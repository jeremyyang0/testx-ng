use axum::extract::{Path, Query, State};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::domain;
use crate::httpapi::commands::web_command_context;
use crate::httpapi::{
    default_days_14, struct_to_payload, ApiError, ApiJson, ApiResult, AppState, CurrentUser,
};
use crate::service::{SemanticMetaResponse, SemanticQueryRequest, SemanticQueryResponse};

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct FailureAnalysisPutRequest {
    pub status: String,
    pub category: String,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub root_cause: String,
    #[serde(default)]
    pub resolution: String,
    #[serde(default)]
    pub issue_url: String,
    #[serde(default)]
    pub updated_by: String,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct FailureTriageListQuery {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub project_id: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct FailureTriageListResponse {
    pub items: Vec<domain::FailureTriageItem>,
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct AnalyticsOverviewQuery {
    #[serde(default = "default_days_14")]
    pub days: i32,
    #[serde(default)]
    pub project_id: String,
}

#[utoipa::path(
    get,
    path = "/api/v1/tasks/{task_id}/failure-analysis",
    operation_id = "get-task-failure-analysis",
    summary = "查询任务失败归因与处理记录",
    tag = "FailureAnalysis",
    params(("task_id" = String, Path, description = "任务 ID")),
    responses((status = 200, body = domain::FailureAnalysis))
)]
async fn get_task_failure_analysis(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
) -> ApiResult<Json<domain::FailureAnalysis>> {
    let fa = state
        .analytics()?
        .get_failure_analysis(&task_id)
        .await
        .map_err(|e| ApiError::from_service_error(e, "任务不存在"))?;
    Ok(Json(fa))
}

#[utoipa::path(
    put,
    path = "/api/v1/tasks/{task_id}/failure-analysis",
    operation_id = "upsert-task-failure-analysis",
    summary = "保存或更新任务失败归因、责任人、根因与缺陷链接",
    tag = "FailureAnalysis",
    params(("task_id" = String, Path, description = "任务 ID")),
    request_body = FailureAnalysisPutRequest,
    responses((status = 200, body = domain::FailureAnalysis))
)]
async fn upsert_task_failure_analysis(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(task_id): Path<String>,
    ApiJson(body): ApiJson<FailureAnalysisPutRequest>,
) -> ApiResult<Json<domain::FailureAnalysis>> {
    let res = state
        .commands()?
        .run(
            "execution.failure_handle",
            &struct_to_payload(&body, &[("task_id", json!(task_id))]),
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let fa: domain::FailureAnalysis = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(fa))
}

#[utoipa::path(
    get,
    path = "/api/v1/failure-analyses",
    operation_id = "list-failure-analyses",
    summary = "查询待处理及历史失败任务清单",
    tag = "FailureAnalysis",
    params(FailureTriageListQuery),
    responses((status = 200, body = FailureTriageListResponse))
)]
async fn list_failure_analyses(
    State(state): State<AppState>,
    Query(q): Query<FailureTriageListQuery>,
) -> ApiResult<Json<FailureTriageListResponse>> {
    let items = state
        .analytics()?
        .list_failure_triage_items(&q.status, &q.project_id)
        .await
        .map_err(|e| ApiError::internal(format!("查询失败任务列表失败: {e}")))?;
    Ok(Json(FailureTriageListResponse { items }))
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct WorkbenchTimelineQuery {
    /// 时间窗口：`6h` | `today`（默认） | `24h` | `7d`
    #[serde(default)]
    pub window: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub machine_code: String,
    /// 条目类型筛选：`all`（默认）| `task` | `scheduled`
    #[serde(default)]
    pub kind: String,
}

#[utoipa::path(
    get,
    path = "/api/v1/analytics/timeline",
    operation_id = "get-workbench-timeline",
    summary = "查询工作台甘特图时间轴（按时间顺序聚合最近执行的测试任务与定时任务计划）",
    tag = "Analytics",
    params(WorkbenchTimelineQuery),
    responses((status = 200, body = domain::WorkbenchTimelineResponse))
)]
async fn get_workbench_timeline(
    State(state): State<AppState>,
    Query(q): Query<WorkbenchTimelineQuery>,
) -> ApiResult<Json<domain::WorkbenchTimelineResponse>> {
    let data = state
        .analytics()?
        .timeline(&q.window, &q.project_id, &q.machine_code, &q.kind)
        .await
        .map_err(|e| ApiError::internal(format!("计算工作台时间轴失败: {e}")))?;
    Ok(Json(data))
}

#[utoipa::path(
    get,
    path = "/api/v1/analytics/overview",
    operation_id = "get-analytics-overview",
    summary = "查询通过率趋势、待处理失败数、框架分布及不稳定用例榜单",
    tag = "Analytics",
    params(AnalyticsOverviewQuery),
    responses((status = 200, body = domain::AnalyticsOverview))
)]
async fn get_analytics_overview(
    State(state): State<AppState>,
    Query(q): Query<AnalyticsOverviewQuery>,
) -> ApiResult<Json<domain::AnalyticsOverview>> {
    let data = state
        .analytics()?
        .overview(q.days, &q.project_id)
        .await
        .map_err(|e| ApiError::internal(format!("计算质量度量趋势失败: {e}")))?;
    Ok(Json(data))
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct SemanticMetaQuery {
    #[serde(default)]
    pub dataset: String,
}

#[utoipa::path(
    get,
    path = "/api/v1/analytics/semantic/meta",
    operation_id = "get-semantic-analytics-meta",
    summary = "查询受控语义分析数据集、度量与维度元数据",
    tag = "Analytics",
    params(SemanticMetaQuery),
    responses((status = 200, body = SemanticMetaResponse))
)]
async fn get_semantic_analytics_meta(
    State(state): State<AppState>,
    Query(q): Query<SemanticMetaQuery>,
) -> ApiResult<Json<SemanticMetaResponse>> {
    let svc = state.semantic_analytics()?;
    let ds = q.dataset.trim();
    Ok(Json(svc.meta(if ds.is_empty() { None } else { Some(ds) })))
}

#[utoipa::path(
    post,
    path = "/api/v1/analytics/semantic/query",
    operation_id = "run-semantic-analytics-query",
    summary = "执行受控语义分析只读聚合查询",
    tag = "Analytics",
    request_body = SemanticQueryRequest,
    responses((status = 200, body = SemanticQueryResponse))
)]
async fn run_semantic_analytics_query(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<SemanticQueryRequest>,
) -> ApiResult<Json<SemanticQueryResponse>> {
    let res = state
        .semantic_analytics()?
        .query(body)
        .await
        .map_err(|e| ApiError::from_service_error(e, "数据集不存在"))?;
    Ok(Json(res))
}

pub fn openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(
            get_task_failure_analysis,
            upsert_task_failure_analysis
        ))
        .routes(routes!(list_failure_analyses))
        .routes(routes!(get_analytics_overview))
        .routes(routes!(get_workbench_timeline))
        .routes(routes!(get_semantic_analytics_meta))
        .routes(routes!(run_semantic_analytics_query))
}
