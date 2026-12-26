use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::command::JsonMap;
use crate::domain;
use crate::httpapi::commands::web_command_context;
use crate::httpapi::{struct_to_payload, ApiError, ApiJson, ApiResult, AppState, CurrentUser};
use crate::serde_helpers::deserialize_null_default;
use crate::service::{query_project_branches, GitBranchQueryResult};

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct ProjectPayload {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub repository: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub project_types: Vec<String>,
    pub framework_name: String,
    #[serde(default)]
    pub support_distributed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub require_failure_handling: Option<bool>,
    #[serde(default)]
    pub automation_coverage: f64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub execution_spec_override: domain::ExecutionSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_codes: Option<Vec<String>>,
    #[serde(default)]
    pub git_credential_id: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ProjectListResponse {
    pub items: Vec<domain::Project>,
}

#[derive(Debug, Deserialize)]
pub struct ProjectBranchesQuery {
    #[serde(default)]
    pub refresh: bool,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects",
    operation_id = "create-project",
    summary = "创建项目并绑定测试框架（支持项目级执行配方覆写、机器池与 Git 凭据绑定）",
    tag = "Projects",
    request_body = ProjectPayload,
    responses((status = 201, body = domain::Project))
)]
async fn create_project(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    ApiJson(body): ApiJson<ProjectPayload>,
) -> ApiResult<(StatusCode, Json<domain::Project>)> {
    let res = state
        .commands()?
        .run(
            "project.create",
            &struct_to_payload(&body, &[]),
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let proj: domain::Project = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok((StatusCode::CREATED, Json(proj)))
}

#[utoipa::path(
    put,
    path = "/api/v1/projects/{id}",
    operation_id = "update-project",
    summary = "更新项目配置、Git 凭据与执行配方覆写（未传 machine_codes 时保留机器配置侧已绑定的机器池）",
    tag = "Projects",
    params(("id" = String, Path, description = "项目 ID")),
    request_body = ProjectPayload,
    responses((status = 200, body = domain::Project))
)]
async fn update_project(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<ProjectPayload>,
) -> ApiResult<Json<domain::Project>> {
    let res = state
        .commands()?
        .run(
            "project.update",
            &struct_to_payload(&body, &[("project_id", json!(id))]),
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let proj: domain::Project = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(proj))
}

#[utoipa::path(
    delete,
    path = "/api/v1/projects/{id}",
    operation_id = "delete-project",
    summary = "删除项目",
    tag = "Projects",
    params(("id" = String, Path, description = "项目 ID")),
    responses((status = 204))
)]
async fn delete_project(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let mut payload = JsonMap::new();
    payload.insert("project_id".into(), json!(id));
    let _ = state
        .commands()?
        .run(
            "project.delete",
            &payload,
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/api/v1/projects",
    operation_id = "list-projects",
    summary = "查询项目列表",
    tag = "Projects",
    responses((status = 200, body = ProjectListResponse))
)]
async fn list_projects(State(state): State<AppState>) -> ApiResult<Json<ProjectListResponse>> {
    let items = state
        .bridge()?
        .list_projects()
        .await
        .map_err(|e| ApiError::internal(format!("查询项目失败: {e}")))?;
    Ok(Json(ProjectListResponse { items }))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{id}",
    operation_id = "get-project",
    summary = "查询单个项目详情",
    tag = "Projects",
    params(("id" = String, Path, description = "项目 ID")),
    responses((status = 200, body = domain::Project))
)]
async fn get_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<domain::Project>> {
    let proj = state
        .bridge()?
        .get_project(&id)
        .await
        .map_err(|e| ApiError::from_service_error(e, "项目不存在"))?;
    Ok(Json(proj))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{id}/branches",
    operation_id = "list-project-branches",
    summary = "查询项目关联 Git 仓库的可选远端分支列表（默认分支置顶，支持 60s 缓存与强制刷新）",
    tag = "Projects",
    params(
        ("id" = String, Path, description = "项目 ID"),
        ("refresh" = Option<bool>, Query, description = "是否绕过短期缓存实时查询远端分支")
    ),
    responses((status = 200, body = GitBranchQueryResult))
)]
async fn list_project_branches(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<ProjectBranchesQuery>,
) -> ApiResult<Json<GitBranchQueryResult>> {
    let proj = state
        .bridge()?
        .get_project(&id)
        .await
        .map_err(|e| ApiError::from_service_error(e, "项目不存在"))?;
    let creds = state.credentials.as_deref();
    let res = query_project_branches(&proj, creds, query.refresh)
        .await
        .map_err(|e| ApiError::from_service_error(e, "项目不存在"))?;
    Ok(Json(res))
}

pub fn openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_projects, create_project))
        .routes(routes!(get_project, update_project, delete_project))
        .routes(routes!(list_project_branches))
}
