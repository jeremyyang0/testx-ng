pub mod agent_bridge;
pub mod agent_releases;
pub mod ai_proxy;
pub mod alerts_routes;
pub mod analytics_routes;
pub mod commands;
pub mod frameworks;
pub mod hci_routes;
pub mod machines;
pub mod open_runs;
pub mod ops_routes;
pub mod projects;
pub mod rbac_routes;
pub mod tasks;

use axum::body::Body;
use axum::extract::{FromRequest, Request};
use axum::http::header::{self, HeaderValue};
use axum::http::{HeaderMap, Method, Response, StatusCode};
use axum::middleware::{self, Next};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use utoipa_scalar::{Scalar, Servable};

use crate::command::{Bus, CommandError, Deps as CommandDeps};
use crate::domain;
use crate::hci::ensure_rustls_provider;
use crate::service::{
    ActionAuditService, AgentReleaseService, AlertService, AnalyticsService, AuthService,
    BridgeService, CredentialService, FrameworkService, HCIService, NotifierService,
    OpenRunService, RBACService, ReportStorage, SemanticAnalyticsService, ServiceError,
    TemplateService, TokenService,
};

/// 汇总 HTTP 路由装配所需的业务服务。
#[derive(Clone, Default)]
pub struct Dependencies {
    pub frameworks: Option<Arc<FrameworkService>>,
    pub bridge: Option<Arc<BridgeService>>,
    pub open_runs: Option<Arc<OpenRunService>>,
    pub tokens: Option<Arc<TokenService>>,
    pub auth: Option<Arc<AuthService>>,
    pub rbac: Option<Arc<RBACService>>,
    pub credentials: Option<Arc<CredentialService>>,
    pub notifier: Option<Arc<NotifierService>>,
    pub templates: Option<Arc<TemplateService>>,
    pub analytics: Option<Arc<AnalyticsService>>,
    pub semantic_analytics: Option<Arc<SemanticAnalyticsService>>,
    pub hci: Option<Arc<HCIService>>,
    pub alerts: Option<Arc<AlertService>>,
    pub agent_releases: Option<Arc<AgentReleaseService>>,
    pub commands: Option<Arc<Bus>>,
    pub action_audits: Option<Arc<ActionAuditService>>,
    pub reports: Option<Arc<dyn ReportStorage>>,
    pub ai_service_url: String,
    pub ai_internal_token: String,
    pub web_dist_dir: String,
}

#[derive(Clone)]
pub struct AppState {
    pub frameworks: Option<Arc<FrameworkService>>,
    pub bridge: Option<Arc<BridgeService>>,
    pub open_runs: Option<Arc<OpenRunService>>,
    pub tokens: Option<Arc<TokenService>>,
    pub auth: Option<Arc<AuthService>>,
    pub rbac: Option<Arc<RBACService>>,
    pub credentials: Option<Arc<CredentialService>>,
    pub notifier: Option<Arc<NotifierService>>,
    pub templates: Option<Arc<TemplateService>>,
    pub analytics: Option<Arc<AnalyticsService>>,
    pub semantic_analytics: Option<Arc<SemanticAnalyticsService>>,
    pub hci: Option<Arc<HCIService>>,
    pub alerts: Option<Arc<AlertService>>,
    pub agent_releases: Option<Arc<AgentReleaseService>>,
    pub commands: Option<Arc<Bus>>,
    pub action_audits: Option<Arc<ActionAuditService>>,
    pub reports: Option<Arc<dyn ReportStorage>>,
    pub ai_service_url: String,
    pub ai_internal_token: String,
    pub short_client: reqwest::Client,
    pub stream_client: reqwest::Client,
}

