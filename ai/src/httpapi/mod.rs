//! `testx-ai` HTTP API 路由层，按路由域拆分为独立子模块：
//! - `mod`：`AppState`、认证中间件、错误映射、总路由装配与 `/v1/*` 内部 Model Gateway
//! - `admin`：`/api/v1/ai/admin/*`（模型/Agent/全局技能/全局 MCP/用量台账）
//! - `workspace_sessions`：工作台引导、偏好、项目、会话、SSE、运行控制与公开分享
//! - `workspace_actions`：审批卡片查询、联动校验、确认/重试与取消
//! - `workspace_assets`：个人技能、个人 MCP、附件与消息图片

mod admin;
mod workspace_actions;
mod workspace_assets;
mod workspace_sessions;

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, HeaderMap, Response, StatusCode};
use axum::middleware::{self, Next};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::attachments::AttachmentService;
use crate::domain::RequestIdentity;
use crate::gateway::{ModelGateway, UsageAttribution};
use crate::knowledge::KnowledgeService;
use crate::mcp_client::RemoteMcpClient;
use crate::store::{AiStore, StoreError};
use crate::testx_client::TestXCoreClient;
use crate::workspace::WorkspaceOrchestrator;

use admin::*;
use workspace_actions::*;
use workspace_assets::*;
use workspace_sessions::*;

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<dyn AiStore>,
    pub gateway: Arc<ModelGateway>,
    pub orchestrator: Arc<WorkspaceOrchestrator>,
    pub attachments: Arc<AttachmentService>,
    pub knowledge: Arc<KnowledgeService>,
    pub core_client: TestXCoreClient,
    pub mcp_client: RemoteMcpClient,
    pub internal_token: String,
    pub secret_key: String,
}

pub(super) type ApiResult<T> = Result<T, (StatusCode, Json<Value>)>;

pub(super) fn err_resp(status: StatusCode, detail: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({ "ok": false, "detail": detail.into() })),
    )
}

pub(super) fn map_store_err(e: StoreError) -> (StatusCode, Json<Value>) {
    match e {
        StoreError::NotFound => err_resp(StatusCode::NOT_FOUND, "资源不存在"),
        StoreError::Conflict(m) => err_resp(StatusCode::CONFLICT, m),
        StoreError::Other(m) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, m),
    }
}

/// 区分存储/数据库/IO 内部故障与客户端业务校验错误，避免数据库异常被误映射为 HTTP 400。
pub(super) fn map_workspace_err(msg: String) -> (StatusCode, Json<Value>) {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("sqlx")
        || lower.contains("postgres")
        || lower.contains("database")
        || lower.contains("storage error")
        || lower.contains("connection refused")
        || lower.contains("connection reset")
        || lower.contains("pool timed out")
        || msg.contains("数据库")
        || msg.contains("保存附件")
        || msg.contains("落库")
        || msg.contains("持久化")
        || msg.contains("加载会话历史失败")
        || msg.contains("创建分叉会话失败")
        || msg.contains("写入分叉历史失败")
        || msg.contains("压缩上下文失败")
        || msg.contains("更新会话状态失败")
    {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, msg);
    }
    if msg.contains("正在运行") || msg.contains("仍在运行") || msg.contains("冲突") {
        return err_resp(StatusCode::CONFLICT, msg);
    }
    err_resp(StatusCode::BAD_REQUEST, msg)
}

