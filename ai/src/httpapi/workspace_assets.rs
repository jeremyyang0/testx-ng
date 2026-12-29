use axum::body::Body;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::header::{self, HeaderValue};
use axum::http::{Response, StatusCode};
use axum::{Extension, Json};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::domain::*;
use crate::mcp_client::validate_mcp_url;
use crate::skills::{parse_skill_zip, sanitize_slug};

use super::admin::{
    encrypt_mcp_headers, read_first_multipart_bytes, ProbeMcpDraftRequest, UpsertMcpRequest,
    UpsertSkillRequest,
};
use super::workspace_sessions::load_owned_session;
use super::{err_resp, map_store_err, map_workspace_err, ApiResult, AppState};

// --- Personal Skills / Personal HTTP MCP / Attachments ---

pub(super) async fn ws_list_skills(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
) -> ApiResult<Json<Value>> {
    let global = state
        .store
        .list_global_skills()
        .await
        .map_err(map_store_err)?;
    let user = state
        .store
        .list_user_skills(&ident.user_id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(json!({ "global": global, "user": user })))
}

pub(super) async fn ws_upsert_user_skill(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Json(req): Json<UpsertSkillRequest>,
) -> ApiResult<Json<SkillRecord>> {
    let cfg = state.store.get_agent_config().await.unwrap_or_default();
    if !cfg.allow_user_skills && !ident.is_superuser {
        return Err(err_resp(StatusCode::FORBIDDEN, "管理员未开放个人技能上传"));
    }
    let slug = sanitize_slug(if req.slug.trim().is_empty() {
        &req.name
    } else {
        &req.slug
    });
    let saved = state
        .store
        .upsert_user_skill(SkillRecord {
            id: Uuid::new_v4().to_string(),
            user_id: Some(ident.user_id),
            slug,
            name: req.name.trim().to_string(),
            description: req.description.trim().to_string(),
            content: req.content,
            files: req.files,
            is_builtin: false,
            is_enabled: req.is_enabled,
            scope: "user".into(),
            workspace: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        })
        .await
        .map_err(map_store_err)?;
    Ok(Json(saved))
}

pub(super) async fn ws_update_user_skill(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
    Json(req): Json<UpsertSkillRequest>,
) -> ApiResult<Json<SkillRecord>> {
    let mut existing = state
        .store
        .get_user_skill(&id)
        .await
        .map_err(map_store_err)?;
    if existing.user_id.as_deref() != Some(ident.user_id.as_str()) && !ident.is_superuser {
        return Err(err_resp(StatusCode::FORBIDDEN, "无权编辑他人的个人技能"));
    }
    existing.name = req.name.trim().to_string();
    existing.description = req.description.trim().to_string();
    existing.content = req.content;
    if !req.files.is_empty() {
        existing.files = req.files;
    }
    existing.is_enabled = req.is_enabled;
    let saved = state
        .store
        .upsert_user_skill(existing)
        .await
        .map_err(map_store_err)?;
    Ok(Json(saved))
}