impl AppState {
    pub fn bridge(&self) -> ApiResult<&Arc<BridgeService>> {
        self.bridge
            .as_ref()
            .ok_or_else(|| ApiError::internal("未初始化 BridgeService"))
    }
    pub fn frameworks(&self) -> ApiResult<&Arc<FrameworkService>> {
        self.frameworks
            .as_ref()
            .ok_or_else(|| ApiError::internal("未初始化 FrameworkService"))
    }
    pub fn open_runs(&self) -> ApiResult<&Arc<OpenRunService>> {
        self.open_runs
            .as_ref()
            .ok_or_else(|| ApiError::internal("未初始化 OpenRunService"))
    }
    pub fn tokens(&self) -> ApiResult<&Arc<TokenService>> {
        self.tokens
            .as_ref()
            .ok_or_else(|| ApiError::internal("未初始化 TokenService"))
    }
    pub fn rbac(&self) -> ApiResult<&Arc<RBACService>> {
        self.rbac
            .as_ref()
            .ok_or_else(|| ApiError::internal("未初始化 RBAC 服务"))
    }
    pub fn credentials(&self) -> ApiResult<&Arc<CredentialService>> {
        self.credentials
            .as_ref()
            .ok_or_else(|| ApiError::internal("未初始化凭据服务"))
    }
    pub fn notifier(&self) -> ApiResult<&Arc<NotifierService>> {
        self.notifier
            .as_ref()
            .ok_or_else(|| ApiError::internal("未初始化通知服务"))
    }
    pub fn templates(&self) -> ApiResult<&Arc<TemplateService>> {
        self.templates
            .as_ref()
            .ok_or_else(|| ApiError::internal("未初始化模板服务"))
    }
    pub fn analytics(&self) -> ApiResult<&Arc<AnalyticsService>> {
        self.analytics
            .as_ref()
            .ok_or_else(|| ApiError::internal("未初始化质量度量服务"))
    }
    pub fn semantic_analytics(&self) -> ApiResult<&Arc<SemanticAnalyticsService>> {
        self.semantic_analytics
            .as_ref()
            .ok_or_else(|| ApiError::internal("未初始化语义分析服务"))
    }
    pub fn hci(&self) -> ApiResult<&Arc<HCIService>> {
        self.hci
            .as_ref()
            .ok_or_else(|| ApiError::internal("未初始化超融合服务"))
    }
    pub fn alerts(&self) -> ApiResult<&Arc<AlertService>> {
        self.alerts
            .as_ref()
            .ok_or_else(|| ApiError::internal("未初始化告警服务"))
    }
    pub fn agent_releases(&self) -> ApiResult<&Arc<AgentReleaseService>> {
        self.agent_releases
            .as_ref()
            .ok_or_else(|| ApiError::internal("未初始化 Agent 版本托管服务"))
    }
    pub fn commands(&self) -> ApiResult<&Arc<Bus>> {
        self.commands
            .as_ref()
            .ok_or_else(|| ApiError::internal("未初始化命令总线"))
    }
    pub fn action_audits(&self) -> ApiResult<&Arc<ActionAuditService>> {
        self.action_audits
            .as_ref()
            .ok_or_else(|| ApiError::internal("未初始化审批审计服务"))
    }
}

/// 统一 HTTP 错误模型（对齐 Huma/RFC9457 JSON 结构，兼容前端 `detail || message || title` 与 `field_errors`）。
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ApiError {
    #[serde(skip)]
    pub status_code: StatusCode,
    pub title: String,
    pub status: u16,
    pub detail: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<ApiErrorDetail>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub field_errors: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ApiErrorDetail {
    pub message: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub location: String,
}

impl ApiError {
    pub fn new(status: StatusCode, detail: impl Into<String>) -> Self {
        Self {
            status_code: status,
            title: status.canonical_reason().unwrap_or("Error").to_string(),
            status: status.as_u16(),
            detail: detail.into(),
            errors: Vec::new(),
            field_errors: BTreeMap::new(),
        }
    }

    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, msg)
    }
    pub fn unauthorized(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, msg)
    }
    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, msg)
    }
    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, msg)
    }
    pub fn conflict(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, msg)
    }
    pub fn unprocessable(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, msg)
    }
    pub fn internal(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, msg)
    }
    pub fn service_unavailable(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, msg)
    }
    pub fn bad_gateway(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, msg)
    }

    pub fn from_command_error(err: CommandError) -> Self {
        let status = StatusCode::from_u16(err.status_code).unwrap_or(StatusCode::BAD_REQUEST);
        let errors = err
            .field_errors
            .iter()
            .map(|(k, msg)| ApiErrorDetail {
                message: msg.clone(),
                location: format!("body.{k}"),
            })
            .collect();
        Self {
            status_code: status,
            title: status.canonical_reason().unwrap_or("Error").to_string(),
            status: status.as_u16(),
            detail: err.message,
            errors,
            field_errors: err.field_errors,
        }
    }

    pub fn from_service_error(err: ServiceError, not_found_msg: &str) -> Self {
        match err {
            ServiceError::NotFound(m) => Self::not_found(if not_found_msg.is_empty() {
                m
            } else {
                not_found_msg.to_string()
            }),
            ServiceError::Conflict(m) => Self::conflict(m),
            ServiceError::Unauthorized => Self::unauthorized(err.to_string()),
            ServiceError::UserDisabled => Self::forbidden("该账号已被禁用，请联系管理员"),
            ServiceError::Forbidden
            | ServiceError::ForbiddenRole
            | ServiceError::CapabilityDisabled => Self::forbidden(err.to_string()),
            ServiceError::TaskAlreadyClosed | ServiceError::TokenRevoked => {
                Self::conflict(err.to_string())
            }
            ServiceError::TokenInvalid => Self::unauthorized(err.to_string()),
            ServiceError::InvalidReportUrl | ServiceError::InvalidInput(_) => {
                Self::bad_request(err.to_string())
            }
            ServiceError::Internal(m) => Self::internal(m),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response<Body> {
        (self.status_code, Json(self)).into_response()
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

/// 允许空请求体（返回 `T::default()`）或 JSON 请求体的通用提取器。
pub struct OptJson<T>(pub T);

impl<S, T> FromRequest<S> for OptJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Default,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let bytes = axum::body::Bytes::from_request(req, state)
            .await
            .map_err(|e| ApiError::bad_request(format!("读取请求体失败: {e}")))?;
        if bytes.iter().all(|b| b.is_ascii_whitespace()) {
            return Ok(Self(T::default()));
        }
        serde_json::from_slice::<T>(&bytes)
            .map(Self)
            .map_err(|e| ApiError::unprocessable(format!("请求 JSON 格式不合法: {e}")))
    }
}

/// JSON 请求体提取器，统一返回 `ApiError`（422）。
pub struct ApiJson<T>(pub T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let bytes = axum::body::Bytes::from_request(req, state)
            .await
            .map_err(|e| ApiError::bad_request(format!("读取请求体失败: {e}")))?;
        serde_json::from_slice::<T>(&bytes)
            .map(Self)
            .map_err(|e| ApiError::unprocessable(format!("请求 JSON 格式不合法: {e}")))
    }
}

