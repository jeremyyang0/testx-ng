use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, Response, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Extension, Json, Router};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio_stream::wrappers::ReceiverStream;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::command::JsonMap;
use crate::domain;
use crate::httpapi::commands::web_command_context;
use crate::httpapi::{
    default_one_i32, default_timeout_3600, struct_to_payload, ApiError, ApiJson, ApiResult,
    AppState, CurrentUser, OptJson,
};
use crate::serde_helpers::deserialize_null_default;
use crate::service::ServiceError;

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct CreateTaskRequest {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub template_id: String,
    pub project_id: String,
    #[serde(default = "default_one_i32")]
    pub parallelism: i32,
    #[serde(default)]
    pub preferred_machine_code: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub target_os_types: Vec<String>,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub git_commit: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub params: BTreeMap<String, Value>,
    #[serde(default)]
    pub extra_cli_args: String,
    #[serde(default)]
    pub template_pre_clone_script: String,
    #[serde(default)]
    pub template_pre_clone_shell: String,
    #[serde(default)]
    pub setup_script: String,
    #[serde(default)]
    pub setup_shell: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub setup_env: BTreeMap<String, String>,
    #[serde(default)]
    pub teardown_script: String,
    #[serde(default)]
    pub teardown_shell: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub teardown_env: BTreeMap<String, String>,
    #[serde(default = "default_timeout_3600")]
    pub timeout_seconds: i32,
    #[serde(default = "default_one_i32")]
    pub priority: i32,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct CancelTaskRequest {
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct RetryTaskRequest {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub case_keys: Vec<String>,
    /// 重跑模式："" / "full"（整任务重跑，未传 case_keys 时默认）、"failed"（仅重跑失败/错误用例）、"selected"（重跑选中用例）
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub mode: String,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct TaskListQuery {
    #[serde(default)]
    pub page: Option<usize>,
    #[serde(default)]
    pub page_size: Option<usize>,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub template_id: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub failure_status: String,
    #[serde(default)]
    pub keyword: String,
    #[serde(default)]
    pub compact: bool,
}

#[derive(Debug, Default, Serialize, ToSchema)]
pub struct TaskListResponse {
    pub items: Vec<domain::Task>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_size: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_count: Option<usize>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub failure_analyses: HashMap<String, domain::FailureAnalysis>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct TaskCasesQuery {
    #[serde(default)]
    pub page: Option<usize>,
    #[serde(default)]
    pub page_size: Option<usize>,
    #[serde(default)]
    pub machine_code: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub keyword: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TaskCasesResponse {
    pub items: Vec<domain::CaseResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_size: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub machine_codes: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TaskAllocationsResponse {
    pub items: Vec<domain::Allocation>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct TaskLogsQuery {
    #[serde(default)]
    pub after_id: Option<i64>,
    #[serde(default)]
    pub before_id: Option<i64>,
    #[serde(default)]
    pub tail: Option<usize>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub machine_code: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TaskLogsResponse {
    pub items: Vec<domain::LogBatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_batches: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_more_before: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub machine_codes: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct TaskLogsStreamQuery {
    #[serde(default)]
    after_id: i64,
    #[serde(default)]
    machine_code: String,
}

#[derive(Debug, Default, Deserialize)]
struct TaskLogsDownloadQuery {
    #[serde(default)]
    machine_code: String,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct TaskShardsQuery {
    #[serde(default)]
    pub kind: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TaskShardsResponse {
    pub items: Vec<domain::ShardMeta>,
}

#[utoipa::path(
    post,
    path = "/api/v1/tasks",
    operation_id = "create-task",
    summary = "创建测试执行任务（自动冻结框架能力快照）",
    tag = "Tasks",
    request_body = CreateTaskRequest,
    responses((status = 201, body = domain::Task))
)]
async fn create_task(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    ApiJson(body): ApiJson<CreateTaskRequest>,
) -> ApiResult<(StatusCode, Json<domain::Task>)> {
    let res = state
        .commands()?
        .run(
            "execution.create",
            &struct_to_payload(&body, &[]),
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let task: domain::Task = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok((StatusCode::CREATED, Json(task)))
}

#[utoipa::path(
    get,
    path = "/api/v1/tasks",
    operation_id = "list-tasks",
    summary = "查询测试执行任务列表（支持真 SQL 分页、多维筛选与 compact 轻量投影）",
    tag = "Tasks",
    params(TaskListQuery),
    responses((status = 200, body = TaskListResponse))
)]
async fn list_tasks(
    State(state): State<AppState>,
    Query(q): Query<TaskListQuery>,
) -> ApiResult<Json<TaskListResponse>> {
    let use_paged = q.page.is_some()
        || q.page_size.is_some()
        || !q.project_id.trim().is_empty()
        || !q.template_id.trim().is_empty()
        || !q.status.trim().is_empty()
        || !q.failure_status.trim().is_empty()
        || !q.keyword.trim().is_empty()
        || q.compact;
    if use_paged {
        let res = state
            .bridge()?
            .list_tasks_page(&domain::TaskPageQuery {
                page: q.page.unwrap_or(1).max(1),
                page_size: q.page_size.unwrap_or(20).clamp(1, 200),
                project_id: q.project_id,
                template_id: q.template_id,
                status: q.status,
                failure_status: q.failure_status,
                keyword: q.keyword,
                compact: q.compact,
            })
            .await
            .map_err(|e| ApiError::internal(format!("分页查询任务列表失败: {e}")))?;
        return Ok(Json(TaskListResponse {
            items: res.items,
            total: Some(res.total),
            page: Some(res.page),
            page_size: Some(res.page_size),
            active_count: Some(res.active_count),
            failure_analyses: res.failure_analyses,
        }));
    }

    let items = state
        .bridge()?
        .list_tasks()
        .await
        .map_err(|e| ApiError::internal(format!("查询任务列表失败: {e}")))?;
    Ok(Json(TaskListResponse {
        items,
        total: None,
        page: None,
        page_size: None,
        active_count: None,
        failure_analyses: HashMap::new(),
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/tasks/{task_id}",
    operation_id = "get-task",
    summary = "查询单个任务详情（携带冻结的 framework_snapshot.capabilities 供前端驱动展示）",
    tag = "Tasks",
    params(("task_id" = String, Path, description = "任务 ID")),
    responses((status = 200, body = domain::Task))
)]
async fn get_task(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
) -> ApiResult<Json<domain::Task>> {
    let task = state
        .bridge()?
        .get_task(&task_id)
        .await
        .map_err(|e| ApiError::from_service_error(e, "任务不存在"))?;
    Ok(Json(task))
}

#[utoipa::path(
    delete,
    path = "/api/v1/tasks/{task_id}",
    operation_id = "delete-task",
    summary = "删除已结束的测试执行任务及其明细记录",
    tag = "Tasks",
    params(("task_id" = String, Path, description = "任务 ID")),
    responses((status = 204))
)]
async fn delete_task(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(task_id): Path<String>,
) -> ApiResult<StatusCode> {
    let mut payload = JsonMap::new();
    payload.insert("task_id".into(), json!(task_id));
    let _ = state
        .commands()?
        .run(
            "execution.delete",
            &payload,
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/tasks/{task_id}/cancel",
    operation_id = "cancel-task",
    summary = "取消任务并立即吊销全部 run_token",
    tag = "Tasks",
    params(("task_id" = String, Path, description = "任务 ID")),
    request_body = CancelTaskRequest,
    responses((status = 200, body = domain::Task))
)]
async fn cancel_task(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(task_id): Path<String>,
    OptJson(body): OptJson<CancelTaskRequest>,
) -> ApiResult<Json<domain::Task>> {
    let mut payload = JsonMap::new();
    payload.insert("task_id".into(), json!(task_id));
    payload.insert("reason".into(), json!(body.reason));
    let res = state
        .commands()?
        .run(
            "execution.cancel",
            &payload,
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let task: domain::Task = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(task))
}

#[utoipa::path(
    post,
    path = "/api/v1/tasks/{task_id}/retry",
    operation_id = "retry-task-cases",
    summary = "重跑任务（支持整任务重跑、失败/错误用例重跑与选中用例重跑）",
    tag = "Tasks",
    params(("task_id" = String, Path, description = "任务 ID")),
    request_body = RetryTaskRequest,
    responses((status = 201, body = domain::Task))
)]
async fn retry_task_cases(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(task_id): Path<String>,
    OptJson(body): OptJson<RetryTaskRequest>,
) -> ApiResult<(StatusCode, Json<domain::Task>)> {
    let mut payload = JsonMap::new();
    payload.insert("task_id".into(), json!(task_id));
    payload.insert("case_keys".into(), json!(body.case_keys));
    if !body.mode.trim().is_empty() {
        payload.insert("mode".into(), json!(body.mode.trim()));
    }
    let res = state
        .commands()?
        .run(
            "execution.retry",
            &payload,
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let task: domain::Task = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok((StatusCode::CREATED, Json(task)))
}

#[utoipa::path(
    get,
    path = "/api/v1/tasks/{task_id}/cases",
    operation_id = "list-task-cases",
    summary = "查询任务的用例执行明细列表（支持真 SQL 分页与多维筛选）",
    tag = "Tasks",
    params(
        ("task_id" = String, Path, description = "任务 ID"),
        TaskCasesQuery
    ),
    responses((status = 200, body = TaskCasesResponse))
)]
async fn list_task_cases(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    Query(q): Query<TaskCasesQuery>,
) -> ApiResult<Json<TaskCasesResponse>> {
    let use_paged = q.page.is_some()
        || q.page_size.is_some()
        || !q.machine_code.trim().is_empty()
        || !q.status.trim().is_empty()
        || !q.keyword.trim().is_empty();
    if use_paged {
        let res = state
            .bridge()?
            .list_cases_by_task_page(
                &task_id,
                &domain::CasePageQuery {
                    page: q.page.unwrap_or(1).max(1),
                    page_size: q.page_size.unwrap_or(20).clamp(1, 200),
                    machine_code: q.machine_code,
                    status: q.status,
                    keyword: q.keyword,
                },
            )
            .await
            .map_err(|e| ApiError::internal(format!("分页查询用例列表失败: {e}")))?;
        return Ok(Json(TaskCasesResponse {
            items: res.items,
            total: Some(res.total),
            page: Some(res.page),
            page_size: Some(res.page_size),
            machine_codes: res.machine_codes,
        }));
    }

    let items = state
        .bridge()?
        .list_cases_by_task(&task_id)
        .await
        .map_err(|e| ApiError::internal(format!("查询用例列表失败: {e}")))?;
    Ok(Json(TaskCasesResponse {
        items,
        total: None,
        page: None,
        page_size: None,
        machine_codes: Vec::new(),
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/tasks/{task_id}/allocations",
    operation_id = "list-task-allocations",
    summary = "查询任务的机器分配拓扑与批次数统计",
    tag = "Tasks",
    params(("task_id" = String, Path, description = "任务 ID")),
    responses((status = 200, body = TaskAllocationsResponse))
)]
async fn list_task_allocations(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
) -> ApiResult<Json<TaskAllocationsResponse>> {
    let items = state
        .bridge()?
        .list_allocations_by_task(&task_id)
        .await
        .map_err(|e| ApiError::internal(format!("查询机器租约拓扑失败: {e}")))?;
    Ok(Json(TaskAllocationsResponse { items }))
}

#[utoipa::path(
    get,
    path = "/api/v1/tasks/{task_id}/logs",
    operation_id = "list-task-logs",
    summary = "查询任务按机器上报的执行日志批次（支持 after_id/before_id/tail 游标分页与机器过滤）",
    tag = "Tasks",
    params(
        ("task_id" = String, Path, description = "任务 ID"),
        TaskLogsQuery
    ),
    responses((status = 200, body = TaskLogsResponse))
)]
async fn list_task_logs(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    Query(q): Query<TaskLogsQuery>,
) -> ApiResult<Json<TaskLogsResponse>> {
    let res = state
        .bridge()?
        .query_logs_by_task(
            &task_id,
            &domain::LogQuery {
                after_id: q.after_id,
                before_id: q.before_id,
                tail: q.tail,
                limit: q.limit,
                machine_code: q.machine_code,
            },
        )
        .await
        .map_err(|e| ApiError::internal(format!("查询任务日志失败: {e}")))?;
    Ok(Json(TaskLogsResponse {
        items: res.items,
        total_batches: Some(res.total_batches),
        first_id: res.first_id,
        last_id: res.last_id,
        has_more_before: Some(res.has_more_before),
        machine_codes: res.machine_codes,
    }))
}

async fn stream_task_logs(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    Query(q): Query<TaskLogsStreamQuery>,
) -> Response<Body> {
    let Ok(bridge) = state.bridge().cloned() else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "BridgeService 未初始化").into_response();
    };
    let machine_filter = q.machine_code.trim().to_string();
    let has_mc = !machine_filter.is_empty() && machine_filter != "__all__";
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(128);

    tokio::spawn(async move {
        // 先订阅内存广播再查库补齐，确保订阅窗口零丢批
        let mut live_rx = bridge.subscribe_task_logs(&task_id);
        let mut last_id = q.after_id;

        // 1. 增量追平 after_id 之后的存量批次
        loop {
            let Ok(page) = bridge
                .query_logs_by_task(
                    &task_id,
                    &domain::LogQuery {
                        after_id: Some(last_id),
                        limit: Some(200),
                        machine_code: if has_mc {
                            machine_filter.clone()
                        } else {
                            String::new()
                        },
                        ..Default::default()
                    },
                )
                .await
            else {
                break;
            };
            if page.items.is_empty() {
                break;
            }
            let count = page.items.len();
            for batch in page.items {
                if batch.id > last_id {
                    last_id = batch.id;
                }
                if let Ok(payload) = serde_json::to_string(&batch) {
                    if tx
                        .send(Ok(Event::default().event("batch").data(payload)))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
            if count < 200 {
                break;
            }
        }

        if let Ok(t) = bridge.get_task(&task_id).await {
            if domain::is_terminal_task_status(&t.status) {
                let _ = tx
                    .send(Ok(Event::default().event("done").data(
                        json!({ "status": t.status, "last_id": last_id }).to_string(),
                    )))
                    .await;
                return;
            }
        }

        // 2. 实时广播推送 + 3s 终态检测（滞后时自动从 DB 无缝追平）
        let mut status_tick = tokio::time::interval(Duration::from_secs(3));
        status_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        status_tick.tick().await;

        loop {
            tokio::select! {
                recv = live_rx.recv() => {
                    match recv {
                        Ok(batch) => {
                            if batch.id <= last_id {
                                continue;
                            }
                            if has_mc && batch.machine_code != machine_filter {
                                last_id = batch.id;
                                continue;
                            }
                            last_id = batch.id;
                            if let Ok(payload) = serde_json::to_string(&batch) {
                                if tx.send(Ok(Event::default().event("batch").data(payload))).await.is_err() {
                                    return;
                                }
                            }
                        }
                        Err(RecvError::Lagged(_)) => {
                            if let Ok(page) = bridge.query_logs_by_task(
                                &task_id,
                                &domain::LogQuery {
                                    after_id: Some(last_id),
                                    limit: Some(500),
                                    machine_code: if has_mc { machine_filter.clone() } else { String::new() },
                                    ..Default::default()
                                },
                            ).await {
                                for batch in page.items {
                                    if batch.id > last_id {
                                        last_id = batch.id;
                                    }
                                    if let Ok(payload) = serde_json::to_string(&batch) {
                                        if tx.send(Ok(Event::default().event("batch").data(payload))).await.is_err() {
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
                _ = status_tick.tick() => {
                    if tx.is_closed() {
                        return;
                    }
                    if let Ok(t) = bridge.get_task(&task_id).await {
                        if domain::is_terminal_task_status(&t.status) {
                            // 终态前做最后一次追平，防止尾批日志竞态漏推
                            if let Ok(page) = bridge.query_logs_by_task(
                                &task_id,
                                &domain::LogQuery {
                                    after_id: Some(last_id),
                                    limit: Some(500),
                                    machine_code: if has_mc { machine_filter.clone() } else { String::new() },
                                    ..Default::default()
                                },
                            ).await {
                                for batch in page.items {
                                    if batch.id > last_id {
                                        last_id = batch.id;
                                    }
                                    if let Ok(payload) = serde_json::to_string(&batch) {
                                        let _ = tx.send(Ok(Event::default().event("batch").data(payload))).await;
                                    }
                                }
                            }
                            let _ = tx
                                .send(Ok(Event::default()
                                    .event("done")
                                    .data(json!({ "status": t.status, "last_id": last_id }).to_string())))
                                .await;
                            return;
                        }
                    }
                }
            }
        }
    });

    let sse = Sse::new(ReceiverStream::new(rx)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("ping"),
    );
    let mut resp = sse.into_response();
    resp.headers_mut()
        .insert("x-accel-buffering", header::HeaderValue::from_static("no"));
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-cache"),
    );
    resp
}

async fn download_task_logs(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    Query(q): Query<TaskLogsDownloadQuery>,
) -> Response<Body> {
    let Ok(bridge) = state.bridge().cloned() else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "BridgeService 未初始化").into_response();
    };
    let mc = q.machine_code.trim().to_string();
    let has_mc = !mc.is_empty() && mc != "__all__";
    let scope_label = if has_mc {
        mc.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>()
    } else {
        "all".to_string()
    };
    let safe_task_id: String = task_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, Infallible>>(32);
    let task_id_bg = task_id.clone();
    tokio::spawn(async move {
        let mut cursor: i64 = 0;
        let mut at_line_start = true;
        loop {
            let Ok(page) = bridge
                .query_logs_by_task(
                    &task_id_bg,
                    &domain::LogQuery {
                        after_id: Some(cursor),
                        limit: Some(200),
                        machine_code: if has_mc { mc.clone() } else { String::new() },
                        ..Default::default()
                    },
                )
                .await
            else {
                break;
            };
            if page.items.is_empty() {
                break;
            }
            let count = page.items.len();
            let mut buf = String::with_capacity(64 * 1024);
            for batch in page.items {
                if batch.id > cursor {
                    cursor = batch.id;
                }
                for item in batch.items {
                    if item.content.is_empty() {
                        continue;
                    }
                    if at_line_start {
                        buf.push('[');
                        buf.push_str(&batch.machine_code);
                        buf.push_str("][");
                        buf.push_str(&item.stream);
                        buf.push_str("] ");
                    }
                    at_line_start = item.content.ends_with('\n');
                    buf.push_str(&item.content);
                }
            }
            if !buf.is_empty() && tx.send(Ok(Bytes::from(buf))).await.is_err() {
                return;
            }
            if count < 200 {
                break;
            }
        }
    });

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(
            header::CONTENT_DISPOSITION,
            format!(r#"attachment; filename="{safe_task_id}-{scope_label}.log""#),
        )
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(ReceiverStream::new(rx)))
        .unwrap()
}

#[utoipa::path(
    get,
    path = "/api/v1/tasks/{task_id}/shards",
    operation_id = "list-task-shards",
    summary = "查询任务已上传的全部产物分片清单（管理端/聚合后读视图）",
    tag = "Tasks",
    params(
        ("task_id" = String, Path, description = "任务 ID"),
        TaskShardsQuery
    ),
    responses((status = 200, body = TaskShardsResponse))
)]
async fn list_task_shards(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    Query(q): Query<TaskShardsQuery>,
) -> ApiResult<Json<TaskShardsResponse>> {
    let items = state
        .bridge()?
        .list_shards_by_task(&task_id, &q.kind)
        .await
        .map_err(|e| ApiError::internal(format!("查询任务分片失败: {e}")))?;
    Ok(Json(TaskShardsResponse { items }))
}

async fn download_task_shard(
    State(state): State<AppState>,
    Path((task_id, shard_id)): Path<(String, String)>,
) -> Response<Body> {
    let Ok(bridge) = state.bridge() else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "BridgeService 未初始化").into_response();
    };
    match bridge.get_shard_by_task(&task_id, &shard_id).await {
        Ok((meta, payload)) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(
                header::CONTENT_DISPOSITION,
                format!(r#"attachment; filename="{}""#, meta.shard_name),
            )
            .body(Body::from(payload))
            .unwrap(),
        Err(ServiceError::NotFound(_)) => (StatusCode::NOT_FOUND, "分片不存在").into_response(),
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
    }
}

pub fn openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_tasks, create_task))
        .routes(routes!(get_task, delete_task))
        .routes(routes!(cancel_task))
        .routes(routes!(retry_task_cases))
        .routes(routes!(list_task_cases))
        .routes(routes!(list_task_allocations))
        .routes(routes!(list_task_logs))
        .routes(routes!(list_task_shards))
}

pub fn raw_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/tasks/{task_id}/shards/{shard_id}/download",
            get(download_task_shard),
        )
        .route("/api/v1/tasks/{task_id}/logs/stream", get(stream_task_logs))
        .route(
            "/api/v1/tasks/{task_id}/logs/download",
            get(download_task_logs),
        )
}
