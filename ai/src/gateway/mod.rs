//! 内置统一 Rust Model Gateway：
//! - 11 项服务商预设 + 兼容性归一化；
//! - AES-256-GCM 凭据解密（绝不向前端或日志泄露明文 Key）；
//! - 多端点 `failover` / `balanced` 调度 + 30 秒失败冷却 + 首包前重试；
//! - `<think>...</think>` / `thinking_prefill` / `delta.thinking` SSE 实时归一化；
//! - 视觉输入自动压缩与裁剪；
//! - 并发信号量限流 + PostgreSQL `ai.usage_ledger` 用量与成本记账；
//! - 兼容 OpenAI `/v1/chat/completions`、`/v1/responses`、`/v1/embeddings`、`/v1/rerank`。

pub mod presets;
pub mod thinking;
pub mod vision;

mod internal_ops;
mod probe;
mod proxy;

pub use probe::{ProbeDraftRequest, ProbeDraftResponse};

use chrono::Utc;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

use crate::crypto::decrypt_secret;
use crate::domain::{AiModelRecord, UsageLedgerEntry};
use crate::store::AiStore;

const ENDPOINT_COOLDOWN: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Default)]
pub struct UsageAttribution {
    pub user_id: String,
    pub username: String,
    pub session_id: String,
    pub project_id: String,
    pub thinking_level: String,
}

#[derive(Debug, Clone)]
pub(in crate::gateway) struct ResolvedEndpoint {
    pub(in crate::gateway) url: String,
    pub(in crate::gateway) api_key: String,
    pub(in crate::gateway) weight: u32,
}

pub struct ModelGateway {
    store: Arc<dyn AiStore>,
    secret_key: String,
    client: reqwest::Client,
    cooldowns: RwLock<HashMap<String, Instant>>,
    semaphores: RwLock<HashMap<String, (usize, Arc<Semaphore>)>>,
    rr_counter: AtomicUsize,
}

