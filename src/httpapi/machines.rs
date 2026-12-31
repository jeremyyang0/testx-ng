use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{header, HeaderName, HeaderValue, Response, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::command::JsonMap;
use crate::domain;
use crate::httpapi::commands::web_command_context;
use crate::httpapi::{
    current_user_from_ext, current_user_id, default_keep_mode, default_limit_30, default_three_i32,
    struct_to_payload, ApiError, ApiJson, ApiResult, AppState, CurrentUser, SimpleAck,
};
use crate::serde_helpers::deserialize_null_default;
use crate::service::{BatchDeleteResultItem, BatchEditMachinesInput, BatchEditResultItem};

#[derive(Debug, Deserialize, ToSchema)]
pub struct MachineRegisterRequest {
    pub machine_code: String,
    #[serde(default = "default_three_i32")]
    pub protocol_version: i32,
    pub agent_instance_id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub agent_version: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub hostname: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub os_type: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub os_raw: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub arch: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub advertise_host: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub api_port: i32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub mac_address: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub mac_addresses: Vec<String>,
    #[serde(default)]
    pub rfb_available: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub console_token: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MachineRegisterResponse {
    pub machine_code: String,
    pub config_version: i32,
    pub heartbeat_interval_seconds: i32,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct MachineHeartbeatRequest {
    pub machine_code: String,
    #[serde(default = "default_three_i32")]
    pub protocol_version: i32,
    pub agent_instance_id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub agent_sync_version: i64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub execution_status: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub current_execution_id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub current_task_id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub screen_available: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub screen_reason: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub hostname: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub advertise_host: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub api_port: i32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub mac_address: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub mac_addresses: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub resources: domain::MachineResources,
    #[serde(default)]
    pub rfb_available: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub console_token: String,
    #[serde(default)]
    pub timestamp: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MachineHeartbeatResponse {
    pub ok: bool,
    pub cancel_execution_ids: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MachineListResponse {
    pub items: Vec<domain::Machine>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct MachineUpdateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hci_name_locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_ids: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct MachineTasksQuery {
    #[serde(default = "default_limit_30")]
    pub limit: i32,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MachineTasksResponse {
    pub items: Vec<domain::Task>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct MachineBatchEditRequest {
    pub machine_codes: Vec<String>,
    #[serde(default = "default_keep_mode")]
    pub project_mode: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub project_ids: Vec<String>,
    #[serde(default)]
    pub hci_power_policy: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub hci_name_locked: Option<bool>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MachineBatchEditResponse {
    pub items: Vec<BatchEditResultItem>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct MachineBatchDeleteRequest {
    pub machine_codes: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MachineBatchDeleteResponse {
    pub items: Vec<BatchDeleteResultItem>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct FavoriteListResponse {
    pub machine_codes: Vec<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/machines",
    operation_id = "list-machines",
    summary = "查询资源池测试机器列表（含项目归属、超融合状态与个人收藏）",
    tag = "Machines",
    responses((status = 200, body = MachineListResponse))
)]
async fn list_machines(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
) -> ApiResult<Json<MachineListResponse>> {
    let bridge = state.bridge()?;
    let items = bridge
        .list_machines()
        .await
        .map_err(|e| ApiError::internal(format!("查询机器列表失败: {e}")))?;
    let uid = current_user_id(&current_user_from_ext(cur));
    let enriched = bridge
        .enrich_machines(&uid, items.clone())
        .await
        .unwrap_or(items);
    Ok(Json(MachineListResponse { items: enriched }))
}

#[utoipa::path(
    get,
    path = "/api/v1/machines/{machine_code}",
    operation_id = "get-machine",
    summary = "查看单台测试机详情",
    tag = "Machines",
    params(("machine_code" = String, Path, description = "机器码")),
    responses((status = 200, body = domain::Machine))
)]
async fn get_machine(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(machine_code): Path<String>,
) -> ApiResult<Json<domain::Machine>> {
    let bridge = state.bridge()?;
    let m = bridge
        .get_machine(&machine_code)
        .await
        .map_err(|e| ApiError::from_service_error(e, "机器不存在"))?;
    let uid = current_user_id(&current_user_from_ext(cur));
    let enriched = bridge.enrich_machine(&uid, m.clone()).await.unwrap_or(m);
    Ok(Json(enriched))
}

#[utoipa::path(
    put,
    path = "/api/v1/machines/{machine_code}",
    operation_id = "update-machine",
    summary = "编辑测试机展示名、备注与所属项目",
    tag = "Machines",
    params(("machine_code" = String, Path, description = "机器码")),
    request_body = MachineUpdateRequest,
    responses((status = 200, body = domain::Machine))
)]
async fn update_machine(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(machine_code): Path<String>,
    ApiJson(body): ApiJson<MachineUpdateRequest>,
) -> ApiResult<Json<domain::Machine>> {
    let res = state
        .commands()?
        .run(
            "machine.update",
            &struct_to_payload(&body, &[("machine_code", json!(machine_code))]),
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let machine: domain::Machine = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(machine))
}

#[utoipa::path(
    delete,
    path = "/api/v1/machines/{machine_code}",
    operation_id = "delete-machine",
    summary = "删除测试机记录（若为超融合动态克隆机，则同步彻底删除对应超融合虚拟机，不进入回收站）",
    tag = "Machines",
    params(("machine_code" = String, Path, description = "机器码")),
    responses((status = 200, body = SimpleAck))
)]
async fn delete_machine(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(machine_code): Path<String>,
) -> ApiResult<Json<SimpleAck>> {
    let mut payload = JsonMap::new();
    payload.insert("machine_code".into(), json!(machine_code));
    let res = state
        .commands()?
        .run(
            "machine.delete",
            &payload,
            &web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    Ok(Json(SimpleAck {
        ok: true,
        message: res.message,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/machines/{machine_code}/tasks",
    operation_id = "list-machine-tasks",
    summary = "查询单台测试机的历史执行任务列表",
    tag = "Machines",
    params(
        ("machine_code" = String, Path, description = "机器码"),
        MachineTasksQuery
    ),
    responses((status = 200, body = MachineTasksResponse))
)]
async fn list_machine_tasks(
    State(state): State<AppState>,
    Path(machine_code): Path<String>,
    Query(q): Query<MachineTasksQuery>,
) -> ApiResult<Json<MachineTasksResponse>> {
    let limit = q.limit.clamp(1, 200) as usize;
    let items = state
        .bridge()?
        .list_tasks_by_machine(&machine_code, limit)
        .await
        .map_err(|e| ApiError::internal(format!("查询机器历史任务失败: {e}")))?;
    Ok(Json(MachineTasksResponse { items }))
}

#[utoipa::path(
    post,
    path = "/api/v1/machines/batch-delete",
    operation_id = "batch-delete-machines",
    summary = "批量删除测试机（超融合动态克隆机先原生批量断电关机，再并发彻底删除，不进入回收站）",
    tag = "Machines",
    request_body = MachineBatchDeleteRequest,
    responses((status = 200, body = MachineBatchDeleteResponse))
)]
async fn batch_delete_machines(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    ApiJson(body): ApiJson<MachineBatchDeleteRequest>,
) -> ApiResult<Json<MachineBatchDeleteResponse>> {
    let uid = current_user_id(&current_user_from_ext(cur));
    let items = state
        .bridge()?
        .batch_delete_machines_with_actor(&body.machine_codes, &uid)
        .await;
    Ok(Json(MachineBatchDeleteResponse { items }))
}

#[utoipa::path(
    post,
    path = "/api/v1/machines/batch-edit",
    operation_id = "batch-edit-machines",
    summary = "批量编辑测试机所属项目与超融合电源策略",
    tag = "Machines",
    request_body = MachineBatchEditRequest,
    responses((status = 200, body = MachineBatchEditResponse))
)]
async fn batch_edit_machines(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<MachineBatchEditRequest>,
) -> ApiResult<Json<MachineBatchEditResponse>> {
    let items = state
        .bridge()?
        .batch_edit_machines(BatchEditMachinesInput {
            machine_codes: body.machine_codes,
            project_mode: body.project_mode,
            project_ids: body.project_ids,
            hci_power_policy: body.hci_power_policy,
            description: body.description,
            hci_name_locked: body.hci_name_locked,
        })
        .await;
    Ok(Json(MachineBatchEditResponse { items }))
}

#[utoipa::path(
    get,
    path = "/api/v1/machines/favorites",
    operation_id = "list-favorite-machines",
    summary = "获取当前用户个人收藏的测试机清单",
    tag = "Machines",
    responses((status = 200, body = FavoriteListResponse))
)]
async fn list_favorite_machines(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
) -> ApiResult<Json<FavoriteListResponse>> {
    let uid = current_user_id(&current_user_from_ext(cur));
    let machine_codes = state
        .bridge()?
        .list_favorite_machine_codes(&uid)
        .await
        .map_err(|e| ApiError::internal(format!("查询收藏列表失败: {e}")))?;
    Ok(Json(FavoriteListResponse { machine_codes }))
}

#[utoipa::path(
    post,
    path = "/api/v1/machines/{machine_code}/favorite",
    operation_id = "add-favorite-machine",
    summary = "收藏测试机",
    tag = "Machines",
    params(("machine_code" = String, Path, description = "机器码")),
    responses((status = 200, body = SimpleAck))
)]
async fn add_favorite_machine(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(machine_code): Path<String>,
) -> ApiResult<Json<SimpleAck>> {
    let uid = current_user_id(&current_user_from_ext(cur));
    state
        .bridge()?
        .add_favorite_machine(&uid, &machine_code)
        .await
        .map_err(|e| ApiError::from_service_error(e, "机器不存在"))?;
    Ok(Json(SimpleAck {
        ok: true,
        message: String::new(),
    }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/machines/{machine_code}/favorite",
    operation_id = "remove-favorite-machine",
    summary = "取消收藏测试机",
    tag = "Machines",
    params(("machine_code" = String, Path, description = "机器码")),
    responses((status = 200, body = SimpleAck))
)]
async fn remove_favorite_machine(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(machine_code): Path<String>,
) -> ApiResult<Json<SimpleAck>> {
    let uid = current_user_id(&current_user_from_ext(cur));
    state
        .bridge()?
        .remove_favorite_machine(&uid, &machine_code)
        .await
        .map_err(|e| ApiError::from_service_error(e, "机器不存在"))?;
    Ok(Json(SimpleAck {
        ok: true,
        message: String::new(),
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/agent/machines/register",
    operation_id = "register-machine",
    summary = "PZAgent 启动注册机器信息与实例 ID",
    tag = "AgentBridge",
    request_body = MachineRegisterRequest,
    responses((status = 200, body = MachineRegisterResponse))
)]
async fn register_machine(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<MachineRegisterRequest>,
) -> ApiResult<Json<MachineRegisterResponse>> {
    let rfb_available = body.rfb_available;
    let console_token = body.console_token;
    let bridge = state.bridge()?;
    let m = bridge
        .register_machine(domain::Machine {
            machine_code: body.machine_code,
            protocol_version: body.protocol_version,
            agent_instance_id: body.agent_instance_id,
            agent_version: body.agent_version,
            hostname: body.hostname,
            os_type: body.os_type,
            os_raw: body.os_raw,
            arch: body.arch,
            advertise_host: body.advertise_host,
            api_port: body.api_port,
            mac_address: body.mac_address,
            mac_addresses: body.mac_addresses,
            screen_available: true,
            ..Default::default()
        })
        .await
        .map_err(|e| ApiError::from_service_error(e, "机器不存在"))?;
    bridge.update_agent_console_meta(&m.machine_code, rfb_available, &console_token);
    Ok(Json(MachineRegisterResponse {
        machine_code: m.machine_code,
        config_version: 1,
        heartbeat_interval_seconds: 10,
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/agent/machines/heartbeat",
    operation_id = "machine-heartbeat",
    summary = "PZAgent 周期心跳与资源上报",
    tag = "AgentBridge",
    request_body = MachineHeartbeatRequest,
    responses((status = 200, body = MachineHeartbeatResponse))
)]
async fn machine_heartbeat(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<MachineHeartbeatRequest>,
) -> ApiResult<Json<MachineHeartbeatResponse>> {
    let rfb_available = body.rfb_available;
    let console_token = body.console_token;
    let bridge = state.bridge()?;
    let (m, cancel_ids) = bridge
        .machine_heartbeat(domain::Machine {
            machine_code: body.machine_code,
            protocol_version: body.protocol_version,
            agent_instance_id: body.agent_instance_id,
            agent_sync_version: body.agent_sync_version,
            execution_status: body.execution_status,
            current_execution_id: body.current_execution_id,
            current_task_id: body.current_task_id,
            screen_available: body.screen_available,
            screen_reason: body.screen_reason,
            hostname: body.hostname,
            advertise_host: body.advertise_host,
            api_port: body.api_port,
            mac_address: body.mac_address,
            mac_addresses: body.mac_addresses,
            resources: body.resources,
            ..Default::default()
        })
        .await
        .map_err(|e| ApiError::from_service_error(e, "机器不存在"))?;
    bridge.update_agent_console_meta(&m.machine_code, rfb_available, &console_token);
    Ok(Json(MachineHeartbeatResponse {
        ok: true,
        cancel_execution_ids: cancel_ids,
    }))
}

pub fn openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_machines))
        .routes(routes!(list_favorite_machines))
        .routes(routes!(batch_edit_machines))
        .routes(routes!(batch_delete_machines))
        .routes(routes!(get_machine, update_machine, delete_machine))
        .routes(routes!(list_machine_tasks))
        .routes(routes!(add_favorite_machine, remove_favorite_machine))
        .routes(routes!(register_machine))
        .routes(routes!(machine_heartbeat))
}

// --- 原始流式透传到 PZAgent 控制面（维护模式 / 调试命令 / 文件浏览 / 自升级） ---

async fn resolve_agent_base(state: &AppState, code: &str) -> Result<String, Response<Body>> {
    let Ok(bridge) = state.bridge() else {
        return Err((StatusCode::INTERNAL_SERVER_ERROR, "BridgeService 未初始化").into_response());
    };
    let m = match bridge.get_machine(code).await {
        Ok(m) => m,
        Err(crate::service::ServiceError::NotFound(_)) => {
            return Err((
                StatusCode::NOT_FOUND,
                Json(json!({ "detail": format!("机器不存在: {code}") })),
            )
                .into_response());
        }
        Err(err) => {
            return Err(
                ApiError::from_service_error(err, &format!("机器不存在: {code}")).into_response(),
            );
        }
    };
    if m.advertise_host.trim().is_empty() || m.api_port <= 0 {
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({ "detail": "机器未上报有效控制面地址" })),
        )
            .into_response());
    }
    Ok(format!("http://{}:{}", m.advertise_host, m.api_port))
}

