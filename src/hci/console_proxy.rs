use anyhow::{anyhow, Result};
use axum::body::Body;
use axum::extract::ws::{Message as AxumWsMsg, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Response, StatusCode};
use axum::response::IntoResponse;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use futures_util::{SinkExt, StreamExt};
use rand::RngCore;
use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as TungMsg;
use tokio_tungstenite::{connect_async_tls_with_config, Connector};
use tracing::warn;
use url::Url;

use crate::domain;
use crate::hci::{
    build_http_client, build_insecure_ws_rustls_config, first_non_empty, ConsoleSession,
};
use crate::store::Store;

pub const CONSOLE_PROXY_PREFIX: &str = "/api/v1/machines/console-proxy";
pub const AGENT_CONSOLE_WS_PATH: &str = "/api/v1/agent/console/ws";
pub const AGENT_TERMINAL_WS_PATH: &str = "/api/v1/agent/terminal/ws";
pub const AGENT_CONSOLE_TOKEN_HEADER: &str = "x-pzagent-console-token";
const RFB_KEYSYM_SHIFT_L: u32 = 0xFFE1;

/// 向活跃 VNC WebSocket 注入的控制指令。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleWsCommand {
    /// 非增量全帧刷新（FramebufferUpdateRequest incremental=0，只读安全无副作用）
    RefreshFrame,
    /// 唤醒休眠显示器（发送无害 Shift_L 轻触 + 非增量全帧刷新，仅交互模式生效）
    WakeDisplay,
}

/// 单次短期免认证同源控制台代理会话。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConsoleProxySession {
    pub session_id: String,
    pub machine_code: String,
    pub machine_name: String,
    pub user_id: String,
    pub upstream_origin: String,
    pub entry_path_query: String,
    pub direct_url: String,
    pub protocol: String,
    pub console_type: String,
    #[serde(default)]
    pub channel: String,
    pub verify_ssl: bool,
    #[serde(skip)]
    pub upstream_headers: BTreeMap<String, String>,
    #[serde(skip)]
    pub cookies: HashMap<String, String>,
    pub is_mock: bool,
    pub read_only: bool,
    pub expires_at: DateTime<Utc>,
}

impl ConsoleProxySession {
    pub fn proxy_prefix(&self) -> String {
        format!("{CONSOLE_PROXY_PREFIX}/{}", self.session_id)
    }

    pub fn entry_proxy_url(&self) -> String {
        format!("{}/entry", self.proxy_prefix())
    }

    pub fn ws_proxy_url(&self) -> String {
        format!("{}/ws", self.proxy_prefix())
    }
}

/// 管理内存级短期同源控制台会话、HTTP/WebSocket 反向代理及机器活跃防关机租约。
pub struct ConsoleProxyManager {
    repo: Arc<dyn Store>,
    sessions: RwLock<HashMap<String, ConsoleProxySession>>,
    ws_senders: RwLock<HashMap<String, Vec<mpsc::Sender<ConsoleWsCommand>>>>,
}

impl ConsoleProxyManager {
    pub fn new(repo: Arc<dyn Store>) -> Self {
        Self {
            repo,
            sessions: RwLock::new(HashMap::new()),
            ws_senders: RwLock::new(HashMap::new()),
        }
    }

    fn cleanup_locked(map: &mut HashMap<String, ConsoleProxySession>, now: DateTime<Utc>) {
        map.retain(|_, s| s.expires_at > now);
    }

    fn register_ws_channel(&self, session_id: &str) -> mpsc::Receiver<ConsoleWsCommand> {
        let (tx, rx) = mpsc::channel(16);
        let mut map = self.ws_senders.write().unwrap();
        let entry = map.entry(session_id.to_string()).or_default();
        entry.retain(|s| !s.is_closed());
        entry.push(tx);
        rx
    }

    fn prune_ws_channels(&self, session_id: &str) {
        let mut map = self.ws_senders.write().unwrap();
        if let Some(list) = map.get_mut(session_id) {
            list.retain(|s| !s.is_closed());
            if list.is_empty() {
                map.remove(session_id);
            }
        }
    }

    /// 主动向当前控制台会话的活跃 VNC WebSocket 发送全帧刷新或显示器唤醒指令。
    /// 当会话处于观摩只读模式时，即使请求 `wake_display=true` 也会自动降级为纯只读全帧刷新。
    pub async fn trigger_console_action(
        &self,
        session_id: &str,
        wake_display: bool,
    ) -> Result<bool> {
        let Some(sess) = self.get_session(session_id) else {
            return Err(anyhow!("控制台会话已过期"));
        };
        if sess.is_mock || sess.console_type == "agent_terminal" {
            return Ok(false);
        }
        let cmd = if wake_display && !sess.read_only {
            ConsoleWsCommand::WakeDisplay
        } else {
            ConsoleWsCommand::RefreshFrame
        };
        let mut delivered = false;
        let mut map = self.ws_senders.write().unwrap();
        if let Some(list) = map.get_mut(session_id) {
            list.retain(|s| !s.is_closed());
            for tx in list.iter() {
                if tx.try_send(cmd).is_ok() {
                    delivered = true;
                }
            }
            if list.is_empty() {
                map.remove(session_id);
            }
        }
        Ok(delivered)
    }

    pub async fn create_session(
        &self,
        machine: &domain::Machine,
        cluster: &domain::HCICluster,
        cs: &ConsoleSession,
        user_id: &str,
        read_only: bool,
    ) -> Result<ConsoleProxySession> {
        let now = Utc::now();
        let mut raw_url = cs.url.trim().to_string();
        let is_mock = raw_url.starts_with("mock-console://");

        let (upstream_origin, entry_path_query) = if is_mock {
            (String::new(), "/".to_string())
        } else {
            let parsed = match Url::parse(&raw_url) {
                Ok(u) if !u.scheme().is_empty() && u.has_host() => u,
                _ => {
                    let base_str = format!("{}/", cluster.base_url.trim_end_matches('/'));
                    let base = Url::parse(&base_str)
                        .map_err(|_| anyhow!("上游控制台 URL 非法: {}", cs.url))?;
                    let joined = base
                        .join(&raw_url)
                        .map_err(|_| anyhow!("上游控制台 URL 非法: {}", cs.url))?;
                    raw_url = joined.to_string();
                    joined
                }
            };
            let host = parsed
                .host_str()
                .ok_or_else(|| anyhow!("上游控制台 URL 非法: {}", cs.url))?;
            let origin = match parsed.port() {
                Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
                None => format!("{}://{}", parsed.scheme(), host),
            };
            let mut pq = if parsed.path().is_empty() {
                "/".to_string()
            } else {
                parsed.path().to_string()
            };
            if let Some(q) = parsed.query() {
                pq.push('?');
                pq.push_str(q);
            }
            (origin, pq)
        };

        let ttl = if cs.expires_in < 300 {
            3600i64
        } else {
            cs.expires_in.min(7200) as i64
        };

        let sess = ConsoleProxySession {
            session_id: generate_session_id(),
            machine_code: machine.machine_code.clone(),
            machine_name: machine.display_name().to_string(),
            user_id: user_id.to_string(),
            upstream_origin,
            entry_path_query,
            direct_url: raw_url,
            protocol: first_non_empty(&[&cs.protocol, "vnc"]),
            console_type: first_non_empty(&[&cs.console_type, "novnc"]),
            channel: "hci".to_string(),
            verify_ssl: cluster.verify_ssl,
            upstream_headers: cs.headers.clone(),
            cookies: HashMap::new(),
            is_mock,
            read_only,
            expires_at: now + ChronoDuration::seconds(ttl),
        };

        {
            let mut map = self.sessions.write().unwrap();
            Self::cleanup_locked(&mut map, now);
            map.insert(sess.session_id.clone(), sess.clone());
        }

        self.touch_machine_activity(&machine.machine_code, Duration::from_secs(120))
            .await;
        Ok(sess)
    }