/// 公共响应包装类型
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SimpleAck {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct HealthResponse {
    pub status: String,
    pub service: String,
}

/// 保存在 Request Extensions 中的当前已认证用户（未登录或开放模式为 None）。
#[derive(Clone, Default)]
pub struct CurrentUser(pub Option<domain::User>);

pub fn current_user_id(user: &Option<domain::User>) -> String {
    user.as_ref()
        .map(|u| u.id.clone())
        .unwrap_or_else(|| "default-admin".to_string())
}

pub fn current_user_from_ext(ext: Option<axum::Extension<CurrentUser>>) -> Option<domain::User> {
    ext.and_then(|e| e.0 .0)
}

pub(crate) fn default_true() -> bool {
    true
}
pub(crate) fn default_one_i32() -> i32 {
    1
}
pub(crate) fn default_three_i32() -> i32 {
    3
}
pub(crate) fn default_timeout_3600() -> i32 {
    3600
}
pub(crate) fn default_lease_600() -> i32 {
    600
}
pub(crate) fn default_limit_50() -> i32 {
    50
}
pub(crate) fn default_limit_30() -> i32 {
    30
}
pub(crate) fn default_days_14() -> i32 {
    14
}
pub(crate) fn default_token_auth_type() -> String {
    "token".to_string()
}
pub(crate) fn default_webhook_channel() -> String {
    "webhook".to_string()
}
pub(crate) fn default_keep_mode() -> String {
    "keep".to_string()
}

struct SecurityAddon;

impl Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        let mut scheme = HttpBuilder::new()
            .scheme(HttpAuthScheme::Bearer)
            .bearer_format("OpaqueRunToken")
            .build();
        scheme.description = Some(
            "平台单次任务角色派发签发的 TESTX_RUN_TOKEN（Authorization: Bearer <token>）"
                .to_string(),
        );
        components.add_security_scheme("runTokenAuth", SecurityScheme::Http(scheme));
    }
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "TestX NG Execution Core",
        version = env!("CARGO_PKG_VERSION"),
        description = "TestX 新一代中心化框架管理、平台原生 xrun 用例队列编排、生产运维基建、RBAC 权限治理与开放 HTTP 执行接入内核（Rust + Axum + utoipa）。"
    ),
    modifiers(&SecurityAddon)
)]
struct ApiDoc;

#[utoipa::path(
    get,
    path = "/healthz",
    operation_id = "health-check",
    summary = "服务健康检查",
    tag = "System",
    responses((status = 200, body = HealthResponse))
)]
async fn health_check() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
        service: "testx-ng".to_string(),
    })
}

