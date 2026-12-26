use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use chrono::Utc;
use reqwest::Method;
use serde_json::{json, Value};
use std::time::Duration;

use crate::domain;
use crate::hci::{
    build_http_client, normalize_power_state, truncate_text, ClusterConfig, ClusterHealth,
    ConsoleSession, ErrorKind, PowerActionResult, Provider, ProviderError, ProviderResult,
    ProviderTaskStatus, ServerGroup, VMInfo,
};

/// 对接符合 TestX 标准南向 REST 契约的超融合适配网关。
pub struct GenericHTTPProvider {
    cfg: ClusterConfig,
    base_url: String,
    client: reqwest::Client,
}

impl GenericHTTPProvider {
    pub fn new(cfg: ClusterConfig) -> ProviderResult<Self> {
        let base = cfg
            .cluster
            .base_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        if base.is_empty() {
            return Err(ProviderError::new(
                ErrorKind::Permanent,
                "generic_http 集群 base_url 不能为空",
            ));
        }
        let timeout = if cfg.cluster.timeout_seconds > 0 {
            Duration::from_secs(cfg.cluster.timeout_seconds as u64)
        } else {
            Duration::from_secs(30)
        };
        let client = build_http_client(cfg.cluster.verify_ssl, timeout, true);
        Ok(Self {
            cfg,
            base_url: base,
            client,
        })
    }

    fn apply_auth(&self, mut req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        req = req.header("Accept", "application/json");
        for (k, v) in &self.cfg.extra_headers {
            if !k.trim().is_empty() {
                req = req.header(k.as_str(), v.as_str());
            }
        }
        match self
            .cfg
            .cluster
            .auth_type
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "bearer_token" => {
                if !self.cfg.plain_auth_secret.is_empty() {
                    req = req.header(
                        "Authorization",
                        format!("Bearer {}", self.cfg.plain_auth_secret),
                    );
                }
            }
            "api_key" => {
                let hdr = if self.cfg.cluster.auth_header_name.trim().is_empty() {
                    "X-API-Key"
                } else {
                    self.cfg.cluster.auth_header_name.trim()
                };
                if !self.cfg.plain_auth_secret.is_empty() {
                    req = req.header(hdr, self.cfg.plain_auth_secret.as_str());
                }
            }
            "basic" => {
                let raw = format!(
                    "{}:{}",
                    self.cfg.cluster.auth_username, self.cfg.plain_auth_secret
                );
                req = req.header("Authorization", format!("Basic {}", STANDARD.encode(raw)));
            }
            _ => {}
        }
        req
    }

    async fn do_json(
        &self,
        method: Method,
        rel_path: &str,
        body: Option<Value>,
        request_id: &str,
    ) -> ProviderResult<Value> {
        let full_url = format!("{}/{}", self.base_url, rel_path.trim_start_matches('/'));
        let mut req = self.client.request(method.clone(), &full_url);
        req = self.apply_auth(req);
        if let Some(b) = body {
            req = req.json(&b);
        }
        if !request_id.is_empty() {
            req = req.header("Idempotency-Key", request_id);
        }

        let resp = req.send().await.map_err(|e| {
            ProviderError::new(
                ErrorKind::Transient,
                format!("连接超融合适配器失败 ({method} {rel_path}): {e}"),
            )
        })?;
        let status = resp.status().as_u16();
        let raw_bytes = resp.bytes().await.unwrap_or_default();
        let raw_text = String::from_utf8_lossy(&raw_bytes);

        if status == 401 || status == 403 {
            return Err(ProviderError::with_status(
                ErrorKind::Auth,
                status,
                format!(
                    "超融合适配器认证失败 (HTTP {status}): {}",
                    truncate_text(&raw_text, 240)
                ),
            ));
        }
        if status == 404 {
            return Err(ProviderError::with_status(
                ErrorKind::NotFound,
                status,
                format!(
                    "超融合资源不存在 (HTTP 404): {}",
                    truncate_text(&raw_text, 240)
                ),
            ));
        }
        if status == 408 || status == 429 || status >= 500 {
            return Err(ProviderError::with_status(
                ErrorKind::Transient,
                status,
                format!(
                    "超融合适配器暂不可用 (HTTP {status}): {}",
                    truncate_text(&raw_text, 240)
                ),
            ));
        }
        if status >= 400 {
            return Err(ProviderError::with_status(
                ErrorKind::Permanent,
                status,
                format!(
                    "超融合适配器拒绝请求 (HTTP {status}): {}",
                    truncate_text(&raw_text, 240)
                ),
            ));
        }
        if raw_text.trim().is_empty() {
            return Ok(json!({}));
        }
        let val: Value = serde_json::from_slice(&raw_bytes).unwrap_or(json!({}));
        unwrap_generic_envelope(val)
    }
}

