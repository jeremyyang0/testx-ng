use axum::body::Body;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Path, Query, Request, State};
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE};
use axum::http::{Response, StatusCode};
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use tower_http::services::ServeDir;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::command::JsonMap;
use crate::domain;
use crate::httpapi::commands::web_command_context;
use crate::httpapi::tasks::TaskListResponse;
use crate::httpapi::{
    default_one_i32, default_timeout_3600, default_token_auth_type, default_true,
    default_webhook_channel, struct_to_payload, ApiError, ApiJson, ApiResult, AppState,
    CurrentUser, OptJson, SimpleAck,
};
use crate::serde_helpers::deserialize_null_default;
use crate::service::{ReportStorage, ReportUploadOptions, ServiceError};

// --- Git Credentials ---

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateGitCredentialRequest {
    pub name: String,
    #[serde(default)]
    pub host_pattern: String,
    #[serde(default = "default_token_auth_type")]
    pub auth_type: String,
    #[serde(default)]
    pub username: String,
    pub secret: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct GitCredentialListResponse {
    pub items: Vec<domain::GitCredential>,
}

#[utoipa::path(
    post,
    path = "/api/v1/git-credentials",
    operation_id = "create-git-credential",
    summary = "创建加密 Git 凭据（AES-256-GCM 落盘，永不回传明文）",
    tag = "Security",
    request_body = CreateGitCredentialRequest,
    responses((status = 201, body = domain::GitCredential))
)]
async fn create_git_credential(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<CreateGitCredentialRequest>,
) -> ApiResult<(StatusCode, Json<domain::GitCredential>)> {
    let cred = state
        .credentials()?
        .create(
            &body.name,
            &body.host_pattern,
            &body.auth_type,
            &body.username,
            &body.secret,
        )
        .await
        .map_err(|e| match e {
            ServiceError::Conflict(_) => ApiError::conflict("凭据名称已存在"),
            other => ApiError::from_service_error(other, ""),
        })?;
    Ok((StatusCode::CREATED, Json(cred)))
}

#[utoipa::path(
    get,
    path = "/api/v1/git-credentials",
    operation_id = "list-git-credentials",
    summary = "查询 Git 凭据列表（仅元信息）",
    tag = "Security",
    responses((status = 200, body = GitCredentialListResponse))
)]
async fn list_git_credentials(
    State(state): State<AppState>,
) -> ApiResult<Json<GitCredentialListResponse>> {
    let items = state
        .credentials()?
        .list()
        .await
        .map_err(|e| ApiError::internal(format!("查询凭据失败: {e}")))?;
    Ok(Json(GitCredentialListResponse { items }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/git-credentials/{id}",
    operation_id = "delete-git-credential",
    summary = "删除 Git 凭据",
    tag = "Security",
    params(("id" = String, Path, description = "凭据 ID")),
    responses((status = 204))
)]
async fn delete_git_credential(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    state
        .credentials()?
        .delete(&id)
        .await
        .map_err(|e| ApiError::from_service_error(e, "凭据不存在"))?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn credential_openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_git_credentials, create_git_credential))
        .routes(routes!(delete_git_credential))
}

// --- Webhooks ---

#[derive(Debug, Deserialize, ToSchema)]
pub struct WebhookPayload {
    pub name: String,
    #[serde(default = "default_webhook_channel")]
    pub channel: String,
    pub url: String,
    #[serde(default)]
    pub secret: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub events: Vec<String>,
    #[serde(default)]
    pub project_id: String,
    #[serde(default = "default_true")]
    pub is_active: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct WebhookListResponse {
    pub items: Vec<domain::NotificationWebhook>,
}

#[utoipa::path(
    post,
    path = "/api/v1/webhooks",
    operation_id = "create-webhook",
    summary = "创建任务终态通知 Webhook（支持通用 Webhook / 飞书 / 钉钉 / 企微）",
    tag = "Notifications",
    request_body = WebhookPayload,
    responses((status = 201, body = domain::NotificationWebhook))
)]
async fn create_webhook(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<WebhookPayload>,
) -> ApiResult<(StatusCode, Json<domain::NotificationWebhook>)> {
    let hook = state
        .notifier()?
        .create(domain::NotificationWebhook {
            name: body.name,
            channel: body.channel,
            url: body.url,
            secret: body.secret,
            events: body.events,
            project_id: body.project_id,
            is_active: body.is_active,
            ..Default::default()
        })
        .await
        .map_err(|e| ApiError::from_service_error(e, ""))?;
    Ok((StatusCode::CREATED, Json(hook)))
}