    /// 创建指向目标机 `pzagent-ng` 内置 RFB WebSocket 控制面的同源代理会话（免超融合直连）。
    pub async fn create_agent_session(
        &self,
        machine: &domain::Machine,
        console_token: &str,
        user_id: &str,
        read_only: bool,
    ) -> Result<ConsoleProxySession> {
        let host = machine.advertise_host.trim();
        if host.is_empty() || machine.api_port <= 0 {
            return Err(anyhow!("目标机未上报有效的 PZAgent 控制面地址"));
        }
        let now = Utc::now();
        let upstream_origin = format!("http://{}:{}", host, machine.api_port);
        let direct_url = format!(
            "ws://{}:{}{}",
            host, machine.api_port, AGENT_CONSOLE_WS_PATH
        );
        let mut upstream_headers = BTreeMap::new();
        if !console_token.trim().is_empty() {
            upstream_headers.insert(
                AGENT_CONSOLE_TOKEN_HEADER.to_string(),
                console_token.trim().to_string(),
            );
        }

        let sess = ConsoleProxySession {
            session_id: generate_session_id(),
            machine_code: machine.machine_code.clone(),
            machine_name: machine.display_name().to_string(),
            user_id: user_id.to_string(),
            upstream_origin,
            entry_path_query: AGENT_CONSOLE_WS_PATH.to_string(),
            direct_url,
            protocol: "vnc".to_string(),
            console_type: "agent_rfb".to_string(),
            channel: "agent".to_string(),
            verify_ssl: false,
            upstream_headers,
            cookies: HashMap::new(),
            is_mock: false,
            read_only,
            expires_at: now + ChronoDuration::seconds(3600),
        };

        {
            let mut map = self.sessions.write().unwrap();
            Self::cleanup_locked(&mut map, now);
            map.insert(sess.session_id.clone(), sess.clone());
        }

        self.touch_machine_activity(&machine.machine_code, Duration::from_secs(120))
            .await;
        Ok(sess)
    }

