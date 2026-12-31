use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, Method, Response, StatusCode};
use axum::middleware::Next;
use axum::response::IntoResponse;
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use utoipa::openapi::OpenApi;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::domain;
use crate::httpapi::{
    current_user_from_ext, ApiError, ApiJson, ApiResult, AppState, CurrentUser, SimpleAck,
};
use crate::service::{AuthClaims, CreateUserInput, ServiceError, UpdateUserInput};

/// JWT 身份识别与 Casbin 接口级 RBAC 授权中间件：
/// - 放行非 /api/v1/*、Open Run (run_token)、Agent Bridge、登录、/auth/me 与控制台代理；
/// - 若请求携带 Bearer Token（含开放模式下主动登录普通账号），始终校验 Token 并按 Casbin 策略拦截；
/// - 若未携带 Token 且 TESTX_AUTH_ENABLED=true：若开启游客只读并命中只读白名单则放行，否则返回 401。
pub async fn auth_middleware(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response<Body> {
    let p = req.uri().path().to_string();
    let is_public_agent_download = req.method() == Method::GET
        && p.starts_with("/api/v1/agent-releases/")
        && p.ends_with("/download");
    let is_public_ai_share = (req.method() == Method::GET || req.method() == Method::HEAD)
        && p.starts_with("/api/v1/ai/public/shares/");
    if !p.starts_with("/api/v1/")
        || p == "/api/v1/auth/login"
        || p == "/api/v1/auth/me"
        || p == "/api/v1/ai/status"
        || p.starts_with("/api/v1/open/")
        || p.starts_with("/api/v1/agent/")
        || p.starts_with("/api/v1/machines/console-proxy/")
        || is_public_agent_download
        || is_public_ai_share
    {
        return next.run(req).await;
    }

    let auth_header = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let query_token = req
        .uri()
        .query()
        .and_then(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == "token")
                .map(|(_, v)| v.into_owned())
        })
        .unwrap_or_default();
    let token = extract_bearer_or_query_token(auth_header, &query_token);

    let is_self_auth_api = p == "/api/v1/auth/profile"
        || p == "/api/v1/auth/password"
        || p == "/api/v1/auth/users/search"
        || p == "/api/v1/machines/favorites"
        || (p.starts_with("/api/v1/machines/") && p.ends_with("/favorite"));
    let is_command_bus_api = p == "/api/v1/commands" || p.starts_with("/api/v1/commands/");
    let is_ai_api = p.starts_with("/api/v1/ai/") || p.starts_with("/api/v1/knowledge/");

    // 1. 携带 Token 时：无论是否开启 TESTX_AUTH_ENABLED，均严格校验 JWT 与 Casbin 策略
    if !token.is_empty() {
        let Some(ref auth) = state.auth else {
            return ApiError::unauthorized("未初始化鉴权服务").into_response();
        };
        let claims = match auth.verify(&token) {
            Ok(c) => c,
            Err(_) => {
                return ApiError::unauthorized("未登录或登录态已过期，请重新登录").into_response();
            }
        };
        if let Some(ref rbac) = state.rbac {
            if !claims.user_id.is_empty() {
                let user = match rbac.get_active_user(&claims.user_id).await {
                    Ok(u) => u,
                    Err(ServiceError::UserDisabled) => {
                        return ApiError::unauthorized("用户已被禁用，请联系管理员")
                            .into_response();
                    }
                    Err(ServiceError::Internal(m)) => {
                        return ApiError::service_unavailable(format!(
                            "认证服务暂时不可用，请稍后重试: {m}"
                        ))
                        .into_response();
                    }
                    Err(_) => {
                        return ApiError::unauthorized("用户不存在或登录态已失效").into_response();
                    }
                };
                if !is_self_auth_api && !is_command_bus_api && !is_ai_api {
                    let (eff_method, eff_path) =
                        canonical_rbac_target(req.method().as_str(), &p);
                    match rbac.enforce_api(&user, eff_method, eff_path.as_ref()).await {
                        Ok(true) => {}
                        Ok(false) => {
                            return ApiError::forbidden(format!(
                                "无权访问该接口: {} {}",
                                req.method().as_str().to_ascii_uppercase(),
                                p
                            ))
                            .into_response();
                        }
                        Err(_) => {
                            return ApiError::internal("权限策略校验失败").into_response();
                        }
                    }
                }
                req.extensions_mut().insert(CurrentUser(Some(user)));
            }
        }
        return next.run(req).await;
    }

    // 2. 未携带 Token：若未开启强制认证则按开放模式放行
    let auth_enabled = state.auth.as_ref().is_some_and(|a| a.enabled());
    if !auth_enabled {
        return next.run(req).await;
    }

    // 3. 开启强制认证但允许游客只读时：放行业务只读 GET 白名单及 CommandBus 入口
    let guest_read = state.auth.as_ref().is_some_and(|a| a.guest_read_enabled());
    if !is_self_auth_api && guest_read {
        if let Some(ref rbac) = state.rbac {
            if rbac.is_guest_read_allowed(req.method().as_str(), &p) {
                return next.run(req).await;
            }
            if is_command_bus_api && (req.method() == Method::GET || p.ends_with("/execute")) {
                return next.run(req).await;
            }
        }
    }

    ApiError::unauthorized("未登录或登录态已过期，请重新登录").into_response()
}

