use std::collections::BTreeMap;

use axum::extract::{Multipart, Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::crypto::encrypt_secret;
use crate::domain::*;
use crate::gateway::presets::{build_call_preview, find_preset, provider_presets};
use crate::gateway::ProbeDraftRequest;
use crate::mcp_client::{decode_headers, validate_mcp_url};
use crate::skills::{parse_skill_zip, sanitize_slug};

use super::{err_resp, map_store_err, ApiResult, AppState};

// ---------------- Admin Models / Agent / Skills / MCP / Usage ----------------

pub(super) async fn admin_model_providers() -> Json<Value> {
    Json(json!({ "providers": provider_presets() }))
}

#[derive(Debug, Deserialize)]
pub(super) struct ResolveModelPreviewRequest {
    provider: String,
    #[serde(default = "def_chat")]
    model_type: String,
    #[serde(default = "def_wire")]
    wire_api: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    model_id: String,
    #[serde(default)]
    compat: Map<String, Value>,
    #[serde(default)]
    request_overrides: Map<String, Value>,
    #[serde(default)]
    thinking_prefill: bool,
}

fn def_chat() -> String {
    "chat".into()
}
fn def_wire() -> String {
    "chat_completions".into()
}

pub(super) async fn admin_model_resolve(
    Json(req): Json<ResolveModelPreviewRequest>,
) -> Json<Value> {
    Json(build_call_preview(
        &req.provider,
        &req.model_type,
        &req.wire_api,
        &req.base_url,
        &req.model_id,
        &req.compat,
        &req.request_overrides,
        req.thinking_prefill,
    ))
}

pub(super) async fn admin_model_probe_draft(
    State(state): State<AppState>,
    Json(req): Json<ProbeDraftRequest>,
) -> Json<Value> {
    let res = state.gateway.probe_draft(&req).await;
    Json(json!(res))
}

pub(super) async fn admin_list_models(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let items = state.store.list_models().await.map_err(map_store_err)?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Deserialize)]
pub(super) struct UpsertModelRequest {
    pub name: String,
    #[serde(default = "def_custom")]
    pub provider: String,
    #[serde(default = "def_chat")]
    pub model_type: String,
    pub model_id: String,
    #[serde(default = "def_wire")]
    pub wire_api: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
    #[serde(default)]
    pub endpoints: Vec<ModelEndpointConfig>,
    #[serde(default = "def_failover")]
    pub endpoint_strategy: String,
    #[serde(default)]
    pub compat: Map<String, Value>,
    #[serde(default)]
    pub request_overrides: Map<String, Value>,
    #[serde(default)]
    pub supports_images: bool,
    #[serde(default = "def_true")]
    pub supports_reasoning: bool,
    #[serde(default)]
    pub thinking_prefill: bool,
    #[serde(default)]
    pub thinking_levels: Option<Vec<String>>,
    #[serde(default)]
    pub default_thinking_level: Option<String>,
    #[serde(default = "def_ctx")]
    pub context_window: i32,
    #[serde(default = "def_max_tok")]
    pub max_tokens: i32,
    #[serde(default)]
    pub input_price_per_1m: f64,
    #[serde(default)]
    pub output_price_per_1m: f64,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default = "def_true")]
    pub is_enabled: bool,
    #[serde(default)]
    pub max_concurrency: i32,
}

fn def_custom() -> String {
    "custom".into()
}
fn def_failover() -> String {
    "failover".into()
}
fn def_true() -> bool {
    true
}
fn def_ctx() -> i32 {
    128000
}
fn def_max_tok() -> i32 {
    8192
}