    /// 创建指向目标机 `pzagent-ng` 内置交互式远程终端 WebSocket 的同源代理会话。
    /// 当传入 `attach_session_id` 时，旁路附着到该机已打开的托管交互终端（支持只读围观或接管）。
    #[allow(clippy::too_many_arguments)]
    pub async fn create_agent_terminal_session(
        &self,
        machine: &domain::Machine,
        console_token: &str,
        user_id: &str,
        shell: Option<&str>,
        cwd: Option<&str>,
        cols: Option<u16>,
        rows: Option<u16>,
    ) -> Result<ConsoleProxySession> {
        self.create_agent_terminal_session_with_attach(
            machine,
            console_token,
            user_id,
            shell,
            cwd,
            cols,
            rows,
            None,
            false,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_agent_terminal_session_with_attach(
        &self,
        machine: &domain::Machine,
        console_token: &str,
        user_id: &str,
        shell: Option<&str>,
        cwd: Option<&str>,
        cols: Option<u16>,
        rows: Option<u16>,
        attach_session_id: Option<&str>,
        readonly: bool,
    ) -> Result<ConsoleProxySession> {
        let host = machine.advertise_host.trim();
        if host.is_empty() || machine.api_port <= 0 {
            return Err(anyhow!("目标机未上报有效的 PZAgent 控制面地址"));
        }
        let now = Utc::now();
        let upstream_origin = format!("http://{}:{}", host, machine.api_port);

        let mut target_url = Url::parse(&format!(
            "ws://{}:{}{}",
            host, machine.api_port, AGENT_TERMINAL_WS_PATH
        ))
        .map_err(|e| anyhow!("构造目标机终端 WebSocket 地址失败: {e}"))?;
        {
            let mut qp = target_url.query_pairs_mut();
            if let Some(sid) = attach_session_id.map(str::trim).filter(|s| !s.is_empty()) {
                qp.append_pair("session_id", sid);
                if readonly {
                    qp.append_pair("readonly", "true");
                }
            } else {
                if let Some(sh) = shell.map(str::trim).filter(|s| !s.is_empty()) {
                    qp.append_pair("shell", sh);
                }
                if let Some(dir) = cwd.map(str::trim).filter(|s| !s.is_empty()) {
                    qp.append_pair("cwd", dir);
                }
                if let Some(c) = cols {
                    qp.append_pair("cols", &c.clamp(20, 500).to_string());
                }
                if let Some(r) = rows {
                    qp.append_pair("rows", &r.clamp(5, 200).to_string());
                }
            }
        }
        let mut entry_path_query = target_url.path().to_string();
        if let Some(q) = target_url.query() {
            if !q.is_empty() {
                entry_path_query.push('?');
                entry_path_query.push_str(q);
            }
        }

        let mut upstream_headers = BTreeMap::new();
        if !console_token.trim().is_empty() {
            upstream_headers.insert(
                AGENT_CONSOLE_TOKEN_HEADER.to_string(),
                console_token.trim().to_string(),
            );
        }

        let sess = ConsoleProxySession {
            session_id: generate_session_id(),
            machine_code: machine.machine_code.clone(),
            machine_name: machine.display_name().to_string(),
            user_id: user_id.to_string(),
            upstream_origin,
            entry_path_query,
            direct_url: target_url.to_string(),
            protocol: "pty".to_string(),
            console_type: "agent_terminal".to_string(),
            channel: "agent".to_string(),
            verify_ssl: false,
            upstream_headers,
            cookies: HashMap::new(),
            is_mock: false,
            read_only: false,
            expires_at: now + ChronoDuration::seconds(3600),
        };

        {
            let mut map = self.sessions.write().unwrap();
            Self::cleanup_locked(&mut map, now);
            map.insert(sess.session_id.clone(), sess.clone());
        }

        self.touch_machine_activity(&machine.machine_code, Duration::from_secs(120))
            .await;
        Ok(sess)
    }

    pub fn get_session(&self, session_id: &str) -> Option<ConsoleProxySession> {
        let now = Utc::now();
        self.sessions
            .read()
            .unwrap()
            .get(session_id)
            .filter(|s| s.expires_at > now)
            .cloned()
    }

    pub async fn heartbeat_session(
        &self,
        session_id: &str,
        read_only: Option<bool>,
    ) -> Option<ConsoleProxySession> {
        let now = Utc::now();
        let sess = {
            let mut map = self.sessions.write().unwrap();
            let s = map.get_mut(session_id)?;
            if s.expires_at <= now {
                return None;
            }
            if let Some(ro) = read_only {
                s.read_only = ro;
            }
            s.clone()
        };
        self.touch_machine_activity(&sess.machine_code, Duration::from_secs(120))
            .await;
        Some(sess)
    }

    pub async fn close_session(&self, session_id: &str) {
        self.ws_senders.write().unwrap().remove(session_id);
        let release_code = {
            let mut map = self.sessions.write().unwrap();
            let Some(removed) = map.remove(session_id) else {
                return;
            };
            let now = Utc::now();
            let still_active = map
                .values()
                .any(|o| o.machine_code == removed.machine_code && o.expires_at > now);
            if still_active {
                None
            } else {
                Some(removed.machine_code)
            }
        };
        if let Some(code) = release_code {
            self.release_machine_activity(&code).await;
        }
    }

    pub async fn touch_machine_activity(&self, machine_code: &str, ttl: Duration) {
        if machine_code.trim().is_empty() {
            return;
        }
        let secs = ttl.as_secs().max(30) as i64;
        let _ = self
            .repo
            .update_machine_console_activity(
                machine_code,
                Some(Utc::now() + ChronoDuration::seconds(secs)),
            )
            .await;
    }

    pub async fn release_machine_activity(&self, machine_code: &str) {
        if machine_code.trim().is_empty() {
            return;
        }
        let _ = self
            .repo
            .update_machine_console_activity(machine_code, None)
            .await;
    }

    /// 处理同源控制台 HTTP 反向代理（含 Mock 控制台渲染与 HTML 路径/WS 重写）。
    pub async fn serve_http(
        &self,
        session_id: &str,
        subpath: &str,
        method: Method,
        raw_query: Option<&str>,
        req_headers: &HeaderMap,
        req_body: bytes::Bytes,
    ) -> Response<Body> {
        let Some(sess) = self.get_session(session_id) else {
            return html_response(
                StatusCode::NOT_FOUND,
                "<h3>控制台会话已过期，请关闭后重新打开远程控制台。</h3>",
            );
        };
        self.touch_machine_activity(&sess.machine_code, Duration::from_secs(120))
            .await;

        if sess.is_mock {
            return html_response(StatusCode::OK, &render_mock_console_html(&sess));
        }
        if sess.channel == "agent"
            || sess.console_type == "agent_rfb"
            || sess.console_type == "agent_terminal"
        {
            return html_response(
                StatusCode::BAD_REQUEST,
                "<h3>当前会话为 PZAgent 内置 WebSocket 通道，请通过 WebSocket 协议连接。</h3>",
            );
        }

        let is_entry = subpath.is_empty() || subpath == "entry";
        let target_url = if is_entry {
            format!("{}{}", sess.upstream_origin, sess.entry_path_query)
        } else {
            let mut rel = format!("/{}", subpath.trim_start_matches('/'));
            if let Some(q) = raw_query {
                if !q.is_empty() {
                    rel.push('?');
                    rel.push_str(q);
                }
            }
            format!("{}{}", sess.upstream_origin, rel)
        };

        let client = build_http_client(sess.verify_ssl, Duration::from_secs(30), is_entry);
        let reqwest_method =
            reqwest::Method::from_bytes(method.as_str().as_bytes()).unwrap_or(reqwest::Method::GET);
        let mut up_req = client.request(reqwest_method, &target_url);

        if let Some(accept) = req_headers.get("accept").and_then(|v| v.to_str().ok()) {
            up_req = up_req.header("Accept", accept);
        }
        if let Some(ct) = req_headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
        {
            up_req = up_req.header("Content-Type", ct);
        }
        let ua = req_headers
            .get("user-agent")
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty())
            .unwrap_or("TestX-Console-Proxy/1.0");
        up_req = up_req.header("User-Agent", ua);
        for (k, v) in &sess.upstream_headers {
            up_req = up_req.header(k.as_str(), v.as_str());
        }
        if !sess.cookies.is_empty() {
            let cookie_str = sess
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            up_req = up_req.header("Cookie", cookie_str);
        }
        if matches!(method, Method::POST | Method::PUT | Method::PATCH) && !req_body.is_empty() {
            up_req = up_req.body(req_body);
        }

        let resp = match up_req.send().await {
            Ok(r) => r,
            Err(err) => {
                return html_response(
                    StatusCode::BAD_GATEWAY,
                    &format!(
                        "<h3>无法连接超融合控制台上游</h3><p>{}</p>",
                        escape_html(&err.to_string())
                    ),
                );
            }
        };

        // 捕获上游 Set-Cookie 存入内存会话
        let set_cookies: Vec<(String, String)> = resp
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter_map(|raw| {
                let first = raw.split(';').next()?.trim();
                let (name, val) = first.split_once('=')?;
                if !val.is_empty() {
                    Some((name.trim().to_string(), val.trim().to_string()))
                } else {
                    None
                }
            })
            .collect();
        if !set_cookies.is_empty() {
            if let Some(s) = self.sessions.write().unwrap().get_mut(session_id) {
                for (k, v) in set_cookies {
                    s.cookies.insert(k, v);
                }
            }
        }

        let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::OK);
        let final_path = resp.url().path().to_string();
        let resp_headers = resp.headers().clone();
        let content_type = resp_headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let raw_bytes = resp.bytes().await.unwrap_or_default();

        let mut builder = Response::builder().status(status);
        for (k, v) in &resp_headers {
            let kl = k.as_str().to_ascii_lowercase();
            if is_hop_by_hop(&kl) {
                continue;
            }
            if kl == "location" {
                if let Ok(loc_str) = v.to_str() {
                    if let Ok(loc_u) = Url::parse(loc_str) {
                        let origin = loc_u.origin().ascii_serialization();
                        if origin == sess.upstream_origin {
                            let mut p = if loc_u.path().is_empty() {
                                "/".to_string()
                            } else {
                                loc_u.path().to_string()
                            };
                            if let Some(q) = loc_u.query() {
                                p.push('?');
                                p.push_str(q);
                            }
                            builder =
                                builder.header("Location", format!("{}{p}", sess.proxy_prefix()));
                            continue;
                        }
                    } else if loc_str.starts_with('/') {
                        builder =
                            builder.header("Location", format!("{}{loc_str}", sess.proxy_prefix()));
                        continue;
                    }
                }
            }
            if let (Ok(hn), Ok(hv)) = (
                HeaderName::from_bytes(k.as_str().as_bytes()),
                HeaderValue::from_bytes(v.as_bytes()),
            ) {
                builder = builder.header(hn, hv);
            }
        }

        if content_type.to_ascii_lowercase().contains("text/html") {
            let ro = self
                .get_session(session_id)
                .map(|s| s.read_only)
                .unwrap_or(sess.read_only);
            let fp = if final_path.is_empty() {
                "/".to_string()
            } else {
                final_path
            };
            let rewritten = rewrite_html_for_proxy(
                &String::from_utf8_lossy(&raw_bytes),
                &sess.proxy_prefix(),
                &sess.upstream_origin,
                &fp,
                ro,
            );
            return builder
                .header("Content-Type", "text/html; charset=utf-8")
                .body(Body::from(rewritten))
                .unwrap_or_else(|_| {
                    html_response(StatusCode::INTERNAL_SERVER_ERROR, "proxy error")
                });
        }

        builder
            .body(Body::from(raw_bytes))
            .unwrap_or_else(|_| html_response(StatusCode::INTERNAL_SERVER_ERROR, "proxy error"))
    }