#[utoipa::path(
    put,
    path = "/api/v1/webhooks/{id}",
    operation_id = "update-webhook",
    summary = "更新通知 Webhook",
    tag = "Notifications",
    params(("id" = String, Path, description = "Webhook ID")),
    request_body = WebhookPayload,
    responses((status = 200, body = domain::NotificationWebhook))
)]
async fn update_webhook(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<WebhookPayload>,
) -> ApiResult<Json<domain::NotificationWebhook>> {
    let hook = state
        .notifier()?
        .update(domain::NotificationWebhook {
            id,
            name: body.name,
            channel: body.channel,
            url: body.url,
            secret: body.secret,
            events: body.events,
            project_id: body.project_id,
            is_active: body.is_active,
            ..Default::default()
        })
        .await
        .map_err(|e| ApiError::from_service_error(e, "通知配置不存在"))?;
    Ok(Json(hook))
}

#[utoipa::path(
    get,
    path = "/api/v1/webhooks",
    operation_id = "list-webhooks",
    summary = "查询通知 Webhook 列表",
    tag = "Notifications",
    responses((status = 200, body = WebhookListResponse))
)]
async fn list_webhooks(State(state): State<AppState>) -> ApiResult<Json<WebhookListResponse>> {
    let items = state
        .notifier()?
        .list()
        .await
        .map_err(|e| ApiError::internal(format!("查询通知列表失败: {e}")))?;
    Ok(Json(WebhookListResponse { items }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/webhooks/{id}",
    operation_id = "delete-webhook",
    summary = "删除通知 Webhook",
    tag = "Notifications",
    params(("id" = String, Path, description = "Webhook ID")),
    responses((status = 204))
)]
async fn delete_webhook(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    state
        .notifier()?
        .delete(&id)
        .await
        .map_err(|e| ApiError::from_service_error(e, "通知配置不存在"))?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/webhooks/{id}/test",
    operation_id = "test-webhook",
    summary = "发送一条测试通知验证连通性",
    tag = "Notifications",
    params(("id" = String, Path, description = "Webhook ID")),
    responses((status = 200, body = SimpleAck))
)]
async fn test_webhook(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<SimpleAck>> {
    state
        .notifier()?
        .send_test(&id)
        .await
        .map_err(|e| match e {
            ServiceError::NotFound(_) => ApiError::not_found("通知配置不存在"),
            ServiceError::Internal(m) => ApiError::internal(m),
            other => ApiError::bad_request(format!("发送测试通知失败: {other}")),
        })?;
    Ok(Json(SimpleAck {
        ok: true,
        message: "测试通知已发送".to_string(),
    }))
}

pub fn webhook_openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_webhooks, create_webhook))
        .routes(routes!(update_webhook, delete_webhook))
        .routes(routes!(test_webhook))
}