/// 装配 Axum 路由器与 utoipa OpenAPI 3.1 服务（自动暴露 /openapi.json、/openapi.yaml 与 /docs Scalar UI）。
pub async fn build_router(deps: Dependencies) -> Router {
    ensure_rustls_provider();

    let commands = match deps.commands {
        Some(bus) => Some(bus),
        None => Bus::new_registry(CommandDeps {
            frameworks: deps.frameworks.clone(),
            bridge: deps.bridge.clone(),
            templates: deps.templates.clone(),
            analytics: deps.analytics.clone(),
            semantic_analytics: deps.semantic_analytics.clone(),
            rbac: deps.rbac.clone(),
            hci: deps.hci.clone(),
            credentials: deps.credentials.clone(),
            http_client: None,
            ai_service_url: deps.ai_service_url.clone(),
            ai_internal_token: deps.ai_internal_token.clone(),
        })
        .ok()
        .map(Arc::new),
    };

    let action_audits = match deps.action_audits.clone() {
        Some(svc) => Some(svc),
        None => match (&commands, &deps.bridge) {
            (Some(bus), Some(bridge)) => Some(Arc::new(ActionAuditService::new(
                bridge.store(),
                Arc::clone(bus),
            ))),
            _ => None,
        },
    };

    let short_client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let stream_client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(15))
        .tcp_keepalive(Some(Duration::from_secs(30)))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let state = AppState {
        frameworks: deps.frameworks.clone(),
        bridge: deps.bridge.clone(),
        open_runs: deps.open_runs.clone(),
        tokens: deps.tokens.clone(),
        auth: deps.auth.clone(),
        rbac: deps.rbac.clone(),
        credentials: deps.credentials.clone(),
        notifier: deps.notifier.clone(),
        templates: deps.templates.clone(),
        analytics: deps.analytics.clone(),
        semantic_analytics: deps.semantic_analytics.clone(),
        hci: deps.hci.clone(),
        alerts: deps.alerts.clone(),
        agent_releases: deps.agent_releases.clone(),
        commands,
        action_audits,
        reports: deps.reports.clone(),
        ai_service_url: deps.ai_service_url.clone(),
        ai_internal_token: deps.ai_internal_token.clone(),
        short_client,
        stream_client,
    };

    let mut oapi_router: OpenApiRouter<AppState> =
        OpenApiRouter::with_openapi(ApiDoc::openapi()).routes(routes!(health_check));

    if state.frameworks.is_some() {
        oapi_router = oapi_router.merge(frameworks::openapi_routes());
    }
    if state.bridge.is_some() {
        oapi_router = oapi_router
            .merge(projects::openapi_routes())
            .merge(machines::openapi_routes())
            .merge(tasks::openapi_routes())
            .merge(agent_bridge::openapi_routes());
    }
    if state.hci.is_some() {
        oapi_router = oapi_router.merge(hci_routes::openapi_routes());
    }
    if state.alerts.is_some() {
        oapi_router = oapi_router.merge(alerts_routes::openapi_routes());
    }
    if state.agent_releases.is_some() {
        oapi_router = oapi_router.merge(agent_releases::openapi_routes());
    }
    if state.open_runs.is_some() && state.tokens.is_some() {
        oapi_router = oapi_router.merge(open_runs::openapi_routes());
    }
    oapi_router = oapi_router.merge(rbac_routes::auth_openapi_routes());
    if state.credentials.is_some() {
        oapi_router = oapi_router.merge(ops_routes::credential_openapi_routes());
    }
    if state.notifier.is_some() {
        oapi_router = oapi_router.merge(ops_routes::webhook_openapi_routes());
    }
    if state.templates.is_some() {
        oapi_router = oapi_router.merge(ops_routes::template_openapi_routes());
    }
    if state.analytics.is_some() || state.semantic_analytics.is_some() {
        oapi_router = oapi_router.merge(analytics_routes::openapi_routes());
    }
    if state.commands.is_some() {
        oapi_router = oapi_router.merge(commands::openapi_routes());
    }
    if state.rbac.is_some() {
        oapi_router = oapi_router.merge(rbac_routes::rbac_openapi_routes());
    }

    let (mut router, mut openapi) = oapi_router.split_for_parts();

    // 保持与老版/前端 RBAC 权限码 `put/api/v1/tasks/{id}/failure-analysis` 完全一致：
    // Axum 路由使用 `{task_id}` 避免 matchit 0.8 同层参数名冲突，OpenAPI & RBAC 目录还原为 `{id}`。
    if let Some(item) = openapi
        .paths
        .paths
        .remove("/api/v1/tasks/{task_id}/failure-analysis")
    {
        openapi
            .paths
            .paths
            .insert("/api/v1/tasks/{id}/failure-analysis".to_string(), item);
    }

    // 挂接非 OpenAPI 原始流式路由（运维透传、分片二进制上传下载、托管报告、同源控制台代理）
    if state.bridge.is_some() {
        router = router
            .merge(machines::raw_ops_proxy_routes())
            .merge(tasks::raw_routes());
    }
    if state.hci.is_some() {
        router = router.merge(hci_routes::raw_console_proxy_routes());
    }
    if state.agent_releases.is_some() {
        router = router.merge(agent_releases::raw_routes());
    }
    if state.open_runs.is_some() && state.tokens.is_some() {
        router = router.merge(open_runs::raw_routes());
    }
    if let Some(ref reports) = state.reports {
        router = router.merge(ops_routes::raw_hosted_report_routes(reports.as_ref()));
    }
    router = router.merge(ai_proxy::raw_ai_proxy_routes());

    // 暴露 /openapi.json、/openapi.yaml 与 /docs (Scalar UI)
    let openapi_arc = Arc::new(openapi.clone());
    let openapi_json = Arc::new(serde_json::to_value(&openapi).unwrap_or_else(|_| json!({})));
    let openapi_yaml = Arc::new(serde_yml::to_string(&openapi).unwrap_or_default().replacen(
        "openapi: '3.1.0'",
        "openapi: 3.1.0",
        1,
    ));

    let json_clone = Arc::clone(&openapi_json);
    let yaml_clone = Arc::clone(&openapi_yaml);
    router = router
        .route(
            "/openapi.json",
            get(move || {
                let v = Arc::clone(&json_clone);
                async move { Json((*v).clone()) }
            }),
        )
        .route(
            "/openapi.yaml",
            get(move || {
                let y = Arc::clone(&yaml_clone);
                async move {
                    (
                        [(header::CONTENT_TYPE, "application/yaml; charset=utf-8")],
                        (*y).clone(),
                    )
                }
            }),
        )
        .route("/docs/scalar.js", get(serve_scalar_js))
        .merge(Scalar::with_url("/docs", openapi).custom_html(SCALAR_OFFLINE_HTML));

    // 自动扫描受控 API 并幂等初始化默认超管/角色/策略
    if let Some(ref rbac) = state.rbac {
        let spec_for_scan = Arc::clone(&openapi_arc);
        rbac.set_api_scanner(move || rbac_routes::collect_managed_apis(&spec_for_scan));
        let (admin_user, admin_pass) = match state.auth {
            Some(ref a) => (
                a.admin_username().to_string(),
                a.admin_password().to_string(),
            ),
            None => ("admin".to_string(), "admin123".to_string()),
        };
        let _ = rbac.ensure_seeded(&admin_user, &admin_pass).await;
    }

    // 挂载前端 SPA 静态资源托管（若存在 web/dist/index.html）
    router = mount_web_spa(router, &deps.web_dist_dir);

    router
        .layer(middleware::from_fn_with_state(
            state.clone(),
            rbac_routes::auth_middleware,
        ))
        .layer(middleware::from_fn(compression_and_etag_middleware))
        .layer(middleware::from_fn(cors_middleware))
        .with_state(state)
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn is_compressible_content_type(ct: &str) -> bool {
    let lower = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    lower.starts_with("application/json")
        || lower.starts_with("text/")
        || lower.starts_with("application/javascript")
        || lower.starts_with("application/x-javascript")
        || lower.starts_with("application/yaml")
        || lower.starts_with("application/xml")
        || lower == "image/svg+xml"
}