pub(crate) fn extract_bearer_or_query_token(auth_header: &str, query_token: &str) -> String {
    let raw = auth_header.trim();
    if raw.len() >= 7 && raw[..7].eq_ignore_ascii_case("bearer ") {
        let tok = raw[7..].trim();
        if !tok.is_empty() {
            return tok.to_string();
        }
    }
    query_token.trim().to_string()
}

/// 从 utoipa OpenAPI 3.1 文档自动扫描全部受控业务接口，并补充流式代理与分片下载接口。
pub fn collect_managed_apis(openapi: &OpenApi) -> Vec<domain::APIRoute> {
    let mut seen: HashMap<String, domain::APIRoute> = HashMap::new();
    let mut add = |method: &str, path: &str, summary: &str, tags: &str| {
        let m = method.trim().to_ascii_uppercase();
        let p = path.trim();
        if !p.starts_with("/api/v1/")
            || p.starts_with("/api/v1/auth/")
            || p.starts_with("/api/v1/ai/")
            || p.starts_with("/api/v1/knowledge/")
            || p.starts_with("/api/v1/open/")
            || p.starts_with("/api/v1/agent/")
            || p.starts_with("/api/v1/machines/console-proxy/")
            || p == "/api/v1/commands"
            || p.starts_with("/api/v1/commands/")
        {
            return;
        }
        let tags = if tags.trim().is_empty() {
            "未分类"
        } else {
            tags.trim()
        };
        let summary = if summary.trim().is_empty() {
            format!("{m} {p}")
        } else {
            summary.trim().to_string()
        };
        seen.insert(
            format!("{m} {p}"),
            domain::APIRoute {
                method: m,
                path: p.to_string(),
                summary,
                tags: tags.to_string(),
                ..Default::default()
            },
        );
    };

    for (path, item) in &openapi.paths.paths {
        let ops: [(&str, Option<&utoipa::openapi::path::Operation>); 7] = [
            ("GET", item.get.as_ref()),
            ("POST", item.post.as_ref()),
            ("PUT", item.put.as_ref()),
            ("PATCH", item.patch.as_ref()),
            ("DELETE", item.delete.as_ref()),
            ("OPTIONS", item.options.as_ref()),
            ("HEAD", item.head.as_ref()),
        ];
        for (method, op_opt) in ops {
            let Some(op) = op_opt else {
                continue;
            };
            let tag = op
                .tags
                .as_ref()
                .and_then(|ts| ts.first())
                .map(|s| s.as_str())
                .unwrap_or("未分类");
            let summary = op.summary.as_deref().unwrap_or_default();
            add(method, path, summary, tag);
        }
    }

    let extra: &[(&str, &str, &str, &str)] = &[
        (
            "GET",
            "/api/v1/tasks/{task_id}/logs/stream",
            "实时推送任务执行日志（SSE）",
            "Tasks",
        ),
        (
            "GET",
            "/api/v1/tasks/{task_id}/logs/download",
            "流式下载任务全量执行日志",
            "Tasks",
        ),
        (
            "GET",
            "/api/v1/tasks/{task_id}/shards/{shard_id}/download",
            "下载任务分片归档",
            "Tasks",
        ),
        (
            "POST",
            "/api/v1/machines/{machine_code}/maintenance",
            "切换测试机维护模式",
            "Machines",
        ),
        (
            "POST",
            "/api/v1/machines/{machine_code}/debug/commands",
            "测试机远程调试命令（NDJSON）",
            "Machines",
        ),
        (
            "POST",
            "/api/v1/machines/{machine_code}/debug/commands/{exec_id}/cancel",
            "中止测试机远程调试命令",
            "Machines",
        ),
        (
            "GET",
            "/api/v1/machines/{machine_code}/files/roots",
            "查看测试机磁盘根目录与快捷路径",
            "Machines",
        ),
        (
            "GET",
            "/api/v1/machines/{machine_code}/files/list",
            "浏览测试机工作区文件",
            "Machines",
        ),
        (
            "GET",
            "/api/v1/machines/{machine_code}/files/glob",
            "递归通配符查找测试机文件",
            "Machines",
        ),
        (
            "GET",
            "/api/v1/machines/{machine_code}/files/grep",
            "按关键词或正则检索测试机文件内容",
            "Machines",
        ),
        (
            "GET",
            "/api/v1/machines/{machine_code}/files/read",
            "分页读取测试机文本与日志文件",
            "Machines",
        ),
        (
            "POST",
            "/api/v1/machines/{machine_code}/files/write",
            "原子写入测试机文本文件",
            "Machines",
        ),
        (
            "POST",
            "/api/v1/machines/{machine_code}/files/edit",
            "局部替换编辑测试机文本文件",
            "Machines",
        ),
        (
            "GET",
            "/api/v1/machines/{machine_code}/screenshot",
            "实时截取测试机桌面屏幕截图",
            "Machines",
        ),
        (
            "POST",
            "/api/v1/machines/{machine_code}/files/mkdir",
            "在测试机工作区创建目录",
            "Machines",
        ),
        (
            "POST",
            "/api/v1/machines/{machine_code}/files/rename",
            "重命名测试机文件或目录",
            "Machines",
        ),
        (
            "DELETE",
            "/api/v1/machines/{machine_code}/files",
            "删除测试机工作区文件",
            "Machines",
        ),
        (
            "POST",
            "/api/v1/machines/{machine_code}/files/upload",
            "上传文件至测试机工作区",
            "Machines",
        ),
        (
            "GET",
            "/api/v1/machines/{machine_code}/files/download",
            "下载测试机工作区文件",
            "Machines",
        ),
        (
            "POST",
            "/api/v1/machines/{machine_code}/self-update",
            "触发测试机 PZAgent 原子自升级",
            "Machines",
        ),
        (
            "POST",
            "/api/v1/agent-releases/upload",
            "上传或替换托管的 PZAgent 二进制安装包",
            "AgentReleases",
        ),
    ];
    for &(m, p, s, t) in extra {
        add(m, p, s, t);
    }

    let mut out: Vec<domain::APIRoute> = seen.into_values().collect();
    out.sort_by(|a, b| {
        a.tags
            .cmp(&b.tags)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.method.cmp(&b.method))
    });
    out
}

