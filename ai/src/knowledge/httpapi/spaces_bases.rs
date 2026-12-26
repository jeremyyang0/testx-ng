use axum::extract::{Path, Query, State};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::domain::RequestIdentity;
use crate::httpapi::AppState;
use crate::knowledge::domain::*;
use crate::knowledge::{CreateBaseInput, CreateSpaceInput, UpdateBaseInput, UpdateSpaceInput};

use super::{map_kb_err, ApiResult};

// ---------------- Spaces ----------------

pub(super) async fn kb_list_spaces(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
) -> ApiResult<Json<Value>> {
    let items = state.knowledge.list_spaces(&id).await.map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "items": items })))
}

pub(super) async fn kb_create_space(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Json(body): Json<CreateSpaceInput>,
) -> ApiResult<Json<Value>> {
    let item = state
        .knowledge
        .create_space(&id, body)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "item": item })))
}

pub(super) async fn kb_update_space(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(space_id): Path<String>,
    Json(body): Json<UpdateSpaceInput>,
) -> ApiResult<Json<Value>> {
    let item = state
        .knowledge
        .update_space(&id, &space_id, body)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "item": item })))
}

pub(super) async fn kb_delete_space(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(space_id): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .knowledge
        .delete_space(&id, &space_id)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn kb_list_space_members(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(space_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let items = state
        .knowledge
        .list_space_members(&id, &space_id)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "items": items })))
}

#[derive(Debug, Deserialize)]
pub(super) struct MembersUpdateBody {
    #[serde(default)]
    members: Vec<KbMemberInput>,
}

pub(super) async fn kb_update_space_members(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(space_id): Path<String>,
    Json(body): Json<MembersUpdateBody>,
) -> ApiResult<Json<Value>> {
    let items = state
        .knowledge
        .update_space_members(&id, &space_id, body.members)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "items": items })))
}

// ---------------- Bases ----------------

#[derive(Debug, Deserialize)]
pub(super) struct ListBasesQuery {
    #[serde(default)]
    space_id: Option<String>,
}

pub(super) async fn kb_list_bases(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Query(q): Query<ListBasesQuery>,
) -> ApiResult<Json<Value>> {
    let items = state
        .knowledge
        .list_bases(&id, q.space_id.as_deref())
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "items": items })))
}

pub(super) async fn kb_get_base(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let item = state
        .knowledge
        .get_base_view(&id, &kb_id)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "item": item })))
}

pub(super) async fn kb_create_base(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Json(body): Json<CreateBaseInput>,
) -> ApiResult<Json<Value>> {
    let item = state
        .knowledge
        .create_base(&id, body)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "item": item })))
}

pub(super) async fn kb_update_base(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
    Json(body): Json<UpdateBaseInput>,
) -> ApiResult<Json<Value>> {
    let item = state
        .knowledge
        .update_base(&id, &kb_id, body)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "item": item })))
}

#[derive(Debug, Deserialize)]
pub(super) struct MoveBaseBody {
    target_space_id: String,
}

pub(super) async fn kb_move_base(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
    Json(body): Json<MoveBaseBody>,
) -> ApiResult<Json<Value>> {
    let item = state
        .knowledge
        .move_base(&id, &kb_id, &body.target_space_id)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "item": item })))
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct RebuildBaseBody {
    #[serde(default)]
    embedding_model_id: Option<String>,
}

pub(super) async fn kb_rebuild_base(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
    body: Option<Json<RebuildBaseBody>>,
) -> ApiResult<Json<Value>> {
    let emb = body.and_then(|b| b.0.embedding_model_id);
    let scheduled = state
        .knowledge
        .rebuild_base(&id, &kb_id, emb)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({
        "ok": true,
        "scheduled_documents": scheduled,
        "message": format!("已排入 {scheduled} 个文档重建索引任务")
    })))
}

pub(super) async fn kb_delete_base(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .knowledge
        .delete_base(&id, &kb_id)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn kb_list_base_members(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let items = state
        .knowledge
        .list_base_members(&id, &kb_id)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "items": items })))
}

pub(super) async fn kb_update_base_members(
    State(state): State<AppState>,
    Extension(id): Extension<RequestIdentity>,
    Path(kb_id): Path<String>,
    Json(body): Json<MembersUpdateBody>,
) -> ApiResult<Json<Value>> {
    let items = state
        .knowledge
        .update_base_members(&id, &kb_id, body.members)
        .await
        .map_err(map_kb_err)?;
    Ok(Json(json!({ "ok": true, "items": items })))
}