fn is_streaming_or_passthrough_path(path: &str) -> bool {
    path.starts_with("/api/v1/ai/")
        || path.ends_with("/stream")
        || path.ends_with("/download")
        || path.contains("/files/upload")
        || path.ends_with("/screenshot")
        || path.contains("/console-proxy/")
        || path.contains("/debug/commands")
        || path.contains("/terminal/sessions")
        || path.ends_with("/self-update")
        || path.ends_with("/upgrade")
}

fn append_vary_header(headers: &mut HeaderMap, token: &'static str) {
    if let Some(existing) = headers.get(header::VARY).and_then(|v| v.to_str().ok()) {
        if existing
            .split(',')
            .any(|part| part.trim().eq_ignore_ascii_case(token))
        {
            return;
        }
        if let Ok(hv) = HeaderValue::from_str(&format!("{existing}, {token}")) {
            headers.insert(header::VARY, hv);
        }
    } else {
        headers.insert(header::VARY, HeaderValue::from_static(token));
    }
}

fn if_none_match_hit(req_inm: Option<&str>, etag: &str) -> bool {
    let Some(raw) = req_inm else {
        return false;
    };
    raw.split(',').any(|cand| {
        let c = cand.trim();
        c == "*" || c == etag || c.strip_prefix("W/") == etag.strip_prefix("W/")
    })
}