// --- Task Templates & Cron ---

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct TemplatePayload {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub project_id: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default = "default_one_i32")]
    pub parallelism: i32,
    #[serde(default)]
    pub preferred_machine_code: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub target_os_types: Vec<String>,
    #[serde(default)]
    pub require_screen: bool,
    #[serde(default = "default_timeout_3600")]
    pub timeout_seconds: i32,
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
    #[serde(default)]
    pub schedule_type: String,
    #[serde(default)]
    pub cron_expr: String,
    #[serde(default)]
    pub interval_minutes: i32,
    #[serde(default)]
    pub cron_enabled: bool,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct RunTemplateRequest {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TemplateListResponse {
    pub items: Vec<domain::TaskTemplate>,
}

#[utoipa::path(
    post,
    path = "/api/v1/templates",
    operation_id = "create-template",
    summary = "创建可复用执行模板（支持 5 段 Cron 定时调度）",
    tag = "Templates",
    request_body = TemplatePayload,
    responses((status = 201, body = domain::TaskTemplate))
)]
async fn create_template(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    ApiJson(body): ApiJson<TemplatePayload>,
) -> ApiResult<(StatusCode, Json<domain::TaskTemplate>)> {
    let ts = body.timeout_seconds;
    let res = state
        .commands()?
        .run(
            "template.create",
            &struct_to_payload(&body, &[("timeout_seconds", json!(ts))]),
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let tpl: domain::TaskTemplate = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok((StatusCode::CREATED, Json(tpl)))
}

#[utoipa::path(
    put,
    path = "/api/v1/templates/{id}",
    operation_id = "update-template",
    summary = "更新执行模板或启停 Cron 定时任务",
    tag = "Templates",
    params(("id" = String, Path, description = "模板 ID")),
    request_body = TemplatePayload,
    responses((status = 200, body = domain::TaskTemplate))
)]
async fn update_template(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<TemplatePayload>,
) -> ApiResult<Json<domain::TaskTemplate>> {
    let ts = body.timeout_seconds;
    let res = state
        .commands()?
        .run(
            "template.update",
            &struct_to_payload(
                &body,
                &[("template_id", json!(id)), ("timeout_seconds", json!(ts))],
            ),
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let tpl: domain::TaskTemplate = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(tpl))
}

#[utoipa::path(
    get,
    path = "/api/v1/templates",
    operation_id = "list-templates",
    summary = "查询执行模板列表",
    tag = "Templates",
    responses((status = 200, body = TemplateListResponse))
)]
async fn list_templates(State(state): State<AppState>) -> ApiResult<Json<TemplateListResponse>> {
    let items = state
        .templates()?
        .list()
        .await
        .map_err(|e| ApiError::internal(format!("查询模板列表失败: {e}")))?;
    Ok(Json(TemplateListResponse { items }))
}

#[utoipa::path(
    get,
    path = "/api/v1/templates/{id}",
    operation_id = "get-template",
    summary = "查询单个执行模板详情",
    tag = "Templates",
    params(("id" = String, Path, description = "模板 ID")),
    responses((status = 200, body = domain::TaskTemplate))
)]
async fn get_template(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<domain::TaskTemplate>> {
    let tpl = state
        .templates()?
        .get(&id)
        .await
        .map_err(|e| ApiError::from_service_error(e, "模板不存在"))?;
    Ok(Json(tpl))
}

#[utoipa::path(
    delete,
    path = "/api/v1/templates/{id}",
    operation_id = "delete-template",
    summary = "删除执行模板",
    tag = "Templates",
    params(("id" = String, Path, description = "模板 ID")),
    responses((status = 204))
)]
async fn delete_template(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let mut payload = JsonMap::new();
    payload.insert("template_id".into(), json!(id));
    let _ = state
        .commands()?
        .run(
            "template.delete",
            &payload,
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/templates/{id}/run",
    operation_id = "run-template",
    summary = "从模板一键触发一次测试执行任务（支持覆盖任务名称与描述）",
    tag = "Templates",
    params(("id" = String, Path, description = "模板 ID")),
    request_body = RunTemplateRequest,
    responses((status = 201, body = domain::Task))
)]
async fn run_template(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(id): Path<String>,
    OptJson(body): OptJson<RunTemplateRequest>,
) -> ApiResult<(StatusCode, Json<domain::Task>)> {
    let mut payload = JsonMap::new();
    payload.insert("template_id".into(), json!(id));
    payload.insert("name".into(), json!(body.name));
    payload.insert("description".into(), json!(body.description));
    let res = state
        .commands()?
        .run("template.run", &payload, &web_command_context(&state, cur))
        .await
        .map_err(ApiError::from_command_error)?;
    let task: domain::Task = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok((StatusCode::CREATED, Json(task)))
}

#[utoipa::path(
    get,
    path = "/api/v1/templates/{id}/tasks",
    operation_id = "list-template-tasks",
    summary = "查询由指定执行模板触发过的历史任务列表",
    tag = "Templates",
    params(("id" = String, Path, description = "模板 ID")),
    responses((status = 200, body = TaskListResponse))
)]
async fn list_template_tasks(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<TaskListResponse>> {
    let items = state
        .templates()?
        .list_tasks(&id)
        .await
        .map_err(|e| ApiError::from_service_error(e, "模板不存在"))?;
    Ok(Json(TaskListResponse {
        items,
        ..Default::default()
    }))
}

pub fn template_openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_templates, create_template))
        .routes(routes!(get_template, update_template, delete_template))
        .routes(routes!(run_template))
        .routes(routes!(list_template_tasks))
}