// --- Auth & Self-Service Routes ---

#[derive(Debug, Deserialize, ToSchema)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LoginResponse {
    pub access_token: String,
    pub token_type: String,
    pub user: AuthClaims,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<domain::User>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub menus: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AuthMeResponse {
    pub auth_enabled: bool,
    pub guest_read_enabled: bool,
    pub authenticated: bool,
    pub guest: bool,
    pub username: String,
    pub role: String,
    pub is_superuser: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<domain::User>,
    pub menus: Vec<String>,
    pub permissions: Vec<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateSelfProfileRequest {
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub email: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ChangeSelfPasswordRequest {
    pub old_password: String,
    pub new_password: String,
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    operation_id = "auth-login",
    summary = "管理面多用户登录并换取 HS256 JWT",
    tag = "Auth",
    request_body = LoginRequest,
    responses((status = 200, body = LoginResponse))
)]
async fn auth_login(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<LoginRequest>,
) -> ApiResult<Json<LoginResponse>> {
    let auth = state
        .auth
        .as_ref()
        .ok_or_else(|| ApiError::internal("未初始化鉴权服务"))?;
    let (tok, claims, profile) = auth
        .login(&body.username, &body.password)
        .await
        .map_err(|e| match e {
            ServiceError::UserDisabled => ApiError::forbidden("该账号已被禁用，请联系管理员"),
            ServiceError::Internal(m) => {
                ApiError::service_unavailable(format!("认证服务暂时不可用: {m}"))
            }
            _ => ApiError::unauthorized("用户名或密码错误"),
        })?;
    let (menus, permissions) = match (&state.rbac, &profile) {
        (Some(rbac), Some(prof)) => rbac.effective_user_access(prof).await.unwrap_or_default(),
        _ => (Vec::new(), Vec::new()),
    };
    Ok(Json(LoginResponse {
        access_token: tok,
        token_type: "Bearer".to_string(),
        user: claims,
        profile,
        menus,
        permissions,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/auth/me",
    operation_id = "auth-me",
    summary = "查询当前鉴权模式、用户信息、可见菜单与接口权限码",
    tag = "Auth",
    responses((status = 200, body = AuthMeResponse))
)]
async fn auth_me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<AuthMeResponse>> {
    let auth_enabled = state.auth.as_ref().is_some_and(|a| a.enabled());
    let guest_read = state.auth.as_ref().is_some_and(|a| a.guest_read_enabled());
    let mut out = AuthMeResponse {
        auth_enabled,
        guest_read_enabled: guest_read,
        authenticated: false,
        guest: false,
        username: String::new(),
        role: String::new(),
        is_superuser: false,
        user: None,
        menus: Vec::new(),
        permissions: Vec::new(),
    };

    let auth_header = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let token = extract_bearer_or_query_token(auth_header, "");

    if !token.is_empty() {
        if let Some(ref auth) = state.auth {
            if let Ok(claims) = auth.verify(&token) {
                if let Some(ref rbac) = state.rbac {
                    if !claims.user_id.is_empty() {
                        match rbac.get_active_user(&claims.user_id).await {
                            Ok(u) => {
                                let (menus, perms) =
                                    rbac.effective_user_access(&u).await.unwrap_or_default();
                                out.authenticated = true;
                                out.username = u.username.clone();
                                out.role = claims.role;
                                out.is_superuser = u.is_superuser;
                                out.user = Some(u);
                                out.menus = menus;
                                out.permissions = perms;
                                return Ok(Json(out));
                            }
                            Err(ServiceError::Internal(m)) => {
                                return Err(ApiError::service_unavailable(format!(
                                    "认证服务暂时不可用: {m}"
                                )));
                            }
                            Err(_) => {}
                        }
                    } else {
                        out.authenticated = true;
                        out.username = claims.username;
                        out.role = claims.role;
                        out.is_superuser = claims.is_superuser;
                        return Ok(Json(out));
                    }
                } else {
                    out.authenticated = true;
                    out.username = claims.username;
                    out.role = claims.role;
                    out.is_superuser = claims.is_superuser;
                    return Ok(Json(out));
                }
            }
        }
    }

    if !auth_enabled {
        out.authenticated = true;
        out.username = "admin".to_string();
        out.role = "admin".to_string();
        out.is_superuser = true;
        if let Some(ref rbac) = state.rbac {
            let super_dummy = domain::User {
                is_superuser: true,
                is_active: true,
                ..Default::default()
            };
            let (menus, perms) = rbac
                .effective_user_access(&super_dummy)
                .await
                .unwrap_or_default();
            out.menus = menus;
            out.permissions = perms;
            if let Ok(users) = rbac.list_users().await {
                if let Some(first) = users.into_iter().next() {
                    out.username = first.username.clone();
                    out.user = Some(first);
                }
            }
        }
        return Ok(Json(out));
    }

    if guest_read {
        if let Some(ref rbac) = state.rbac {
            let (menus, perms) = rbac.guest_access();
            out.guest = true;
            out.username = "游客".to_string();
            out.role = "guest".to_string();
            out.menus = menus;
            out.permissions = perms;
        }
    }

    Ok(Json(out))
}

async fn resolve_self_user(
    state: &AppState,
    cur_user: Option<domain::User>,
) -> ApiResult<Option<domain::User>> {
    if cur_user.is_some() {
        return Ok(cur_user);
    }
    let auth_enabled = state.auth.as_ref().is_some_and(|a| a.enabled());
    if !auth_enabled {
        if let Some(ref rbac) = state.rbac {
            let users = rbac
                .list_users()
                .await
                .map_err(|e| ApiError::service_unavailable(format!("查询用户失败: {e}")))?;
            return Ok(users.into_iter().next());
        }
    }
    Ok(None)
}

#[utoipa::path(
    put,
    path = "/api/v1/auth/profile",
    operation_id = "auth-update-profile",
    summary = "更新当前登录用户的个人资料",
    tag = "Auth",
    request_body = UpdateSelfProfileRequest,
    responses((status = 200, body = domain::User))
)]
async fn auth_update_profile(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    ApiJson(body): ApiJson<UpdateSelfProfileRequest>,
) -> ApiResult<Json<domain::User>> {
    let rbac = state.rbac()?;
    let u = resolve_self_user(&state, current_user_from_ext(cur))
        .await?
        .ok_or_else(|| ApiError::unauthorized("请先登录"))?;
    let updated = rbac
        .update_self_profile(&u.id, &body.display_name, &body.email)
        .await
        .map_err(map_rbac_error)?;
    Ok(Json(updated))
}

#[utoipa::path(
    put,
    path = "/api/v1/auth/password",
    operation_id = "auth-change-password",
    summary = "修改当前登录用户的密码",
    tag = "Auth",
    request_body = ChangeSelfPasswordRequest,
    responses((status = 200, body = SimpleAck))
)]
async fn auth_change_password(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    ApiJson(body): ApiJson<ChangeSelfPasswordRequest>,
) -> ApiResult<Json<SimpleAck>> {
    let rbac = state.rbac()?;
    let u = resolve_self_user(&state, current_user_from_ext(cur))
        .await?
        .ok_or_else(|| ApiError::unauthorized("请先登录"))?;
    rbac.change_self_password(&u.id, &body.old_password, &body.new_password)
        .await
        .map_err(map_rbac_error)?;
    Ok(Json(SimpleAck {
        ok: true,
        message: "密码已更新".to_string(),
    }))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct UserCandidateItem {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub is_superuser: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct UserCandidateSearchResponse {
    pub items: Vec<UserCandidateItem>,
}

#[derive(Debug, Deserialize)]
struct UserSearchQuery {
    #[serde(default)]
    keyword: String,
}

#[utoipa::path(
    get,
    path = "/api/v1/auth/users/search",
    operation_id = "auth-search-users",
    summary = "按关键字检索活跃用户精简列表（供知识库成员授权使用）",
    tag = "Auth",
    responses((status = 200, body = UserCandidateSearchResponse))
)]
async fn auth_search_users(
    State(state): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<UserSearchQuery>,
) -> ApiResult<Json<UserCandidateSearchResponse>> {
    let rbac = state.rbac()?;
    let kw = q.keyword.trim().to_ascii_lowercase();
    let users = rbac.list_users().await.map_err(map_rbac_error)?;
    let items: Vec<UserCandidateItem> = users
        .into_iter()
        .filter(|u| u.is_active)
        .filter(|u| {
            kw.is_empty()
                || u.username.to_ascii_lowercase().contains(&kw)
                || u.display_name.to_ascii_lowercase().contains(&kw)
                || u.id.to_ascii_lowercase().contains(&kw)
        })
        .take(50)
        .map(|u| UserCandidateItem {
            id: u.id,
            username: u.username,
            display_name: u.display_name,
            is_superuser: u.is_superuser,
        })
        .collect();
    Ok(Json(UserCandidateSearchResponse { items }))
}

