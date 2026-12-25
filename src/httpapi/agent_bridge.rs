use axum::extract::{Path, State};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::domain;
use crate::httpapi::{ApiError, ApiJson, ApiResult, AppState, SimpleAck};
use crate::serde_helpers::deserialize_null_default;
use crate::service::LifecycleInput;

#[derive(Debug, Deserialize, ToSchema)]
pub struct ExecutionLifecycleRequest {
    pub task_id: String,
    pub machine_code: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub agent_instance_id: String,
    pub phase: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub stage: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub batches_completed: i32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub cancelled: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub timed_out: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub error_message: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub git_commit: String,
    #[serde(default)]
    pub timestamp: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct LogBatchRequest {
    pub task_id: String,
    pub execution_id: String,
    pub machine_code: String,
    pub session_id: String,
    pub items: Vec<domain::LogItem>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LogBatchResponse {
    pub ack_sequence: i64,
}

#[utoipa::path(
    post,
    path = "/api/v1/agent/executions/{execution_id}/lifecycle",
    operation_id = "report-execution-lifecycle",
    summary = "PZAgent 回报单机进程生命周期（含 batch_worker 统计与退出码兜底收敛）",
    tag = "AgentBridge",
    params(("execution_id" = String, Path, description = "执行租约 ID")),
    request_body = ExecutionLifecycleRequest,
    responses((status = 200, body = SimpleAck))
)]
async fn report_execution_lifecycle(
    State(state): State<AppState>,
    Path(execution_id): Path<String>,
    ApiJson(body): ApiJson<ExecutionLifecycleRequest>,
) -> ApiResult<Json<SimpleAck>> {
    state
        .bridge()?
        .handle_execution_lifecycle(LifecycleInput {
            execution_id,
            task_id: body.task_id,
            machine_code: body.machine_code,
            phase: body.phase,
            stage: body.stage,
            exit_code: body.exit_code,
            batches_completed: body.batches_completed,
            cancelled: body.cancelled,
            timed_out: body.timed_out,
            error_message: body.error_message,
            git_commit: body.git_commit,
        })
        .await
        .map_err(|e| ApiError::from_service_error(e, "任务不存在"))?;
    Ok(Json(SimpleAck {
        ok: true,
        message: String::new(),
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/agent/logs/batch",
    operation_id = "upload-execution-logs-batch",
    summary = "PZAgent 批量直传执行日志（返回 ack_sequence 驱动本地 WAL 清理）",
    tag = "AgentBridge",
    request_body = LogBatchRequest,
    responses((status = 200, body = LogBatchResponse))
)]
async fn upload_execution_logs_batch(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<LogBatchRequest>,
) -> ApiResult<Json<LogBatchResponse>> {
    let ack = state
        .bridge()?
        .append_log_batch(domain::LogBatch {
            task_id: body.task_id,
            execution_id: body.execution_id,
            machine_code: body.machine_code,
            session_id: body.session_id,
            items: body.items,
            ..Default::default()
        })
        .await
        .map_err(|e| ApiError::internal(format!("日志落盘失败: {e}")))?;
    Ok(Json(LogBatchResponse { ack_sequence: ack }))
}

pub fn openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(report_execution_lifecycle))
        .routes(routes!(upload_execution_logs_batch))
}