/// 零新增外部依赖的 HTTP Gzip 压缩 + Weak ETag / 304 Not Modified 中间件：
/// - 跳过流式接口（SSE / NDJSON / 文件下载 / WebSocket / 控制台代理）与已编码响应；
/// - 为 `/api/v1/*` GET 响应自动生成 Weak ETag，命中 `If-None-Match` 直接返回 304 空体；
/// - 对 >= 1KB 的 JSON/JS/CSS/文本响应执行快速 Gzip 压缩，带宽直降 70%~90%。
async fn compression_and_etag_middleware(req: Request, next: Next) -> Response<Body> {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let wants_gzip = accepts_gzip(req.headers());
    let req_inm = req
        .headers()
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let is_upgrade = req.headers().contains_key(header::UPGRADE);

    let resp = next.run(req).await;

    if is_upgrade
        || resp.status() != StatusCode::OK
        || is_streaming_or_passthrough_path(&path)
        || resp.headers().contains_key(header::CONTENT_ENCODING)
    {
        return resp;
    }

    let content_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if content_type
        .to_ascii_lowercase()
        .starts_with("text/event-stream")
        || content_type
            .to_ascii_lowercase()
            .starts_with("application/x-ndjson")
    {
        return resp;
    }

    let compressible = is_compressible_content_type(&content_type);
    let enable_etag = method == Method::GET && path.starts_with("/api/v1/");
    if !enable_etag && !(wants_gzip && compressible) {
        return resp;
    }

    let (mut parts, body) = resp.into_parts();
    let Ok(raw_bytes) = axum::body::to_bytes(body, 16 * 1024 * 1024).await else {
        return Response::from_parts(parts, Body::empty());
    };

    if enable_etag {
        let etag = format!("W/\"{:x}-{:016x}\"", raw_bytes.len(), fnv1a64(&raw_bytes));
        if let Ok(hv) = HeaderValue::from_str(&etag) {
            parts.headers.insert(header::ETAG, hv);
        }
        if !parts.headers.contains_key(header::CACHE_CONTROL) {
            parts
                .headers
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        }
        if if_none_match_hit(req_inm.as_deref(), &etag) {
            parts.status = StatusCode::NOT_MODIFIED;
            parts.headers.remove(header::CONTENT_LENGTH);
            parts.headers.remove(header::CONTENT_TYPE);
            append_vary_header(&mut parts.headers, "Accept-Encoding");
            return Response::from_parts(parts, Body::empty());
        }
    }

    if wants_gzip && compressible && raw_bytes.len() >= 1024 {
        let mut encoder =
            GzEncoder::new(Vec::with_capacity(raw_bytes.len() / 3), Compression::fast());
        if encoder.write_all(&raw_bytes).is_ok() {
            if let Ok(compressed) = encoder.finish() {
                if compressed.len() < raw_bytes.len() {
                    parts
                        .headers
                        .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
                    parts
                        .headers
                        .insert(header::CONTENT_LENGTH, HeaderValue::from(compressed.len()));
                    append_vary_header(&mut parts.headers, "Accept-Encoding");
                    return Response::from_parts(parts, Body::from(compressed));
                }
            }
        }
    }

    parts
        .headers
        .insert(header::CONTENT_LENGTH, HeaderValue::from(raw_bytes.len()));
    Response::from_parts(parts, Body::from(raw_bytes))
}

async fn cors_middleware(req: Request, next: Next) -> Response<Body> {
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    if req.method() == Method::OPTIONS {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        apply_cors_headers(resp.headers_mut(), origin.as_deref());
        return resp;
    }

    let mut resp = next.run(req).await;
    apply_cors_headers(resp.headers_mut(), origin.as_deref());
    resp
}

fn apply_cors_headers(headers: &mut axum::http::HeaderMap, origin: Option<&str>) {
    if let Some(orig) = origin {
        if let Ok(hv) = HeaderValue::from_str(orig) {
            headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, hv);
            append_vary_header(headers, "Origin");
        }
    } else {
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
    }
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(
            "Authorization, Content-Type, Accept, If-None-Match, Idempotency-Key, Last-Event-ID, X-Command-Source",
        ),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("ETag"),
    );
}

fn mount_web_spa(router: Router<AppState>, dist_dir: &str) -> Router<AppState> {
    let trimmed = dist_dir.trim();
    if trimmed.is_empty() {
        return router;
    }
    let dist_path = PathBuf::from(trimmed);
    let index_path = dist_path.join("index.html");
    if !index_path.is_file() {
        return router;
    }
    let abs_dist = std::fs::canonicalize(&dist_path).unwrap_or(dist_path);
    let abs_index = abs_dist.join("index.html");
    let static_svc = ServeDir::new(&abs_dist).fallback(ServeFile::new(&abs_index));

    let serve_spa = move |req: Request| {
        let svc = static_svc.clone();
        async move {
            let p = req.uri().path().to_string();
            if p.starts_with("/api/")
                || p == "/api"
                || p.starts_with("/reports/")
                || p == "/openapi.yaml"
                || p == "/openapi.json"
                || p == "/docs"
                || p.starts_with("/docs/")
                || p == "/healthz"
            {
                return StatusCode::NOT_FOUND.into_response();
            }
            match svc.oneshot(req).await {
                Ok(resp) => {
                    let mut out = resp.into_response();
                    if p.starts_with("/assets/") {
                        out.headers_mut().insert(
                            header::CACHE_CONTROL,
                            HeaderValue::from_static("public, max-age=31536000, immutable"),
                        );
                    } else {
                        out.headers_mut()
                            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
                    }
                    out
                }
                Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            }
        }
    };

    router.fallback(serve_spa)
}

const SCALAR_JS_GZ: &[u8] = include_bytes!("../../assets/scalar-api-reference.js.gz");

