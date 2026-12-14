use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, Response, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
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
    pub project_id: String,
    #[serde(default = "default_one_i32")]
    pub parallelism: i32,
    #[serde(default)]
    pub preferred_machine_code: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub target_os_types: Vec<String>,
    #[serde(default)]
    pub branch: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub params: BTreeMap<String, Value>,
    #[serde(default)]
    pub extra_cli_args: String,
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
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TaskListResponse {
    pub items: Vec<domain::Task>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TaskCasesResponse {
    pub items: Vec<domain::CaseResult>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TaskAllocationsResponse {
    pub items: Vec<domain::Allocation>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TaskLogsResponse {
    pub items: Vec<domain::LogBatch>,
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
    summary = "查询测试执行任务列表",
    tag = "Tasks",
    responses((status = 200, body = TaskListResponse))
)]
async fn list_tasks(State(state): State<AppState>) -> ApiResult<Json<TaskListResponse>> {
    let items = state
        .bridge()?
        .list_tasks()
        .await
        .map_err(|e| ApiError::internal(format!("查询任务列表失败: {e}")))?;
    Ok(Json(TaskListResponse { items }))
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
    summary = "通用选中用例/失败用例重跑（需框架启用 case_retry 能力）",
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
    summary = "查询任务的用例执行明细列表",
    tag = "Tasks",
    params(("task_id" = String, Path, description = "任务 ID")),
    responses((status = 200, body = TaskCasesResponse))
)]
async fn list_task_cases(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
) -> ApiResult<Json<TaskCasesResponse>> {
    let items = state
        .bridge()?
        .list_cases_by_task(&task_id)
        .await
        .map_err(|e| ApiError::internal(format!("查询用例列表失败: {e}")))?;
    Ok(Json(TaskCasesResponse { items }))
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
    summary = "查询任务按机器上报的执行日志批次",
    tag = "Tasks",
    params(("task_id" = String, Path, description = "任务 ID")),
    responses((status = 200, body = TaskLogsResponse))
)]
async fn list_task_logs(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
) -> ApiResult<Json<TaskLogsResponse>> {
    let items = state
        .bridge()?
        .list_logs_by_task(&task_id)
        .await
        .map_err(|e| ApiError::internal(format!("查询任务日志失败: {e}")))?;
    Ok(Json(TaskLogsResponse { items }))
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
    Router::new().route(
        "/api/v1/tasks/{task_id}/shards/{shard_id}/download",
        get(download_task_shard),
    )
}
