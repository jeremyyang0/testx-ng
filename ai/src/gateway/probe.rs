use axum::http::header;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

use crate::crypto::decrypt_secret;
use crate::gateway::presets::{self, resolve_compat};

use super::ModelGateway;

#[derive(Debug, Clone, Deserialize)]
pub struct ProbeDraftRequest {
    pub provider: String,
    #[serde(default = "default_chat")]
    pub model_type: String,
    #[serde(default = "default_chat_wire")]
    pub wire_api: String,
    pub model_id: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key: Option<String>,
    /// 编辑已有模型未重新填 Key 时，传入 existing_model_id 复用已加密保存的 Key
    #[serde(default)]
    pub existing_model_id: Option<String>,
    #[serde(default)]
    pub compat: Map<String, Value>,
    #[serde(default)]
    pub request_overrides: Map<String, Value>,
}

fn default_chat() -> String {
    "chat".to_string()
}
fn default_chat_wire() -> String {
    "chat_completions".to_string()
}

#[derive(Debug, Clone, Serialize)]
pub struct ProbeDraftResponse {
    pub ok: bool,
    pub latency_ms: u64,
    pub status_code: u16,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_preview: Option<String>,
}

impl ModelGateway {
    /// 纯内存草稿连通性探测：绝不将未保存的 API Key 写入数据库。
    pub async fn probe_draft(&self, req: &ProbeDraftRequest) -> ProbeDraftResponse {
        let started = Instant::now();
        let preset = presets::find_preset(&req.provider);
        let base_url = if req.base_url.trim().is_empty() {
            preset.base_url.to_string()
        } else {
            req.base_url.trim().trim_end_matches('/').to_string()
        };
        if base_url.is_empty() {
            return ProbeDraftResponse {
                ok: false,
                latency_ms: 0,
                status_code: 400,
                message: "请填写模型服务地址 (Base URL)".to_string(),
                reply_preview: None,
            };
        }

        let mut api_key = req.api_key.clone().unwrap_or_default().trim().to_string();
        if api_key.is_empty() {
            if let Some(ref existing_id) = req.existing_model_id {
                if let Ok(existing) = self.store.get_model(existing_id).await {
                    api_key = decrypt_secret(
                        &self.secret_key,
                        &existing.api_key_ciphertext,
                        &existing.api_key_nonce,
                    )
                    .unwrap_or_default();
                }
            }
        }

        let eff_compat = resolve_compat(&req.provider, &req.compat);
        let (path, payload) = match req.model_type.as_str() {
            "embedding" => (
                "/embeddings",
                json!({ "model": req.model_id, "input": "ping" }),
            ),
            "rerank" => (
                "/rerank",
                json!({
                    "model": req.model_id,
                    "query": "ping",
                    "documents": ["hello world"]
                }),
            ),
            _ if req.wire_api == "responses" => (
                "/responses",
                json!({
                    "model": req.model_id,
                    "input": "Reply with OK.",
                    "max_output_tokens": 16,
                    "stream": false
                }),
            ),
            _ => {
                let mut body = json!({
                    "model": req.model_id,
                    "messages": [{ "role": "user", "content": "Reply with OK." }],
                    "stream": false
                });
                body[eff_compat.max_tokens_field.as_str()] = json!(16);
                ("/chat/completions", body)
            }
        };

        let target = format!("{base_url}{path}");
        let mut rb = self
            .client
            .post(&target)
            .timeout(Duration::from_secs(20))
            .header(header::CONTENT_TYPE, "application/json")
            .json(&payload);
        if !api_key.is_empty() {
            rb = rb.bearer_auth(&api_key);
        }

        match rb.send().await {
            Ok(resp) => {
                let code = resp.status().as_u16();
                let latency_ms = started.elapsed().as_millis() as u64;
                let text = resp.text().await.unwrap_or_default();
                if (200..300).contains(&code) {
                    let preview = serde_json::from_str::<Value>(&text).ok().and_then(|v| {
                        v["choices"][0]["message"]["content"]
                            .as_str()
                            .or_else(|| v["output_text"].as_str())
                            .map(|s| s.chars().take(120).collect::<String>())
                    });
                    ProbeDraftResponse {
                        ok: true,
                        latency_ms,
                        status_code: code,
                        message: "模型连接探测成功".to_string(),
                        reply_preview: preview,
                    }
                } else {
                    let short: String = text.trim().chars().take(300).collect();
                    ProbeDraftResponse {
                        ok: false,
                        latency_ms,
                        status_code: code,
                        message: format!("上游返回 HTTP {code}: {short}"),
                        reply_preview: None,
                    }
                }
            }
            Err(err) => ProbeDraftResponse {
                ok: false,
                latency_ms: started.elapsed().as_millis() as u64,
                status_code: 502,
                message: format!("连接上游失败: {err}"),
                reply_preview: None,
            },
        }
    }
}