pub fn auth_openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(auth_login))
        .routes(routes!(auth_me))
        .routes(routes!(auth_update_profile))
        .routes(routes!(auth_change_password))
        .routes(routes!(auth_search_users))
}

// --- RBAC Management Routes (/api/v1/rbac/*) ---

#[derive(Debug, Serialize, ToSchema)]
pub struct RBACUserListResponse {
    pub items: Vec<domain::User>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateRBACUserRequest {
    pub username: String,
    #[serde(
        default,
        deserialize_with = "crate::serde_helpers::deserialize_null_default"
    )]
    pub display_name: String,
    #[serde(
        default,
        deserialize_with = "crate::serde_helpers::deserialize_null_default"
    )]
    pub email: String,
    pub password: String,
    #[serde(default)]
    pub is_active: Option<bool>,
    #[serde(
        default,
        deserialize_with = "crate::serde_helpers::deserialize_null_default"
    )]
    pub is_superuser: bool,
    #[serde(
        default,
        deserialize_with = "crate::serde_helpers::deserialize_null_default"
    )]
    pub role_ids: Vec<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateRBACUserRequest {
    #[serde(
        default,
        deserialize_with = "crate::serde_helpers::deserialize_null_default"
    )]
    pub display_name: String,
    #[serde(
        default,
        deserialize_with = "crate::serde_helpers::deserialize_null_default"
    )]
    pub email: String,
    #[serde(
        default,
        deserialize_with = "crate::serde_helpers::deserialize_null_default"
    )]
    pub is_active: bool,
    #[serde(
        default,
        deserialize_with = "crate::serde_helpers::deserialize_null_default"
    )]
    pub is_superuser: bool,
    #[serde(
        default,
        deserialize_with = "crate::serde_helpers::deserialize_null_default"
    )]
    pub role_ids: Vec<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ResetPasswordRequest {
    pub new_password: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RBACRoleListResponse {
    pub items: Vec<domain::Role>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateRBACRoleRequest {
    pub code: String,
    pub name: String,
    #[serde(
        default,
        deserialize_with = "crate::serde_helpers::deserialize_null_default"
    )]
    pub description: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateRBACRoleRequest {
    pub name: String,
    #[serde(
        default,
        deserialize_with = "crate::serde_helpers::deserialize_null_default"
    )]
    pub description: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateRolePermissionsRequest {
    #[serde(
        default,
        deserialize_with = "crate::serde_helpers::deserialize_null_default"
    )]
    pub menu_keys: Vec<String>,
    #[serde(
        default,
        deserialize_with = "crate::serde_helpers::deserialize_null_default"
    )]
    pub api_keys: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RBACMenusResponse {
    pub items: Vec<domain::MenuItem>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RBACAPIsResponse {
    pub items: Vec<domain::APIRoute>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SyncAPIsResponse {
    pub synced: usize,
}

#[utoipa::path(
    get,
    path = "/api/v1/rbac/users",
    operation_id = "rbac-list-users",
    summary = "查询用户列表及其绑定角色",
    tag = "RBAC",
    responses((status = 200, body = RBACUserListResponse))
)]
async fn rbac_list_users(State(state): State<AppState>) -> ApiResult<Json<RBACUserListResponse>> {
    let items = state.rbac()?.list_users().await.map_err(map_rbac_error)?;
    Ok(Json(RBACUserListResponse { items }))
}

