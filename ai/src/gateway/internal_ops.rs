use axum::http::header;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::domain::AiModelRecord;
use crate::gateway::presets::{resolve_compat, scrub_request_overrides};
use crate::gateway::vision::sanitize_chat_messages_vision;

use super::{extract_usage_tokens, ModelGateway, UsageAttribution};

impl ModelGateway {
    /// 供内部知识库流水线调用：批量生成向量（自动分批、故障转移并计量至 `ai.usage_ledger`）。
    pub async fn embed_texts(
        self: &Arc<Self>,
        model_id_or_name: &str,
        texts: &[String],
        attr: UsageAttribution,
    ) -> Result<(Vec<Vec<f32>>, usize, String), String> {
        if texts.is_empty() {
            return Ok((Vec::new(), 0, model_id_or_name.to_string()));
        }
        let model = self.lookup_model(model_id_or_name, "embeddings").await?;
        let mut all_vectors: Vec<Vec<f32>> = Vec::with_capacity(texts.len());
        let mut detected_dim: usize = 0;

        for batch in texts.chunks(32) {
            let body = json!({
                "model": model.id,
                "input": batch,
                "encoding_format": "float"
            });
            let val = self.invoke_json("embeddings", &model, body, &attr).await?;
            let Some(data) = val.get("data").and_then(Value::as_array) else {
                return Err("Embedding 上游响应缺少 data 数组".to_string());
            };
            // 按 index 排序确保与输入顺序完全一致
            let mut indexed: Vec<(usize, Vec<f32>)> = Vec::with_capacity(data.len());
            for (pos, item) in data.iter().enumerate() {
                let idx = item
                    .get("index")
                    .and_then(Value::as_u64)
                    .map(|n| n as usize)
                    .unwrap_or(pos);
                let vec_vals = item
                    .get("embedding")
                    .and_then(Value::as_array)
                    .ok_or_else(|| "Embedding 响应项缺少 embedding 浮点数组".to_string())?;
                let mut vec_f32 = Vec::with_capacity(vec_vals.len());
                for x in vec_vals {
                    vec_f32.push(x.as_f64().unwrap_or(0.0) as f32);
                }
                if detected_dim == 0 && !vec_f32.is_empty() {
                    detected_dim = vec_f32.len();
                }
                indexed.push((idx, vec_f32));
            }
            indexed.sort_by_key(|(idx, _)| *idx);
            if indexed.len() != batch.len() {
                return Err(format!(
                    "Embedding 返回数量({})与输入批次({})不匹配",
                    indexed.len(),
                    batch.len()
                ));
            }
            for (_, v) in indexed {
                all_vectors.push(v);
            }
        }
        Ok((all_vectors, detected_dim, model.id))
    }