    /// 处理同源控制台 WebSocket 双向升级代理（支持 `verify_ssl=false` 与防关机租约续期）。
    pub async fn serve_websocket(
        self: Arc<Self>,
        ws: WebSocketUpgrade,
        session_id: String,
        subpath: String,
        raw_query: Option<String>,
        req_headers: HeaderMap,
    ) -> Response<Body> {
        let Some(sess) = self.get_session(&session_id) else {
            return (StatusCode::NOT_FOUND, "console session not available").into_response();
        };
        if sess.is_mock {
            return (StatusCode::NOT_FOUND, "console session not available").into_response();
        }

        let ws_origin = sess
            .upstream_origin
            .replacen("https://", "wss://", 1)
            .replacen("http://", "ws://", 1);
        let upstream_ws_url = if sess.channel == "agent"
            || sess.console_type == "agent_rfb"
            || sess.console_type == "agent_terminal"
        {
            // Agent 内置 RFB / Terminal 通道固定锁定到创建会话时绑定的路径，禁止外部拼接任意路径
            format!("{ws_origin}{}", sess.entry_path_query)
        } else {
            let mut rel = format!("/{}", subpath.trim_start_matches('/'));
            if let Some(ref q) = raw_query {
                if !q.is_empty() {
                    rel.push('?');
                    rel.push_str(q);
                }
            }
            format!("{ws_origin}{rel}")
        };

        let subprotocols: Vec<String> = req_headers
            .get("sec-websocket-protocol")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let Ok(mut up_req) = upstream_ws_url.as_str().into_client_request() else {
            return (StatusCode::BAD_GATEWAY, "invalid upstream websocket url").into_response();
        };
        if let Ok(origin_val) = HeaderValue::from_str(&sess.upstream_origin) {
            up_req.headers_mut().insert("Origin", origin_val);
        }
        for (k, v) in &sess.upstream_headers {
            if let (Ok(hn), Ok(hv)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(v),
            ) {
                up_req.headers_mut().insert(hn, hv);
            }
        }
        if !sess.cookies.is_empty() {
            let cookie_str = sess
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            if let Ok(hv) = HeaderValue::from_str(&cookie_str) {
                up_req.headers_mut().insert("Cookie", hv);
            }
        }
        if !subprotocols.is_empty() {
            if let Ok(hv) = HeaderValue::from_str(&subprotocols.join(", ")) {
                up_req.headers_mut().insert("Sec-WebSocket-Protocol", hv);
            }
        }

        let connector = if upstream_ws_url.starts_with("wss://") && !sess.verify_ssl {
            Some(Connector::Rustls(build_insecure_ws_rustls_config()))
        } else {
            None
        };

        let (up_ws, up_resp) =
            match connect_async_tls_with_config(up_req, None, true, connector).await {
                Ok(ok) => ok,
                Err(err) => {
                    warn!(url = %upstream_ws_url, error = %err, "控制台 WebSocket 连接上游失败");
                    return (
                        StatusCode::BAD_GATEWAY,
                        format!("upstream websocket dial failed: {err}"),
                    )
                        .into_response();
                }
            };

        let negotiated = up_resp
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        let ws = if let Some(proto) = negotiated {
            ws.protocols([proto])
        } else {
            ws
        };

        let machine_code = sess.machine_code.clone();
        let is_agent_rfb = sess.console_type == "agent_rfb";
        let allow_rfb_detect = sess.console_type != "agent_terminal";
        let sid = session_id.clone();
        let manager = self.clone();
        ws.on_upgrade(move |client_ws| async move {
            let cmd_rx = manager.register_ws_channel(&sid);
            relay_websockets(
                manager.clone(),
                sid.clone(),
                machine_code,
                is_agent_rfb,
                allow_rfb_detect,
                client_ws,
                up_ws,
                cmd_rx,
            )
            .await;
            manager.prune_ws_channels(&sid);
        })
    }
}

#[derive(Default)]
struct RfbRelayState {
    is_rfb: bool,
    fb_size: Option<(u16, u16)>,
    u2c_fb_bytes: u64,
    auto_refresh_scheduled: bool,
}

/// 构造 RFC 6143 FramebufferUpdateRequest（10 字节）；`incremental=false` 强制服务端立即返回完整帧。
pub fn build_rfb_fbur(incremental: bool, width: u16, height: u16) -> Vec<u8> {
    vec![
        3,
        if incremental { 1 } else { 0 },
        0,
        0,
        0,
        0,
        (width >> 8) as u8,
        (width & 0xff) as u8,
        (height >> 8) as u8,
        (height & 0xff) as u8,
    ]
}

/// 构造 RFC 6143 KeyEvent（8 字节）。
pub fn build_rfb_key_event(down: bool, keysym: u32) -> Vec<u8> {
    vec![
        4,
        if down { 1 } else { 0 },
        0,
        0,
        ((keysym >> 24) & 0xff) as u8,
        ((keysym >> 16) & 0xff) as u8,
        ((keysym >> 8) & 0xff) as u8,
        (keysym & 0xff) as u8,
    ]
}

/// 严格按 RFB Client-to-Server 消息边界解析二进制帧，提取全屏 FramebufferUpdateRequest 分辨率 `(w, h)`。
/// 仅当整个缓冲严格落在完整消息边界上时才返回 `Some`，避免误判非 RFB 协议或截断帧。
pub fn extract_rfb_fbur_size(buf: &[u8]) -> Option<(u16, u16)> {
    if buf.is_empty() {
        return None;
    }
    let mut off = 0usize;
    let mut found: Option<(u16, u16)> = None;
    while off < buf.len() {
        match buf[off] {
            // SetPixelFormat (20 bytes)
            0 => {
                if off + 20 > buf.len() {
                    return None;
                }
                off += 20;
            }
            // SetEncodings (4 + 4*n bytes)
            2 => {
                if off + 4 > buf.len() {
                    return None;
                }
                let n = u16::from_be_bytes([buf[off + 2], buf[off + 3]]) as usize;
                let total = 4usize.checked_add(n.checked_mul(4)?)?;
                if off + total > buf.len() {
                    return None;
                }
                off += total;
            }
            // FramebufferUpdateRequest (10 bytes)
            3 => {
                if off + 10 > buf.len() {
                    return None;
                }
                let inc = buf[off + 1];
                if inc > 1 {
                    return None;
                }
                let x = u16::from_be_bytes([buf[off + 2], buf[off + 3]]);
                let y = u16::from_be_bytes([buf[off + 4], buf[off + 5]]);
                let w = u16::from_be_bytes([buf[off + 6], buf[off + 7]]);
                let h = u16::from_be_bytes([buf[off + 8], buf[off + 9]]);
                if x == 0 && y == 0 && w >= 64 && h >= 64 {
                    found = Some((w, h));
                }
                off += 10;
            }
            // KeyEvent (8 bytes)
            4 => {
                if off + 8 > buf.len() {
                    return None;
                }
                off += 8;
            }
            // PointerEvent (6 bytes)
            5 => {
                if off + 6 > buf.len() {
                    return None;
                }
                off += 6;
            }
            // ClientCutText (8 + len bytes)
            6 => {
                if off + 8 > buf.len() {
                    return None;
                }
                let len =
                    u32::from_be_bytes([buf[off + 4], buf[off + 5], buf[off + 6], buf[off + 7]])
                        as usize;
                let total = 8usize.checked_add(len)?;
                if off + total > buf.len() {
                    return None;
                }
                off += total;
            }
            _ => return None,
        }
    }
    if off == buf.len() {
        found
    } else {
        None
    }
}

