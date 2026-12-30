use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{self, HeaderValue};
use axum::http::{HeaderMap, Response, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::{Extension, Json};
use chrono::Utc;
use futures_util::stream;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;
use uuid::Uuid;

use crate::domain::*;
use crate::store::{SessionMetadataPatch, StoreError};
use crate::testx_client::TestXCoreClient;
use crate::workspace::PromptRequest;
use crate::workspace_skills::load_remote_skill_doc;

use super::workspace_assets::{
    build_content_disposition, query_flag_truthy, serve_attachment_response, AttachmentContentQuery,
};
use super::{err_resp, map_store_err, map_workspace_err, ApiResult, AppState};

// ---------------- Workspace APIs (/api/v1/ai/workspace/*) ----------------

#[derive(Debug, Default, Deserialize)]
pub(super) struct MyUsageQuery {
    #[serde(default)]
    days: Option<i64>,
}

/// 当前登录用户自己的 AI 使用热力图与用量汇总（严格按 `ident.user_id` 隔离，供新建对话空白态展示）。
pub(super) async fn ws_my_usage(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Query(q): Query<MyUsageQuery>,
) -> ApiResult<Json<UsageSummaryResponse>> {
    let scope_uid = if !ident.user_id.trim().is_empty() {
        ident.user_id.trim()
    } else if !ident.username.trim().is_empty() {
        ident.username.trim()
    } else {
        "system"
    };
    let out = state
        .store
        .query_usage_summary(q.days.unwrap_or(90).clamp(1, 365), Some(scope_uid), 0)
        .await
        .map_err(map_store_err)?;
    Ok(Json(out))
}

pub(super) async fn ws_bootstrap(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
) -> ApiResult<Json<Value>> {
    let models: Vec<AiModelRecord> = state
        .store
        .list_models()
        .await
        .map_err(map_store_err)?
        .into_iter()
        .filter(|m| m.is_enabled && m.model_type == "chat")
        .collect();
    let agent = state
        .store
        .get_agent_config()
        .await
        .map_err(map_store_err)?;
    let projects = state
        .store
        .list_projects(&ident.user_id)
        .await
        .map_err(map_store_err)?;
    let sessions = state
        .store
        .list_sessions(&ident.user_id, false)
        .await
        .map_err(map_store_err)?;
    let prefs = state
        .store
        .get_user_prefs(&ident.user_id)
        .await
        .map_err(map_store_err)?;
    let global_skills = state
        .store
        .list_global_skills()
        .await
        .map_err(map_store_err)?;
    let user_skills = state
        .store
        .list_user_skills(&ident.user_id)
        .await
        .map_err(map_store_err)?;
    let global_mcp = state
        .store
        .list_global_mcp_servers()
        .await
        .map_err(map_store_err)?;
    let user_mcp = state
        .store
        .list_user_mcp_servers(&ident.user_id)
        .await
        .map_err(map_store_err)?;

    Ok(Json(json!({
        "agent": {
            "name": agent.name,
            "default_model_id": agent.default_model_id,
            "thinking_level": agent.thinking_level,
            "default_permission_mode": agent.default_permission_mode,
            "allow_user_mcp": agent.allow_user_mcp,
            "allow_user_skills": agent.allow_user_skills,
        },
        "models": models,
        "projects": projects,
        "sessions": sessions,
        "prefs": prefs,
        "skills": { "global": global_skills, "user": user_skills },
        "mcp_servers": { "global": global_mcp, "user": user_mcp },
    })))
}

pub(super) async fn ws_get_prefs(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
) -> ApiResult<Json<UserWorkspacePrefs>> {
    let prefs = state
        .store
        .get_user_prefs(&ident.user_id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(prefs))
}

pub(super) async fn ws_save_prefs(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Json(mut prefs): Json<UserWorkspacePrefs>,
) -> ApiResult<Json<UserWorkspacePrefs>> {
    prefs.user_id = ident.user_id;
    let saved = state
        .store
        .save_user_prefs(prefs)
        .await
        .map_err(map_store_err)?;
    Ok(Json(saved))
}

#[derive(Debug, Deserialize)]
pub(super) struct UpsertProjectRequest {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    testx_project_id: String,
    #[serde(default)]
    system_prompt: String,
    #[serde(default)]
    default_model_id: Option<String>,
}

pub(super) async fn ws_list_projects(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
) -> ApiResult<Json<Value>> {
    let items = state
        .store
        .list_projects(&ident.user_id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(json!({ "items": items })))
}

pub(super) async fn ws_create_project(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Json(req): Json<UpsertProjectRequest>,
) -> ApiResult<Json<WorkspaceProject>> {
    if req.name.trim().is_empty() {
        return Err(err_resp(StatusCode::BAD_REQUEST, "项目名称不能为空"));
    }
    let saved = state
        .store
        .upsert_project(WorkspaceProject {
            id: Uuid::new_v4().to_string(),
            user_id: ident.user_id,
            name: req.name.trim().to_string(),
            description: req.description.trim().to_string(),
            testx_project_id: req.testx_project_id.trim().to_string(),
            system_prompt: req.system_prompt,
            default_model_id: req.default_model_id,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        })
        .await
        .map_err(map_store_err)?;
    Ok(Json(saved))
}

pub(super) async fn ws_update_project(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
    Json(req): Json<UpsertProjectRequest>,
) -> ApiResult<Json<WorkspaceProject>> {
    let mut existing = state.store.get_project(&id).await.map_err(map_store_err)?;
    if existing.user_id != ident.user_id && !ident.is_superuser {
        return Err(err_resp(StatusCode::FORBIDDEN, "无权编辑他人的工作台项目"));
    }
    existing.name = req.name.trim().to_string();
    existing.description = req.description.trim().to_string();
    existing.testx_project_id = req.testx_project_id.trim().to_string();
    existing.system_prompt = req.system_prompt;
    existing.default_model_id = req.default_model_id;
    let saved = state
        .store
        .upsert_project(existing)
        .await
        .map_err(map_store_err)?;
    Ok(Json(saved))
}

pub(super) async fn ws_delete_project(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let existing = state.store.get_project(&id).await.map_err(map_store_err)?;
    if existing.user_id != ident.user_id && !ident.is_superuser {
        return Err(err_resp(StatusCode::FORBIDDEN, "无权删除他人的工作台项目"));
    }
    state
        .store
        .delete_project(&id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn load_owned_session(
    state: &AppState,
    id: &str,
    ident: &RequestIdentity,
) -> ApiResult<AiSessionRecord> {
    let sess = state.store.get_session(id).await.map_err(map_store_err)?;
    if sess.user_id != ident.user_id && !ident.is_superuser {
        return Err(err_resp(StatusCode::FORBIDDEN, "无权访问他人的会话"));
    }
    Ok(sess)
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct ListSessionsQuery {
    #[serde(default)]
    include_archived: bool,
}

pub(super) async fn ws_list_sessions(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Query(q): Query<ListSessionsQuery>,
) -> ApiResult<Json<Value>> {
    let items = state
        .store
        .list_sessions(&ident.user_id, q.include_archived)
        .await
        .map_err(map_store_err)?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct CreateSessionRequest {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    model_id: Option<String>,
    #[serde(default)]
    thinking_level: Option<String>,
    #[serde(default)]
    permission_mode: Option<String>,
    #[serde(default)]
    target_machine_code: Option<String>,
    #[serde(default)]
    target_work_dir: Option<String>,
}

async fn validate_online_target_machine(
    core_client: &TestXCoreClient,
    auth: Option<&str>,
    machine_code: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    let machine = core_client
        .get_machine(auth, machine_code)
        .await
        .map_err(|(code, msg)| {
            if code == 404 {
                err_resp(
                    StatusCode::BAD_REQUEST,
                    format!("测试机 `{machine_code}` 不存在"),
                )
            } else {
                err_resp(
                    StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY),
                    format!("校验测试机状态失败: {msg}"),
                )
            }
        })?;
    let agent_status = machine
        .get("agent_status")
        .and_then(Value::as_str)
        .unwrap_or("");
    let exec_status = machine
        .get("execution_status")
        .and_then(Value::as_str)
        .unwrap_or("");
    if agent_status != "online" || exec_status == "deleting" {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            format!("仅允许选择当前在线的测试机（`{machine_code}` 当前离线或不可用）"),
        ));
    }
    Ok(())
}

pub(super) async fn ws_create_session(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Json(req): Json<CreateSessionRequest>,
) -> ApiResult<Json<AiSessionRecord>> {
    let target_machine_code = req
        .target_machine_code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let target_work_dir = req
        .target_work_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if target_machine_code.is_none() && target_work_dir.is_some() {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "平台模式下不能指定机器工作目录，请先选择在线测试机",
        ));
    }
    if let Some(ref code) = target_machine_code {
        validate_online_target_machine(&state.core_client, ident.delegated_auth.as_deref(), code)
            .await?;
    }

    let agent = state.store.get_agent_config().await.unwrap_or_default();
    let chosen_model_id = req.model_id.or(agent.default_model_id);
    let default_thinking = match chosen_model_id.as_deref() {
        Some(mid) => state
            .store
            .get_model(mid)
            .await
            .map(|m| m.default_thinking_level)
            .unwrap_or_else(|_| agent.thinking_level.clone()),
        None => agent.thinking_level.clone(),
    };
    let perm_mode = normalize_permission_mode(
        req.permission_mode
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&agent.default_permission_mode),
    );
    let saved = state
        .store
        .upsert_session(AiSessionRecord {
            id: Uuid::new_v4().to_string(),
            user_id: ident.user_id.clone(),
            username: ident.username.clone(),
            project_id: req.project_id.filter(|s| !s.trim().is_empty()),
            title: req
                .title
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "新对话".to_string()),
            model_id: chosen_model_id,
            thinking_level: req
                .thinking_level
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(default_thinking),
            permission_mode: perm_mode,
            target_machine_code,
            target_work_dir,
            parent_session_id: None,
            is_archived: false,
            share_token: None,
            shared_at: None,
            last_seq: 0,
            message_count: 0,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        })
        .await
        .map_err(map_store_err)?;
    if saved.target_machine_code.is_some() && saved.target_work_dir.is_some() {
        let _ = state
            .orchestrator
            .ensure_workspace_skills(&saved, &ident, true)
            .await;
    }
    Ok(Json(saved))
}

