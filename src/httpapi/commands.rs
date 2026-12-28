use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::command::{
    build_input_json_schema, domain_label, CatalogItem, CommandContext, CommandResult, FormSpec,
    JsonMap, MCPToolDefinition, MODE_WRITE, SOURCE_AI, SOURCE_API, SOURCE_CLI, SOURCE_MCP,
    SOURCE_WEB,
};
use crate::httpapi::{
    current_user_from_ext, ApiError, ApiJson, ApiResult, AppState, CurrentUser, OptJson,
};
use crate::service::{
    ActionAuditView, ConfirmActionRequest, ConfirmActionResponse, CreateActionDraftRequest,
};

pub(crate) fn web_command_context(
    state: &AppState,
    cur: Option<Extension<CurrentUser>>,
) -> CommandContext {
    build_command_context(state, current_user_from_ext(cur), SOURCE_WEB, "")
}

fn api_command_context(
    state: &AppState,
    cur: Option<Extension<CurrentUser>>,
    headers: &HeaderMap,
    default_source: &str,
) -> CommandContext {
    let raw = headers
        .get("X-Command-Source")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let src = match raw.as_str() {
        "ai" => SOURCE_AI,
        "mcp" => SOURCE_MCP,
        "cli" => SOURCE_CLI,
        _ => default_source,
    };
    let session_id = headers
        .get("X-AI-Session-Id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .trim();
    build_command_context(state, current_user_from_ext(cur), src, session_id)
}

fn build_command_context(
    state: &AppState,
    user: Option<crate::domain::User>,
    source: &str,
    session_id: &str,
) -> CommandContext {
    CommandContext {
        user,
        source: source.to_string(),
        session_id: session_id.to_string(),
        auth_enabled: state.auth.as_ref().is_some_and(|a| a.enabled()),
        guest_read_enabled: state.auth.as_ref().is_some_and(|a| a.guest_read_enabled()),
    }
}

fn all_domain_labels() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("execution".into(), "测试执行".into()),
        ("template".into(), "任务模板".into()),
        ("project".into(), "项目管理".into()),
        ("framework".into(), "测试框架".into()),
        ("machine".into(), "测试机器".into()),
        ("analytics".into(), "质量度量".into()),
    ])
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct ListCommandsQuery {
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub keyword: String,
    #[serde(default)]
    pub include_schema: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CommandListResponse {
    pub domains: BTreeMap<String, String>,
    pub items: Vec<CatalogItem>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CommandMCPResponse {
    pub tools: Vec<MCPToolDefinition>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CommandDetailResponse {
    pub command: CatalogItem,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec: Option<FormSpec>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct CommandDraftRequest {
    #[serde(default)]
    #[schema(value_type = Object)]
    pub values: JsonMap,
    #[serde(default)]
    pub precheck: Option<bool>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CommandDraftResponse {
    pub command_id: String,
    pub valid: bool,
    pub spec: FormSpec,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub errors: BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct CommandSubmitRequest {
    #[serde(default)]
    #[schema(value_type = Object)]
    pub values: JsonMap,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct CommandExecuteRequest {
    #[serde(default)]
    #[schema(value_type = Object)]
    pub payload: JsonMap,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CommandActionResponse {
    pub ok: bool,
    pub command_id: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "JsonMap::is_empty")]
    #[schema(value_type = Object)]
    pub summary: JsonMap,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    pub cleaned: Option<JsonMap>,
}

fn action_resp(
    cmd_id: &str,
    res: CommandResult,
    cleaned: Option<JsonMap>,
) -> CommandActionResponse {
    CommandActionResponse {
        ok: true,
        command_id: cmd_id.to_string(),
        message: res.message,
        data: res.data,
        summary: res.summary,
        cleaned,
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/commands",
    operation_id = "list-commands",
    summary = "发现当前用户有权调用的统一业务命令目录（实时继承 Casbin RBAC 策略）",
    tag = "Commands",
    params(ListCommandsQuery),
    responses((status = 200, body = CommandListResponse))
)]
async fn list_commands(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    headers: HeaderMap,
    Query(q): Query<ListCommandsQuery>,
) -> ApiResult<Json<CommandListResponse>> {
    let bus = state.commands()?;
    let cctx = api_command_context(&state, cur, &headers, SOURCE_API);
    let items = bus
        .catalog(&cctx, &q.domain, &q.mode, &q.keyword, q.include_schema)
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(Json(CommandListResponse {
        domains: all_domain_labels(),
        items,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/commands/mcp-tools",
    operation_id = "list-mcp-tools",
    summary = "将当前用户有权调用的命令导出为标准 MCP Tool 定义列表",
    tag = "Commands",
    responses((status = 200, body = CommandMCPResponse))
)]
async fn list_mcp_tools(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    headers: HeaderMap,
) -> ApiResult<Json<CommandMCPResponse>> {
    let bus = state.commands()?;
    let cctx = api_command_context(&state, cur, &headers, SOURCE_MCP);
    let tools = bus
        .mcp_tools(&cctx)
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(Json(CommandMCPResponse { tools }))
}

#[utoipa::path(
    get,
    path = "/api/v1/commands/{command_id}",
    operation_id = "get-command",
    summary = "查询单个命令元数据、输入 JSON Schema 及初始动态表单规格",
    tag = "Commands",
    params(("command_id" = String, Path, description = "命令 ID")),
    responses((status = 200, body = CommandDetailResponse))
)]
async fn get_command(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    headers: HeaderMap,
    Path(command_id): Path<String>,
) -> ApiResult<Json<CommandDetailResponse>> {
    let bus = state.commands()?;
    let cctx = api_command_context(&state, cur, &headers, SOURCE_API);
    let cmd = bus
        .require(&command_id, &cctx)
        .await
        .map_err(ApiError::from_command_error)?;
    let mut m = cmd.meta();
    m.domain_label = domain_label(&m.domain).to_string();
    let mut item = CatalogItem {
        input_schema: m.read_schema.clone(),
        meta: m.clone(),
    };
    let mut spec_opt = None;
    if m.mode == MODE_WRITE {
        let (spec, _) = bus
            .draft(&m.id, &JsonMap::new(), &cctx, false)
            .await
            .map_err(ApiError::from_command_error)?;
        item.input_schema = Some(build_input_json_schema(&spec.fields));
        spec_opt = Some(spec);
    }
    Ok(Json(CommandDetailResponse {
        command: item,
        spec: spec_opt,
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/commands/{command_id}/draft",
    operation_id = "draft-command-form",
    summary = "生成或联动刷新命令的动态表单规格并执行草稿校验",
    tag = "Commands",
    params(("command_id" = String, Path, description = "命令 ID")),
    request_body = CommandDraftRequest,
    responses((status = 200, body = CommandDraftResponse))
)]
async fn draft_command_form(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    headers: HeaderMap,
    Path(command_id): Path<String>,
    OptJson(body): OptJson<CommandDraftRequest>,
) -> ApiResult<Json<CommandDraftResponse>> {
    let bus = state.commands()?;
    let cctx = api_command_context(&state, cur, &headers, SOURCE_API);
    let precheck = body.precheck.unwrap_or(true);
    let (spec, errs) = bus
        .draft(&command_id, &body.values, &cctx, precheck)
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(Json(CommandDraftResponse {
        command_id,
        valid: errs.is_empty(),
        spec,
        errors: errs,
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/commands/{command_id}/submit",
    operation_id = "submit-command-form",
    summary = "校验并提交动态表单执行命令",
    tag = "Commands",
    params(("command_id" = String, Path, description = "命令 ID")),
    request_body = CommandSubmitRequest,
    responses((status = 200, body = CommandActionResponse))
)]
async fn submit_command_form(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    headers: HeaderMap,
    Path(command_id): Path<String>,
    OptJson(body): OptJson<CommandSubmitRequest>,
) -> ApiResult<Json<CommandActionResponse>> {
    let bus = state.commands()?;
    let cctx = api_command_context(&state, cur, &headers, SOURCE_API);
    let cmd = bus
        .require(&command_id, &cctx)
        .await
        .map_err(ApiError::from_command_error)?;
    let (res, cleaned) = if cmd.meta().mode == MODE_WRITE {
        if let Some(svc) = state.action_audits.as_ref() {
            svc.execute_audited_direct(&command_id, &body.values, &cctx, "submit")
                .await
                .map_err(ApiError::from_command_error)?
        } else {
            bus.submit_form(&command_id, &body.values, &cctx)
                .await
                .map_err(ApiError::from_command_error)?
        }
    } else {
        bus.submit_form(&command_id, &body.values, &cctx)
            .await
            .map_err(ApiError::from_command_error)?
    };
    Ok(Json(action_resp(&command_id, res, Some(cleaned))))
}

#[utoipa::path(
    post,
    path = "/api/v1/commands/{command_id}/execute",
    operation_id = "execute-command",
    summary = "执行只读或写命令（写命令强制经过动态表单校验并落库审计）",
    tag = "Commands",
    params(("command_id" = String, Path, description = "命令 ID")),
    request_body = CommandExecuteRequest,
    responses((status = 200, body = CommandActionResponse))
)]
async fn execute_command(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    headers: HeaderMap,
    Path(command_id): Path<String>,
    OptJson(body): OptJson<CommandExecuteRequest>,
) -> ApiResult<Json<CommandActionResponse>> {
    let bus = state.commands()?;
    let cctx = api_command_context(&state, cur, &headers, SOURCE_API);
    let cmd = bus
        .require(&command_id, &cctx)
        .await
        .map_err(ApiError::from_command_error)?;
    if cmd.meta().mode == MODE_WRITE {
        let (res, cleaned) = if let Some(svc) = state.action_audits.as_ref() {
            svc.execute_audited_direct(&command_id, &body.payload, &cctx, "execute")
                .await
                .map_err(ApiError::from_command_error)?
        } else {
            bus.submit_form(&command_id, &body.payload, &cctx)
                .await
                .map_err(ApiError::from_command_error)?
        };
        return Ok(Json(action_resp(&command_id, res, Some(cleaned))));
    }
    let res = bus
        .run(&command_id, &body.payload, &cctx)
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(Json(action_resp(&command_id, res, None)))
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct ListActionAuditsQuery {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub limit: Option<usize>,
    /// 仅返回待审批/审批草稿类卡片记录，排除 Bypass 等免审批直执行（submit/execute）审计行
    #[serde(default)]
    pub approval_only: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ActionAuditListResponse {
    pub items: Vec<crate::domain::CommandActionAudit>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct ResolveActionFormRequest {
    #[serde(default)]
    #[schema(value_type = Object)]
    pub values: JsonMap,
}

#[utoipa::path(
    post,
    path = "/api/v1/commands/actions/draft",
    operation_id = "create-command-action-draft",
    summary = "创建单对象、同构批量或异构组合写操作审批草稿并落库审计",
    tag = "Commands",
    request_body = CreateActionDraftRequest,
    responses((status = 200, body = ActionAuditView))
)]
async fn create_action_draft(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<CreateActionDraftRequest>,
) -> ApiResult<Json<ActionAuditView>> {
    let svc = state.action_audits()?;
    let cctx = api_command_context(&state, cur, &headers, SOURCE_AI);
    let view = svc
        .create_draft(&body, &cctx)
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(Json(view))
}

#[utoipa::path(
    get,
    path = "/api/v1/commands/actions",
    operation_id = "list-command-actions",
    summary = "查询当前用户或指定会话的写操作审批审计记录",
    tag = "Commands",
    params(ListActionAuditsQuery),
    responses((status = 200, body = ActionAuditListResponse))
)]
async fn list_action_audits(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    headers: HeaderMap,
    Query(q): Query<ListActionAuditsQuery>,
) -> ApiResult<Json<ActionAuditListResponse>> {
    let svc = state.action_audits()?;
    let cctx = api_command_context(&state, cur, &headers, SOURCE_AI);
    let items = svc
        .list_audits(
            Some(&q.session_id),
            Some(&q.status),
            q.limit.unwrap_or(50),
            q.approval_only,
            &cctx,
        )
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(Json(ActionAuditListResponse { items }))
}

#[utoipa::path(
    get,
    path = "/api/v1/commands/actions/{audit_id}",
    operation_id = "get-command-action",
    summary = "查询单条写操作审批记录与最新动态表单规格",
    tag = "Commands",
    params(("audit_id" = String, Path, description = "审批记录 ID")),
    responses((status = 200, body = ActionAuditView))
)]
async fn get_action_audit(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    headers: HeaderMap,
    Path(audit_id): Path<String>,
) -> ApiResult<Json<ActionAuditView>> {
    let svc = state.action_audits()?;
    let cctx = api_command_context(&state, cur, &headers, SOURCE_AI);
    let view = svc
        .get_audit_view(&audit_id, &cctx)
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(Json(view))
}

#[utoipa::path(
    post,
    path = "/api/v1/commands/actions/{audit_id}/resolve",
    operation_id = "resolve-command-action-form",
    summary = "在用户编辑审批卡片字段时联动刷新表单选项、校验错误与 Diff 预览",
    tag = "Commands",
    params(("audit_id" = String, Path, description = "审批记录 ID")),
    request_body = ResolveActionFormRequest,
    responses((status = 200, body = ActionAuditView))
)]
async fn resolve_action_form(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    headers: HeaderMap,
    Path(audit_id): Path<String>,
    OptJson(body): OptJson<ResolveActionFormRequest>,
) -> ApiResult<Json<ActionAuditView>> {
    let svc = state.action_audits()?;
    let cctx = api_command_context(&state, cur, &headers, SOURCE_AI);
    let view = svc
        .resolve_form(&audit_id, &body.values, &cctx)
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(Json(view))
}

#[utoipa::path(
    post,
    path = "/api/v1/commands/actions/{audit_id}/confirm",
    operation_id = "confirm-command-action",
    summary = "确认并防重放执行审批草稿（支持单对象、勾选批量、异构组合与失败重试）",
    tag = "Commands",
    params(("audit_id" = String, Path, description = "审批记录 ID")),
    request_body = ConfirmActionRequest,
    responses((status = 200, body = ConfirmActionResponse))
)]
async fn confirm_action_audit(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    headers: HeaderMap,
    Path(audit_id): Path<String>,
    OptJson(body): OptJson<ConfirmActionRequest>,
) -> ApiResult<Json<ConfirmActionResponse>> {
    let svc = state.action_audits()?;
    let cctx = api_command_context(&state, cur, &headers, SOURCE_AI);
    let res = svc
        .confirm(&audit_id, &body, &cctx)
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(Json(res))
}

#[utoipa::path(
    post,
    path = "/api/v1/commands/actions/{audit_id}/cancel",
    operation_id = "cancel-command-action",
    summary = "取消待确认的写操作审批草稿",
    tag = "Commands",
    params(("audit_id" = String, Path, description = "审批记录 ID")),
    responses((status = 200, body = crate::domain::CommandActionAudit))
)]
async fn cancel_action_audit(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    headers: HeaderMap,
    Path(audit_id): Path<String>,
) -> ApiResult<Json<crate::domain::CommandActionAudit>> {
    let svc = state.action_audits()?;
    let cctx = api_command_context(&state, cur, &headers, SOURCE_AI);
    let audit = svc
        .cancel(&audit_id, &cctx)
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(Json(audit))
}