async fn send_rfb_wake_sequence(up_send_tx: &mpsc::Sender<TungMsg>, w: u16, h: u16) {
    let _ = up_send_tx
        .send(TungMsg::Binary(
            build_rfb_key_event(true, RFB_KEYSYM_SHIFT_L).into(),
        ))
        .await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    let _ = up_send_tx
        .send(TungMsg::Binary(
            build_rfb_key_event(false, RFB_KEYSYM_SHIFT_L).into(),
        ))
        .await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    let _ = up_send_tx
        .send(TungMsg::Binary(build_rfb_fbur(false, w, h).into()))
        .await;
}

/// 服务端协议级 RFB C2S 只读过滤状态机：
/// - 跟踪 RFB 3.x 握手阶段（`ClientVersion` -> `SecurityType::None` -> `ClientInit`）与后续消息边界；
/// - 观摩只读模式 (`read_only=true`) 下自动拦截丢弃 `KeyEvent(4)`、`PointerEvent(5)`、`ClientCutText(6)`，
///   同时放行 `SetPixelFormat(0)`、`SetEncodings(2)`、`FramebufferUpdateRequest(3)`；
/// - 遇到自定义安全握手或非标准扩展消息自动退回安全透传，绝不破坏连接。
#[derive(Debug)]
pub struct RfbClientReadOnlyFilter {
    stage: RfbFilterStage,
    buf: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RfbFilterStage {
    HandshakeVersion,
    HandshakeSecuritySelect,
    HandshakeClientInit,
    Messages,
    Passthrough,
}

#[derive(Debug, Default)]
pub struct RfbFilterOutput {
    pub forward_bytes: Vec<u8>,
    pub last_fbur_size: Option<(u16, u16)>,
}

impl RfbClientReadOnlyFilter {
    pub fn new() -> Self {
        Self {
            stage: RfbFilterStage::HandshakeVersion,
            buf: Vec::new(),
        }
    }

