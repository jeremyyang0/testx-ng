use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::header::{self, AUTHORIZATION};
use axum::http::{HeaderMap, Response, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::domain;
use crate::httpapi::{
    default_lease_600, default_true, ApiError, ApiJson, ApiResult, AppState, OptJson,
};
use crate::serde_helpers::{deserialize_null_default, is_zero_i32};
use crate::service::{
    BatchReleaseOutput, CaseBatchOutput, CaseRegisterOutput, FinishInput, RunAck, ServiceError,
    StatusUpdateInput,
};

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct OpenStatusRequest {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub status: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub phase: String,
    #[serde(default)]
    pub progress: Option<i32>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub summary: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub result_url: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct OpenFinishRequest {
    pub status: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub result: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub summary: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub error_message: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub result_url: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct OpenCaseRegisterItem {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub case_id: String,
    pub case_key: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub display_name: String,
    #[serde(default)]
    pub estimated_duration_secs: Option<f64>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct OpenCaseRegisterRequest {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub chunk_index: i32,
    #[serde(default = "default_true")]
    pub is_final: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub cases: Vec<OpenCaseRegisterItem>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct OpenBatchClaimRequest {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub max_batch_size: i32,
    #[serde(default = "default_lease_600")]
    pub lease_seconds: i32,
}

impl Default for OpenBatchClaimRequest {
    fn default() -> Self {
        Self {
            max_batch_size: 0,
            lease_seconds: 600,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct OpenBatchHeartbeatRequest {
    #[serde(default = "default_lease_600")]
    pub extend_seconds: i32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub active_case_stall_seconds: i32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub between_cases_stall_seconds: i32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub batch_hard_limit_seconds: i32,
}

impl Default for OpenBatchHeartbeatRequest {
    fn default() -> Self {
        Self {
            extend_seconds: 600,
            active_case_stall_seconds: 0,
            between_cases_stall_seconds: 0,
            batch_hard_limit_seconds: 0,
        }
    }
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct OpenBatchSettleRequest {
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub error_type: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub error_message: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub killed_by_watchdog: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub timed_out: bool,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct OpenBatchReleaseRequest {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub reason: String,
    #[serde(default)]
    pub only_unfinished: Option<bool>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct OpenCaseItem {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub case_id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub case_key: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub nodeid: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub display_name: String,
    pub status: String,
    #[serde(default)]
    pub execution_time: Option<f64>,
    #[serde(default)]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub error_message: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub error_type: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub stack_trace: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub output: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub machine_code: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct OpenCaseBatchRequest {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub batch_id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub cases: Vec<OpenCaseItem>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct OpenShardListQuery {
    #[serde(default)]
    pub kind: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct OpenShardListResponse {
    pub task_id: String,
    pub items: Vec<domain::ShardMeta>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct OpenCoordinatorReportRequest {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub ready: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub endpoint_url: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub metadata: BTreeMap<String, Value>,
    #[serde(default = "default_true")]
    pub accept_more_workers: bool,
    #[serde(default)]
    pub remaining_work: Option<i32>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct OpenCoordinatorResponse {
    pub task_id: String,
    pub ready: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub endpoint_url: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub metadata: BTreeMap<String, Value>,
    pub accept_more_workers: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_work: Option<i32>,
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub retry_after_ms: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct OpenWorkerStatusRequest {
    pub status: String,
    #[serde(default)]
    pub reason: String,
}

async fn verify_run_token(
    state: &AppState,
    headers: &HeaderMap,
    task_id: &str,
) -> ApiResult<domain::RunToken> {
    let auth = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    state
        .tokens()?
        .verify(auth, task_id)
        .await
        .map_err(|e| match e {
            ServiceError::TokenRevoked => {
                ApiError::conflict("run_token 已被吊销，请停止上报并退出")
            }
            ServiceError::Internal(m) => {
                ApiError::service_unavailable(format!("令牌校验服务暂时不可用: {m}"))
            }
            _ => ApiError::unauthorized("run_token 无效或已过期"),
        })
}

fn map_open_run_error(err: ServiceError) -> ApiError {
    match err {
        ServiceError::NotFound(_) => ApiError::not_found("任务、批次、分片或租约不存在"),
        ServiceError::ForbiddenRole | ServiceError::CapabilityDisabled => {
            ApiError::forbidden(err.to_string())
        }
        ServiceError::TaskAlreadyClosed => ApiError::conflict(err.to_string()),
        ServiceError::Internal(m) => ApiError::internal(m),
        other => ApiError::bad_request(other.to_string()),
    }
}

#[utoipa::path(
    patch,
    path = "/api/v1/open/runs/{task_id}/status",
    operation_id = "open-update-run-status",
    summary = "[Open v1.1 / Core] 更新运行状态、进度、摘要或外部报告链接",
    tag = "OpenRunV1",
    security(("runTokenAuth" = [])),
    params(("task_id" = String, Path, description = "任务 ID")),
    request_body = OpenStatusRequest,
    responses((status = 200, body = RunAck))
)]
async fn open_update_run_status(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<OpenStatusRequest>,
) -> ApiResult<Json<RunAck>> {
    let tok = verify_run_token(&state, &headers, &task_id).await?;
    let ack = state
        .open_runs()?
        .update_status(
            &tok,
            StatusUpdateInput {
                status: body.status,
                phase: body.phase,
                progress: body.progress,
                summary: body.summary,
                result_url: body.result_url,
            },
        )
        .await
        .map_err(map_open_run_error)?;
    Ok(Json(ack))
}

#[utoipa::path(
    post,
    path = "/api/v1/open/runs/{task_id}/finish",
    operation_id = "open-finish-run",
    summary = "[Open v1.1 / Core] 主动声明任务终态与摘要",
    tag = "OpenRunV1",
    security(("runTokenAuth" = [])),
    params(("task_id" = String, Path, description = "任务 ID")),
    request_body = OpenFinishRequest,
    responses((status = 200, body = RunAck))
)]
async fn open_finish_run(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<OpenFinishRequest>,
) -> ApiResult<Json<RunAck>> {
    let tok = verify_run_token(&state, &headers, &task_id).await?;
    let ack = state
        .open_runs()?
        .finish_run(
            &tok,
            FinishInput {
                status: body.status,
                result: body.result,
                summary: body.summary,
                error_message: body.error_message,
                result_url: body.result_url,
            },
        )
        .await
        .map_err(map_open_run_error)?;
    Ok(Json(ack))
}

#[utoipa::path(
    post,
    path = "/api/v1/open/runs/{task_id}/cases:register",
    operation_id = "open-register-cases",
    summary = "[Open v1.1 / CaseQueue] 收集阶段分片注册全量用例队列",
    tag = "OpenRunV1",
    security(("runTokenAuth" = [])),
    params(("task_id" = String, Path, description = "任务 ID")),
    request_body = OpenCaseRegisterRequest,
    responses((status = 200, body = CaseRegisterOutput))
)]
async fn open_register_cases(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<OpenCaseRegisterRequest>,
) -> ApiResult<Json<CaseRegisterOutput>> {
    let tok = verify_run_token(&state, &headers, &task_id).await?;
    let items: Vec<domain::CaseResult> = body
        .cases
        .into_iter()
        .map(|c| domain::CaseResult {
            case_id: c.case_id.trim().to_string(),
            case_key: c.case_key.trim().to_string(),
            display_name: c.display_name.trim().to_string(),
            estimated_duration_secs: c.estimated_duration_secs,
            status: "pending".to_string(),
            ..Default::default()
        })
        .collect();
    let res = state
        .open_runs()?
        .register_cases(&tok, items, body.is_final)
        .await
        .map_err(map_open_run_error)?;
    Ok(Json(res))
}

#[utoipa::path(
    post,
    path = "/api/v1/open/runs/{task_id}/batches:claim",
    operation_id = "open-claim-batch",
    summary = "[Open v1.1 / CaseQueue] 动态抢占认领下一批待执行用例",
    tag = "OpenRunV1",
    security(("runTokenAuth" = [])),
    params(("task_id" = String, Path, description = "任务 ID")),
    request_body = OpenBatchClaimRequest,
    responses((status = 200, body = domain::BatchClaimResult))
)]
async fn open_claim_batch(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    OptJson(body): OptJson<OpenBatchClaimRequest>,
) -> ApiResult<Json<domain::BatchClaimResult>> {
    let tok = verify_run_token(&state, &headers, &task_id).await?;
    let res = state
        .open_runs()?
        .claim_batch(&tok, body.max_batch_size, body.lease_seconds)
        .await
        .map_err(map_open_run_error)?;
    Ok(Json(res))
}

#[utoipa::path(
    post,
    path = "/api/v1/open/runs/{task_id}/batches/{batch_id}/heartbeat",
    operation_id = "open-heartbeat-batch",
    summary = "[Open v1.2 / CaseQueue] 长耗时批次租约续期与三层无进展看门狗检测",
    tag = "OpenRunV1",
    security(("runTokenAuth" = [])),
    params(
        ("task_id" = String, Path, description = "任务 ID"),
        ("batch_id" = String, Path, description = "批次 ID")
    ),
    request_body = OpenBatchHeartbeatRequest,
    responses((status = 200, body = domain::BatchHeartbeatResult))
)]
async fn open_heartbeat_batch(
    State(state): State<AppState>,
    Path((task_id, batch_id)): Path<(String, String)>,
    headers: HeaderMap,
    OptJson(body): OptJson<OpenBatchHeartbeatRequest>,
) -> ApiResult<Json<domain::BatchHeartbeatResult>> {
    let tok = verify_run_token(&state, &headers, &task_id).await?;
    let limits = domain::BatchWatchdogLimits {
        active_case_stall: Duration::from_secs(body.active_case_stall_seconds.max(0) as u64),
        between_cases_stall: Duration::from_secs(body.between_cases_stall_seconds.max(0) as u64),
        batch_hard_limit: Duration::from_secs(body.batch_hard_limit_seconds.max(0) as u64),
    };
    let res = state
        .open_runs()?
        .heartbeat_batch(&tok, &batch_id, body.extend_seconds, limits)
        .await
        .map_err(map_open_run_error)?;
    Ok(Json(res))
}

#[utoipa::path(
    post,
    path = "/api/v1/open/runs/{task_id}/batches/{batch_id}/settle",
    operation_id = "open-settle-batch",
    summary = "[Open v1.2 / CaseQueue] 批次退出/崩溃/看门狗强杀后精准定责与未跑用例无损续跑",
    tag = "OpenRunV1",
    security(("runTokenAuth" = [])),
    params(
        ("task_id" = String, Path, description = "任务 ID"),
        ("batch_id" = String, Path, description = "批次 ID")
    ),
    request_body = OpenBatchSettleRequest,
    responses((status = 200, body = domain::BatchSettleResult))
)]
async fn open_settle_batch(
    State(state): State<AppState>,
    Path((task_id, batch_id)): Path<(String, String)>,
    headers: HeaderMap,
    OptJson(body): OptJson<OpenBatchSettleRequest>,
) -> ApiResult<Json<domain::BatchSettleResult>> {
    let tok = verify_run_token(&state, &headers, &task_id).await?;
    let res = state
        .open_runs()?
        .settle_batch(
            &tok,
            &batch_id,
            domain::BatchSettleInput {
                exit_code: body.exit_code,
                error_type: body.error_type,
                error_message: body.error_message,
                killed_by_watchdog: body.killed_by_watchdog,
                timed_out: body.timed_out,
            },
        )
        .await
        .map_err(map_open_run_error)?;
    Ok(Json(res))
}

#[utoipa::path(
    post,
    path = "/api/v1/open/runs/{task_id}/batches/{batch_id}/release",
    operation_id = "open-release-batch",
    summary = "[Open v1.1 / CaseQueue] 主动归还当前批次内未终态用例",
    tag = "OpenRunV1",
    security(("runTokenAuth" = [])),
    params(
        ("task_id" = String, Path, description = "任务 ID"),
        ("batch_id" = String, Path, description = "批次 ID")
    ),
    request_body = OpenBatchReleaseRequest,
    responses((status = 200, body = BatchReleaseOutput))
)]
async fn open_release_batch(
    State(state): State<AppState>,
    Path((task_id, batch_id)): Path<(String, String)>,
    headers: HeaderMap,
    OptJson(body): OptJson<OpenBatchReleaseRequest>,
) -> ApiResult<Json<BatchReleaseOutput>> {
    let tok = verify_run_token(&state, &headers, &task_id).await?;
    let only_unfinished = body.only_unfinished.unwrap_or(true);
    let res = state
        .open_runs()?
        .release_batch(&tok, &batch_id, only_unfinished)
        .await
        .map_err(map_open_run_error)?;
    Ok(Json(res))
}

#[utoipa::path(
    post,
    path = "/api/v1/open/runs/{task_id}/cases:batch",
    operation_id = "open-batch-upsert-cases",
    summary = "[Open v1.1 / case_results] 批量上报用例执行明细（免客户端 sync_version）",
    tag = "OpenRunV1",
    security(("runTokenAuth" = [])),
    params(("task_id" = String, Path, description = "任务 ID")),
    request_body = OpenCaseBatchRequest,
    responses((status = 200, body = CaseBatchOutput))
)]
async fn open_batch_upsert_cases(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<OpenCaseBatchRequest>,
) -> ApiResult<Json<CaseBatchOutput>> {
    let tok = verify_run_token(&state, &headers, &task_id).await?;
    let mut items = Vec::with_capacity(body.cases.len());
    for c in body.cases {
        let mut case_key = c.case_key.trim().to_string();
        if case_key.is_empty() {
            case_key = c.nodeid.trim().to_string();
        }
        if case_key.is_empty() {
            return Err(ApiError::bad_request(
                "每条用例必须提供 case_key（或兼容字段 nodeid）",
            ));
        }
        items.push(domain::CaseResult {
            case_id: c.case_id.trim().to_string(),
            case_key,
            display_name: c.display_name.trim().to_string(),
            status: c.status,
            execution_time: c.execution_time,
            started_at: c.started_at,
            completed_at: c.completed_at,
            error_message: c.error_message,
            error_type: c.error_type,
            stack_trace: c.stack_trace,
            output: c.output,
            machine_code: c.machine_code.trim().to_string(),
            ..Default::default()
        });
    }
    let res = state
        .open_runs()?
        .batch_upsert_cases(&tok, body.batch_id.trim(), items)
        .await
        .map_err(map_open_run_error)?;
    Ok(Json(res))
}