#[utoipa::path(
    post,
    path = "/api/v1/commands/actions/{audit_id}/retry-failed",
    operation_id = "retry-failed-command-action",
    summary = "针对含失败项的批量或组合审批记录，仅提取失败项生成新的待审批草稿卡片",
    tag = "Commands",
    params(("audit_id" = String, Path, description = "原审批记录 ID")),
    responses((status = 200, body = ActionAuditView))
)]
async fn retry_failed_action_audit(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    headers: HeaderMap,
    Path(audit_id): Path<String>,
) -> ApiResult<Json<ActionAuditView>> {
    let svc = state.action_audits()?;
    let cctx = api_command_context(&state, cur, &headers, SOURCE_AI);
    let view = svc
        .retry_failed(&audit_id, &cctx)
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(Json(view))
}

pub fn openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_commands))
        .routes(routes!(list_mcp_tools))
        .routes(routes!(list_action_audits))
        .routes(routes!(create_action_draft))
        .routes(routes!(get_action_audit))
        .routes(routes!(resolve_action_form))
        .routes(routes!(confirm_action_audit))
        .routes(routes!(cancel_action_audit))
        .routes(routes!(retry_failed_action_audit))
        .routes(routes!(get_command))
        .routes(routes!(draft_command_form))
        .routes(routes!(submit_command_form))
        .routes(routes!(execute_command))
}