pub fn build_router(state: AppState) -> Router {
    let gateway_routes = Router::new()
        .route("/v1/chat/completions", post(v1_chat_completions))
        .route("/v1/responses", post(v1_responses))
        .route("/v1/embeddings", post(v1_embeddings))
        .route("/v1/rerank", post(v1_rerank));

    let admin_routes = Router::new()
        .route(
            "/api/v1/ai/admin/models/providers",
            get(admin_model_providers),
        )
        .route("/api/v1/ai/admin/models/resolve", post(admin_model_resolve))
        .route(
            "/api/v1/ai/admin/models/probe-draft",
            post(admin_model_probe_draft),
        )
        .route(
            "/api/v1/ai/admin/models",
            get(admin_list_models).post(admin_create_model),
        )
        .route(
            "/api/v1/ai/admin/models/{id}",
            put(admin_update_model).delete(admin_delete_model),
        )
        .route(
            "/api/v1/ai/admin/agent",
            get(admin_get_agent).put(admin_save_agent),
        )
        .route(
            "/api/v1/ai/admin/skills",
            get(admin_list_skills).post(admin_upsert_skill),
        )
        .route(
            "/api/v1/ai/admin/skills/upload",
            post(admin_upload_skill_zip),
        )
        .route(
            "/api/v1/ai/admin/skills/{id}",
            put(admin_update_skill).delete(admin_delete_skill),
        )
        .route(
            "/api/v1/ai/admin/mcp",
            get(admin_list_mcp).post(admin_upsert_mcp),
        )
        .route(
            "/api/v1/ai/admin/mcp/probe-draft",
            post(admin_probe_mcp_draft),
        )
        .route(
            "/api/v1/ai/admin/mcp/{id}/probe",
            post(admin_probe_mcp_saved),
        )
        .route(
            "/api/v1/ai/admin/mcp/{id}",
            put(admin_update_mcp).delete(admin_delete_mcp),
        )
        .route("/api/v1/ai/admin/usage", get(admin_usage_summary));

    let workspace_routes = Router::new()
        .route("/api/v1/ai/workspace/bootstrap", get(ws_bootstrap))
        .route("/api/v1/ai/workspace/my-usage", get(ws_my_usage))
        .route(
            "/api/v1/ai/workspace/prefs",
            get(ws_get_prefs).put(ws_save_prefs),
        )
        .route(
            "/api/v1/ai/workspace/projects",
            get(ws_list_projects).post(ws_create_project),
        )
        .route(
            "/api/v1/ai/workspace/projects/{id}",
            put(ws_update_project).delete(ws_delete_project),
        )
        .route(
            "/api/v1/ai/workspace/sessions",
            get(ws_list_sessions).post(ws_create_session),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}",
            get(ws_get_session)
                .patch(ws_patch_session)
                .delete(ws_delete_session),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/events",
            get(ws_session_events),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/prompt",
            post(ws_session_prompt),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/steer",
            post(ws_session_steer),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/abort",
            post(ws_session_abort),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/ui-response",
            post(ws_session_ui_response),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/rewind",
            post(ws_session_rewind),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/fork",
            post(ws_session_fork),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/clone",
            post(ws_session_clone),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/compact",
            post(ws_session_compact),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/export",
            get(ws_session_export),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/share",
            post(ws_session_share_create).delete(ws_session_share_revoke),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/workspace-skills",
            get(ws_session_workspace_skills_get),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/workspace-skills/refresh",
            post(ws_session_workspace_skills_refresh),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/workspace-skills/prefs",
            put(ws_session_workspace_skills_prefs),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/workspace-skills/{slug}/preview",
            get(ws_session_workspace_skill_preview),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/entries/{entry_id}/images/{index}",
            get(ws_session_entry_image),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/actions/{audit_id}",
            get(ws_action_get),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/actions/{audit_id}/resolve",
            post(ws_action_resolve),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/actions/{audit_id}/confirm",
            post(ws_action_confirm),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/actions/{audit_id}/cancel",
            post(ws_action_cancel),
        )
        .route(
            "/api/v1/ai/workspace/sessions/{id}/actions/{audit_id}/retry-failed",
            post(ws_action_retry_failed),
        )
        .route(
            "/api/v1/ai/workspace/skills",
            get(ws_list_skills).post(ws_upsert_user_skill),
        )
        .route(
            "/api/v1/ai/workspace/skills/upload",
            post(ws_upload_user_skill_zip),
        )
        .route(
            "/api/v1/ai/workspace/skills/{id}",
            put(ws_update_user_skill).delete(ws_delete_user_skill),
        )
        .route(
            "/api/v1/ai/workspace/mcp",
            get(ws_list_mcp).post(ws_upsert_user_mcp),
        )
        .route(
            "/api/v1/ai/workspace/mcp/probe-draft",
            post(ws_probe_user_mcp_draft),
        )
        .route(
            "/api/v1/ai/workspace/mcp/{id}",
            put(ws_update_user_mcp).delete(ws_delete_user_mcp),
        )
        .route(
            "/api/v1/ai/workspace/attachments",
            get(ws_list_attachments).post(ws_upload_attachment),
        )
        .route(
            "/api/v1/ai/workspace/attachments/{id}/content",
            get(ws_attachment_content),
        )
        .route(
            "/api/v1/ai/workspace/attachments/{id}",
            delete(ws_delete_attachment),
        );

    let public_share_routes = Router::new()
        .route("/api/v1/ai/public/shares/{token}", get(public_share_get))
        .route(
            "/api/v1/ai/public/shares/{token}/export",
            get(public_share_export),
        )
        .route(
            "/api/v1/ai/public/shares/{token}/entries/{entry_id}/images/{index}",
            get(public_share_entry_image),
        )
        .route(
            "/api/v1/ai/public/shares/{token}/attachments/{id}/content",
            get(public_share_attachment_content),
        );

    Router::new()
        .route("/healthz", get(healthz))
        .merge(gateway_routes)
        .merge(admin_routes)
        .merge(workspace_routes)
        .merge(public_share_routes)
        .merge(crate::knowledge::httpapi::knowledge_routes())
        .layer(DefaultBodyLimit::max(128 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            internal_auth_middleware,
        ))
        .with_state(state)
}