pub(super) async fn ws_get_session(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let sess = load_owned_session(&state, &id, &ident).await?;
    let detail = state
        .orchestrator
        .get_session_detail(&sess, &ident)
        .await
        .map_err(|m| err_resp(StatusCode::INTERNAL_SERVER_ERROR, m))?;
    Ok(Json(detail))
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct PatchSessionRequest {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    model_id: Option<String>,
    #[serde(default)]
    thinking_level: Option<String>,
    #[serde(default)]
    permission_mode: Option<String>,
    #[serde(default)]
    target_machine_code: Option<String>,
    #[serde(default)]
    target_work_dir: Option<String>,
    #[serde(default)]
    is_archived: Option<bool>,
}

pub(super) async fn ws_patch_session(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
    Json(req): Json<PatchSessionRequest>,
) -> ApiResult<Json<AiSessionRecord>> {
    let sess = load_owned_session(&state, &id, &ident).await?;
    let next_target_machine = req
        .target_machine_code
        .map(|s| (!s.trim().is_empty()).then(|| s.trim().to_string()));
    let next_target_work_dir = req
        .target_work_dir
        .map(|s| (!s.trim().is_empty()).then(|| s.trim().to_string()));

    if (next_target_machine.is_some() || next_target_work_dir.is_some()) && sess.message_count > 0 {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "已有对话记录的会话不支持更改目标测试机或工作目录，请新建会话",
        ));
    }

    let effective_machine = match &next_target_machine {
        Some(opt) => opt.as_deref(),
        None => sess.target_machine_code.as_deref(),
    };
    if let Some(Some(ref dir)) = next_target_work_dir {
        if effective_machine.is_none() && !dir.is_empty() {
            return Err(err_resp(
                StatusCode::BAD_REQUEST,
                "平台模式下不能指定机器工作目录，请先选择在线测试机",
            ));
        }
    }
    if let Some(Some(ref code)) = next_target_machine {
        validate_online_target_machine(&state.core_client, ident.delegated_auth.as_deref(), code)
            .await?;
    }

    let target_changed =
        next_target_machine.is_some() || next_target_work_dir.is_some();
    let patch = SessionMetadataPatch {
        title: req.title.filter(|t| !t.trim().is_empty()),
        project_id: req
            .project_id
            .map(|pid| (!pid.trim().is_empty()).then_some(pid)),
        model_id: req
            .model_id
            .map(|mid| (!mid.trim().is_empty()).then_some(mid)),
        thinking_level: req.thinking_level.filter(|tl| !tl.trim().is_empty()),
        permission_mode: req.permission_mode.filter(|pm| !pm.trim().is_empty()),
        target_machine_code: next_target_machine,
        target_work_dir: next_target_work_dir,
        is_archived: req.is_archived,
    };
    let saved = state
        .store
        .patch_session(&id, patch)
        .await
        .map_err(map_store_err)?;
    if target_changed {
        if saved.target_machine_code.is_some() && saved.target_work_dir.is_some() {
            let _ = state
                .orchestrator
                .ensure_workspace_skills(&saved, &ident, true)
                .await;
        } else {
            state.orchestrator.clear_workspace_skills(&saved.id).await;
        }
    }
    Ok(Json(saved))
}