async fn save_model_inner(
    state: &AppState,
    existing: Option<AiModelRecord>,
    req: UpsertModelRequest,
) -> ApiResult<AiModelRecord> {
    if req.name.trim().is_empty() || req.model_id.trim().is_empty() {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "模型名称与模型标识不能为空",
        ));
    }
    let (api_key_ct, api_key_nonce) = if req.clear_api_key {
        (String::new(), String::new())
    } else if let Some(plain) = req
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        encrypt_secret(&state.secret_key, plain)
            .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    } else if let Some(ref ex) = existing {
        (ex.api_key_ciphertext.clone(), ex.api_key_nonce.clone())
    } else {
        (String::new(), String::new())
    };

    let mut endpoints = Vec::with_capacity(req.endpoints.len());
    for (idx, mut ep) in req.endpoints.into_iter().enumerate() {
        if let Some(plain) = ep
            .api_key
            .take()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            let (ct, nonce) = encrypt_secret(&state.secret_key, &plain)
                .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            ep.api_key_ciphertext = ct;
            ep.api_key_nonce = nonce;
            ep.has_api_key = true;
        } else if let Some(prev) = existing.as_ref().and_then(|ex| ex.endpoints.get(idx)) {
            if prev.url == ep.url {
                ep.api_key_ciphertext = prev.api_key_ciphertext.clone();
                ep.api_key_nonce = prev.api_key_nonce.clone();
                ep.has_api_key = !ep.api_key_ciphertext.is_empty();
            }
        }
        endpoints.push(ep);
    }

    let provider_key = req.provider.trim().to_ascii_lowercase();
    let preset = find_preset(&provider_key);
    let raw_levels = req
        .thinking_levels
        .or_else(|| existing.as_ref().map(|e| e.thinking_levels.clone()))
        .unwrap_or_else(|| {
            preset
                .thinking_levels
                .iter()
                .map(|s| (*s).to_string())
                .collect()
        });
    let thinking_levels = normalize_thinking_levels(&raw_levels, req.supports_reasoning);
    let raw_default_thinking = req
        .default_thinking_level
        .as_deref()
        .or_else(|| existing.as_ref().map(|e| e.default_thinking_level.as_str()))
        .unwrap_or(preset.default_thinking_level);
    let default_thinking_level = normalize_default_thinking_level(
        raw_default_thinking,
        &thinking_levels,
        req.supports_reasoning,
    );

    let now = Utc::now();
    let rec = AiModelRecord {
        id: existing
            .as_ref()
            .map(|e| e.id.clone())
            .unwrap_or_else(|| Uuid::new_v4().to_string()),
        name: req.name.trim().to_string(),
        provider: provider_key,
        model_type: req.model_type.trim().to_ascii_lowercase(),
        model_id: req.model_id.trim().to_string(),
        wire_api: req.wire_api.trim().to_ascii_lowercase(),
        base_url: req.base_url.trim().trim_end_matches('/').to_string(),
        has_api_key: !api_key_ct.is_empty(),
        api_key_ciphertext: api_key_ct,
        api_key_nonce,
        endpoints,
        endpoint_strategy: req.endpoint_strategy,
        compat: req.compat,
        request_overrides: req.request_overrides,
        supports_images: req.supports_images,
        supports_reasoning: req.supports_reasoning,
        thinking_prefill: req.thinking_prefill,
        thinking_levels,
        default_thinking_level,
        context_window: req.context_window.max(2048),
        max_tokens: req.max_tokens.max(256),
        input_price_per_1m: req.input_price_per_1m.max(0.0),
        output_price_per_1m: req.output_price_per_1m.max(0.0),
        is_default: req.is_default,
        is_enabled: req.is_enabled,
        max_concurrency: req.max_concurrency.max(0),
        created_at: existing.as_ref().map(|e| e.created_at).unwrap_or(now),
        updated_at: now,
    };

    state.store.upsert_model(rec).await.map_err(map_store_err)
}

pub(super) async fn admin_create_model(
    State(state): State<AppState>,
    Json(req): Json<UpsertModelRequest>,
) -> ApiResult<Json<AiModelRecord>> {
    Ok(Json(save_model_inner(&state, None, req).await?))
}

pub(super) async fn admin_update_model(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<UpsertModelRequest>,
) -> ApiResult<Json<AiModelRecord>> {
    let existing = state.store.get_model(&id).await.map_err(map_store_err)?;
    Ok(Json(save_model_inner(&state, Some(existing), req).await?))
}

