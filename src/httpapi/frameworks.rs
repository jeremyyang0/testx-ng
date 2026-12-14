use axum::extract::{Path, State};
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
use crate::httpapi::{
    default_true, struct_to_payload, ApiError, ApiJson, ApiResult, AppState, CurrentUser,
};
use crate::serde_helpers::deserialize_null_default;

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct CreateFrameworkRequest {
    pub name: String,
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_true")]
    pub is_active: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub capabilities: domain::FrameworkCapabilities,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub execution_spec: domain::ExecutionSpec,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub retry_config: domain::RetryConfig,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub params: Vec<domain::ParamSpec>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct UpdateFrameworkRequest {
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub capabilities: domain::FrameworkCapabilities,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub execution_spec: domain::ExecutionSpec,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub retry_config: domain::RetryConfig,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub params: Vec<domain::ParamSpec>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct FrameworkListResponse {
    pub items: Vec<domain::Framework>,
}

#[utoipa::path(
    post,
    path = "/api/v1/frameworks",
    operation_id = "create-framework",
    summary = "注册测试框架（含能力声明、分 OS 执行配方与参数 Schema）",
    tag = "Frameworks",
    request_body = CreateFrameworkRequest,
    responses((status = 201, body = domain::Framework))
)]
async fn create_framework(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    ApiJson(body): ApiJson<CreateFrameworkRequest>,
) -> ApiResult<(StatusCode, Json<domain::Framework>)> {
    let res = state
        .commands()?
        .run(
            "framework.create",
            &struct_to_payload(&body, &[]),
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let fw: domain::Framework = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok((StatusCode::CREATED, Json(fw)))
}

#[utoipa::path(
    get,
    path = "/api/v1/frameworks",
    operation_id = "list-frameworks",
    summary = "查询已注册的测试框架列表",
    tag = "Frameworks",
    responses((status = 200, body = FrameworkListResponse))
)]
async fn list_frameworks(
    State(state): State<AppState>,
) -> ApiResult<Json<FrameworkListResponse>> {
    let items = state
        .frameworks()?
        .list()
        .await
        .map_err(|e| ApiError::internal(format!("查询框架失败: {e}")))?;
    Ok(Json(FrameworkListResponse { items }))
}

#[utoipa::path(
    get,
    path = "/api/v1/frameworks/{name}",
    operation_id = "get-framework",
    summary = "查询单个测试框架详情",
    tag = "Frameworks",
    params(("name" = String, Path, description = "框架标识")),
    responses((status = 200, body = domain::Framework))
)]
async fn get_framework(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Json<domain::Framework>> {
    let fw = state
        .frameworks()?
        .get(&name)
        .await
        .map_err(|e| ApiError::from_service_error(e, "框架不存在"))?;
    Ok(Json(fw))
}

#[utoipa::path(
    put,
    path = "/api/v1/frameworks/{name}",
    operation_id = "update-framework",
    summary = "更新测试框架配置",
    tag = "Frameworks",
    params(("name" = String, Path, description = "框架标识")),
    request_body = UpdateFrameworkRequest,
    responses((status = 200, body = domain::Framework))
)]
async fn update_framework(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(name): Path<String>,
    ApiJson(body): ApiJson<UpdateFrameworkRequest>,
) -> ApiResult<Json<domain::Framework>> {
    let res = state
        .commands()?
        .run(
            "framework.update",
            &struct_to_payload(&body, &[("name", json!(name))]),
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let fw: domain::Framework = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(fw))
}

#[utoipa::path(
    delete,
    path = "/api/v1/frameworks/{name}",
    operation_id = "delete-framework",
    summary = "删除测试框架",
    tag = "Frameworks",
    params(("name" = String, Path, description = "框架标识")),
    responses((status = 204))
)]
async fn delete_framework(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(name): Path<String>,
) -> ApiResult<StatusCode> {
    let mut payload = JsonMap::new();
    payload.insert("name".into(), json!(name));
    let _ = state
        .commands()?
        .run(
            "framework.delete",
            &payload,
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/frameworks/{name}/params",
    operation_id = "create-framework-param",
    summary = "为测试框架新增参数定义",
    tag = "Frameworks",
    params(("name" = String, Path, description = "框架标识")),
    request_body = domain::ParamSpec,
    responses((status = 201, body = domain::Framework))
)]
async fn create_framework_param(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(name): Path<String>,
    ApiJson(body): ApiJson<domain::ParamSpec>,
) -> ApiResult<(StatusCode, Json<domain::Framework>)> {
    let mut payload = JsonMap::new();
    payload.insert("framework_name".into(), json!(name));
    payload.insert("param".into(), json!(body));
    let res = state
        .commands()?
        .run(
            "framework.param_create",
            &payload,
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let fw: domain::Framework = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok((StatusCode::CREATED, Json(fw)))
}

#[utoipa::path(
    put,
    path = "/api/v1/frameworks/{name}/params/{key}",
    operation_id = "update-framework-param",
    summary = "更新测试框架的指定参数定义",
    tag = "Frameworks",
    params(
        ("name" = String, Path, description = "框架标识"),
        ("key" = String, Path, description = "参数键")
    ),
    request_body = domain::ParamSpec,
    responses((status = 200, body = domain::Framework))
)]
async fn update_framework_param(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path((name, key)): Path<(String, String)>,
    ApiJson(body): ApiJson<domain::ParamSpec>,
) -> ApiResult<Json<domain::Framework>> {
    let mut payload = JsonMap::new();
    payload.insert("framework_name".into(), json!(name));
    payload.insert("key".into(), json!(key));
    payload.insert("param".into(), json!(body));
    let res = state
        .commands()?
        .run(
            "framework.param_update",
            &payload,
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let fw: domain::Framework = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(fw))
}

#[utoipa::path(
    delete,
    path = "/api/v1/frameworks/{name}/params/{key}",
    operation_id = "delete-framework-param",
    summary = "删除测试框架的指定参数定义",
    tag = "Frameworks",
    params(
        ("name" = String, Path, description = "框架标识"),
        ("key" = String, Path, description = "参数键")
    ),
    responses((status = 200, body = domain::Framework))
)]
async fn delete_framework_param(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path((name, key)): Path<(String, String)>,
) -> ApiResult<Json<domain::Framework>> {
    let mut payload = JsonMap::new();
    payload.insert("framework_name".into(), json!(name));
    payload.insert("key".into(), json!(key));
    let res = state
        .commands()?
        .run(
            "framework.param_delete",
            &payload,
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let fw: domain::Framework = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(fw))
}

pub fn openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_frameworks, create_framework))
        .routes(routes!(get_framework, update_framework, delete_framework))
        .routes(routes!(create_framework_param))
        .routes(routes!(update_framework_param, delete_framework_param))
}