fn unwrap_generic_envelope(val: Value) -> ProviderResult<Value> {
    if let Value::Object(ref map) = val {
        if let (Some(data), Some(code_val)) = (map.get("data"), map.get("code")) {
            if let Some(code) = code_val.as_i64() {
                if code != 0 && code != 200 {
                    let msg = map
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default();
                    return Err(ProviderError::with_code(
                        ErrorKind::Permanent,
                        code.to_string(),
                        format!("超融合业务错误 (code={code}): {msg}"),
                    ));
                }
                return Ok(data.clone());
            }
        }
    }
    Ok(val)
}

fn parse_power_result(val: Value, fallback_state: &str) -> PowerActionResult {
    let mut res: PowerActionResult = serde_json::from_value(val).unwrap_or_default();
    if !res.accepted && !res.already_in_state {
        res.accepted = true;
    }
    res.power_state = if res.power_state.is_empty() {
        fallback_state.to_string()
    } else {
        normalize_power_state(&res.power_state)
    };
    res
}

fn path_escape(seg: &str) -> String {
    url::form_urlencoded::byte_serialize(seg.as_bytes()).collect()
}

#[async_trait]
impl Provider for GenericHTTPProvider {
    async fn health(&self) -> ProviderResult<ClusterHealth> {
        let raw = self.do_json(Method::GET, "/health", None, "").await?;
        let mut out: ClusterHealth = serde_json::from_value(raw).unwrap_or_default();
        if out.status.is_empty() {
            out.status = "ok".into();
        }
        Ok(out)
    }

    async fn get_capacity(&self) -> ProviderResult<domain::HCICapacitySnapshot> {
        let raw = self.do_json(Method::GET, "/capacity", None, "").await?;
        let mut cap: domain::HCICapacitySnapshot = serde_json::from_value(raw).map_err(|e| {
            ProviderError::new(ErrorKind::Permanent, format!("解析集群容量失败: {e}"))
        })?;
        if cap.sampled_at.is_none() {
            cap.sampled_at = Some(Utc::now());
        }
        Ok(cap)
    }

    async fn list_groups(&self) -> ProviderResult<Vec<ServerGroup>> {
        Ok(Vec::new())
    }

    async fn list_vms(&self) -> ProviderResult<Vec<VMInfo>> {
        let raw = self.do_json(Method::GET, "/vms", None, "").await?;
        let mut items: Vec<VMInfo> = if raw.is_array() {
            serde_json::from_value(raw).map_err(|e| {
                ProviderError::new(ErrorKind::Permanent, format!("解析虚拟机清单失败: {e}"))
            })?
        } else {
            serde_json::from_value(raw.get("items").cloned().unwrap_or(Value::Array(vec![])))
                .map_err(|e| {
                    ProviderError::new(ErrorKind::Permanent, format!("解析虚拟机清单失败: {e}"))
                })?
        };
        for item in &mut items {
            item.power_state = normalize_power_state(&item.power_state);
            let (_, macs) = domain::normalize_mac_list("", &item.mac_addresses);
            item.mac_addresses = macs;
        }
        Ok(items)
    }