async fn healthz() -> Json<Value> {
    Json(json!({ "status": "ok", "service": "testx-ai", "version": env!("CARGO_PKG_VERSION") }))
}

fn read_hdr(headers: &HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_string()
}

async fn internal_auth_middleware(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response<Body> {
    let path = req.uri().path().to_string();
    if path == "/healthz" {
        return next.run(req).await;
    }

    if !state.internal_token.is_empty() {
        let got_header = read_hdr(req.headers(), "x-testx-internal-token");
        let got_bearer = req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .unwrap_or("")
            .trim()
            .to_string();
        if got_header != state.internal_token && got_bearer != state.internal_token {
            return err_resp(StatusCode::UNAUTHORIZED, "缺少有效的内部服务令牌").into_response();
        }
    }

    let user_id = {
        let u = read_hdr(req.headers(), "x-testx-user-id");
        if u.is_empty() {
            "default-admin".to_string()
        } else {
            u
        }
    };
    let username = {
        let u = read_hdr(req.headers(), "x-testx-username");
        if u.is_empty() {
            "admin".to_string()
        } else {
            u
        }
    };
    let is_superuser = read_hdr(req.headers(), "x-testx-is-superuser").eq_ignore_ascii_case("true");
    let delegated_auth = {
        let d = read_hdr(req.headers(), "x-testx-delegated-auth");
        if d.is_empty() {
            None
        } else {
            Some(d)
        }
    };

    if path.starts_with("/api/v1/ai/admin") && !is_superuser {
        return err_resp(StatusCode::FORBIDDEN, "仅管理员可访问 AI 配置接口").into_response();
    }

    req.extensions_mut().insert(RequestIdentity {
        user_id,
        username,
        is_superuser,
        delegated_auth,
    });
    next.run(req).await
}

// ---------------- Internal OpenAI-compatible Model Gateway (/v1/*) ----------------

fn attribution_from_headers(headers: &HeaderMap) -> UsageAttribution {
    let get = |k: &str| {
        headers
            .get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    UsageAttribution {
        user_id: get("x-ai-user-id"),
        username: get("x-ai-username"),
        session_id: get("x-ai-session-id"),
        project_id: get("x-ai-project-id"),
        thinking_level: get("x-ai-thinking-level"),
    }
}

async fn v1_chat_completions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response<Body> {
    state
        .gateway
        .proxy_openai("chat_completions", body, attribution_from_headers(&headers))
        .await
}

async fn v1_responses(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response<Body> {
    state
        .gateway
        .proxy_openai("responses", body, attribution_from_headers(&headers))
        .await
}

async fn v1_embeddings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response<Body> {
    state
        .gateway
        .proxy_openai("embeddings", body, attribution_from_headers(&headers))
        .await
}

async fn v1_rerank(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response<Body> {
    state
        .gateway
        .proxy_openai("rerank", body, attribution_from_headers(&headers))
        .await
}

#[cfg(test)]
mod error_mapping_tests {
    use super::*;

    #[test]
    fn workspace_errors_preserve_500_for_db_and_400_for_validation() {
        let (st_db, _) = map_workspace_err("加载会话历史失败: pool timed out".to_string());
        assert_eq!(st_db, StatusCode::INTERNAL_SERVER_ERROR);
        let (st_conflict, _) = map_workspace_err("会话正在运行中，无法回退".to_string());
        assert_eq!(st_conflict, StatusCode::CONFLICT);
        let (st_bad, _) = map_workspace_err("消息内容不能为空".to_string());
        assert_eq!(st_bad, StatusCode::BAD_REQUEST);
    }
}