pub(super) async fn ws_delete_user_skill(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let existing = state
        .store
        .get_user_skill(&id)
        .await
        .map_err(map_store_err)?;
    if existing.user_id.as_deref() != Some(ident.user_id.as_str()) && !ident.is_superuser {
        return Err(err_resp(StatusCode::FORBIDDEN, "无权删除他人的个人技能"));
    }
    state
        .store
        .delete_user_skill(&id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn ws_upload_user_skill_zip(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    mp: Multipart,
) -> ApiResult<Json<SkillRecord>> {
    let cfg = state.store.get_agent_config().await.unwrap_or_default();
    if !cfg.allow_user_skills && !ident.is_superuser {
        return Err(err_resp(StatusCode::FORBIDDEN, "管理员未开放个人技能上传"));
    }
    let (_, _, bytes) = read_first_multipart_bytes(mp)
        .await
        .map_err(|m| err_resp(StatusCode::BAD_REQUEST, m))?;
    let (slug, name, desc, body, files) =
        parse_skill_zip(&bytes).map_err(|m| err_resp(StatusCode::BAD_REQUEST, m))?;
    let saved = state
        .store
        .upsert_user_skill(SkillRecord {
            id: Uuid::new_v4().to_string(),
            user_id: Some(ident.user_id),
            slug,
            name,
            description: desc,
            content: body,
            files,
            is_builtin: false,
            is_enabled: true,
            scope: "user".into(),
            workspace: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        })
        .await
        .map_err(map_store_err)?;
    Ok(Json(saved))
}

pub(super) async fn ws_list_mcp(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
) -> ApiResult<Json<Value>> {
    let global = state
        .store
        .list_global_mcp_servers()
        .await
        .map_err(map_store_err)?;
    let user = state
        .store
        .list_user_mcp_servers(&ident.user_id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(json!({ "global": global, "user": user })))
}

pub(super) async fn ws_upsert_user_mcp(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Json(req): Json<UpsertMcpRequest>,
) -> ApiResult<Json<McpServerRecord>> {
    let cfg = state.store.get_agent_config().await.unwrap_or_default();
    if !cfg.allow_user_mcp && !ident.is_superuser {
        return Err(err_resp(StatusCode::FORBIDDEN, "管理员未开放个人 MCP 配置"));
    }
    validate_mcp_url(&req.url, &cfg.mcp_allowed_hosts, true)
        .map_err(|m| err_resp(StatusCode::BAD_REQUEST, m))?;
    let (ct, nonce, keys) = encrypt_mcp_headers(&state.secret_key, &req.headers, None)?;
    let saved = state
        .store
        .upsert_user_mcp_server(McpServerRecord {
            id: Uuid::new_v4().to_string(),
            user_id: Some(ident.user_id),
            name: req.name.trim().to_string(),
            description: req.description.trim().to_string(),
            url: req.url.trim().to_string(),
            headers_ciphertext: ct,
            headers_nonce: nonce,
            header_keys: keys,
            timeout_secs: req.timeout_secs.clamp(5, MAX_TOOL_TIMEOUT_SECS_UPPER),
            is_enabled: req.is_enabled,
            scope: "user".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        })
        .await
        .map_err(map_store_err)?;
    Ok(Json(saved))
}

pub(super) async fn ws_update_user_mcp(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
    Json(req): Json<UpsertMcpRequest>,
) -> ApiResult<Json<McpServerRecord>> {
    let cfg = state.store.get_agent_config().await.unwrap_or_default();
    validate_mcp_url(&req.url, &cfg.mcp_allowed_hosts, true)
        .map_err(|m| err_resp(StatusCode::BAD_REQUEST, m))?;
    let mut existing = state
        .store
        .get_user_mcp_server(&id)
        .await
        .map_err(map_store_err)?;
    if existing.user_id.as_deref() != Some(ident.user_id.as_str()) && !ident.is_superuser {
        return Err(err_resp(StatusCode::FORBIDDEN, "无权编辑他人的个人 MCP"));
    }
    let (ct, nonce, keys) = encrypt_mcp_headers(&state.secret_key, &req.headers, Some(&existing))?;
    existing.name = req.name.trim().to_string();
    existing.description = req.description.trim().to_string();
    existing.url = req.url.trim().to_string();
    existing.headers_ciphertext = ct;
    existing.headers_nonce = nonce;
    existing.header_keys = keys;
    existing.timeout_secs = req.timeout_secs.clamp(5, MAX_TOOL_TIMEOUT_SECS_UPPER);
    existing.is_enabled = req.is_enabled;
    let saved = state
        .store
        .upsert_user_mcp_server(existing)
        .await
        .map_err(map_store_err)?;
    Ok(Json(saved))
}

pub(super) async fn ws_delete_user_mcp(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let existing = state
        .store
        .get_user_mcp_server(&id)
        .await
        .map_err(map_store_err)?;
    if existing.user_id.as_deref() != Some(ident.user_id.as_str()) && !ident.is_superuser {
        return Err(err_resp(StatusCode::FORBIDDEN, "无权删除他人的个人 MCP"));
    }
    state
        .store
        .delete_user_mcp_server(&id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn ws_probe_user_mcp_draft(
    State(state): State<AppState>,
    Json(req): Json<ProbeMcpDraftRequest>,
) -> ApiResult<Json<Value>> {
    let cfg = state.store.get_agent_config().await.unwrap_or_default();
    validate_mcp_url(&req.url, &cfg.mcp_allowed_hosts, true)
        .map_err(|m| err_resp(StatusCode::BAD_REQUEST, m))?;
    let res = state
        .mcp_client
        .probe_server(
            "user-draft",
            &req.name,
            &req.url,
            &req.headers,
            req.timeout_secs.clamp(5, 60) as u64,
        )
        .await;
    Ok(Json(json!(res)))
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct AttachmentQuery {
    #[serde(default)]
    session_id: String,
}

pub(super) async fn ws_list_attachments(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Query(q): Query<AttachmentQuery>,
) -> ApiResult<Json<Value>> {
    let items = state
        .store
        .list_attachments(&ident.user_id, &q.session_id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(json!({ "items": items })))
}

pub(super) async fn ws_upload_attachment(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Query(q): Query<AttachmentQuery>,
    mp: Multipart,
) -> ApiResult<Json<AttachmentRecord>> {
    let (filename, mime, bytes) = read_first_multipart_bytes(mp)
        .await
        .map_err(|m| err_resp(StatusCode::BAD_REQUEST, m))?;
    let rec = state
        .attachments
        .save_upload(&ident.user_id, &q.session_id, &filename, &mime, &bytes)
        .await
        .map_err(map_workspace_err)?;
    Ok(Json(rec))
}

pub(super) async fn ws_session_entry_image(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path((id, entry_id, index)): Path<(String, String, usize)>,
) -> ApiResult<Response<Body>> {
    let sess = load_owned_session(&state, &id, &ident).await?;
    let (mime, bytes) = state
        .orchestrator
        .read_entry_image(&sess, &entry_id, index)
        .await
        .map_err(|m| err_resp(StatusCode::NOT_FOUND, m))?;
    let ct = HeaderValue::from_str(&mime).unwrap_or_else(|_| HeaderValue::from_static("image/png"));
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, ct)
        .header(header::CACHE_CONTROL, "private, max-age=3600")
        .body(Body::from(bytes))
        .unwrap())
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct AttachmentContentQuery {
    #[serde(default)]
    pub(super) download: Option<String>,
}

pub(super) fn query_flag_truthy(raw: Option<&str>) -> bool {
    matches!(
        raw.map(str::trim).map(str::to_ascii_lowercase).as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

pub(super) fn build_content_disposition(disposition: &str, filename: &str) -> Option<HeaderValue> {
    let ascii_fallback: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let fallback = if ascii_fallback.trim_matches('_').is_empty() {
        "download.txt".to_string()
    } else {
        ascii_fallback
    };
    let mut encoded = String::with_capacity(filename.len() * 3);
    for b in filename.as_bytes() {
        let ch = *b as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~') {
            encoded.push(ch);
        } else {
            encoded.push_str(&format!("%{:02X}", b));
        }
    }
    let val = format!("{disposition}; filename=\"{fallback}\"; filename*=UTF-8''{encoded}");
    HeaderValue::from_str(&val).ok()
}

pub(super) async fn serve_attachment_response(
    state: &AppState,
    rec: &AttachmentRecord,
    download: bool,
    cache_control: &'static str,
) -> ApiResult<Response<Body>> {
    let bytes = state
        .attachments
        .read_bytes(rec)
        .await
        .map_err(|m| err_resp(StatusCode::NOT_FOUND, m))?;
    let ct_raw = if rec.kind == "text" && !rec.mime_type.to_ascii_lowercase().contains("charset=") {
        format!("{}; charset=utf-8", rec.mime_type)
    } else {
        rec.mime_type.clone()
    };
    let ct = HeaderValue::from_str(&ct_raw)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, ct)
        .header(header::CACHE_CONTROL, cache_control);
    let disp_kind = if download { "attachment" } else { "inline" };
    if let Some(cd) = build_content_disposition(disp_kind, &rec.filename) {
        builder = builder.header(header::CONTENT_DISPOSITION, cd);
    }
    Ok(builder.body(Body::from(bytes)).unwrap())
}

pub(super) async fn ws_attachment_content(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
    Query(q): Query<AttachmentContentQuery>,
) -> ApiResult<Response<Body>> {
    let rec = state
        .store
        .get_attachment(&id)
        .await
        .map_err(map_store_err)?;
    if rec.user_id != ident.user_id && !ident.is_superuser {
        return Err(err_resp(StatusCode::FORBIDDEN, "无权访问他人附件"));
    }
    serve_attachment_response(
        &state,
        &rec,
        query_flag_truthy(q.download.as_deref()),
        "private, max-age=3600",
    )
    .await
}

pub(super) async fn ws_delete_attachment(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let rec = state
        .store
        .get_attachment(&id)
        .await
        .map_err(map_store_err)?;
    if rec.user_id != ident.user_id && !ident.is_superuser {
        return Err(err_resp(StatusCode::FORBIDDEN, "无权删除他人附件"));
    }
    state
        .attachments
        .delete_with_file(&rec)
        .await
        .map_err(|m| err_resp(StatusCode::INTERNAL_SERVER_ERROR, m))?;
    Ok(Json(json!({ "ok": true })))
}
