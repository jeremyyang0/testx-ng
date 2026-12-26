use axum::body::Body;
use axum::http::{header, HeaderValue, Response, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use bytes::Bytes;
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Instant;

use crate::domain::AiModelRecord;
use crate::gateway::presets::{resolve_compat, scrub_request_overrides};
use crate::gateway::thinking::{normalize_sse_chat_chunk_frames, ThinkingContentParser};
use crate::gateway::vision::sanitize_chat_messages_vision;

use super::{extract_usage_from_value, extract_usage_tokens, ModelGateway, UsageAttribution};

impl ModelGateway {
    /// OpenAI 兼容统一转发入口（`/v1/chat/completions`, `/v1/responses`, `/v1/embeddings`, `/v1/rerank`）。
    pub async fn proxy_openai(
        self: &Arc<Self>,
        kind: &str, // "chat_completions" | "responses" | "embeddings" | "rerank"
        mut body: Value,
        attr: UsageAttribution,
    ) -> Response<Body> {
        let started = Instant::now();
        let requested_model = body
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();

        let model = match self.lookup_model(&requested_model, kind).await {
            Ok(m) => m,
            Err(msg) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": { "message": msg, "type": "invalid_request_error" } })),
                )
                    .into_response();
            }
        };

        // 并发控制（max_concurrency > 0 时生效）
        let _permit = if model.max_concurrency > 0 {
            let sem = self.get_semaphore(&model.id, model.max_concurrency as usize);
            sem.acquire_owned().await.ok()
        } else {
            None
        };

        // 组装候选端点
        let endpoints = self.ordered_endpoints(&model);
        if endpoints.is_empty() {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": { "message": "模型未配置有效上游地址 (base_url)" } })),
            )
                .into_response();
        }

        // 重写 model 字段为上游真实 model_id，并应用 compat + request_overrides + 视觉压缩
        let eff_compat = resolve_compat(&model.provider, &model.compat);
        if let Some(obj) = body.as_object_mut() {
            obj.insert("model".to_string(), json!(model.model_id));
            if kind == "chat_completions" {
                // max_tokens 字段名兼容转换
                if eff_compat.max_tokens_field == "max_completion_tokens" {
                    if let Some(mt) = obj.remove("max_tokens") {
                        obj.entry("max_completion_tokens").or_insert(mt);
                    }
                } else if let Some(mct) = obj.remove("max_completion_tokens") {
                    obj.entry("max_tokens").or_insert(mct);
                }
                if !eff_compat.supports_reasoning_effort {
                    obj.remove("reasoning_effort");
                }
                // 按服务商兼容协议透传单次会话选定的思考强度
                let req_thinking = attr.thinking_level.trim().to_ascii_lowercase();
                if model.supports_reasoning && !req_thinking.is_empty() {
                    match eff_compat.thinking_format.as_str() {
                        "zai" => {
                            let mode = if req_thinking == "off" {
                                "disabled"
                            } else {
                                "enabled"
                            };
                            obj.entry("thinking")
                                .or_insert_with(|| json!({ "type": mode }));
                        }
                        "qwen" => {
                            obj.entry("enable_thinking")
                                .or_insert_with(|| json!(req_thinking != "off"));
                        }
                        "qwen-chat-template" => {
                            obj.entry("chat_template_kwargs").or_insert_with(
                                || json!({ "enable_thinking": req_thinking != "off" }),
                            );
                        }
                        "openrouter" => {
                            obj.remove("reasoning_effort");
                            if req_thinking != "off" {
                                obj.entry("reasoning")
                                    .or_insert_with(|| json!({ "effort": req_thinking }));
                            }
                        }
                        _ => {
                            if eff_compat.supports_reasoning_effort {
                                if req_thinking == "off" {
                                    obj.remove("reasoning_effort");
                                } else {
                                    obj.insert("reasoning_effort".to_string(), json!(req_thinking));
                                }
                            }
                        }
                    }
                }
                if !eff_compat.supports_store {
                    obj.remove("store");
                }
                if !eff_compat.supports_developer_role {
                    if let Some(msgs) = obj.get_mut("messages").and_then(Value::as_array_mut) {
                        for m in msgs {
                            if m.get("role").and_then(Value::as_str) == Some("developer") {
                                if let Some(mo) = m.as_object_mut() {
                                    mo.insert("role".to_string(), json!("system"));
                                }
                            }
                        }
                    }
                }
                let is_stream = obj.get("stream").and_then(Value::as_bool).unwrap_or(false);
                if is_stream && eff_compat.supports_usage_in_streaming {
                    obj.entry("stream_options")
                        .or_insert_with(|| json!({ "include_usage": true }));
                }
            }
            for (k, v) in scrub_request_overrides(&model.request_overrides, kind) {
                obj.entry(k).or_insert(v);
            }
        }

        if kind == "chat_completions" {
            sanitize_chat_messages_vision(&mut body, model.supports_images);
        }

        let is_stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
        let upstream_path = match kind {
            "responses" => "/responses",
            "embeddings" => "/embeddings",
            "rerank" => "/rerank",
            _ => "/chat/completions",
        };

        let mut last_err = String::new();
        let mut chosen_resp: Option<(reqwest::Response, String)> = None;

        for ep in &endpoints {
            let target = format!("{}{}", ep.url.trim_end_matches('/'), upstream_path);
            let mut rb = self
                .client
                .post(&target)
                .header(header::CONTENT_TYPE, "application/json")
                .json(&body);
            if !ep.api_key.is_empty() {
                rb = rb.bearer_auth(&ep.api_key);
            }
            match rb.send().await {
                Ok(resp) if resp.status().is_success() => {
                    chosen_resp = Some((resp, ep.url.clone()));
                    break;
                }
                Ok(resp) => {
                    let status = resp.status();
                    let err_txt = resp.text().await.unwrap_or_default();
                    let short: String = err_txt.trim().chars().take(400).collect();
                    last_err = format!("HTTP {} from {}: {}", status.as_u16(), ep.url, short);
                    // 仅对 429 / 5xx 标记冷却并尝试故障转移；4xx 参数错误直接透传返回
                    if status.as_u16() == 429 || status.is_server_error() {
                        self.mark_cooldown(&ep.url);
                        continue;
                    }
                    self.record_usage_bg(
                        &model,
                        &attr,
                        &ep.url,
                        0,
                        0,
                        0,
                        started.elapsed().as_millis() as i64,
                        "error",
                        &last_err,
                    );
                    return Response::builder()
                        .status(
                            StatusCode::from_u16(status.as_u16())
                                .unwrap_or(StatusCode::BAD_REQUEST),
                        )
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(err_txt))
                        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response());
                }
                Err(err) => {
                    last_err = format!("{} 连接失败: {err}", ep.url);
                    self.mark_cooldown(&ep.url);
                }
            }
        }

        let Some((upstream_resp, ep_url)) = chosen_resp else {
            self.record_usage_bg(
                &model,
                &attr,
                "",
                0,
                0,
                0,
                started.elapsed().as_millis() as i64,
                "error",
                &last_err,
            );
            return (
                StatusCode::BAD_GATEWAY,
                Json(
                    json!({ "error": { "message": format!("所有上游端点均不可用: {last_err}") } }),
                ),
            )
                .into_response();
        };

        if !is_stream {
            let status =
                StatusCode::from_u16(upstream_resp.status().as_u16()).unwrap_or(StatusCode::OK);
            let raw_bytes = upstream_resp.bytes().await.unwrap_or_default();
            let (inp, out, cached) = extract_usage_tokens(&raw_bytes);
            self.record_usage_bg(
                &model,
                &attr,
                &ep_url,
                inp,
                out,
                cached,
                started.elapsed().as_millis() as i64,
                if status.is_success() { "ok" } else { "error" },
                "",
            );
            return Response::builder()
                .status(status)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(raw_bytes))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
        }

        // 流式 SSE：实时执行 `<think>` / `thinking_prefill` / `delta.thinking` 归一化，并在流结束后写入 usage_ledger
        let gateway_clone = Arc::clone(self);
        let model_clone = model.clone();
        let prefill = model.thinking_prefill;
        let is_chat = kind == "chat_completions";

        let byte_stream = upstream_resp.bytes_stream().eventsource();
        let out_stream = async_stream_sse(
            byte_stream,
            is_chat,
            prefill,
            gateway_clone,
            model_clone,
            attr,
            ep_url,
            started,
        );

        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-cache")
            .header("x-accel-buffering", HeaderValue::from_static("no"))
            .body(Body::from_stream(out_stream))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
    }
}