// --- Hosted HTML Report Upload & Static Serving ---

#[derive(Debug, Default, Deserialize)]
struct ReportUploadQuery {
    #[serde(default)]
    report_type: String,
    #[serde(default)]
    entry: String,
}

async fn upload_hosted_report(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    Query(q): Query<ReportUploadQuery>,
    req: Request,
) -> Response<Body> {
    let auth_header = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let Ok(tokens) = state.tokens() else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "TokenService 未初始化").into_response();
    };
    let tok = match tokens.verify(&auth_header, &task_id).await {
        Ok(t) => t,
        Err(ServiceError::TokenRevoked) => {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "error": "token_revoked", "detail": "run_token 已被吊销" })),
            )
                .into_response();
        }
        Err(ServiceError::Internal(m)) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "service_unavailable", "detail": format!("令牌校验服务暂时不可用: {m}") })),
            )
                .into_response();
        }
        Err(err) => {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "unauthorized", "detail": err.to_string() })),
            )
                .into_response();
        }
    };

    let mut report_type = q.report_type.trim().to_string();
    let mut entry_file = q.entry.trim().to_string();
    let ct = req
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();

    let zip_bytes: Vec<u8> = if ct.starts_with("multipart/form-data") {
        let mut multipart = match Multipart::from_request(req, &state).await {
            Ok(mp) => mp,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("解析 multipart 报告失败: {err}"),
                )
                    .into_response();
            }
        };
        let mut found_file: Option<Vec<u8>> = None;
        while let Ok(Some(field)) = multipart.next_field().await {
            match field.name().unwrap_or_default() {
                "report_type" if report_type.is_empty() => {
                    report_type = field.text().await.unwrap_or_default().trim().to_string();
                }
                "entry" if entry_file.is_empty() => {
                    entry_file = field.text().await.unwrap_or_default().trim().to_string();
                }
                "file" => match field.bytes().await {
                    Ok(b) => found_file = Some(b.to_vec()),
                    Err(_) => {
                        return (StatusCode::BAD_REQUEST, "读取报告文件失败").into_response();
                    }
                },
                _ => {}
            }
        }
        match found_file {
            Some(b) => b,
            None => return (StatusCode::BAD_REQUEST, "缺少 file 字段").into_response(),
        }
    } else {
        match axum::body::to_bytes(req.into_body(), 256 * 1024 * 1024).await {
            Ok(b) => b.to_vec(),
            Err(_) => return (StatusCode::BAD_REQUEST, "读取报告内容失败").into_response(),
        }
    };

    let Ok(open_runs) = state.open_runs() else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "OpenRunService 未初始化").into_response();
    };
    match open_runs
        .upload_report_archive_with_options(
            &tok,
            &zip_bytes,
            ReportUploadOptions {
                report_type,
                entry_file,
            },
        )
        .await
    {
        Ok(meta) => (
            StatusCode::CREATED,
            Json(json!({
                "ok": true,
                "task_id": task_id,
                "report_type": meta.report_type,
                "entry_file": meta.entry_file,
                "result_url": meta.entry_url,
                "file_count": meta.file_count,
            })),
        )
            .into_response(),
        Err(err) => ApiError::from_service_error(err, "任务不存在").into_response(),
    }
}

pub fn raw_hosted_report_routes(reports: &dyn ReportStorage) -> Router<AppState> {
    let report_dir = PathBuf::from(reports.report_dir());
    let _ = fs::create_dir_all(&report_dir);
    let abs_dir = fs::canonicalize(&report_dir).unwrap_or(report_dir);
    Router::new()
        .route(
            "/api/v1/open/runs/{task_id}/report",
            post(upload_hosted_report),
        )
        .layer(DefaultBodyLimit::max(256 * 1024 * 1024))
        .nest_service("/reports", ServeDir::new(abs_dir))
}