    async fn get_vm(&self, vm_id: &str) -> ProviderResult<VMInfo> {
        let raw = self
            .do_json(
                Method::GET,
                &format!("/vms/{}", path_escape(vm_id)),
                None,
                "",
            )
            .await?;
        let mut vm: VMInfo = serde_json::from_value(raw).map_err(|e| {
            ProviderError::new(ErrorKind::Permanent, format!("解析虚拟机详情失败: {e}"))
        })?;
        vm.power_state = normalize_power_state(&vm.power_state);
        let (_, macs) = domain::normalize_mac_list("", &vm.mac_addresses);
        vm.mac_addresses = macs;
        Ok(vm)
    }

    async fn power_on(&self, vm_id: &str, request_id: &str) -> ProviderResult<PowerActionResult> {
        let raw = self
            .do_json(
                Method::POST,
                &format!("/vms/{}/power-on", path_escape(vm_id)),
                Some(json!({ "request_id": request_id })),
                request_id,
            )
            .await?;
        Ok(parse_power_result(raw, domain::HCI_POWER_STARTING))
    }

    async fn shutdown(
        &self,
        vm_id: &str,
        request_id: &str,
        reason: &str,
    ) -> ProviderResult<PowerActionResult> {
        let raw = self
            .do_json(
                Method::POST,
                &format!("/vms/{}/shutdown", path_escape(vm_id)),
                Some(json!({ "request_id": request_id, "reason": reason })),
                request_id,
            )
            .await?;
        Ok(parse_power_result(raw, domain::HCI_POWER_STOPPING))
    }

    async fn power_off(
        &self,
        vm_id: &str,
        request_id: &str,
        reason: &str,
    ) -> ProviderResult<PowerActionResult> {
        let raw = self
            .do_json(
                Method::POST,
                &format!("/vms/{}/power-off", path_escape(vm_id)),
                Some(json!({ "request_id": request_id, "force": true, "reason": reason })),
                request_id,
            )
            .await?;
        Ok(parse_power_result(raw, domain::HCI_POWER_STOPPED))
    }

    async fn reboot(
        &self,
        vm_id: &str,
        request_id: &str,
        force: bool,
    ) -> ProviderResult<PowerActionResult> {
        let raw = self
            .do_json(
                Method::POST,
                &format!("/vms/{}/reboot", path_escape(vm_id)),
                Some(json!({ "request_id": request_id, "force": force })),
                request_id,
            )
            .await?;
        Ok(parse_power_result(raw, domain::HCI_POWER_STARTING))
    }

    async fn get_task(&self, provider_task_id: &str) -> ProviderResult<Option<ProviderTaskStatus>> {
        match self
            .do_json(
                Method::GET,
                &format!("/tasks/{}", path_escape(provider_task_id)),
                None,
                "",
            )
            .await
        {
            Ok(raw) => Ok(serde_json::from_value(raw).ok()),
            Err(err) if err.is_not_found() => Ok(None),
            Err(err) => Err(err),
        }
    }

    async fn get_console(&self, vm_id: &str) -> ProviderResult<ConsoleSession> {
        let raw = self
            .do_json(
                Method::POST,
                &format!("/vms/{}/console", path_escape(vm_id)),
                Some(json!({ "protocol": "vnc", "type": "novnc" })),
                "",
            )
            .await?;
        let mut cs: ConsoleSession = serde_json::from_value(raw).map_err(|_| {
            ProviderError::new(ErrorKind::Permanent, "超融合适配器未返回有效的控制台 URL")
        })?;
        if cs.url.trim().is_empty() {
            return Err(ProviderError::new(
                ErrorKind::Permanent,
                "超融合适配器未返回有效的控制台 URL",
            ));
        }
        if cs.protocol.is_empty() {
            cs.protocol = "vnc".into();
        }
        if cs.console_type.is_empty() {
            cs.console_type = "novnc".into();
        }
        Ok(cs)
    }
}
