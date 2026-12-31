//! 知识库 HTTP API 路由层（挂载在 `testx-ai` 上，经由 `NG/testx` `:18090` 反向代理对外提供服务）。

mod chunks;
mod code_repos;
mod documents;
mod spaces_bases;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::domain::RequestIdentity;
use crate::httpapi::AppState;
use crate::knowledge::domain::KbSearchRequest;
use crate::knowledge::{KbError, UpdateSettingsInput};

use chunks::*;
use code_repos::*;
use documents::*;
use spaces_bases::*;

type ApiResult<T> = Result<T, (StatusCode, Json<Value>)>;

pub(super) fn map_kb_err(err: KbError) -> (StatusCode, Json<Value>) {
    let (code, msg) = match err {
        KbError::BadRequest(m) => (StatusCode::BAD_REQUEST, m),
        KbError::Forbidden(m) => (StatusCode::FORBIDDEN, m),
        KbError::NotFound(m) => (StatusCode::NOT_FOUND, m),
        KbError::Conflict(m) => (StatusCode::CONFLICT, m),
        KbError::Internal(m) => (StatusCode::INTERNAL_SERVER_ERROR, m),
    };
    (code, Json(json!({ "ok": false, "detail": msg })))
}

pub fn knowledge_routes() -> Router<AppState> {
    Router::new()
        // --- 管理员知识库全局配置 ---
        .route(
            "/api/v1/ai/admin/knowledge/settings",
            get(admin_get_kb_settings).put(admin_save_kb_settings),
        )
        .route("/api/v1/ai/admin/knowledge/ocr/test", post(admin_test_ocr))
        // --- 目录树与检索 ---
        .route("/api/v1/knowledge/tree", get(kb_tree))
        .route("/api/v1/knowledge/search", post(kb_search))
        .route("/api/v1/knowledge/users", get(kb_search_users))
        // --- 知识空间 ---
        .route(
            "/api/v1/knowledge/spaces",
            get(kb_list_spaces).post(kb_create_space),
        )
        .route(
            "/api/v1/knowledge/spaces/{id}",
            put(kb_update_space).delete(kb_delete_space),
        )
        .route(
            "/api/v1/knowledge/spaces/{id}/members",
            get(kb_list_space_members).put(kb_update_space_members),
        )
        // --- 知识库 ---
        .route(
            "/api/v1/knowledge/bases",
            get(kb_list_bases).post(kb_create_base),
        )
        .route(
            "/api/v1/knowledge/bases/{id}",
            get(kb_get_base).put(kb_update_base).delete(kb_delete_base),
        )
        .route("/api/v1/knowledge/bases/{id}/move", post(kb_move_base))
        .route(
            "/api/v1/knowledge/bases/{id}/rebuild",
            post(kb_rebuild_base),
        )
        .route(
            "/api/v1/knowledge/bases/{id}/members",
            get(kb_list_base_members).put(kb_update_base_members),
        )
        // --- 文档上传与治理 ---
        .route(
            "/api/v1/knowledge/bases/{id}/documents",
            get(kb_list_documents).post(kb_upload_document),
        )
        .route(
            "/api/v1/knowledge/bases/{id}/documents/folders",
            get(kb_list_document_folders),
        )
        .route(
            "/api/v1/knowledge/bases/{id}/documents/ids",
            get(kb_list_document_ids),
        )
        .route("/api/v1/knowledge/documents/move", post(kb_move_documents))
        .route("/api/v1/knowledge/documents/stop", post(kb_stop_documents))
        .route(
            "/api/v1/knowledge/documents/{id}",
            get(kb_get_document).delete(kb_delete_document),
        )
        .route(
            "/api/v1/knowledge/documents/{id}/reparse",
            post(kb_reparse_document),
        )
        .route(
            "/api/v1/knowledge/documents/{id}/file",
            get(kb_get_document_file).head(kb_get_document_file),
        )
        .route(
            "/api/v1/knowledge/documents/{id}/content",
            get(kb_get_document_content),
        )
        .route(
            "/api/v1/knowledge/documents/{id}/locate-anchor",
            get(kb_locate_document_anchor),
        )
        .route(
            "/api/v1/knowledge/documents/{id}/sheet",
            get(kb_get_document_sheet),
        )
        .route(
            "/api/v1/knowledge/documents/{id}/assets/{index}",
            get(kb_get_document_asset),
        )
        // --- 分块与在线修订历史 ---
        .route(
            "/api/v1/knowledge/documents/{id}/chunks",
            get(kb_list_document_chunks),
        )
        .route(
            "/api/v1/knowledge/chunks/{id}",
            put(kb_update_chunk).patch(kb_toggle_chunk),
        )
        .route(
            "/api/v1/knowledge/chunks/{id}/revisions",
            get(kb_list_chunk_revisions),
        )
        .route(
            "/api/v1/knowledge/chunks/{id}/revert",
            post(kb_revert_chunk),
        )
        // --- 代码知识库（仓库同步、AI 引导、目录浏览、多维代码检索与版本 Diff） ---
        .route("/api/v1/knowledge/code/branches", post(kb_code_branches))
        .route("/api/v1/knowledge/code/projects", get(kb_code_projects))
        .route(
            "/api/v1/knowledge/code/git-credentials",
            get(kb_code_git_credentials),
        )
        .route("/api/v1/knowledge/bases/{id}/code/sync", post(kb_code_sync))
        .route(
            "/api/v1/knowledge/bases/{id}/code/sync/cancel",
            post(kb_code_sync_cancel),
        )
        .route(
            "/api/v1/knowledge/bases/{id}/code/overview",
            get(kb_code_overview),
        )
        .route(
            "/api/v1/knowledge/bases/{id}/code/guides/{slug}",
            get(kb_code_get_guide)
                .put(kb_code_upsert_guide)
                .delete(kb_code_delete_guide),
        )
        .route(
            "/api/v1/knowledge/bases/{id}/code/guide/generate",
            post(kb_code_guide_generate),
        )
        .route(
            "/api/v1/knowledge/bases/{id}/code/guide/cancel",
            post(kb_code_guide_cancel),
        )
        .route("/api/v1/knowledge/bases/{id}/code/tree", get(kb_code_tree))
        .route(
            "/api/v1/knowledge/bases/{id}/code/files",
            get(kb_code_files),
        )
        .route(
            "/api/v1/knowledge/bases/{id}/code/file",
            get(kb_code_read_file),
        )
        .route(
            "/api/v1/knowledge/bases/{id}/code/search",
            post(kb_code_search),
        )
        .route("/api/v1/knowledge/bases/{id}/code/diff", post(kb_code_diff))
}