#[utoipa::path(
    post,
    path = "/api/v1/rbac/users",
    operation_id = "rbac-create-user",
    summary = "创建用户并绑定角色",
    tag = "RBAC",
    request_body = CreateRBACUserRequest,
    responses((status = 201, body = domain::User))
)]
async fn rbac_create_user(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<CreateRBACUserRequest>,
) -> ApiResult<(StatusCode, Json<domain::User>)> {
    let u = state
        .rbac()?
        .create_user(CreateUserInput {
            username: body.username,
            display_name: body.display_name,
            email: body.email,
            password: body.password,
            is_active: body.is_active.unwrap_or(true),
            is_superuser: body.is_superuser,
            role_ids: body.role_ids,
        })
        .await
        .map_err(map_rbac_error)?;
    Ok((StatusCode::CREATED, Json(u)))
}

#[utoipa::path(
    put,
    path = "/api/v1/rbac/users/{id}",
    operation_id = "rbac-update-user",
    summary = "更新用户信息、状态与角色绑定",
    tag = "RBAC",
    params(("id" = String, Path, description = "用户 ID")),
    request_body = UpdateRBACUserRequest,
    responses((status = 200, body = domain::User))
)]
async fn rbac_update_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<UpdateRBACUserRequest>,
) -> ApiResult<Json<domain::User>> {
    let u = state
        .rbac()?
        .update_user(
            &id,
            UpdateUserInput {
                display_name: body.display_name,
                email: body.email,
                is_active: body.is_active,
                is_superuser: body.is_superuser,
                role_ids: body.role_ids,
            },
        )
        .await
        .map_err(map_rbac_error)?;
    Ok(Json(u))
}

