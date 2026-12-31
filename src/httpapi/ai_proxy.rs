//! `/api/v1/ai/*` 透传反向代理（面向独立 Rust `testx-ai` Sidecar）。
//!
//! - 对浏览器保持单端口 `:18090` 无 Nginx 同源访问；
//! - 自动透传 SSE 流式响应与 multipart 附件上传（零缓冲）；
//! - 校验登录态与管理面权限，注入 `X-TestX-Internal-Token` 与 5 分钟短期用户委托 JWT（`X-TestX-Delegated-Auth`），
//!   使 `testx-ai` 回调 `testx-ng` CommandBus / 语义分析时实时继承当前用户 Casbin RBAC。

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::header::{self, HeaderName, HeaderValue};
use axum::http::{HeaderMap, Response, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{any, get, post};
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::httpapi::{current_user_from_ext, AppState, CurrentUser};
use crate::service::query_remote_branches_uncached;

/// testx 与 testx-ai 同仓同版发布，因此期望的 testx-ai 版本就是 testx 自身版本。
const EXPECTED_AI_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Serialize)]
pub struct AiStatusResponse {
    pub enabled: bool,
    pub reachable: bool,
    /// testx-ai 自报版本；未启用、不可达或旧版未上报时为 null。
    pub version: Option<String>,
    pub expected_version: &'static str,
    pub version_matched: bool,
}

async fn probe_ai_service(client: &reqwest::Client, base_url: &str) -> AiStatusResponse {
    let base = base_url.trim();
    let mut status = AiStatusResponse {
        enabled: !base.is_empty(),
        reachable: false,
        version: None,
        expected_version: EXPECTED_AI_VERSION,
        version_matched: false,
    };
    if !status.enabled {
        return status;
    }
    let resp = client
        .get(format!("{base}/healthz"))
        .timeout(Duration::from_secs(2))
        .send()
        .await;
    if let Ok(resp) = resp {
        status.reachable = resp.status().is_success();
        if status.reachable {
            status.version = resp
                .json::<Value>()
                .await
                .ok()
                .and_then(|body| body["version"].as_str().map(str::to_string));
            status.version_matched = status.version.as_deref() == Some(EXPECTED_AI_VERSION);
        }
    }
    status
}

async fn ai_status(State(state): State<AppState>) -> Json<AiStatusResponse> {
    Json(probe_ai_service(&state.short_client, &state.ai_service_url).await)
}

/// 后台核对 testx-ai 版本，仅在首次连通或版本变化时记录日志。
/// 两个镜像可独立重启，只在 testx 启动时检查一次会漏掉之后单独升级 testx-ai 的情况。
pub async fn run_ai_version_watch(ai_service_url: String, cancel: CancellationToken) {
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let mut ticker = tokio::time::interval(Duration::from_secs(30));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut logged: Option<Option<String>> = None;
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = ticker.tick() => {}
        }
        let status = probe_ai_service(&client, &ai_service_url).await;
        if !status.reachable || logged.as_ref() == Some(&status.version) {
            continue;
        }
        let ai_version = status.version.as_deref().unwrap_or("未上报");
        if status.version_matched {
            info!(ai_version, "testx-ai 版本与平台一致");
        } else {
            warn!(
                ai_version,
                expected_version = EXPECTED_AI_VERSION,
                "testx-ai 版本与平台不一致，部分 AI 功能可能异常，请使用同一版本的镜像重新部署"
            );
        }
        logged = Some(status.version);
    }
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

fn verify_internal_ai_token(state: &AppState, headers: &HeaderMap) -> Result<(), Response<Body>> {
    let expected = state.ai_internal_token.trim();
    if expected.is_empty() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "ok": false, "detail": "未配置内部通信令牌" })),
        )
            .into_response());
    }
    let got = headers
        .get("X-TestX-Internal-Token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if got != expected {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "ok": false, "detail": "内部通信令牌无效" })),
        )
            .into_response());
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
struct InternalGitResolveReq {
    #[serde(default)]
    repo_url: String,
    #[serde(default)]
    git_credential_id: String,
    #[serde(default)]
    project_id: String,
}

