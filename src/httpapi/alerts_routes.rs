use axum::extract::{Path, Query, State};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::domain;
use crate::httpapi::{
    current_user_from_ext, current_user_id, default_limit_50, ApiError, ApiResult, AppState,
    CurrentUser, OptJson,
};

#[derive(Debug, Deserialize, IntoParams)]
pub struct AlertsListQuery {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub source: String,
    #[serde(default = "default_limit_50")]
    pub limit: i32,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AlertsListResponse {
    pub items: Vec<domain::SystemAlert>,
    pub open_count: usize,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AlertsUnreadCountResponse {
    pub open_count: usize,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct AlertResolveBatchRequest {
    #[serde(
        default,
        deserialize_with = "crate::serde_helpers::deserialize_null_default"
    )]
    pub ids: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AlertResolveBatchResponse {
    pub resolved: usize,
}

fn resolver_name(user: &Option<domain::User>) -> String {
    user.as_ref()
        .map(|u| u.username.clone())
        .unwrap_or_else(|| current_user_id(user))
}

#[utoipa::path(
    get,
    path = "/api/v1/alerts",
    operation_id = "list-system-alerts",
    summary = "查询站内系统告警列表",
    tag = "Alerts",
    params(AlertsListQuery),
    responses((status = 200, body = AlertsListResponse))
)]
async fn list_system_alerts(
    State(state): State<AppState>,
    Query(q): Query<AlertsListQuery>,
) -> ApiResult<Json<AlertsListResponse>> {
    let alerts = state.alerts()?;
    let limit = q.limit.clamp(1, 200) as usize;
    let items = alerts
        .list(&q.status, &q.source, limit)
        .await
        .map_err(|e| ApiError::internal(format!("查询系统告警失败: {e}")))?;
    let open_count = alerts.count_open().await.unwrap_or(0);
    Ok(Json(AlertsListResponse { items, open_count }))
}

#[utoipa::path(
    get,
    path = "/api/v1/alerts/unread-count",
    operation_id = "count-open-system-alerts",
    summary = "获取未处理系统告警数量",
    tag = "Alerts",
    responses((status = 200, body = AlertsUnreadCountResponse))
)]
async fn count_open_system_alerts(
    State(state): State<AppState>,
) -> ApiResult<Json<AlertsUnreadCountResponse>> {
    let open_count = state
        .alerts()?
        .count_open()
        .await
        .map_err(|e| ApiError::internal(format!("查询告警计数失败: {e}")))?;
    Ok(Json(AlertsUnreadCountResponse { open_count }))
}

#[utoipa::path(
    post,
    path = "/api/v1/alerts/{id}/resolve",
    operation_id = "resolve-system-alert",
    summary = "将单条系统告警标记为已处理",
    tag = "Alerts",
    params(("id" = String, Path, description = "告警 ID")),
    responses((status = 200, body = domain::SystemAlert))
)]
async fn resolve_system_alert(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(id): Path<String>,
) -> ApiResult<Json<domain::SystemAlert>> {
    let u = current_user_from_ext(cur);
    let a = state
        .alerts()?
        .resolve(&id, &resolver_name(&u))
        .await
        .map_err(|e| ApiError::from_service_error(e, "告警不存在"))?;
    Ok(Json(a))
}

#[utoipa::path(
    post,
    path = "/api/v1/alerts/resolve-batch",
    operation_id = "resolve-system-alerts-batch",
    summary = "批量或全部将未处理告警标记为已处理",
    tag = "Alerts",
    request_body = AlertResolveBatchRequest,
    responses((status = 200, body = AlertResolveBatchResponse))
)]
async fn resolve_system_alerts_batch(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    OptJson(body): OptJson<AlertResolveBatchRequest>,
) -> ApiResult<Json<AlertResolveBatchResponse>> {
    let u = current_user_from_ext(cur);
    let resolved = state
        .alerts()?
        .resolve_batch(&body.ids, &resolver_name(&u))
        .await
        .map_err(|e| ApiError::internal(format!("批量处理告警失败: {e}")))?;
    Ok(Json(AlertResolveBatchResponse { resolved }))
}

pub fn openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_system_alerts))
        .routes(routes!(count_open_system_alerts))
        .routes(routes!(resolve_system_alert))
        .routes(routes!(resolve_system_alerts_batch))
}