async fn proxy_to_agent(
    state: &AppState,
    code: &str,
    target_path: &str,
    use_stream_client: bool,
    req: Request,
) -> Response<Body> {
    let agent_base = match resolve_agent_base(state, code).await {
        Ok(base) => base,
        Err(resp) => return resp,
    };
    let mut target_url = format!("{agent_base}{target_path}");
    if let Some(q) = req.uri().query() {
        if !q.is_empty() {
            target_url.push('?');
            target_url.push_str(q);
        }
    }
    let method = reqwest::Method::from_bytes(req.method().as_str().as_bytes())
        .unwrap_or(reqwest::Method::GET);
    let content_type = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let content_length = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let client = if use_stream_client {
        &state.stream_client
    } else {
        &state.short_client
    };

    let mut out_req = client.request(method, &target_url);
    if let Some(ct) = content_type {
        out_req = out_req.header(header::CONTENT_TYPE, ct);
    }
    if let Some(cl) = content_length {
        out_req = out_req.header(header::CONTENT_LENGTH, cl);
    }
    out_req = out_req.body(reqwest::Body::wrap_stream(
        req.into_body().into_data_stream(),
    ));

    let resp = match out_req.send().await {
        Ok(r) => r,
        Err(err) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "ok": false, "detail": format!("连接 PZAgent 失败: {err}") })),
            )
                .into_response();
        }
    };

    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::OK);
    let mut builder = Response::builder().status(status);
    for name in [
        "content-type",
        "content-disposition",
        "content-length",
        "cache-control",
        "x-screen-width",
        "x-screen-height",
        "x-screen-monitors",
        "x-screen-backend",
    ] {
        if let Some(v) = resp.headers().get(name) {
            if let (Ok(hn), Ok(hv)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_bytes(v.as_bytes()),
            ) {
                builder = builder.header(hn, hv);
            }
        }
    }
    builder
        .body(Body::from_stream(resp.bytes_stream()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn proxy_maintenance(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(machine_code): Path<String>,
    body: axum::body::Bytes,
) -> Response<Body> {
    let mut payload = if body.iter().all(|b| b.is_ascii_whitespace()) {
        JsonMap::new()
    } else {
        match serde_json::from_slice::<serde_json::Value>(&body) {
            Ok(serde_json::Value::Object(map)) => map,
            Ok(_) => {
                return ApiError::unprocessable("维护模式请求体必须是 JSON 对象").into_response();
            }
            Err(e) => {
                return ApiError::unprocessable(format!("请求 JSON 格式不合法: {e}"))
                    .into_response();
            }
        }
    };
    payload.insert("machine_code".into(), json!(machine_code));
    let bus = match state.commands() {
        Ok(b) => b,
        Err(e) => return e.into_response(),
    };
    match bus
        .run(
            "machine.maintenance",
            &payload,
            &web_command_context(&state, cur),
        )
        .await
    {
        Ok(res) => Json(res.data.unwrap_or_else(|| json!({ "ok": true }))).into_response(),
        Err(e) => ApiError::from_command_error(e).into_response(),
    }
}

pub fn raw_ops_proxy_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/machines/{machine_code}/maintenance",
            post(proxy_maintenance),
        )
        .route(
            "/api/v1/machines/{machine_code}/debug/commands",
            post(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/debug/commands", true, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/debug/commands/{execution_id}/cancel",
            post(
                |State(state): State<AppState>,
                 Path((code, exec_id)): Path<(String, String)>,
                 req: Request| async move {
                    let target = format!("/api/v1/agent/debug/commands/{exec_id}/cancel");
                    proxy_to_agent(&state, &code, &target, false, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files/roots",
            get(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/files/roots", false, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files/list",
            get(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/files/list", false, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files/glob",
            get(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/files/glob", false, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files/grep",
            get(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/files/grep", false, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files/read",
            get(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/files/read", false, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files/write",
            post(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/files/write", false, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files/edit",
            post(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/files/edit", false, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/screenshot",
            get(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/screen/capture", false, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files/download",
            get(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/files/download", true, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files/upload",
            post(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/files/upload", true, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files/upload/init",
            post(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/files/upload/init", false, req)
                        .await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files/upload/{upload_id}/chunk",
            post(
                |State(state): State<AppState>,
                 Path((code, upload_id)): Path<(String, String)>,
                 req: Request| async move {
                    let target = format!("/api/v1/agent/files/upload/{upload_id}/chunk");
                    proxy_to_agent(&state, &code, &target, true, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files/upload/{upload_id}/complete",
            post(
                |State(state): State<AppState>,
                 Path((code, upload_id)): Path<(String, String)>,
                 req: Request| async move {
                    let target = format!("/api/v1/agent/files/upload/{upload_id}/complete");
                    proxy_to_agent(&state, &code, &target, false, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files/upload/{upload_id}",
            delete(
                |State(state): State<AppState>,
                 Path((code, upload_id)): Path<(String, String)>,
                 req: Request| async move {
                    let target = format!("/api/v1/agent/files/upload/{upload_id}");
                    proxy_to_agent(&state, &code, &target, false, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files/mkdir",
            post(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/files/mkdir", false, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files/rename",
            post(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/files/rename", false, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/files",
            delete(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/files", false, req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/{machine_code}/self-update",
            post(
                |State(state): State<AppState>, Path(code): Path<String>, req: Request| async move {
                    proxy_to_agent(&state, &code, "/api/v1/agent/self-update", true, req).await
                },
            ),
        )
        .layer(DefaultBodyLimit::disable())
}