    pub fn process(&mut self, incoming: &[u8], read_only: bool) -> RfbFilterOutput {
        let mut out = RfbFilterOutput::default();
        if incoming.is_empty() {
            return out;
        }
        if self.stage == RfbFilterStage::Passthrough {
            out.forward_bytes.extend_from_slice(incoming);
            return out;
        }

        self.buf.extend_from_slice(incoming);

        loop {
            match self.stage {
                RfbFilterStage::HandshakeVersion => {
                    let prefix_len = self.buf.len().min(4);
                    if self.buf[..prefix_len] != b"RFB "[..prefix_len] {
                        self.stage = RfbFilterStage::Passthrough;
                        out.forward_bytes.append(&mut self.buf);
                        break;
                    }
                    if self.buf.len() < 12 {
                        break;
                    }
                    if !self.buf.starts_with(b"RFB ")
                        || self.buf[7] != b'.'
                        || self.buf[11] != b'\n'
                    {
                        self.stage = RfbFilterStage::Passthrough;
                        out.forward_bytes.append(&mut self.buf);
                        break;
                    }
                    let minor = std::str::from_utf8(&self.buf[8..11])
                        .ok()
                        .and_then(|s| s.parse::<u16>().ok())
                        .unwrap_or(8);
                    out.forward_bytes.extend(self.buf.drain(..12));
                    self.stage = if minor >= 7 {
                        RfbFilterStage::HandshakeSecuritySelect
                    } else {
                        RfbFilterStage::HandshakeClientInit
                    };
                }
                RfbFilterStage::HandshakeSecuritySelect => {
                    if self.buf.is_empty() {
                        break;
                    }
                    let sec = self.buf.remove(0);
                    out.forward_bytes.push(sec);
                    // 仅 SecurityType::None (1) 无后续质询字节，其他认证协议回退透传避免误判
                    self.stage = if sec == 1 {
                        RfbFilterStage::HandshakeClientInit
                    } else {
                        RfbFilterStage::Passthrough
                    };
                    if self.stage == RfbFilterStage::Passthrough {
                        out.forward_bytes.append(&mut self.buf);
                        break;
                    }
                }
                RfbFilterStage::HandshakeClientInit => {
                    if self.buf.is_empty() {
                        break;
                    }
                    out.forward_bytes.push(self.buf.remove(0));
                    self.stage = RfbFilterStage::Messages;
                }
                RfbFilterStage::Messages => {
                    if self.buf.is_empty() {
                        break;
                    }
                    let msg_type = self.buf[0];
                    let msg_len = match msg_type {
                        // SetPixelFormat (20 bytes)
                        0 => Some(20usize),
                        // SetEncodings (4 + 4*n bytes)
                        2 => {
                            if self.buf.len() < 4 {
                                break;
                            }
                            let n = u16::from_be_bytes([self.buf[2], self.buf[3]]) as usize;
                            4usize.checked_add(n.saturating_mul(4))
                        }
                        // FramebufferUpdateRequest (10 bytes)
                        3 => Some(10usize),
                        // KeyEvent (8 bytes)
                        4 => Some(8usize),
                        // PointerEvent (6 bytes)
                        5 => Some(6usize),
                        // ClientCutText (8 + len bytes)
                        6 => {
                            if self.buf.len() < 8 {
                                break;
                            }
                            let len = u32::from_be_bytes([
                                self.buf[4],
                                self.buf[5],
                                self.buf[6],
                                self.buf[7],
                            ]) as usize;
                            if len > 16 * 1024 * 1024 {
                                None
                            } else {
                                8usize.checked_add(len)
                            }
                        }
                        _ => None,
                    };

                    let Some(total) = msg_len else {
                        self.stage = RfbFilterStage::Passthrough;
                        out.forward_bytes.append(&mut self.buf);
                        break;
                    };
                    if self.buf.len() < total {
                        break;
                    }

                    if msg_type == 3 {
                        let x = u16::from_be_bytes([self.buf[2], self.buf[3]]);
                        let y = u16::from_be_bytes([self.buf[4], self.buf[5]]);
                        let w = u16::from_be_bytes([self.buf[6], self.buf[7]]);
                        let h = u16::from_be_bytes([self.buf[8], self.buf[9]]);
                        if x == 0 && y == 0 && w >= 64 && h >= 64 {
                            out.last_fbur_size = Some((w, h));
                        }
                    }

                    let drop_for_ro = read_only && matches!(msg_type, 4..=6);
                    if drop_for_ro {
                        self.buf.drain(..total);
                    } else {
                        out.forward_bytes.extend(self.buf.drain(..total));
                    }
                }
                RfbFilterStage::Passthrough => {
                    out.forward_bytes.append(&mut self.buf);
                    break;
                }
            }
        }

        out
    }
}

impl Default for RfbClientReadOnlyFilter {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(clippy::too_many_arguments)]
async fn relay_websockets<S>(
    manager: Arc<ConsoleProxyManager>,
    session_id: String,
    machine_code: String,
    is_agent_rfb: bool,
    allow_rfb_detect: bool,
    client_ws: WebSocket,
    up_ws: tokio_tungstenite::WebSocketStream<S>,
    mut cmd_rx: mpsc::Receiver<ConsoleWsCommand>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    manager
        .touch_machine_activity(&machine_code, Duration::from_secs(120))
        .await;

    let (mut client_tx, mut client_rx) = client_ws.split();
    let (mut up_tx, mut up_rx) = up_ws.split();
    let (up_send_tx, mut up_send_rx) = mpsc::channel::<TungMsg>(256);
    let rfb_state = Arc::new(RwLock::new(RfbRelayState {
        is_rfb: is_agent_rfb,
        ..Default::default()
    }));

    // 单一上游写入协程：串行化客户端透传、保活 Ping、全帧刷新与唤醒序列，绝不交错破坏 RFB 帧边界
    let up_writer = async move {
        while let Some(msg) = up_send_rx.recv().await {
            let is_close = matches!(msg, TungMsg::Close(_));
            if up_tx.send(msg).await.is_err() {
                break;
            }
            if is_close {
                break;
            }
        }
    };

    let keepalive_mgr = manager.clone();
    let keepalive_code = machine_code.clone();
    let keepalive_tx = up_send_tx.clone();
    let keepalive = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(25));
        interval.tick().await;
        loop {
            interval.tick().await;
            keepalive_mgr
                .touch_machine_activity(&keepalive_code, Duration::from_secs(120))
                .await;
            if keepalive_tx
                .send(TungMsg::Ping(Vec::new().into()))
                .await
                .is_err()
            {
                break;
            }
        }
    });

    // 响应主动刷新 / 唤醒指令
    let cmd_state = rfb_state.clone();
    let cmd_up_tx = up_send_tx.clone();
    let cmd_task = tokio::spawn(async move {
        while let Some(cmd) = cmd_rx.recv().await {
            let dims = {
                let st = cmd_state.read().unwrap();
                if st.is_rfb {
                    st.fb_size
                } else {
                    None
                }
            };
            let Some((w, h)) = dims else {
                continue;
            };
            match cmd {
                ConsoleWsCommand::RefreshFrame => {
                    let _ = cmd_up_tx
                        .send(TungMsg::Binary(build_rfb_fbur(false, w, h).into()))
                        .await;
                }
                ConsoleWsCommand::WakeDisplay => {
                    send_rfb_wake_sequence(&cmd_up_tx, w, h).await;
                }
            }
        }
    });

    let c2u_state = rfb_state.clone();
    let c2u_mgr = manager.clone();
    let c2u_sid = session_id.clone();
    let c2u_tx = up_send_tx.clone();
    let auto_refresh_handle: Arc<std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>> =
        Arc::new(std::sync::Mutex::new(None));
    let auto_refresh_holder = auto_refresh_handle.clone();

    let c2u = async move {
        let mut ro_filter = RfbClientReadOnlyFilter::new();
        while let Some(Ok(msg)) = client_rx.next().await {
            let mut should_schedule_refresh = false;
            let out = match msg {
                AxumWsMsg::Binary(b) => {
                    let is_rfb = c2u_state.read().unwrap().is_rfb;
                    if is_rfb {
                        let is_ro = c2u_mgr
                            .get_session(&c2u_sid)
                            .map(|s| s.read_only)
                            .unwrap_or(false);
                        let filtered = ro_filter.process(&b, is_ro);
                        let fbur_dims = filtered
                            .last_fbur_size
                            .or_else(|| extract_rfb_fbur_size(&b));
                        if let Some((w, h)) = fbur_dims {
                            let mut st = c2u_state.write().unwrap();
                            st.fb_size = Some((w, h));
                            if !st.auto_refresh_scheduled && !is_agent_rfb {
                                st.auto_refresh_scheduled = true;
                                should_schedule_refresh = true;
                            }
                        }
                        if filtered.forward_bytes.is_empty() {
                            continue;
                        }
                        TungMsg::Binary(filtered.forward_bytes.into())
                    } else {
                        TungMsg::Binary(b)
                    }
                }
                AxumWsMsg::Text(t) => TungMsg::Text(t.to_string().into()),
                AxumWsMsg::Ping(p) => TungMsg::Ping(p),
                AxumWsMsg::Pong(p) => TungMsg::Pong(p),
                AxumWsMsg::Close(_) => {
                    let _ = c2u_tx.send(TungMsg::Close(None)).await;
                    break;
                }
            };
            if c2u_tx.send(out).await.is_err() {
                break;
            }
            if should_schedule_refresh {
                let st_clone = c2u_state.clone();
                let tx_clone = c2u_tx.clone();
                let mgr_clone = c2u_mgr.clone();
                let sid_clone = c2u_sid.clone();
                let handle = tokio::spawn(async move {
                    // 建连后 +500ms 与 +1500ms 两次被动全帧刷新（incremental=0），修复长时静态画面/画布尺寸变化导致的首帧黑屏
                    for delay_ms in [500u64, 1000u64] {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                        let dims = st_clone.read().unwrap().fb_size;
                        if let Some((w, h)) = dims {
                            if tx_clone
                                .send(TungMsg::Binary(build_rfb_fbur(false, w, h).into()))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                    // 若仍几乎未收到像素数据且处于交互控制模式，轻触 Shift_L 唤醒休眠显示器并补拉全帧
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    let (dims, bytes_seen) = {
                        let st = st_clone.read().unwrap();
                        (st.fb_size, st.u2c_fb_bytes)
                    };
                    let is_ro = mgr_clone
                        .get_session(&sid_clone)
                        .map(|s| s.read_only)
                        .unwrap_or(true);
                    if !is_ro && bytes_seen < 512 {
                        if let Some((w, h)) = dims {
                            send_rfb_wake_sequence(&tx_clone, w, h).await;
                        }
                    }
                });
                *auto_refresh_holder.lock().unwrap() = Some(handle);
            }
        }
    };

    let u2c_state = rfb_state.clone();
    let u2c = async move {
        let mut first_bin = true;
        while let Some(Ok(msg)) = up_rx.next().await {
            if allow_rfb_detect {
                if let TungMsg::Binary(ref b) = msg {
                    if first_bin {
                        first_bin = false;
                        if b.len() >= 12 && b.starts_with(b"RFB ") {
                            u2c_state.write().unwrap().is_rfb = true;
                        }
                    } else {
                        let mut st = u2c_state.write().unwrap();
                        if st.is_rfb && st.fb_size.is_some() {
                            st.u2c_fb_bytes = st.u2c_fb_bytes.saturating_add(b.len() as u64);
                        }
                    }
                }
            }
            let out = match msg {
                TungMsg::Text(t) => AxumWsMsg::Text(t.to_string().into()),
                TungMsg::Binary(b) => AxumWsMsg::Binary(b),
                TungMsg::Ping(p) => AxumWsMsg::Ping(p),
                TungMsg::Pong(p) => AxumWsMsg::Pong(p),
                TungMsg::Close(_) => {
                    let _ = client_tx.send(AxumWsMsg::Close(None)).await;
                    break;
                }
                TungMsg::Frame(_) => continue,
            };
            if client_tx.send(out).await.is_err() {
                break;
            }
        }
    };

    tokio::select! {
        _ = c2u => {}
        _ = u2c => {}
        _ = up_writer => {}
    }
    keepalive.abort();
    cmd_task.abort();
    let pending_refresh = auto_refresh_handle.lock().unwrap().take();
    if let Some(h) = pending_refresh {
        h.abort();
    }
}

fn generate_session_id() -> String {
    let mut buf = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

fn is_hop_by_hop(lower_name: &str) -> bool {
    matches!(
        lower_name,
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailers"
            | "transfer-encoding"
            | "upgrade"
            | "content-encoding"
            | "content-length"
            | "x-frame-options"
            | "content-security-policy"
            | "content-security-policy-report-only"
            | "set-cookie"
    )
}

fn html_root_attr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)(\b(?:src|href|action)\s*=\s*["'])(/[^"']*)"#).unwrap())
}

fn head_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)<head\b[^>]*>").unwrap())
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn html_response(status: StatusCode, body: &str) -> Response<Body> {
    Response::builder()
        .status(status)
        .header("Content-Type", "text/html; charset=utf-8")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn build_read_only_guard_script(session_id: &str, read_only: bool) -> String {
    let initial = if read_only { "true" } else { "false" };
    let sid_json = serde_json::to_string(session_id).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"<script>(function(){{var SID={sid_json};var RO={initial};var BOUND=false;var EV=['keydown','keyup','keypress','mousedown','mouseup','mousemove','click','dblclick','contextmenu','wheel','pointerdown','pointerup','pointermove','touchstart','touchmove','touchend','paste','cut','drop','beforeinput','input'];function isRO(){{try{{var m=window.top&&window.top.__TESTX_CONSOLE_RO_MAP__;if(m&&SID&&Object.prototype.hasOwnProperty.call(m,SID))return Boolean(m[SID]);}}catch(e){{}}return RO;}}function guard(e){{if(!isRO()){{syncListeners();return;}}if(e&&e.isTrusted===false)return;e.preventDefault();e.stopImmediatePropagation();return false;}}function syncListeners(){{var want=isRO();if(want===BOUND)return;for(var i=0;i<EV.length;i++){{if(want){{window.addEventListener(EV[i],guard,{{capture:true,passive:false}});}}else{{window.removeEventListener(EV[i],guard,true);}}}}BOUND=want;}}function syncBadge(){{try{{if(window.self!==window.top)return;var b=document.getElementById('__testx_ro_badge');if(!isRO()){{if(b)b.remove();return;}}if(!b&&document.body){{b=document.createElement('div');b.id='__testx_ro_badge';b.textContent='观摩只读模式（已拦截鼠标键盘输入）';b.style.cssText='position:fixed;top:10px;right:12px;z-index:2147483647;pointer-events:none;background:rgba(180,83,9,0.92);color:#fff;font:12px/1.4 system-ui,sans-serif;padding:4px 10px;border-radius:999px;box-shadow:0 2px 8px rgba(0,0,0,0.35);';document.body.appendChild(b);}}}}catch(e){{}}}}function broadcastChildren(val){{try{{var fs=window.frames;for(var i=0;i<fs.length;i++){{try{{fs[i].postMessage({{type:'testx_console_read_only',sessionId:SID,readOnly:val}},'*');}}catch(e){{}}}}}}catch(e){{}}}}function releaseAndFocus(){{try{{if(document.pointerLockElement&&document.exitPointerLock)document.exitPointerLock();}}catch(e){{}}try{{window.focus();var cv=document.querySelector('canvas');if(cv){{if(cv.style&&cv.style.pointerEvents==='none')cv.style.pointerEvents='';if(typeof cv.focus==='function')cv.focus({{preventScroll:true}});}}}}catch(e){{}}}}function setRO(v){{RO=Boolean(v);syncListeners();if(isRO()){{try{{if(document.activeElement&&document.activeElement.blur)document.activeElement.blur();}}catch(e){{}}}}else{{releaseAndFocus();}}syncBadge();broadcastChildren(isRO());}}function checkBlankCanvas(){{try{{if(window.self===window.top)return;var cvs=document.querySelectorAll('canvas');var target=null;for(var i=0;i<cvs.length;i++){{if(cvs[i].width>=64&&cvs[i].height>=64){{target=cvs[i];break;}}}}if(!target)return;var ctx=target.getContext('2d');if(!ctx)return;var allBlack=true;for(var r=1;r<=5&&allBlack;r++){{for(var c=1;c<=5&&allBlack;c++){{var px=Math.min(target.width-1,Math.floor((target.width*c)/6));var py=Math.min(target.height-1,Math.floor((target.height*r)/6));var d=ctx.getImageData(px,py,1,1).data;if(d[0]>4||d[1]>4||d[2]>4)allBlack=false;}}}}if(allBlack){{window.top.postMessage({{type:'testx_console_blank_detected',sessionId:SID}},window.location.origin);}}}}catch(e){{}}}}window.addEventListener('message',function(ev){{var ok=(ev.origin===window.location.origin||ev.origin==='null'||window.location.origin==='null');if(ok&&ev.data&&ev.data.type==='testx_console_read_only'){{if(!ev.data.sessionId||!SID||ev.data.sessionId===SID)setRO(ev.data.readOnly);}}}});syncListeners();function onReady(){{syncListeners();syncBadge();setTimeout(checkBlankCanvas,1600);setTimeout(checkBlankCanvas,3200);}}if(document.readyState==='loading'){{document.addEventListener('DOMContentLoaded',onReady);}}else{{onReady();}}}})();</script>"#
    )
}

fn build_ws_fetch_shim(proxy_prefix: &str, upstream_origin: &str, read_only: bool) -> String {
    let pj = serde_json::to_string(proxy_prefix).unwrap_or_else(|_| "\"\"".into());
    let uj = serde_json::to_string(upstream_origin).unwrap_or_else(|_| "\"\"".into());
    let session_id = proxy_prefix
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("");
    format!(
        r#"<script>(function(){{var P={pj},U={uj};function rw(raw,isWs){{try{{var s=String(raw||'');if(!s||s.indexOf(P)===0||s.indexOf('data:')===0||s.indexOf('blob:')===0)return s;var u=new URL(s,window.location.href);var p=u.pathname||'';if(p.indexOf(P)===0)return s;var up=U?new URL(U):null;if(u.host===window.location.host||(up&&u.host===up.host)){{var scheme=isWs?(window.location.protocol==='https:'?'wss:':'ws:'):window.location.protocol;return scheme+'//'+window.location.host+P+(p.charAt(0)==='/'?p:'/'+p)+(u.search||'');}}}}catch(e){{}}return raw;}}var OrigWS=window.WebSocket;if(OrigWS){{window.WebSocket=function(u,p){{var t=rw(u,true);return p!==undefined?new OrigWS(t,p):new OrigWS(t);}};window.WebSocket.prototype=OrigWS.prototype;window.WebSocket.CONNECTING=OrigWS.CONNECTING;window.WebSocket.OPEN=OrigWS.OPEN;window.WebSocket.CLOSING=OrigWS.CLOSING;window.WebSocket.CLOSED=OrigWS.CLOSED;}}var origFetch=window.fetch;if(origFetch){{window.fetch=function(inpt,init){{if(typeof inpt==='string')return origFetch.call(this,rw(inpt,false),init);return origFetch.call(this,inpt,init);}};}}if(window.XMLHttpRequest&&window.XMLHttpRequest.prototype){{var origOpen=window.XMLHttpRequest.prototype.open;window.XMLHttpRequest.prototype.open=function(m,u){{var args=Array.prototype.slice.call(arguments);if(typeof u==='string')args[1]=rw(u,false);return origOpen.apply(this,args);}};}}}})();</script>{}"#,
        build_read_only_guard_script(session_id, read_only)
    )
}

pub fn rewrite_html_for_proxy(
    html_text: &str,
    proxy_prefix: &str,
    upstream_origin: &str,
    final_path: &str,
    read_only: bool,
) -> String {
    let escaped_prefix = proxy_prefix.trim_end_matches('/');
    let mut rewritten = html_root_attr_re()
        .replace_all(html_text, |caps: &Captures<'_>| {
            let prefix_attr = &caps[1];
            let raw_path = &caps[2];
            if raw_path.starts_with("//")
                || raw_path.starts_with(&format!("{CONSOLE_PROXY_PREFIX}/"))
            {
                caps[0].to_string()
            } else {
                format!("{prefix_attr}{escaped_prefix}{raw_path}")
            }
        })
        .into_owned();

    if !upstream_origin.is_empty() {
        rewritten = rewritten.replace(
            &format!("{upstream_origin}/"),
            &format!("{escaped_prefix}/"),
        );
    }

    let dir_path = match final_path.rfind('/') {
        Some(idx) if idx > 0 => &final_path[..idx],
        _ => "",
    };
    let base_href = format!("{escaped_prefix}{dir_path}/");
    let inject = format!(
        r#"<base href="{}">{}"#,
        escape_html(&base_href),
        build_ws_fetch_shim(escaped_prefix, upstream_origin, read_only)
    );
    if let Some(m) = head_tag_re().find(&rewritten) {
        format!(
            "{}{}{}",
            &rewritten[..m.end()],
            inject,
            &rewritten[m.end()..]
        )
    } else {
        format!("{inject}{rewritten}")
    }
}