#[utoipa::path(
    post,
    path = "/api/v1/rbac/users/{id}/reset-password",
    operation_id = "rbac-reset-user-password",
    summary = "管理员重置指定用户密码",
    tag = "RBAC",
    params(("id" = String, Path, description = "用户 ID")),
    request_body = ResetPasswordRequest,
    responses((status = 200, body = SimpleAck))
)]
async fn rbac_reset_user_password(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<ResetPasswordRequest>,
) -> ApiResult<Json<SimpleAck>> {
    state
        .rbac()?
        .reset_user_password(&id, &body.new_password)
        .await
        .map_err(map_rbac_error)?;
    Ok(Json(SimpleAck {
        ok: true,
        message: "密码已重置".to_string(),
    }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/rbac/users/{id}",
    operation_id = "rbac-delete-user",
    summary = "删除用户并清理其角色策略",
    tag = "RBAC",
    params(("id" = String, Path, description = "用户 ID")),
    responses((status = 204))
)]
async fn rbac_delete_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
    cur: Option<Extension<CurrentUser>>,
) -> ApiResult<StatusCode> {
    let operator_id = current_user_from_ext(cur).map(|u| u.id).unwrap_or_default();
    state
        .rbac()?
        .delete_user(&id, &operator_id)
        .await
        .map_err(map_rbac_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/api/v1/rbac/roles",
    operation_id = "rbac-list-roles",
    summary = "查询角色列表及授权统计",
    tag = "RBAC",
    responses((status = 200, body = RBACRoleListResponse))
)]
async fn rbac_list_roles(State(state): State<AppState>) -> ApiResult<Json<RBACRoleListResponse>> {
    let items = state.rbac()?.list_roles().await.map_err(map_rbac_error)?;
    Ok(Json(RBACRoleListResponse { items }))
}