    /// 供内部知识库混合检索调用：使用 Rerank 模型对候选文档重排，返回 `(doc_index, score)` 降序列表。
    pub async fn rerank_documents(
        self: &Arc<Self>,
        model_id_or_name: &str,
        query: &str,
        documents: &[String],
        top_n: usize,
        attr: UsageAttribution,
    ) -> Result<Vec<(usize, f64)>, String> {
        if documents.is_empty() {
            return Ok(Vec::new());
        }
        let model = self.lookup_model(model_id_or_name, "rerank").await?;
        let body = json!({
            "model": model.id,
            "query": query,
            "documents": documents,
            "top_n": top_n.clamp(1, documents.len()),
            "return_documents": false
        });
        let val = self.invoke_json("rerank", &model, body, &attr).await?;
        let list = val
            .get("results")
            .or_else(|| val.get("data"))
            .and_then(Value::as_array)
            .ok_or_else(|| "Rerank 上游响应缺少 results/data 数组".to_string())?;
        let mut out: Vec<(usize, f64)> = Vec::with_capacity(list.len());
        for (pos, item) in list.iter().enumerate() {
            let idx = item
                .get("index")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(pos);
            let score = item
                .get("relevance_score")
                .or_else(|| item.get("score"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            if idx < documents.len() {
                out.push((idx, score));
            }
        }
        out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        Ok(out)
    }

    /// 供内部知识库摘要 / VLM 图片理解调用：发送非流式文本或图文 Chat 请求并计量。
    pub async fn complete_text(
        self: &Arc<Self>,
        model_id_or_name: &str,
        system_prompt: &str,
        user_text: &str,
        images: &[(String, String)], // (mime_type, base64_data)
        max_tokens: u32,
        attr: UsageAttribution,
    ) -> Result<String, String> {
        let model = self
            .lookup_model(model_id_or_name, "chat_completions")
            .await?;
        let mut messages: Vec<Value> = Vec::new();
        if !system_prompt.trim().is_empty() {
            messages.push(json!({ "role": "system", "content": system_prompt.trim() }));
        }
        if images.is_empty() {
            messages.push(json!({ "role": "user", "content": user_text }));
        } else {
            if !model.supports_images {
                return Err(format!(
                    "所选模型 `{}` 未启用视觉能力 (supports_images=false)",
                    model.name
                ));
            }
            let mut parts: Vec<Value> = Vec::with_capacity(images.len() + 1);
            parts.push(json!({ "type": "text", "text": user_text }));
            for (mime, b64) in images {
                parts.push(json!({
                    "type": "image_url",
                    "image_url": { "url": format!("data:{mime};base64,{b64}") }
                }));
            }
            messages.push(json!({ "role": "user", "content": parts }));
        }
        let body = json!({
            "model": model.id,
            "messages": messages,
            "stream": false,
            "max_tokens": max_tokens.clamp(64, 4096),
            "temperature": 0.2
        });
        let val = self
            .invoke_json("chat_completions", &model, body, &attr)
            .await?;
        let content = val["choices"][0]["message"]["content"]
            .as_str()
            .or_else(|| val["output_text"].as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        Ok(content)
    }

    /// 内部非流式 JSON 调用核心（共享端点故障转移、并发限流、兼容字段重写与用量记账）。
    async fn invoke_json(
        self: &Arc<Self>,
        kind: &str,
        model: &AiModelRecord,
        mut body: Value,
        attr: &UsageAttribution,
    ) -> Result<Value, String> {
        let started = Instant::now();
        let _permit = if model.max_concurrency > 0 {
            let sem = self.get_semaphore(&model.id, model.max_concurrency as usize);
            sem.acquire_owned().await.ok()
        } else {
            None
        };

        let endpoints = self.ordered_endpoints(model);
        if endpoints.is_empty() {
            return Err("模型未配置有效上游地址 (base_url)".to_string());
        }

        let eff_compat = resolve_compat(&model.provider, &model.compat);
        if let Some(obj) = body.as_object_mut() {
            obj.insert("model".to_string(), json!(model.model_id));
            if kind == "chat_completions" {
                if eff_compat.max_tokens_field == "max_completion_tokens" {
                    if let Some(mt) = obj.remove("max_tokens") {
                        obj.entry("max_completion_tokens").or_insert(mt);
                    }
                }
                if !eff_compat.supports_store {
                    obj.remove("store");
                }
            }
            for (k, v) in scrub_request_overrides(&model.request_overrides, kind) {
                obj.entry(k).or_insert(v);
            }
        }
        if kind == "chat_completions" {
            sanitize_chat_messages_vision(&mut body, model.supports_images);
        }

        let upstream_path = match kind {
            "embeddings" => "/embeddings",
            "rerank" => "/rerank",
            _ => "/chat/completions",
        };

        let mut last_err = String::new();
        for ep in &endpoints {
            let target = format!("{}{}", ep.url.trim_end_matches('/'), upstream_path);
            let mut rb = self
                .client
                .post(&target)
                .timeout(Duration::from_secs(90))
                .header(header::CONTENT_TYPE, "application/json")
                .json(&body);
            if !ep.api_key.is_empty() {
                rb = rb.bearer_auth(&ep.api_key);
            }
            match rb.send().await {
                Ok(resp) if resp.status().is_success() => {
                    let raw = resp.bytes().await.unwrap_or_default();
                    let (inp, out, cached) = extract_usage_tokens(&raw);
                    self.record_usage_bg(
                        model,
                        attr,
                        &ep.url,
                        inp,
                        out,
                        cached,
                        started.elapsed().as_millis() as i64,
                        "ok",
                        "",
                    );
                    return serde_json::from_slice::<Value>(&raw)
                        .map_err(|e| format!("解析上游 JSON 失败: {e}"));
                }
                Ok(resp) => {
                    let status = resp.status();
                    let err_txt = resp.text().await.unwrap_or_default();
                    let short: String = err_txt.trim().chars().take(360).collect();
                    last_err = format!("HTTP {} from {}: {}", status.as_u16(), ep.url, short);
                    if status.as_u16() == 429 || status.is_server_error() {
                        self.mark_cooldown(&ep.url);
                        continue;
                    }
                    self.record_usage_bg(
                        model,
                        attr,
                        &ep.url,
                        0,
                        0,
                        0,
                        started.elapsed().as_millis() as i64,
                        "error",
                        &last_err,
                    );
                    return Err(last_err);
                }
                Err(err) => {
                    last_err = format!("{} 连接失败: {err}", ep.url);
                    self.mark_cooldown(&ep.url);
                }
            }
        }

        self.record_usage_bg(
            model,
            attr,
            "",
            0,
            0,
            0,
            started.elapsed().as_millis() as i64,
            "error",
            &last_err,
        );
        Err(format!("所有上游端点均不可用: {last_err}"))
    }
}