async fn internal_git_resolve_credential(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<InternalGitResolveReq>,
) -> Response<Body> {
    if let Err(resp) = verify_internal_ai_token(&state, &headers) {
        return resp;
    }
    let mut repo_url = body.repo_url.trim().to_string();
    let mut cred_id = body.git_credential_id.trim().to_string();
    let mut project_name = String::new();

    if !body.project_id.trim().is_empty() {
        if let Some(ref bridge) = state.bridge {
            if let Ok(proj) = bridge.get_project(body.project_id.trim()).await {
                if repo_url.is_empty() {
                    repo_url = proj.repository.clone();
                }
                if cred_id.is_empty() {
                    cred_id = proj.git_credential_id.clone();
                }
                project_name = proj.name;
            }
        }
    }

    let resolved = match state.credentials.as_ref() {
        Some(svc) => svc.resolve_for_repository(&repo_url, &cred_id).await,
        None => None,
    };

    match resolved {
        Some((username, secret, credential_name)) => Json(json!({
            "ok": true,
            "found": true,
            "username": username,
            "secret": secret,
            "credential_name": credential_name,
            "resolved_repo_url": repo_url,
            "project_name": project_name,
        }))
        .into_response(),
        None => Json(json!({
            "ok": true,
            "found": false,
            "username": "",
            "secret": "",
            "credential_name": "",
            "resolved_repo_url": repo_url,
            "project_name": project_name,
        }))
        .into_response(),
    }
}

async fn internal_git_branches(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<InternalGitResolveReq>,
) -> Response<Body> {
    if let Err(resp) = verify_internal_ai_token(&state, &headers) {
        return resp;
    }
    let mut repo_url = body.repo_url.trim().to_string();
    let mut cred_id = body.git_credential_id.trim().to_string();
    if !body.project_id.trim().is_empty() {
        if let Some(ref bridge) = state.bridge {
            if let Ok(proj) = bridge.get_project(body.project_id.trim()).await {
                if repo_url.is_empty() {
                    repo_url = proj.repository;
                }
                if cred_id.is_empty() {
                    cred_id = proj.git_credential_id;
                }
            }
        }
    }
    if repo_url.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "detail": "请填写代码仓库地址" })),
        )
            .into_response();
    }
    let (cred_pair, cred_name) = match state.credentials.as_ref() {
        Some(svc) => match svc.resolve_for_repository(&repo_url, &cred_id).await {
            Some((u, s, n)) => (Some((u, s)), n),
            None => (None, String::new()),
        },
        None => (None, String::new()),
    };
    match query_remote_branches_uncached(repo_url, cred_pair).await {
        Ok((branches, default_branch)) => Json(json!({
            "ok": true,
            "branches": branches,
            "default_branch": default_branch,
            "credential_name": cred_name,
        }))
        .into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "detail": err })),
        )
            .into_response(),
    }
}

async fn internal_git_projects(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(resp) = verify_internal_ai_token(&state, &headers) {
        return resp;
    }
    let items: Vec<Value> = match state.bridge.as_ref() {
        Some(bridge) => bridge
            .list_projects()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|p| !p.repository.trim().is_empty())
            .map(|p| {
                json!({
                    "id": p.id,
                    "name": p.name,
                    "description": p.description,
                    "repository": p.repository,
                    "git_credential_id": p.git_credential_id,
                    "framework_name": p.framework_name,
                })
            })
            .collect(),
        None => Vec::new(),
    };
    Json(json!({ "ok": true, "items": items })).into_response()
}

async fn internal_git_credentials(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(resp) = verify_internal_ai_token(&state, &headers) {
        return resp;
    }
    let items: Vec<Value> = match state.credentials.as_ref() {
        Some(svc) => svc
            .list()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|c| {
                json!({
                    "id": c.id,
                    "name": c.name,
                    "host_pattern": c.host_pattern,
                    "auth_type": c.auth_type,
                    "username": c.username,
                })
            })
            .collect(),
        None => Vec::new(),
    };
    Json(json!({ "ok": true, "items": items })).into_response()
}

pub fn raw_ai_proxy_routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/ai/status", get(ai_status))
        .route("/api/v1/ai/{*rest}", any(proxy_ai_request))
        .route("/api/v1/knowledge/{*rest}", any(proxy_ai_request))
        .route(
            "/internal/ai/git/resolve-credential",
            post(internal_git_resolve_credential),
        )
        .route("/internal/ai/git/branches", post(internal_git_branches))
        .route("/internal/ai/git/projects", get(internal_git_projects))
        .route("/internal/ai/git/credentials", get(internal_git_credentials))
        .layer(DefaultBodyLimit::max(128 * 1024 * 1024))
}