pub(super) async fn ws_delete_session(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let _ = load_owned_session(&state, &id, &ident).await?;
    let _ = state.orchestrator.abort(&id).await;
    state.orchestrator.remove_hub(&id);
    state
        .store
        .delete_session(&id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct EventsQuery {
    #[serde(default)]
    after_seq: u64,
}

pub(super) async fn ws_session_events(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
    Query(q): Query<EventsQuery>,
    headers: HeaderMap,
) -> ApiResult<Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>>> {
    let _ = load_owned_session(&state, &id, &ident).await?;
    let last_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let after = q.after_seq.max(last_id);
    let hub = state.orchestrator.hub_for(&id);
    let (resync_required, replay, rx) = hub.subscribe(after);
    let max_replayed_seq = replay.last().map(|e| e.seq).unwrap_or(after);
    let initial_state = hub.state_snapshot(resync_required).await;

    let initial_stream = stream::once(async move {
        Ok::<Event, Infallible>(
            Event::default()
                .event("session_state")
                .data(initial_state.to_string()),
        )
    });

    let replay_stream = stream::iter(replay.into_iter().map(|ev| {
        Ok::<Event, Infallible>(
            Event::default()
                .id(ev.seq.to_string())
                .event(ev.event)
                .data(ev.data.to_string()),
        )
    }));

    let hub_live = Arc::clone(&hub);
    let live_stream = BroadcastStream::new(rx)
        .then(move |item| {
            let hub_live = Arc::clone(&hub_live);
            async move {
                match item {
                    Ok(ev) => {
                        // 跳过与初始 replay 重叠的 seq，防止订阅窗口边界帧被下发两次
                        if ev.seq > 0 && ev.seq <= max_replayed_seq {
                            return None;
                        }
                        let mut sse_ev = Event::default().event(ev.event).data(ev.data.to_string());
                        if ev.seq > 0 {
                            sse_ev = sse_ev.id(ev.seq.to_string());
                        }
                        Some(Ok::<Event, Infallible>(sse_ev))
                    }
                    // 广播队列发生 Lagged 丢帧时不再静默吞掉，立即下发 session_state(resync_required=true) 触发前端对账
                    Err(_) => {
                        let snap = hub_live.state_snapshot(true).await;
                        Some(Ok::<Event, Infallible>(
                            Event::default()
                                .event("session_state")
                                .data(snap.to_string()),
                        ))
                    }
                }
            }
        })
        .filter_map(|opt| opt);

    Ok(
        Sse::new(initial_stream.chain(replay_stream).chain(live_stream)).keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("ping"),
        ),
    )
}

pub(super) async fn ws_session_prompt(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
    Json(req): Json<PromptRequest>,
) -> ApiResult<Json<Value>> {
    let sess = load_owned_session(&state, &id, &ident).await?;
    let res = state
        .orchestrator
        .start_prompt(sess, ident, req)
        .await
        .map_err(map_workspace_err)?;
    Ok(Json(res))
}

#[derive(Debug, Deserialize)]
pub(super) struct SteerRequest {
    text: String,
}

pub(super) async fn ws_session_steer(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
    Json(req): Json<SteerRequest>,
) -> ApiResult<Json<Value>> {
    let _ = load_owned_session(&state, &id, &ident).await?;
    let res = state
        .orchestrator
        .steer(&id, &req.text)
        .await
        .map_err(|m| err_resp(StatusCode::CONFLICT, m))?;
    Ok(Json(res))
}

pub(super) async fn ws_session_abort(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let _ = load_owned_session(&state, &id, &ident).await?;
    let res = state
        .orchestrator
        .abort(&id)
        .await
        .map_err(|m| err_resp(StatusCode::INTERNAL_SERVER_ERROR, m))?;
    Ok(Json(res))
}

#[derive(Debug, Deserialize)]
pub(super) struct UiResponseRequest {
    request_id: String,
    answer: Value,
}

pub(super) async fn ws_session_ui_response(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
    Json(req): Json<UiResponseRequest>,
) -> ApiResult<Json<Value>> {
    let _ = load_owned_session(&state, &id, &ident).await?;
    let res = state
        .orchestrator
        .respond_ui(&id, &req.request_id, req.answer)
        .await
        .map_err(|m| err_resp(StatusCode::NOT_FOUND, m))?;
    Ok(Json(res))
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct RewindRequest {
    #[serde(default)]
    entry_id: Option<String>,
}

pub(super) async fn ws_session_rewind(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
    Json(req): Json<RewindRequest>,
) -> ApiResult<Json<Value>> {
    let sess = load_owned_session(&state, &id, &ident).await?;
    let res = state
        .orchestrator
        .rewind_session(&sess, req.entry_id.as_deref())
        .await
        .map_err(map_workspace_err)?;
    Ok(Json(res))
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct ForkRequest {
    #[serde(default)]
    entry_id: Option<String>,
    #[serde(default)]
    title: Option<String>,
}

pub(super) async fn ws_session_fork(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
    Json(req): Json<ForkRequest>,
) -> ApiResult<Json<AiSessionRecord>> {
    let sess = load_owned_session(&state, &id, &ident).await?;
    let forked = state
        .orchestrator
        .fork_session(&sess, req.entry_id, req.title)
        .await
        .map_err(map_workspace_err)?;
    Ok(Json(forked))
}

pub(super) async fn ws_session_clone(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
) -> ApiResult<Json<AiSessionRecord>> {
    let sess = load_owned_session(&state, &id, &ident).await?;
    let cloned = state
        .orchestrator
        .fork_session(&sess, None, Some(format!("{} (副本)", sess.title)))
        .await
        .map_err(map_workspace_err)?;
    Ok(Json(cloned))
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct CompactRequest {
    #[serde(default)]
    instructions: Option<String>,
}

pub(super) async fn ws_session_compact(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
    body: Option<Json<CompactRequest>>,
) -> ApiResult<Json<Value>> {
    let sess = load_owned_session(&state, &id, &ident).await?;
    let instructions = body
        .and_then(|Json(r)| r.instructions)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let res = state
        .orchestrator
        .compact_session(&sess, &ident, instructions.as_deref())
        .await
        .map_err(map_workspace_err)?;
    Ok(Json(res))
}

pub(super) async fn ws_session_export(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
) -> ApiResult<Response<Body>> {
    let sess = load_owned_session(&state, &id, &ident).await?;
    let md = state
        .orchestrator
        .export_markdown(&sess)
        .await
        .map_err(|m| err_resp(StatusCode::INTERNAL_SERVER_ERROR, m))?;
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/markdown; charset=utf-8")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"session-{}.md\"", sess.id),
        )
        .body(Body::from(md))
        .unwrap())
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct CreateShareRequest {
    #[serde(default)]
    regenerate: bool,
}

pub(super) async fn ws_session_share_create(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
    body: Option<Json<CreateShareRequest>>,
) -> ApiResult<Json<Value>> {
    let mut sess = load_owned_session(&state, &id, &ident).await?;
    let regenerate = body.map(|Json(r)| r.regenerate).unwrap_or(false);
    let token = if !regenerate {
        if let Some(existing) = sess
            .share_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            existing.to_string()
        } else {
            let tok = Uuid::new_v4().simple().to_string();
            sess = state
                .store
                .set_session_share(&id, Some(tok.clone()), Some(Utc::now()))
                .await
                .map_err(map_store_err)?;
            tok
        }
    } else {
        let tok = Uuid::new_v4().simple().to_string();
        sess = state
            .store
            .set_session_share(&id, Some(tok.clone()), Some(Utc::now()))
            .await
            .map_err(map_store_err)?;
        tok
    };
    Ok(Json(json!({
        "ok": true,
        "session_id": sess.id,
        "share_token": token,
        "shared_at": sess.shared_at,
        "share_path": format!("/share/ai/{token}"),
    })))
}

pub(super) async fn ws_session_share_revoke(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let _ = load_owned_session(&state, &id, &ident).await?;
    let _ = state
        .store
        .set_session_share(&id, None, None)
        .await
        .map_err(map_store_err)?;
    Ok(Json(json!({ "ok": true })))
}

async fn load_shared_session(state: &AppState, token: &str) -> ApiResult<AiSessionRecord> {
    let tok = token.trim();
    if tok.is_empty() {
        return Err(err_resp(StatusCode::NOT_FOUND, "分享链接不存在或已失效"));
    }
    state
        .store
        .get_session_by_share_token(tok)
        .await
        .map_err(|e| match e {
            StoreError::NotFound => err_resp(StatusCode::NOT_FOUND, "分享链接不存在或已失效"),
            other => map_store_err(other),
        })
}

pub(super) async fn public_share_get(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> ApiResult<Json<Value>> {
    let sess = load_shared_session(&state, &token).await?;
    let view = state
        .orchestrator
        .get_shared_session_view(&sess, token.trim())
        .await
        .map_err(|m| err_resp(StatusCode::INTERNAL_SERVER_ERROR, m))?;
    Ok(Json(view))
}

pub(super) async fn public_share_export(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> ApiResult<Response<Body>> {
    let sess = load_shared_session(&state, &token).await?;
    let md = state
        .orchestrator
        .export_markdown(&sess)
        .await
        .map_err(|m| err_resp(StatusCode::INTERNAL_SERVER_ERROR, m))?;
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/markdown; charset=utf-8");
    let fname = format!(
        "{}.md",
        if sess.title.trim().is_empty() {
            "session"
        } else {
            sess.title.trim()
        }
    );
    if let Some(cd) = build_content_disposition("attachment", &fname) {
        builder = builder.header(header::CONTENT_DISPOSITION, cd);
    }
    Ok(builder.body(Body::from(md)).unwrap())
}

pub(super) async fn public_share_entry_image(
    State(state): State<AppState>,
    Path((token, entry_id, index)): Path<(String, String, usize)>,
) -> ApiResult<Response<Body>> {
    let sess = load_shared_session(&state, &token).await?;
    let (mime, bytes) = state
        .orchestrator
        .read_entry_image(&sess, &entry_id, index)
        .await
        .map_err(|m| err_resp(StatusCode::NOT_FOUND, m))?;
    let ct = HeaderValue::from_str(&mime).unwrap_or_else(|_| HeaderValue::from_static("image/png"));
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, ct)
        .header(header::CACHE_CONTROL, "public, max-age=3600")
        .body(Body::from(bytes))
        .unwrap())
}

pub(super) async fn public_share_attachment_content(
    State(state): State<AppState>,
    Path((token, id)): Path<(String, String)>,
    Query(q): Query<AttachmentContentQuery>,
) -> ApiResult<Response<Body>> {
    let sess = load_shared_session(&state, &token).await?;
    let rec = state
        .store
        .get_attachment(&id)
        .await
        .map_err(map_store_err)?;
    if rec.session_id != sess.id {
        return Err(err_resp(
            StatusCode::NOT_FOUND,
            "附件不存在或不属于该分享会话",
        ));
    }
    serve_attachment_response(
        &state,
        &rec,
        query_flag_truthy(q.download.as_deref()),
        "public, max-age=3600",
    )
    .await
}

// --- 会话级临时工作目录技能（仅内存态，随绑定机器+目录自动发现，按需只读预览） ---

pub(super) async fn ws_session_workspace_skills_get(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
) -> ApiResult<Json<WorkspaceSkillsSnapshot>> {
    let sess = load_owned_session(&state, &id, &ident).await?;
    let snap = state
        .orchestrator
        .ensure_workspace_skills(&sess, &ident, false)
        .await;
    Ok(Json(snap))
}

pub(super) async fn ws_session_workspace_skills_refresh(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
) -> ApiResult<Json<WorkspaceSkillsSnapshot>> {
    let sess = load_owned_session(&state, &id, &ident).await?;
    let snap = state
        .orchestrator
        .ensure_workspace_skills(&sess, &ident, true)
        .await;
    Ok(Json(snap))
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct WorkspaceSkillPrefsRequest {
    #[serde(default)]
    disabled_skill_ids: Vec<String>,
}

pub(super) async fn ws_session_workspace_skills_prefs(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path(id): Path<String>,
    Json(req): Json<WorkspaceSkillPrefsRequest>,
) -> ApiResult<Json<WorkspaceSkillsSnapshot>> {
    let sess = load_owned_session(&state, &id, &ident).await?;
    let snap = state
        .orchestrator
        .set_workspace_skills_disabled(&sess, &ident, req.disabled_skill_ids)
        .await;
    Ok(Json(snap))
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct WorkspaceSkillPreviewQuery {
    #[serde(default)]
    file: String,
}

pub(super) async fn ws_session_workspace_skill_preview(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path((id, slug)): Path<(String, String)>,
    Query(q): Query<WorkspaceSkillPreviewQuery>,
) -> ApiResult<Json<Value>> {
    let sess = load_owned_session(&state, &id, &ident).await?;
    let snap = state
        .orchestrator
        .ensure_workspace_skills(&sess, &ident, false)
        .await;
    let needle = slug.trim();
    let skill = snap
        .skills
        .iter()
        .find(|s| s.slug.eq_ignore_ascii_case(needle) || s.id == needle)
        .ok_or_else(|| err_resp(StatusCode::NOT_FOUND, format!("当前会话未注册目录技能 `{needle}`")))?;
    let doc = load_remote_skill_doc(
        &state.core_client,
        ident.delegated_auth.as_deref(),
        skill,
        &q.file,
    )
    .await
    .map_err(|m| err_resp(StatusCode::BAD_GATEWAY, m))?;
    Ok(Json(json!({
        "skill": skill,
        "doc": doc,
    })))
}