#[utoipa::path(
    post,
    path = "/api/v1/rbac/roles",
    operation_id = "rbac-create-role",
    summary = "创建自定义角色",
    tag = "RBAC",
    request_body = CreateRBACRoleRequest,
    responses((status = 201, body = domain::Role))
)]
async fn rbac_create_role(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<CreateRBACRoleRequest>,
) -> ApiResult<(StatusCode, Json<domain::Role>)> {
    let r = state
        .rbac()?
        .create_role(&body.code, &body.name, &body.description)
        .await
        .map_err(map_rbac_error)?;
    Ok((StatusCode::CREATED, Json(r)))
}

#[utoipa::path(
    put,
    path = "/api/v1/rbac/roles/{id}",
    operation_id = "rbac-update-role",
    summary = "更新角色名称与说明",
    tag = "RBAC",
    params(("id" = String, Path, description = "角色 ID")),
    request_body = UpdateRBACRoleRequest,
    responses((status = 200, body = domain::Role))
)]
async fn rbac_update_role(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<UpdateRBACRoleRequest>,
) -> ApiResult<Json<domain::Role>> {
    let r = state
        .rbac()?
        .update_role(&id, &body.name, &body.description)
        .await
        .map_err(map_rbac_error)?;
    Ok(Json(r))
}

#[utoipa::path(
    delete,
    path = "/api/v1/rbac/roles/{id}",
    operation_id = "rbac-delete-role",
    summary = "删除自定义角色及其 Casbin 策略",
    tag = "RBAC",
    params(("id" = String, Path, description = "角色 ID")),
    responses((status = 204))
)]
async fn rbac_delete_role(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    state
        .rbac()?
        .delete_role(&id)
        .await
        .map_err(map_rbac_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/api/v1/rbac/roles/{id}/permissions",
    operation_id = "rbac-get-role-permissions",
    summary = "查询角色的菜单权限与接口权限清单",
    tag = "RBAC",
    params(("id" = String, Path, description = "角色 ID")),
    responses((status = 200, body = domain::RolePermissions))
)]
async fn rbac_get_role_permissions(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<domain::RolePermissions>> {
    let perms = state
        .rbac()?
        .get_role_permissions(&id)
        .await
        .map_err(map_rbac_error)?;
    Ok(Json(perms))
}

#[utoipa::path(
    put,
    path = "/api/v1/rbac/roles/{id}/permissions",
    operation_id = "rbac-set-role-permissions",
    summary = "保存角色的菜单权限与接口权限至 Casbin 策略表",
    tag = "RBAC",
    params(("id" = String, Path, description = "角色 ID")),
    request_body = UpdateRolePermissionsRequest,
    responses((status = 200, body = domain::RolePermissions))
)]
async fn rbac_set_role_permissions(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<UpdateRolePermissionsRequest>,
) -> ApiResult<Json<domain::RolePermissions>> {
    let perms = state
        .rbac()?
        .set_role_permissions(&id, &body.menu_keys, &body.api_keys)
        .await
        .map_err(map_rbac_error)?;
    Ok(Json(perms))
}