const SCALAR_OFFLINE_HTML: &str = r#"<!doctype html>
<html>
<head>
    <title>TestX API Docs</title>
    <meta charset="utf-8"/>
    <meta name="viewport" content="width=device-width, initial-scale=1"/>
</head>
<body>
<script>
(function () {
    // 禁用 Scalar 弹窗的 ViewTransition morph 动画：
    // Chromium 111–119 在顶层 <dialog> 关闭瞬间触发 document.startViewTransition() 存在 Blink 渲染进程崩溃缺陷，
    // 禁用后弹窗打开/关闭走普通 DOM 路径，无闪烁且彻底避免“网页崩溃”。
    try {
        if (typeof document === "object" && document !== null) {
            Object.defineProperty(document, "startViewTransition", {
                configurable: true,
                writable: true,
                value: undefined
            });
        }
    } catch (_) {}

    // 兼容纯内网旧版浏览器（如 Chrome 90–119 / Win7 Chrome 109 / 旧版 Edge）缺失的现代 Web/ES API
    if (typeof URL === "function" && typeof URL.canParse !== "function") {
        URL.canParse = function (url, base) {
            try {
                if (arguments.length < 2 || base === undefined) {
                    new URL(url);
                } else {
                    new URL(url, base);
                }
                return true;
            } catch (_) {
                return false;
            }
        };
    }
    if (typeof Object.hasOwn !== "function") {
        Object.hasOwn = function (obj, prop) {
            if (obj === null || obj === undefined) {
                throw new TypeError("Cannot convert undefined or null to object");
            }
            return Object.prototype.hasOwnProperty.call(Object(obj), prop);
        };
    }
    if (typeof Array.prototype.at !== "function") {
        Object.defineProperty(Array.prototype, "at", {
            configurable: true,
            writable: true,
            value: function (n) {
                var len = this.length >>> 0;
                var i = Math.trunc(n) || 0;
                if (i < 0) i += len;
                return i < 0 || i >= len ? undefined : this[i];
            }
        });
    }
    if (typeof String.prototype.at !== "function") {
        Object.defineProperty(String.prototype, "at", {
            configurable: true,
            writable: true,
            value: function (n) {
                var s = String(this);
                var len = s.length;
                var i = Math.trunc(n) || 0;
                if (i < 0) i += len;
                return i < 0 || i >= len ? undefined : s.charAt(i);
            }
        });
    }
    if (typeof Array.prototype.findLast !== "function") {
        Object.defineProperty(Array.prototype, "findLast", {
            configurable: true,
            writable: true,
            value: function (fn, thisArg) {
                for (var i = this.length - 1; i >= 0; i--) {
                    if (fn.call(thisArg, this[i], i, this)) return this[i];
                }
                return undefined;
            }
        });
    }
    if (typeof Array.prototype.findLastIndex !== "function") {
        Object.defineProperty(Array.prototype, "findLastIndex", {
            configurable: true,
            writable: true,
            value: function (fn, thisArg) {
                for (var i = this.length - 1; i >= 0; i--) {
                    if (fn.call(thisArg, this[i], i, this)) return i;
                }
                return -1;
            }
        });
    }
    if (typeof Array.prototype.toSorted !== "function") {
        Object.defineProperty(Array.prototype, "toSorted", {
            configurable: true,
            writable: true,
            value: function (cmp) {
                return Array.prototype.slice.call(this).sort(cmp);
            }
        });
    }
    if (typeof Array.prototype.toReversed !== "function") {
        Object.defineProperty(Array.prototype, "toReversed", {
            configurable: true,
            writable: true,
            value: function () {
                return Array.prototype.slice.call(this).reverse();
            }
        });
    }
    if (typeof Array.prototype.toSpliced !== "function") {
        Object.defineProperty(Array.prototype, "toSpliced", {
            configurable: true,
            writable: true,
            value: function () {
                var copy = Array.prototype.slice.call(this);
                Array.prototype.splice.apply(copy, arguments);
                return copy;
            }
        });
    }
    if (typeof Array.prototype.with !== "function") {
        Object.defineProperty(Array.prototype, "with", {
            configurable: true,
            writable: true,
            value: function (idx, val) {
                var copy = Array.prototype.slice.call(this);
                var i = Math.trunc(idx) || 0;
                if (i < 0) i += copy.length;
                if (i < 0 || i >= copy.length) throw new RangeError("Invalid index");
                copy[i] = val;
                return copy;
            }
        });
    }
    if (typeof AbortSignal === "function") {
        if (typeof AbortSignal.prototype.throwIfAborted !== "function") {
            AbortSignal.prototype.throwIfAborted = function () {
                if (this.aborted) {
                    throw this.reason !== undefined
                        ? this.reason
                        : new DOMException("Aborted", "AbortError");
                }
            };
        }
        if (typeof AbortSignal.timeout !== "function") {
            AbortSignal.timeout = function (ms) {
                var ctrl = new AbortController();
                setTimeout(function () {
                    ctrl.abort(new DOMException("Signal timed out", "TimeoutError"));
                }, ms);
                return ctrl.signal;
            };
        }
        if (typeof AbortSignal.any !== "function") {
            AbortSignal.any = function (signals) {
                var ctrl = new AbortController();
                var list = Array.from(signals || []);
                for (var i = 0; i < list.length; i++) {
                    if (list[i] && list[i].aborted) {
                        ctrl.abort(list[i].reason);
                        return ctrl.signal;
                    }
                }
                list.forEach(function (sig) {
                    if (sig && typeof sig.addEventListener === "function") {
                        sig.addEventListener("abort", function () {
                            ctrl.abort(sig.reason);
                        }, { once: true });
                    }
                });
                return ctrl.signal;
            };
        }
    }
    if (typeof globalThis.structuredClone !== "function") {
        globalThis.structuredClone = function clone(val, seen) {
            if (val === null || typeof val !== "object") return val;
            seen = seen || new WeakMap();
            if (seen.has(val)) return seen.get(val);
            if (val instanceof Date) return new Date(val.getTime());
            if (val instanceof RegExp) return new RegExp(val.source, val.flags);
            if (val instanceof Map) {
                var m = new Map();
                seen.set(val, m);
                val.forEach(function (v, k) { m.set(clone(k, seen), clone(v, seen)); });
                return m;
            }
            if (val instanceof Set) {
                var s = new Set();
                seen.set(val, s);
                val.forEach(function (v) { s.add(clone(v, seen)); });
                return s;
            }
            if (ArrayBuffer.isView(val)) {
                return new val.constructor(val.buffer.slice(val.byteOffset, val.byteOffset + val.byteLength));
            }
            if (val instanceof ArrayBuffer) return val.slice(0);
            if (Array.isArray(val)) {
                var arr = [];
                seen.set(val, arr);
                for (var i = 0; i < val.length; i++) arr[i] = clone(val[i], seen);
                return arr;
            }
            var out = {};
            seen.set(val, out);
            Object.keys(val).forEach(function (k) { out[k] = clone(val[k], seen); });
            return out;
        };
    }
})();
</script>
<script
        id="api-reference"
        type="application/json"
        data-configuration='{"telemetry":false,"withDefaultFonts":false,"hideClientButton":true,"agent":{"disabled":true},"proxyUrl":""}'>$spec</script>
