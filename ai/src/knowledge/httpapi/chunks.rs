use axum::extract::{Path, Query, State};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::domain::RequestIdentity;
use crate::httpapi::AppState;
use crate::knowledge::UpdateChunkInput;

use super::{map_kb_err, ApiResult};

// ---------------- Chunks & Revisions ----------------

#[derive(Debug, Deserialize, Default)]
pub(super) struct ListChunksQuery {
    #[serde(default)]
    page: Option<usize>,
    #[serde(default)]
    page_size: Option<usize>,
    #[serde(default)]
    keyword: String,
    #[serde(default)]
    around_chunk: Option<i32>,
}

pub(super) async fn kb_list_document_chunks(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(doc_id): Path<String>,
    Query(q): Query<ListChunksQuery>,
) -> ApiResult<Json<Value>> {
    let page = q.page.unwrap_or(1);
    let page_size = q.page_size.unwrap_or(40);
    let res = state
        .knowledge
        .list_document_chunks_page(&id, &doc_id, page, page_size, &q.keyword, q.around_chunk)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({
        "ok": true,
        "items": res.items,
        "total": res.total,
        "page": res.page,
        "page_size": res.page_size,
        "has_more": res.has_more
    })))
}

pub(super) async fn kb_update_chunk(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(chunk_id): Path<String>,
    Json(body): Json<UpdateChunkInput>,
) -> ApiResult<Json<Value>> {
    let item = state
        .knowledge
        .update_chunk(&id, &chunk_id, body)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "item": item })))
}

#[derive(Debug, Deserialize)]
pub(super) struct ToggleChunkBody {
    is_enabled: bool,
}

pub(super) async fn kb_toggle_chunk(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(chunk_id): Path<String>,
    Json(body): Json<ToggleChunkBody>,
) -> ApiResult<Json<Value>> {
    let item = state
        .knowledge
        .set_chunk_enabled(&id, &chunk_id, body.is_enabled)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "item": item })))
}

pub(super) async fn kb_list_chunk_revisions(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(chunk_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let items = state
        .knowledge
        .list_chunk_revisions(&id, &chunk_id)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "items": items })))
}

#[derive(Debug, Deserialize)]
pub(super) struct RevertChunkBody {
    revision_id: String,
}

pub(super) async fn kb_revert_chunk(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(chunk_id): Path<String>,
    Json(body): Json<RevertChunkBody>,
) -> ApiResult<Json<Value>> {
    let item = state
        .knowledge
        .revert_chunk(&id, &chunk_id, &body.revision_id)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "item": item })))
}