#[allow(clippy::too_many_arguments)]
fn async_stream_sse<S, E>(
    mut upstream: S,
    is_chat: bool,
    prefill: bool,
    gateway: Arc<ModelGateway>,
    model: AiModelRecord,
    attr: UsageAttribution,
    ep_url: String,
    started: Instant,
) -> impl futures_util::Stream<Item = Result<Bytes, std::io::Error>> + Send
where
    S: futures_util::Stream<Item = Result<eventsource_stream::Event, E>> + Unpin + Send + 'static,
    E: std::fmt::Display + Send + 'static,
{
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(64);
    tokio::spawn(async move {
        let mut parser = ThinkingContentParser::new(prefill);
        let mut inp_tokens = 0i64;
        let mut out_tokens = 0i64;
        let mut cached_tokens = 0i64;
        let mut err_msg = String::new();

        while let Some(item) = upstream.next().await {
            match item {
                Ok(evt) => {
                    let data = evt.data;
                    if data.trim() == "[DONE]" {
                        let _ = tx.send(Ok(Bytes::from("data: [DONE]\n\n"))).await;
                        break;
                    }
                    if let Ok(val) = serde_json::from_str::<Value>(&data) {
                        let (i, o, c) = extract_usage_from_value(&val);
                        if i > 0 || o > 0 {
                            inp_tokens = i;
                            out_tokens = o;
                            cached_tokens = c;
                        }
                        let frames = if is_chat {
                            normalize_sse_chat_chunk_frames(val, &mut parser)
                        } else {
                            vec![val]
                        };
                        let mut closed = false;
                        for out_val in frames {
                            let mut frame = String::new();
                            if !evt.event.is_empty() && evt.event != "message" {
                                frame.push_str("event: ");
                                frame.push_str(&evt.event);
                                frame.push('\n');
                            }
                            frame.push_str("data: ");
                            frame.push_str(&out_val.to_string());
                            frame.push_str("\n\n");
                            if tx.send(Ok(Bytes::from(frame))).await.is_err() {
                                closed = true;
                                break;
                            }
                        }
                        if closed {
                            break;
                        }
                    } else {
                        let frame = format!("data: {data}\n\n");
                        if tx.send(Ok(Bytes::from(frame))).await.is_err() {
                            break;
                        }
                    }
                }
                Err(e) => {
                    err_msg = e.to_string();
                    break;
                }
            }
        }

        gateway.record_usage_bg(
            &model,
            &attr,
            &ep_url,
            inp_tokens,
            out_tokens,
            cached_tokens,
            started.elapsed().as_millis() as i64,
            if err_msg.is_empty() { "ok" } else { "error" },
            &err_msg,
        );
    });
    tokio_stream::wrappers::ReceiverStream::new(rx)
}