<script src="/docs/scalar.js"></script>
</body>
</html>"#;

fn accepts_gzip(headers: &HeaderMap) -> bool {
    let Some(val) = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    val.split(',').any(|item| {
        let mut parts = item.split(';');
        let encoding = parts.next().unwrap_or("").trim();
        if !encoding.eq_ignore_ascii_case("gzip") {
            return false;
        }
        for param in parts {
            let mut kv = param.splitn(2, '=');
            let k = kv.next().unwrap_or("").trim();
            let v = kv.next().unwrap_or("").trim();
            if k.eq_ignore_ascii_case("q") {
                if let Ok(q) = v.parse::<f32>() {
                    return q > 0.0;
                }
            }
        }
        true
    })
}

async fn serve_scalar_js(headers: HeaderMap) -> Response<Body> {
    if accepts_gzip(&headers) {
        return (
            StatusCode::OK,
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/javascript; charset=utf-8"),
                ),
                (header::CONTENT_ENCODING, HeaderValue::from_static("gzip")),
                (header::VARY, HeaderValue::from_static("Accept-Encoding")),
                (
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("public, max-age=86400"),
                ),
            ],
            SCALAR_JS_GZ,
        )
            .into_response();
    }

    let mut decoder = GzDecoder::new(SCALAR_JS_GZ);
    let mut raw = Vec::new();
    if let Err(err) = decoder.read_to_end(&mut raw) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to decode scalar asset: {err}"),
        )
            .into_response();
    }

    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/javascript; charset=utf-8"),
            ),
            (header::VARY, HeaderValue::from_static("Accept-Encoding")),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=86400"),
            ),
        ],
        raw,
    )
        .into_response()
}

/// 将任意 Serialize 结构转为 CommandBus 所需的 `JsonMap`，并可附加键值对。
pub(crate) fn struct_to_payload<T: Serialize>(
    v: &T,
    extras: &[(&str, Value)],
) -> crate::command::JsonMap {
    let mut map = match serde_json::to_value(v) {
        Ok(Value::Object(m)) => m,
        _ => crate::command::JsonMap::new(),
    };
    for (k, val) in extras {
        if !k.is_empty() {
            map.insert((*k).to_string(), val.clone());
        }
    }
    map
}
