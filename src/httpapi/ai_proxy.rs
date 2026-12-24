//! `/api/v1/ai/*` 透传反向代理（面向独立 Rust `testx-ai` Sidecar）。
//!
//! - 对浏览器保持单端口 `:18090` 无 Nginx 同源访问；
//! - 自动透传 SSE 流式响应与 multipart 附件上传（零缓冲）；
//! - 校验登录态与管理面权限，注入 `X-TestX-Internal-Token` 与 5 分钟短期用户委托 JWT（`X-TestX-Delegated-Auth`），
//!   使 `testx-ai` 回调 `testx-ng` CommandBus / 语义分析时实时继承当前用户 Casbin RBAC。

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::header::{self, HeaderName, HeaderValue};
use axum::http::{Response, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{any, get};
use axum::{Extension, Json, Router};
use serde::Serialize;
use serde_json::json;
use std::time::Duration;

use crate::httpapi::{current_user_from_ext, AppState, CurrentUser};

#[derive(Debug, Serialize)]
pub struct AiStatusResponse {
    pub enabled: bool,
    pub reachable: bool,
}

async fn ai_status(State(state): State<AppState>) -> Json<AiStatusResponse> {
    let base = state.ai_service_url.trim();
    if base.is_empty() {
        return Json(AiStatusResponse {
            enabled: false,
            reachable: false,
        });
    }
    let url = format!("{base}/healthz");
    let reachable = state
        .short_client
        .get(&url)
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false);
    Json(AiStatusResponse {
        enabled: true,
        reachable,
    })
}

async fn proxy_ai_request(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    req: Request,
) -> Response<Body> {
    let base = state.ai_service_url.trim();
    if base.is_empty() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "ok": false,
                "detail": "AI 服务未启用（请配置 TESTX_AI_URL 并启动 testx-ai Sidecar）"
            })),
        )
            .into_response();
    }

    let path = req.uri().path().to_string();
    let is_public_share = path.starts_with("/api/v1/ai/public/shares/");
    if is_public_share
        && req.method() != axum::http::Method::GET
        && req.method() != axum::http::Method::HEAD
    {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(json!({ "ok": false, "detail": "公开分享链接仅支持只读访问" })),
        )
            .into_response();
    }

    let user = if is_public_share {
        None
    } else {
        current_user_from_ext(cur)
    };

    // `/api/v1/ai/admin/*` 需要超级管理员权限（在开启认证时严格校验）
    let auth_enabled = state.auth.as_ref().is_some_and(|a| a.enabled());
    if auth_enabled && path.starts_with("/api/v1/ai/admin") {
        let allowed = user.as_ref().is_some_and(|u| u.is_superuser);
        if !allowed {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "ok": false, "detail": "仅管理员可访问 AI 管理配置接口" })),
            )
                .into_response();
        }
    }

    let mut target_url = format!("{base}{path}");
    if let Some(q) = req.uri().query() {
        if !q.is_empty() {
            target_url.push('?');
            target_url.push_str(q);
        }
    }

    let method = reqwest::Method::from_bytes(req.method().as_str().as_bytes())
        .unwrap_or(reqwest::Method::GET);

    let mut out_req = state.stream_client.request(method, &target_url);

    // 透传客户端安全请求头（含 Range 以支持大 PDF / 音视频分片流式加载）
    for key in [
        header::CONTENT_TYPE,
        header::ACCEPT,
        header::RANGE,
        header::IF_RANGE,
        header::IF_NONE_MATCH,
        header::HeaderName::from_static("idempotency-key"),
        header::HeaderName::from_static("last-event-id"),
    ] {
        if let Some(v) = req.headers().get(&key) {
            if let Ok(val) = v.to_str() {
                out_req = out_req.header(key.as_str(), val);
            }
        }
    }

    // 注入内部共享令牌与当前登录用户身份 + 短期委托 JWT（公开分享链接严禁冒用管理员身份或签发委托令牌）
    if !state.ai_internal_token.is_empty() {
        out_req = out_req.header("X-TestX-Internal-Token", &state.ai_internal_token);
    }
    if is_public_share {
        out_req = out_req
            .header("X-TestX-User-Id", "anonymous")
            .header("X-TestX-Username", "anonymous")
            .header("X-TestX-Is-Superuser", "false");
    } else {
        let (uid, uname, is_super) = match user.as_ref() {
            Some(u) => (u.id.as_str(), u.username.as_str(), u.is_superuser),
            None => ("default-admin", "admin", !auth_enabled),
        };
        out_req = out_req
            .header("X-TestX-User-Id", uid)
            .header("X-TestX-Username", uname)
            .header(
                "X-TestX-Is-Superuser",
                if is_super { "true" } else { "false" },
            );

        // AI 多步长对话（单轮最多 500 次工具调用 / 单次工具最长 3600s）期间需持续回调 testx-ng，
        // 对话触发/交互接口签发 4 小时委托令牌，其余短接口保持 5 分钟。
        let delegated_ttl = if path.ends_with("/prompt")
            || path.ends_with("/steer")
            || path.ends_with("/ui-response")
        {
            14_400
        } else {
            300
        };
        if let Some(ref auth) = state.auth {
            if let Ok(delegated) = auth.sign_delegated_token(user.as_ref(), delegated_ttl) {
                out_req = out_req.header("X-TestX-Delegated-Auth", format!("Bearer {delegated}"));
            }
        }
    }

    out_req = out_req.body(reqwest::Body::wrap_stream(
        req.into_body().into_data_stream(),
    ));

    let resp = match out_req.send().await {
        Ok(r) => r,
        Err(err) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "ok": false,
                    "detail": format!("连接 AI 服务失败: {err}")
                })),
            )
                .into_response();
        }
    };

    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::OK);
    let mut builder = Response::builder().status(status);
    for name in [
        "content-type",
        "content-disposition",
        "content-length",
        "content-range",
        "accept-ranges",
        "etag",
        "cache-control",
        "x-accel-buffering",
    ] {
        if let Some(v) = resp.headers().get(name) {
            if let (Ok(hn), Ok(hv)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_bytes(v.as_bytes()),
            ) {
                builder = builder.header(hn, hv);
            }
        }
    }
    builder
        .body(Body::from_stream(resp.bytes_stream()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

pub fn raw_ai_proxy_routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/ai/status", get(ai_status))
        .route("/api/v1/ai/{*rest}", any(proxy_ai_request))
        .route("/api/v1/knowledge/{*rest}", any(proxy_ai_request))
        .layer(DefaultBodyLimit::max(128 * 1024 * 1024))
}
