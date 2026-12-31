//! 代码知识库 HTTP API 路由处理器（挂载在 `/api/v1/knowledge/*` 下）。

use axum::extract::{Path, Query, State};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::domain::RequestIdentity;
use crate::httpapi::AppState;
use crate::knowledge::code_repo::{
    CodeDiffRequest, CodeGuideGenerateInput, CodeGuideUpsertInput, CodeSearchRequest,
};

use super::{map_kb_err, ApiResult};

#[derive(Debug, Deserialize)]
pub(super) struct CodeBranchesBody {
    #[serde(default)]
    repo_url: String,
    #[serde(default)]
    git_credential_id: String,
    #[serde(default)]
    project_id: String,
}

pub(super) async fn kb_code_branches(
    State(state): State<AppState>,
    Json(body): Json<CodeBranchesBody>,
) -> ApiResult<Json<Value>> {
    let val = state
        .knowledge
        .code_query_branches(&body.repo_url, &body.git_credential_id, &body.project_id)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(val))
}

pub(super) async fn kb_code_projects(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let val = state
        .knowledge
        .code_list_projects()
        .await
        .map_err(map_kb_err)?;
    Ok(Json(val))
}

pub(super) async fn kb_code_git_credentials(
    State(state): State<AppState>,
) -> ApiResult<Json<Value>> {
    let val = state
        .knowledge
        .code_list_git_credentials()
        .await
        .map_err(map_kb_err)?;
    Ok(Json(val))
}

pub(super) async fn kb_code_sync(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let repo = state
        .knowledge
        .trigger_code_sync(&id, &kb_id)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "repo": repo })))
}

pub(super) async fn kb_code_sync_cancel(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .knowledge
        .cancel_code_sync(&id, &kb_id)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn kb_code_overview(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let overview = state
        .knowledge
        .get_code_overview(&id, &kb_id)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "overview": overview })))
}

pub(super) async fn kb_code_get_guide(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path((kb_id, slug)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let item = state
        .knowledge
        .get_code_guide(&id, &kb_id, &slug)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "item": item })))
}

pub(super) async fn kb_code_upsert_guide(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path((kb_id, slug)): Path<(String, String)>,
    Json(body): Json<CodeGuideUpsertInput>,
) -> ApiResult<Json<Value>> {
    let item = state
        .knowledge
        .upsert_code_guide(&id, &kb_id, &slug, body)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "item": item })))
}

pub(super) async fn kb_code_delete_guide(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path((kb_id, slug)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    state
        .knowledge
        .delete_code_guide(&id, &kb_id, &slug)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn kb_code_guide_generate(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
    body: Option<Json<CodeGuideGenerateInput>>,
) -> ApiResult<Json<Value>> {
    let repo = state
        .knowledge
        .trigger_code_guide_generate(&id, &kb_id, body.map(|b| b.0).unwrap_or_default())
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "repo": repo })))
}

pub(super) async fn kb_code_guide_cancel(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .knowledge
        .cancel_code_guide_generate(&id, &kb_id)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
pub(super) struct CodeTreeQuery {
    #[serde(default)]
    dir: Option<String>,
}

pub(super) async fn kb_code_tree(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
    Query(q): Query<CodeTreeQuery>,
) -> ApiResult<Json<Value>> {
    let items = state
        .knowledge
        .code_list_tree(&id, &kb_id, q.dir.as_deref())
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "items": items })))
}

#[derive(Debug, Deserialize)]
pub(super) struct CodeFilesQuery {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    lang: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

pub(super) async fn kb_code_files(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
    Query(q): Query<CodeFilesQuery>,
) -> ApiResult<Json<Value>> {
    let (items, total) = state
        .knowledge
        .code_list_files(
            &id,
            &kb_id,
            q.q.as_deref(),
            q.lang.as_deref(),
            q.scope.as_deref(),
            q.limit.unwrap_or(100),
        )
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "total": total, "items": items })))
}

#[derive(Debug, Deserialize)]
pub(super) struct CodeFileReadQuery {
    path: String,
    #[serde(default)]
    start_line: Option<usize>,
    #[serde(default)]
    end_line: Option<usize>,
    #[serde(default)]
    max_lines: Option<usize>,
}

pub(super) async fn kb_code_read_file(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
    Query(q): Query<CodeFileReadQuery>,
) -> ApiResult<Json<Value>> {
    let file = state
        .knowledge
        .code_read_file(
            &id,
            &kb_id,
            &q.path,
            q.start_line.unwrap_or(1),
            q.end_line,
            q.max_lines.unwrap_or(400),
        )
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "file": file })))
}

pub(super) async fn kb_code_search(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
    Json(body): Json<CodeSearchRequest>,
) -> ApiResult<Json<Value>> {
    let result = state
        .knowledge
        .code_search(&id, &kb_id, body)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "result": result })))
}

pub(super) async fn kb_code_diff(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
    Json(body): Json<CodeDiffRequest>,
) -> ApiResult<Json<Value>> {
    let diff = state
        .knowledge
        .code_diff(&id, &kb_id, body)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "diff": diff })))
}