pub(super) async fn admin_delete_model(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    state.store.delete_model(&id).await.map_err(map_store_err)?;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn admin_get_agent(
    State(state): State<AppState>,
) -> ApiResult<Json<WorkspaceAgentConfig>> {
    let cfg = state
        .store
        .get_agent_config()
        .await
        .map_err(map_store_err)?;
    Ok(Json(cfg))
}

pub(super) async fn admin_save_agent(
    State(state): State<AppState>,
    Json(mut cfg): Json<WorkspaceAgentConfig>,
) -> ApiResult<Json<WorkspaceAgentConfig>> {
    cfg.default_permission_mode = normalize_permission_mode(&cfg.default_permission_mode);
    cfg.max_tool_turns = cfg.max_tool_turns.clamp(1, MAX_TOOL_TURNS_UPPER);
    cfg.tool_timeout_secs = cfg.tool_timeout_secs.clamp(10, MAX_TOOL_TIMEOUT_SECS_UPPER);
    let saved = state
        .store
        .save_agent_config(cfg)
        .await
        .map_err(map_store_err)?;
    Ok(Json(saved))
}

#[derive(Debug, Deserialize)]
pub(super) struct UpsertSkillRequest {
    #[serde(default)]
    pub(super) slug: String,
    pub(super) name: String,
    #[serde(default)]
    pub(super) description: String,
    pub(super) content: String,
    #[serde(default)]
    pub(super) files: BTreeMap<String, String>,
    #[serde(default = "def_true")]
    pub(super) is_enabled: bool,
}

pub(super) async fn admin_list_skills(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let items = state
        .store
        .list_global_skills()
        .await
        .map_err(map_store_err)?;
    Ok(Json(json!({ "items": items })))
}

pub(super) async fn admin_upsert_skill(
    State(state): State<AppState>,
    Json(req): Json<UpsertSkillRequest>,
) -> ApiResult<Json<SkillRecord>> {
    if req.name.trim().is_empty() || req.content.trim().is_empty() {
        return Err(err_resp(StatusCode::BAD_REQUEST, "技能名称与正文不能为空"));
    }
    let slug = sanitize_slug(if req.slug.trim().is_empty() {
        &req.name
    } else {
        &req.slug
    });
    let saved = state
        .store
        .upsert_global_skill(SkillRecord {
            id: Uuid::new_v4().to_string(),
            user_id: None,
            slug,
            name: req.name.trim().to_string(),
            description: req.description.trim().to_string(),
            content: req.content,
            files: req.files,
            is_builtin: false,
            is_enabled: req.is_enabled,
            scope: "global".into(),
            workspace: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        })
        .await
        .map_err(map_store_err)?;
    Ok(Json(saved))
}

pub(super) async fn admin_update_skill(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<UpsertSkillRequest>,
) -> ApiResult<Json<SkillRecord>> {
    let mut existing = state
        .store
        .get_global_skill(&id)
        .await
        .map_err(map_store_err)?;
    existing.name = req.name.trim().to_string();
    existing.description = req.description.trim().to_string();
    existing.content = req.content;
    if !req.files.is_empty() {
        existing.files = req.files;
    }
    existing.is_enabled = req.is_enabled;
    let saved = state
        .store
        .upsert_global_skill(existing)
        .await
        .map_err(map_store_err)?;
    Ok(Json(saved))
}

pub(super) async fn admin_delete_skill(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let existing = state
        .store
        .get_global_skill(&id)
        .await
        .map_err(map_store_err)?;
    if existing.is_builtin {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "内置核心技能不支持删除，可切换停用",
        ));
    }
    state
        .store
        .delete_global_skill(&id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn read_first_multipart_bytes(
    mut mp: Multipart,
) -> Result<(String, String, Vec<u8>), String> {
    if let Some(field) = mp.next_field().await.map_err(|e| e.to_string())? {
        let filename = field
            .file_name()
            .map(str::to_string)
            .unwrap_or_else(|| "upload.bin".to_string());
        let mime = field
            .content_type()
            .map(str::to_string)
            .unwrap_or_else(|| "application/octet-stream".to_string());
        let data = field.bytes().await.map_err(|e| e.to_string())?;
        return Ok((filename, mime, data.to_vec()));
    }
    Err("请上传文件".to_string())
}

pub(super) async fn admin_upload_skill_zip(
    State(state): State<AppState>,
    mp: Multipart,
) -> ApiResult<Json<SkillRecord>> {
    let (_, _, bytes) = read_first_multipart_bytes(mp)
        .await
        .map_err(|m| err_resp(StatusCode::BAD_REQUEST, m))?;
    let (slug, name, desc, body, files) =
        parse_skill_zip(&bytes).map_err(|m| err_resp(StatusCode::BAD_REQUEST, m))?;
    let saved = state
        .store
        .upsert_global_skill(SkillRecord {
            id: Uuid::new_v4().to_string(),
            user_id: None,
            slug,
            name,
            description: desc,
            content: body,
            files,
            is_builtin: false,
            is_enabled: true,
            scope: "global".into(),
            workspace: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        })
        .await
        .map_err(map_store_err)?;
    Ok(Json(saved))
}

#[derive(Debug, Deserialize)]
pub(super) struct UpsertMcpRequest {
    pub(super) name: String,
    #[serde(default)]
    pub(super) description: String,
    pub(super) url: String,
    #[serde(default)]
    pub(super) headers: Option<BTreeMap<String, String>>,
    #[serde(default = "def_timeout")]
    pub(super) timeout_secs: i32,
    #[serde(default = "def_true")]
    pub(super) is_enabled: bool,
}

fn def_timeout() -> i32 {
    30
}

pub(super) fn encrypt_mcp_headers(
    secret_key: &str,
    headers: &Option<BTreeMap<String, String>>,
    existing: Option<&McpServerRecord>,
) -> ApiResult<(String, String, Vec<String>)> {
    if let Some(map) = headers {
        if map.is_empty() {
            return Ok((String::new(), String::new(), Vec::new()));
        }
        let keys: Vec<String> = map.keys().cloned().collect();
        let raw = serde_json::to_string(map).unwrap_or_default();
        let (ct, nonce) = encrypt_secret(secret_key, &raw)
            .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        return Ok((ct, nonce, keys));
    }
    if let Some(ex) = existing {
        return Ok((
            ex.headers_ciphertext.clone(),
            ex.headers_nonce.clone(),
            ex.header_keys.clone(),
        ));
    }
    Ok((String::new(), String::new(), Vec::new()))
}

pub(super) async fn admin_list_mcp(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let items = state
        .store
        .list_global_mcp_servers()
        .await
        .map_err(map_store_err)?;
    Ok(Json(json!({ "items": items })))
}

pub(super) async fn admin_upsert_mcp(
    State(state): State<AppState>,
    Json(req): Json<UpsertMcpRequest>,
) -> ApiResult<Json<McpServerRecord>> {
    validate_mcp_url(&req.url, &[], false).map_err(|m| err_resp(StatusCode::BAD_REQUEST, m))?;
    let (ct, nonce, keys) = encrypt_mcp_headers(&state.secret_key, &req.headers, None)?;
    let saved = state
        .store
        .upsert_global_mcp_server(McpServerRecord {
            id: Uuid::new_v4().to_string(),
            user_id: None,
            name: req.name.trim().to_string(),
            description: req.description.trim().to_string(),
            url: req.url.trim().to_string(),
            headers_ciphertext: ct,
            headers_nonce: nonce,
            header_keys: keys,
            timeout_secs: req.timeout_secs.clamp(5, MAX_TOOL_TIMEOUT_SECS_UPPER),
            is_enabled: req.is_enabled,
            scope: "global".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        })
        .await
        .map_err(map_store_err)?;
    Ok(Json(saved))
}

pub(super) async fn admin_update_mcp(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<UpsertMcpRequest>,
) -> ApiResult<Json<McpServerRecord>> {
    validate_mcp_url(&req.url, &[], false).map_err(|m| err_resp(StatusCode::BAD_REQUEST, m))?;
    let mut existing = state
        .store
        .get_global_mcp_server(&id)
        .await
        .map_err(map_store_err)?;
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
        .upsert_global_mcp_server(existing)
        .await
        .map_err(map_store_err)?;
    Ok(Json(saved))
}

pub(super) async fn admin_delete_mcp(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    state
        .store
        .delete_global_mcp_server(&id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
pub(super) struct ProbeMcpDraftRequest {
    #[serde(default)]
    pub(super) name: String,
    pub(super) url: String,
    #[serde(default)]
    pub(super) headers: BTreeMap<String, String>,
    #[serde(default = "def_timeout")]
    pub(super) timeout_secs: i32,
}

pub(super) async fn admin_probe_mcp_draft(
    State(state): State<AppState>,
    Json(req): Json<ProbeMcpDraftRequest>,
) -> ApiResult<Json<Value>> {
    validate_mcp_url(&req.url, &[], false).map_err(|m| err_resp(StatusCode::BAD_REQUEST, m))?;
    let res = state
        .mcp_client
        .probe_server(
            "draft",
            &req.name,
            &req.url,
            &req.headers,
            req.timeout_secs.clamp(5, 60) as u64,
        )
        .await;
    Ok(Json(json!(res)))
}

pub(super) async fn admin_probe_mcp_saved(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let srv = state
        .store
        .get_global_mcp_server(&id)
        .await
        .map_err(map_store_err)?;
    let headers = decode_headers(
        &state.secret_key,
        &srv.headers_ciphertext,
        &srv.headers_nonce,
    );
    let res = state
        .mcp_client
        .probe_server(
            &srv.id,
            &srv.name,
            &srv.url,
            &headers,
            srv.timeout_secs.clamp(5, 60) as u64,
        )
        .await;
    Ok(Json(json!(res)))
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct UsageQuery {
    #[serde(default)]
    days: Option<i64>,
    #[serde(default)]
    user_id: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

pub(super) async fn admin_usage_summary(
    State(state): State<AppState>,
    Query(q): Query<UsageQuery>,
) -> ApiResult<Json<UsageSummaryResponse>> {
    let out = state
        .store
        .query_usage_summary(
            q.days.unwrap_or(14),
            q.user_id.as_deref().filter(|s| !s.trim().is_empty()),
            q.limit.unwrap_or(100).clamp(1, 100),
        )
        .await
        .map_err(map_store_err)?;
    Ok(Json(out))
}