#[utoipa::path(
    get,
    path = "/api/v1/rbac/menus",
    operation_id = "rbac-list-menus",
    summary = "获取受控页面菜单目录",
    tag = "RBAC",
    responses((status = 200, body = RBACMenusResponse))
)]
async fn rbac_list_menus(State(state): State<AppState>) -> ApiResult<Json<RBACMenusResponse>> {
    let items = state.rbac()?.list_menus();
    Ok(Json(RBACMenusResponse { items }))
}

#[utoipa::path(
    get,
    path = "/api/v1/rbac/apis",
    operation_id = "rbac-list-apis",
    summary = "获取已同步的受控接口目录",
    tag = "RBAC",
    responses((status = 200, body = RBACAPIsResponse))
)]
async fn rbac_list_apis(State(state): State<AppState>) -> ApiResult<Json<RBACAPIsResponse>> {
    let items = state.rbac()?.list_apis().await.map_err(map_rbac_error)?;
    Ok(Json(RBACAPIsResponse { items }))
}

#[utoipa::path(
    post,
    path = "/api/v1/rbac/apis/sync",
    operation_id = "rbac-sync-apis",
    summary = "重新扫描 OpenAPI 与路由并同步受控接口清单",
    tag = "RBAC",
    responses((status = 200, body = SyncAPIsResponse))
)]
async fn rbac_sync_apis(State(state): State<AppState>) -> ApiResult<Json<SyncAPIsResponse>> {
    let synced = state.rbac()?.sync_apis().await.map_err(map_rbac_error)?;
    Ok(Json(SyncAPIsResponse { synced }))
}

pub fn rbac_openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(rbac_list_users, rbac_create_user))
        .routes(routes!(rbac_update_user, rbac_delete_user))
        .routes(routes!(rbac_reset_user_password))
        .routes(routes!(rbac_list_roles, rbac_create_role))
        .routes(routes!(rbac_update_role, rbac_delete_role))
        .routes(routes!(
            rbac_get_role_permissions,
            rbac_set_role_permissions
        ))
        .routes(routes!(rbac_list_menus))
        .routes(routes!(rbac_list_apis))
        .routes(routes!(rbac_sync_apis))
}

fn map_rbac_error(err: ServiceError) -> ApiError {
    match err {
        ServiceError::NotFound(_) => ApiError::not_found("资源不存在"),
        ServiceError::Conflict(_) => ApiError::conflict("用户名或角色标识/名称已存在"),
        ServiceError::InvalidInput(msg) => ApiError::bad_request(msg),
        ServiceError::Unauthorized => ApiError::unauthorized(err.to_string()),
        ServiceError::Forbidden | ServiceError::UserDisabled => {
            ApiError::forbidden(err.to_string())
        }
        other => ApiError::internal(other.to_string()),
    }
}

/// 将机器大文件分片上传子路由（init / chunk / complete / delete）统一映射回
/// `POST /api/v1/machines/{machine_code}/files/upload` 权限码，避免已有角色需重新授权。
fn canonical_rbac_target<'a>(method: &'a str, path: &'a str) -> (&'a str, std::borrow::Cow<'a, str>) {
    if path.starts_with("/api/v1/machines/") {
        if let Some(idx) = path.find("/files/upload/") {
            let base = format!("{}/files/upload", &path[..idx]);
            return ("POST", std::borrow::Cow::Owned(base));
        }
    }
    (method, std::borrow::Cow::Borrowed(path))
}

#[cfg(test)]
mod tests {
    use super::canonical_rbac_target;

    #[test]
    fn canonical_rbac_target_maps_chunked_upload_subroutes_to_base_upload_permission() {
        assert_eq!(
            canonical_rbac_target("POST", "/api/v1/machines/m1/files/upload/init"),
            ("POST", "/api/v1/machines/m1/files/upload".into())
        );
        assert_eq!(
            canonical_rbac_target("POST", "/api/v1/machines/m1/files/upload/abc123/chunk"),
            ("POST", "/api/v1/machines/m1/files/upload".into())
        );
        assert_eq!(
            canonical_rbac_target("POST", "/api/v1/machines/m1/files/upload/abc123/complete"),
            ("POST", "/api/v1/machines/m1/files/upload".into())
        );
        assert_eq!(
            canonical_rbac_target("DELETE", "/api/v1/machines/m1/files/upload/abc123"),
            ("POST", "/api/v1/machines/m1/files/upload".into())
        );
        assert_eq!(
            canonical_rbac_target("DELETE", "/api/v1/machines/m1/files"),
            ("DELETE", "/api/v1/machines/m1/files".into())
        );
    }
}
