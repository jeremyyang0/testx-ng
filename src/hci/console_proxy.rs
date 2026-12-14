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
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as TungMsg;
use tokio_tungstenite::{connect_async_tls_with_config, Connector};
use tracing::warn;
use url::Url;

use crate::domain;
use crate::hci::{build_http_client, build_insecure_ws_rustls_config, first_non_empty, ConsoleSession};
use crate::store::Store;

pub const CONSOLE_PROXY_PREFIX: &str = "/api/v1/machines/console-proxy";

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
}

/// 管理内存级短期同源控制台会话、HTTP/WebSocket 反向代理及机器活跃防关机租约。
pub struct ConsoleProxyManager {
    repo: Arc<dyn Store>,
    sessions: RwLock<HashMap<String, ConsoleProxySession>>,
}

impl ConsoleProxyManager {
    pub fn new(repo: Arc<dyn Store>) -> Self {
        Self {
            repo,
            sessions: RwLock::new(HashMap::new()),
        }
    }

    fn cleanup_locked(map: &mut HashMap<String, ConsoleProxySession>, now: DateTime<Utc>) {
        map.retain(|_, s| s.expires_at > now);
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
        if let Ok(mut mach) = self.repo.get_machine(machine_code).await {
            mach.hci_console_active_until = Some(Utc::now() + ChronoDuration::seconds(secs));
            let _ = self.repo.upsert_machine(mach).await;
        }
    }

    pub async fn release_machine_activity(&self, machine_code: &str) {
        if machine_code.trim().is_empty() {
            return;
        }
        if let Ok(mut mach) = self.repo.get_machine(machine_code).await {
            mach.hci_console_active_until = None;
            let _ = self.repo.upsert_machine(mach).await;
        }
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
        if let Some(ct) = req_headers.get("content-type").and_then(|v| v.to_str().ok()) {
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
                            builder = builder.header("Location", format!("{}{p}", sess.proxy_prefix()));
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
                .unwrap_or_else(|_| html_response(StatusCode::INTERNAL_SERVER_ERROR, "proxy error"));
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
        let mut rel = format!("/{}", subpath.trim_start_matches('/'));
        if let Some(ref q) = raw_query {
            if !q.is_empty() {
                rel.push('?');
                rel.push_str(q);
            }
        }
        let upstream_ws_url = format!("{ws_origin}{rel}");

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
                up_req
                    .headers_mut()
                    .insert("Sec-WebSocket-Protocol", hv);
            }
        }

        let connector = if upstream_ws_url.starts_with("wss://") && !sess.verify_ssl {
            Some(Connector::Rustls(build_insecure_ws_rustls_config()))
        } else {
            None
        };

        let (up_ws, up_resp) =
            match connect_async_tls_with_config(up_req, None, false, connector).await {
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
        let manager = self.clone();
        ws.on_upgrade(move |client_ws| async move {
            relay_websockets(manager, machine_code, client_ws, up_ws).await;
        })
    }
}