// ---------------- Admin Settings ----------------

async fn admin_get_kb_settings(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let settings = state.knowledge.get_settings().await.map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "settings": settings })))
}

async fn admin_save_kb_settings(
    State(state): State<AppState>,
    Json(body): Json<UpdateSettingsInput>,
) -> ApiResult<Json<Value>> {
    let settings = state
        .knowledge
        .save_settings(body)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "settings": settings })))
}

#[derive(Debug, Deserialize)]
struct TestOcrBody {
    #[serde(default)]
    ocr_parser_url: Option<String>,
    #[serde(default)]
    ocr_parser_token: Option<String>,
}

async fn admin_test_ocr(
    State(state): State<AppState>,
    Json(body): Json<TestOcrBody>,
) -> ApiResult<Json<Value>> {
    let (status_code, message) = state
        .knowledge
        .test_ocr_connection(
            body.ocr_parser_url.as_deref(),
            body.ocr_parser_token.as_deref(),
        )
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({
        "ok": true,
        "status_code": status_code,
        "message": message
    })))
}

// ---------------- Tree / Search / Users ----------------

async fn kb_tree(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
) -> ApiResult<Json<Value>> {
    let items = state.knowledge.get_tree(&id).await.map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "items": items })))
}

async fn kb_search(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Json(body): Json<KbSearchRequest>,
) -> ApiResult<Json<Value>> {
    let res = state
        .knowledge
        .search(&id, body)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "result": res })))
}

#[derive(Debug, Deserialize)]
struct UserSearchQuery {
    #[serde(default)]
    keyword: String,
}

async fn kb_search_users(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Query(q): Query<UserSearchQuery>,
) -> ApiResult<Json<Value>> {
    match state
        .core_client
        .search_users(id.delegated_auth.as_deref(), &q.keyword)
        .await
    {
        Ok(val) => Ok(Json(val)),
        Err((code, msg)) => Err((
            StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY),
            Json(json!({ "ok": false, "detail": msg })),
        )),
    }
}