#[utoipa::path(
    get,
    path = "/api/v1/open/runs/{task_id}/shards",
    operation_id = "open-list-shards",
    summary = "[Open v1.1 / shard_artifacts] 查询任务已上传的全部产物分片清单",
    tag = "OpenRunV1",
    security(("runTokenAuth" = [])),
    params(
        ("task_id" = String, Path, description = "任务 ID"),
        OpenShardListQuery
    ),
    responses((status = 200, body = OpenShardListResponse))
)]
async fn open_list_shards(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    Query(q): Query<OpenShardListQuery>,
) -> ApiResult<Json<OpenShardListResponse>> {
    let tok = verify_run_token(&state, &headers, &task_id).await?;
    let items = state
        .open_runs()?
        .list_shards(&tok, &q.kind)
        .await
        .map_err(map_open_run_error)?;
    Ok(Json(OpenShardListResponse { task_id, items }))
}

#[utoipa::path(
    post,
    path = "/api/v1/open/runs/{task_id}/coordinator",
    operation_id = "open-report-coordinator",
    summary = "[Open v1.1 / custom_coordinator] 自定义 Master 上报协调端点",
    tag = "OpenRunV1",
    security(("runTokenAuth" = [])),
    params(("task_id" = String, Path, description = "任务 ID")),
    request_body = OpenCoordinatorReportRequest,
    responses((status = 200, body = OpenCoordinatorResponse))
)]
async fn open_report_coordinator(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<OpenCoordinatorReportRequest>,
) -> ApiResult<Json<OpenCoordinatorResponse>> {
    let tok = verify_run_token(&state, &headers, &task_id).await?;
    let info = state
        .open_runs()?
        .report_coordinator(
            &tok,
            domain::CoordinatorInfo {
                ready: body.ready,
                endpoint_url: body.endpoint_url.trim().to_string(),
                metadata: body.metadata,
                accept_more_workers: body.accept_more_workers,
                remaining_work: body.remaining_work,
                updated_at: None,
            },
        )
        .await
        .map_err(map_open_run_error)?;
    Ok(Json(OpenCoordinatorResponse {
        task_id,
        ready: info.ready,
        endpoint_url: info.endpoint_url,
        metadata: info.metadata,
        accept_more_workers: info.accept_more_workers,
        remaining_work: info.remaining_work,
        retry_after_ms: 0,
        updated_at: info.updated_at,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/open/runs/{task_id}/coordinator",
    operation_id = "open-get-coordinator",
    summary = "[Open v1.1 / custom_coordinator] 自定义 Worker 轮询获取 Master 协调端点",
    tag = "OpenRunV1",
    security(("runTokenAuth" = [])),
    params(("task_id" = String, Path, description = "任务 ID")),
    responses((status = 200, body = OpenCoordinatorResponse))
)]
async fn open_get_coordinator(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Json<OpenCoordinatorResponse>> {
    let tok = verify_run_token(&state, &headers, &task_id).await?;
    let info = state
        .open_runs()?
        .get_coordinator(&tok)
        .await
        .map_err(map_open_run_error)?;
    Ok(Json(OpenCoordinatorResponse {
        task_id,
        ready: info.ready,
        endpoint_url: info.endpoint_url,
        metadata: info.metadata,
        accept_more_workers: info.accept_more_workers,
        remaining_work: info.remaining_work,
        retry_after_ms: if info.ready { 0 } else { 1000 },
        updated_at: info.updated_at,
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/open/runs/{task_id}/workers/{allocation_id}/status",
    operation_id = "open-report-worker-status",
    summary = "[Open v1.1 / custom_coordinator] 上报自定义分布式子节点状态",
    tag = "OpenRunV1",
    security(("runTokenAuth" = [])),
    params(
        ("task_id" = String, Path, description = "任务 ID"),
        ("allocation_id" = String, Path, description = "机器租约 ID")
    ),
    request_body = OpenWorkerStatusRequest,
    responses((status = 200, body = RunAck))
)]
async fn open_report_worker_status(
    State(state): State<AppState>,
    Path((task_id, allocation_id)): Path<(String, String)>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<OpenWorkerStatusRequest>,
) -> ApiResult<Json<RunAck>> {
    let tok = verify_run_token(&state, &headers, &task_id).await?;
    let ack = state
        .open_runs()?
        .report_worker_status(&tok, &allocation_id, &body.status, &body.reason)
        .await
        .map_err(map_open_run_error)?;
    Ok(Json(ack))
}

// --- 二进制分片上传与下载 ---

async fn upload_open_shard(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Response<Body> {
    let tok = match verify_run_token(&state, &headers, &task_id).await {
        Ok(t) => t,
        Err(e) => return e.into_response(),
    };

    let mut kind = String::new();
    let mut shard_name = String::new();
    let mut batch_id = String::new();
    let mut file_filename = String::new();
    let mut data: Option<Vec<u8>> = None;

    while let Ok(Some(field)) = multipart.next_field().await {
        let name = field.name().unwrap_or_default().to_string();
        match name.as_str() {
            "kind" => kind = field.text().await.unwrap_or_default().trim().to_string(),
            "shard_name" => shard_name = field.text().await.unwrap_or_default().trim().to_string(),
            "batch_id" => batch_id = field.text().await.unwrap_or_default().trim().to_string(),
            "file" => {
                if let Some(fname) = field.file_name() {
                    file_filename = fname.to_string();
                }
                match field.bytes().await {
                    Ok(bytes) => data = Some(bytes.to_vec()),
                    Err(_) => {
                        return (StatusCode::BAD_REQUEST, "读取上传流失败").into_response();
                    }
                }
            }
            _ => {}
        }
    }

    if kind.is_empty() {
        return (StatusCode::BAD_REQUEST, "缺少必填字段 kind").into_response();
    }
    let Some(payload) = data else {
        return (StatusCode::BAD_REQUEST, "缺少上传文件 file").into_response();
    };
    if shard_name.is_empty() {
        shard_name = file_filename;
    }

    let Ok(svc) = state.open_runs() else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "OpenRunService 未初始化").into_response();
    };
    match svc
        .save_shard(&tok, &kind, &shard_name, &batch_id, &payload)
        .await
    {
        Ok(meta) => (StatusCode::CREATED, Json(meta)).into_response(),
        Err(err) => map_open_run_error(err).into_response(),
    }
}

async fn download_open_shard(
    State(state): State<AppState>,
    Path((task_id, shard_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response<Body> {
    let tok = match verify_run_token(&state, &headers, &task_id).await {
        Ok(t) => t,
        Err(e) => return e.into_response(),
    };
    let Ok(svc) = state.open_runs() else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "OpenRunService 未初始化").into_response();
    };
    match svc.get_shard(&tok, &shard_id).await {
        Ok((meta, payload)) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(
                header::CONTENT_DISPOSITION,
                format!(r#"attachment; filename="{}""#, meta.shard_name),
            )
            .body(Body::from(payload))
            .unwrap(),
        Err(err) => map_open_run_error(err).into_response(),
    }
}

pub fn openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(open_update_run_status))
        .routes(routes!(open_finish_run))
        .routes(routes!(open_register_cases))
        .routes(routes!(open_claim_batch))
        .routes(routes!(open_heartbeat_batch))
        .routes(routes!(open_settle_batch))
        .routes(routes!(open_release_batch))
        .routes(routes!(open_batch_upsert_cases))
        .routes(routes!(open_list_shards))
        .routes(routes!(open_report_coordinator, open_get_coordinator))
        .routes(routes!(open_report_worker_status))
}

pub fn raw_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/open/runs/{task_id}/shards",
            post(upload_open_shard),
        )
        .route(
            "/api/v1/open/runs/{task_id}/shards/{shard_id}/download",
            get(download_open_shard),
        )
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024 * 1024))
}