async fn relay_websockets<S>(
    manager: Arc<ConsoleProxyManager>,
    machine_code: String,
    client_ws: WebSocket,
    up_ws: tokio_tungstenite::WebSocketStream<S>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    manager
        .touch_machine_activity(&machine_code, Duration::from_secs(120))
        .await;

    let (mut client_tx, mut client_rx) = client_ws.split();
    let (mut up_tx, mut up_rx) = up_ws.split();

    let keepalive_mgr = manager.clone();
    let keepalive_code = machine_code.clone();
    let keepalive = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        interval.tick().await;
        loop {
            interval.tick().await;
            keepalive_mgr
                .touch_machine_activity(&keepalive_code, Duration::from_secs(120))
                .await;
        }
    });

    let c2u = async {
        while let Some(Ok(msg)) = client_rx.next().await {
            let out = match msg {
                AxumWsMsg::Text(t) => TungMsg::Text(t.to_string().into()),
                AxumWsMsg::Binary(b) => TungMsg::Binary(b),
                AxumWsMsg::Ping(p) => TungMsg::Ping(p),
                AxumWsMsg::Pong(p) => TungMsg::Pong(p),
                AxumWsMsg::Close(_) => {
                    let _ = up_tx.send(TungMsg::Close(None)).await;
                    break;
                }
            };
            if up_tx.send(out).await.is_err() {
                break;
            }
        }
    };

    let u2c = async {
        while let Some(Ok(msg)) = up_rx.next().await {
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
    }
    keepalive.abort();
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

fn build_read_only_guard_script(read_only: bool) -> String {
    let initial = if read_only { "true" } else { "false" };
    format!(
        r#"<script>(function(){{var RO={initial};var EV=['keydown','keyup','keypress','mousedown','mouseup','mousemove','click','dblclick','contextmenu','wheel','pointerdown','pointerup','pointermove','touchstart','touchmove','touchend','paste','cut','drop','beforeinput','input'];function guard(e){{if(!RO)return;e.preventDefault();e.stopImmediatePropagation();return false;}}for(var i=0;i<EV.length;i++){{window.addEventListener(EV[i],guard,{{capture:true,passive:false}});}}function syncBadge(){{try{{if(window.self!==window.top)return;var b=document.getElementById('__testx_ro_badge');if(!RO){{if(b)b.remove();return;}}if(!b&&document.body){{b=document.createElement('div');b.id='__testx_ro_badge';b.textContent='观摩只读模式（已拦截鼠标键盘输入）';b.style.cssText='position:fixed;top:10px;right:12px;z-index:2147483647;pointer-events:none;background:rgba(180,83,9,0.92);color:#fff;font:12px/1.4 system-ui,sans-serif;padding:4px 10px;border-radius:999px;box-shadow:0 2px 8px rgba(0,0,0,0.35);';document.body.appendChild(b);}}}}catch(e){{}}}}function setRO(v){{RO=Boolean(v);if(RO){{try{{if(document.activeElement&&document.activeElement.blur)document.activeElement.blur();}}catch(e){{}}}}syncBadge();}}window.addEventListener('message',function(ev){{if(ev.origin===window.location.origin&&ev.data&&ev.data.type==='testx_console_read_only'){{setRO(ev.data.readOnly);}}}});if(document.readyState==='loading'){{document.addEventListener('DOMContentLoaded',syncBadge);}}else{{syncBadge();}}}})();</script>"#
    )
}

fn build_ws_fetch_shim(proxy_prefix: &str, upstream_origin: &str, read_only: bool) -> String {
    let pj = serde_json::to_string(proxy_prefix).unwrap_or_else(|_| "\"\"".into());
    let uj = serde_json::to_string(upstream_origin).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"<script>(function(){{var P={pj},U={uj};function rw(raw,isWs){{try{{var s=String(raw||'');if(!s||s.indexOf(P)===0||s.indexOf('data:')===0||s.indexOf('blob:')===0)return s;var u=new URL(s,window.location.href);var p=u.pathname||'';if(p.indexOf(P)===0)return s;var up=U?new URL(U):null;if(u.host===window.location.host||(up&&u.host===up.host)){{var scheme=isWs?(window.location.protocol==='https:'?'wss:':'ws:'):window.location.protocol;return scheme+'//'+window.location.host+P+(p.charAt(0)==='/'?p:'/'+p)+(u.search||'');}}}}catch(e){{}}return raw;}}var OrigWS=window.WebSocket;if(OrigWS){{window.WebSocket=function(u,p){{var t=rw(u,true);return p!==undefined?new OrigWS(t,p):new OrigWS(t);}};window.WebSocket.prototype=OrigWS.prototype;window.WebSocket.CONNECTING=OrigWS.CONNECTING;window.WebSocket.OPEN=OrigWS.OPEN;window.WebSocket.CLOSING=OrigWS.CLOSING;window.WebSocket.CLOSED=OrigWS.CLOSED;}}var origFetch=window.fetch;if(origFetch){{window.fetch=function(inpt,init){{if(typeof inpt==='string')return origFetch.call(this,rw(inpt,false),init);return origFetch.call(this,inpt,init);}};}}}})();</script>{}"#,
        build_read_only_guard_script(read_only)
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
        format!("{}{}{}", &rewritten[..m.end()], inject, &rewritten[m.end()..])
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
        build_read_only_guard_script(sess.read_only)
    )
}