impl ModelGateway {
    pub fn new(store: Arc<dyn AiStore>, secret_key: impl Into<String>) -> Self {
        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            store,
            secret_key: secret_key.into(),
            client,
            cooldowns: RwLock::new(HashMap::new()),
            semaphores: RwLock::new(HashMap::new()),
            rr_counter: AtomicUsize::new(0),
        }
    }

    pub fn secret_key(&self) -> &str {
        &self.secret_key
    }

    /// 供 `rpi-ai` 构造指向本地 Model Gateway `/v1` 的模型元数据。
    pub async fn resolve_chat_model(
        &self,
        model_id_or_name: Option<&str>,
    ) -> Result<AiModelRecord, String> {
        if let Some(id) = model_id_or_name.map(str::trim).filter(|s| !s.is_empty()) {
            if let Ok(m) = self.store.get_model(id).await {
                if m.is_enabled {
                    return Ok(m);
                }
            }
            if let Ok(m) = self.store.get_model_by_name(id).await {
                if m.is_enabled {
                    return Ok(m);
                }
            }
        }
        let all = self.store.list_models().await.map_err(|e| e.to_string())?;
        if let Some(m) = all
            .iter()
            .find(|m| m.is_enabled && m.model_type == "chat" && m.is_default)
        {
            return Ok(m.clone());
        }
        if let Some(m) = all
            .into_iter()
            .find(|m| m.is_enabled && m.model_type == "chat")
        {
            return Ok(m);
        }
        Err("尚未配置可用的对话模型，请前往「系统设置 → AI 配置」添加模型".to_string())
    }

    pub(in crate::gateway) async fn lookup_model(
        &self,
        requested: &str,
        kind: &str,
    ) -> Result<AiModelRecord, String> {
        let want_type = match kind {
            "embeddings" => "embedding",
            "rerank" => "rerank",
            _ => "chat",
        };
        if !requested.is_empty() {
            if let Ok(m) = self.store.get_model(requested).await {
                if m.is_enabled {
                    return Ok(m);
                }
            }
            if let Ok(m) = self.store.get_model_by_name(requested).await {
                if m.is_enabled {
                    return Ok(m);
                }
            }
        }
        let all = self.store.list_models().await.map_err(|e| e.to_string())?;
        if let Some(m) = all
            .iter()
            .find(|m| m.is_enabled && m.model_type == want_type && m.is_default)
        {
            return Ok(m.clone());
        }
        if let Some(m) = all
            .into_iter()
            .find(|m| m.is_enabled && m.model_type == want_type)
        {
            return Ok(m);
        }
        Err(format!(
            "未找到已启用的 `{want_type}` 类型模型 `{requested}`"
        ))
    }

    pub(in crate::gateway) fn ordered_endpoints(
        &self,
        model: &AiModelRecord,
    ) -> Vec<ResolvedEndpoint> {
        let preset = presets::find_preset(&model.provider);
        let main_key = decrypt_secret(
            &self.secret_key,
            &model.api_key_ciphertext,
            &model.api_key_nonce,
        )
        .unwrap_or_default();
        let main_url = if model.base_url.trim().is_empty() {
            preset.base_url.to_string()
        } else {
            model.base_url.trim().trim_end_matches('/').to_string()
        };

        let mut all: Vec<ResolvedEndpoint> = Vec::new();
        if !main_url.is_empty() {
            all.push(ResolvedEndpoint {
                url: main_url,
                api_key: main_key.clone(),
                weight: 100,
            });
        }
        for ep in &model.endpoints {
            let u = ep.url.trim().trim_end_matches('/').to_string();
            if u.is_empty() {
                continue;
            }
            let k = if !ep.api_key_ciphertext.is_empty() {
                decrypt_secret(&self.secret_key, &ep.api_key_ciphertext, &ep.api_key_nonce)
                    .unwrap_or_else(|_| main_key.clone())
            } else {
                main_key.clone()
            };
            all.push(ResolvedEndpoint {
                url: u,
                api_key: k,
                weight: ep.weight.max(1),
            });
        }

        if all.len() <= 1 {
            return all;
        }

        if model.endpoint_strategy == "balanced" {
            // 按权重展开轮询池，使高权重端点承担更多流量
            let mut weighted_indices: Vec<usize> = Vec::new();
            for (i, ep) in all.iter().enumerate() {
                let copies = (ep.weight.clamp(1, 100) / 10).max(1) as usize;
                for _ in 0..copies {
                    weighted_indices.push(i);
                }
            }
            if !weighted_indices.is_empty() {
                let pick = weighted_indices
                    [self.rr_counter.fetch_add(1, Ordering::Relaxed) % weighted_indices.len()];
                all.rotate_left(pick);
            }
        }

        let now = Instant::now();
        let cooldowns = self.cooldowns.read().unwrap();
        let mut healthy = Vec::new();
        let mut cooling = Vec::new();
        for ep in all {
            if cooldowns
                .get(&ep.url)
                .map(|until| *until > now)
                .unwrap_or(false)
            {
                cooling.push(ep);
            } else {
                healthy.push(ep);
            }
        }
        healthy.extend(cooling);
        healthy
    }

    pub(in crate::gateway) fn mark_cooldown(&self, url: &str) {
        self.cooldowns
            .write()
            .unwrap()
            .insert(url.to_string(), Instant::now() + ENDPOINT_COOLDOWN);
    }

    pub(in crate::gateway) fn get_semaphore(&self, model_id: &str, limit: usize) -> Arc<Semaphore> {
        let mut guard = self.semaphores.write().unwrap();
        if let Some((cap, sem)) = guard.get(model_id) {
            if *cap == limit {
                return Arc::clone(sem);
            }
        }
        let sem = Arc::new(Semaphore::new(limit.max(1)));
        guard.insert(model_id.to_string(), (limit, Arc::clone(&sem)));
        sem
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::gateway) fn record_usage_bg(
        &self,
        model: &AiModelRecord,
        attr: &UsageAttribution,
        endpoint_url: &str,
        input_tokens: i64,
        output_tokens: i64,
        cached_tokens: i64,
        latency_ms: i64,
        status: &str,
        error_message: &str,
    ) {
        let cost = (input_tokens as f64 / 1_000_000.0) * model.input_price_per_1m
            + (output_tokens as f64 / 1_000_000.0) * model.output_price_per_1m;
        let entry = UsageLedgerEntry {
            id: 0,
            user_id: attr.user_id.clone(),
            username: attr.username.clone(),
            session_id: attr.session_id.clone(),
            project_id: attr.project_id.clone(),
            model_id: model.id.clone(),
            model_name: model.name.clone(),
            provider: model.provider.clone(),
            endpoint_url: endpoint_url.to_string(),
            input_tokens,
            output_tokens,
            cached_tokens,
            estimated_cost_usd: cost,
            latency_ms,
            status: status.to_string(),
            error_message: error_message.chars().take(500).collect(),
            created_at: Utc::now(),
        };
        let store = Arc::clone(&self.store);
        tokio::spawn(async move {
            let _ = store.record_usage(entry).await;
        });
    }
}

pub(in crate::gateway) fn extract_usage_tokens(raw: &[u8]) -> (i64, i64, i64) {
    let Ok(v) = serde_json::from_slice::<Value>(raw) else {
        return (0, 0, 0);
    };
    extract_usage_from_value(&v)
}

pub(in crate::gateway) fn extract_usage_from_value(v: &Value) -> (i64, i64, i64) {
    let u = &v["usage"];
    let inp = u["prompt_tokens"]
        .as_i64()
        .or_else(|| u["input_tokens"].as_i64())
        .unwrap_or(0);
    let out = u["completion_tokens"]
        .as_i64()
        .or_else(|| u["output_tokens"].as_i64())
        .unwrap_or(0);
    let cached = u["prompt_tokens_details"]["cached_tokens"]
        .as_i64()
        .or_else(|| u["input_tokens_details"]["cached_tokens"].as_i64())
        .unwrap_or(0);
    (inp, out, cached)
}