fn render_mock_console_html(sess: &ConsoleProxySession) -> String {
    let name = escape_html(&sess.machine_name);
    let code = escape_html(&sess.machine_code);
    let mode_text = if sess.read_only {
        "当前处于观摩只读模式（鼠标与键盘输入已拦截）。"
    } else {
        "当前处于交互控制模式（允许鼠标与键盘输入）。"
    };
    format!(
        r#"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8" /><title>Mock 远程控制台 - {name}</title>{}<style>body{{margin:0;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;background:#0f172a;color:#e2e8f0;display:flex;align-items:center;justify-content:center;min-height:100vh}}.box{{border:1px solid #334155;background:#1e293b;border-radius:12px;padding:24px 28px;max-width:560px}}h1{{margin:0 0 8px;font-size:16px;color:#38bdf8}}p{{margin:6px 0;font-size:13px;color:#cbd5e1;line-height:1.6}}.badge{{display:inline-block;background:#065f46;color:#a7f3d0;padding:2px 8px;border-radius:999px;font-size:12px;margin-bottom:10px}}</style></head><body><div class="box"><span class="badge">Mock noVNC 演练控制台已连接</span><h1>{name} ({code})</h1><p>当前集群为内置 Mock 演练驱动，生产接入深信服 SCP 后此处直接展示虚拟机 noVNC 远程桌面。</p><p id="mode-note">{mode_text}</p><p>控制台活跃保护锁已生效：关闭本窗口前，弹性编排器不会自动关机或驱逐该虚拟机。</p></div></body></html>"#,
        build_read_only_guard_script(&sess.session_id, sess.read_only)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfb_read_only_filter_drops_input_and_preserves_display_requests() {
        let mut filter = RfbClientReadOnlyFilter::new();

        // 1) RFB 3.8 握手 + None 安全类型 + ClientInit 即使在只读模式下也必须完整放行
        let mut handshake = Vec::new();
        handshake.extend_from_slice(b"RFB 003.008\n");
        handshake.push(1); // SecurityType::None
        handshake.push(1); // ClientInit (shared=1)
        let res = filter.process(&handshake, true);
        assert_eq!(res.forward_bytes, handshake);

        // 2) 合并帧：FBUR + KeyEvent + PointerEvent + ClientCutText -> 只读模式仅保留 FBUR
        let fbur = build_rfb_fbur(true, 1920, 1080);
        let key = build_rfb_key_event(true, 0x0061);
        let ptr = vec![5, 1, 0, 100, 0, 200];
        let cut = vec![6, 0, 0, 0, 0, 0, 0, 2, b'o', b'k'];
        let mut mixed = Vec::new();
        mixed.extend_from_slice(&fbur);
        mixed.extend_from_slice(&key);
        mixed.extend_from_slice(&ptr);
        mixed.extend_from_slice(&cut);

        // 刻意拆成两个半包验证跨帧状态机
        let part1 = filter.process(&mixed[..13], true);
        assert_eq!(part1.forward_bytes, fbur);
        assert_eq!(part1.last_fbur_size, Some((1920, 1080)));
        let part2 = filter.process(&mixed[13..], true);
        assert!(part2.forward_bytes.is_empty());

        // 3) 切换为交互模式后，键鼠与剪贴板立即恢复放行
        let res_rw = filter.process(&[key.as_slice(), ptr.as_slice()].concat(), false);
        assert_eq!(res_rw.forward_bytes.len(), key.len() + ptr.len());
    }

    #[tokio::test]
    async fn agent_terminal_session_encodes_query_and_isolates_protocol() {
        let store = Arc::new(crate::store::memory::MemoryStore::new());
        let mgr = ConsoleProxyManager::new(store);
        let machine = domain::Machine {
            machine_code: "win-1".to_string(),
            hostname: "DESKTOP-1".to_string(),
            advertise_host: "10.0.0.5".to_string(),
            api_port: 19700,
            ..Default::default()
        };
        let sess = mgr
            .create_agent_terminal_session(
                &machine,
                "secret-token-123",
                "u1",
                Some("powershell"),
                Some("C:\\work dir\\中文"),
                Some(140),
                Some(40),
            )
            .await
            .expect("create terminal session");

        assert_eq!(sess.protocol, "pty");
        assert_eq!(sess.console_type, "agent_terminal");
        assert_eq!(sess.channel, "agent");
        assert!(sess.entry_path_query.starts_with(AGENT_TERMINAL_WS_PATH));
        assert!(sess.entry_path_query.contains("shell=powershell"));
        assert!(sess.entry_path_query.contains("cols=140"));
        assert!(sess.entry_path_query.contains("rows=40"));
        assert_eq!(
            sess.upstream_headers
                .get(AGENT_CONSOLE_TOKEN_HEADER)
                .map(String::as_str),
            Some("secret-token-123")
        );

        let attached = mgr
            .create_agent_terminal_session_with_attach(
                &machine,
                "secret-token-123",
                "u1",
                None,
                None,
                None,
                None,
                Some("ai-sess-42"),
                true,
            )
            .await
            .expect("attach terminal session");
        assert!(attached.entry_path_query.contains("session_id=ai-sess-42"));
        assert!(attached.entry_path_query.contains("readonly=true"));
    }
}
