use axum::body::Body;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{FromRequestParts, Path, Query, Request, State};
use axum::http::{header, Response, StatusCode};
use axum::response::IntoResponse;
use axum::routing::any;
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::domain;
use crate::hci::{
    supported_provider_types, ClusterHealth, ProviderTypeOption, ReconcilePreviewResult,
    ServerGroup, SyncResult,
};
use crate::httpapi::{
    current_user_from_ext, current_user_id, default_limit_50, default_true, ApiError, ApiJson,
    ApiResult, AppState, CurrentUser, OptJson, SimpleAck,
};
use crate::serde_helpers::deserialize_null_default;
use crate::service::{
    ClusterVMItem, CreateConsoleResult, HCIClusterUpsertInput, MachineHCIBindingInput,
    ServiceError,
};

#[derive(Debug, Serialize, ToSchema)]
pub struct HCIProviderTypesResponse {
    pub items: Vec<ProviderTypeOption>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct HCIClusterListResponse {
    pub items: Vec<domain::HCICluster>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct HCIClusterDeleteQuery {
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct HCIClusterRequest {
    pub name: String,
    #[serde(default)]
    pub provider_type: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub auth_type: String,
    #[serde(default)]
    pub auth_username: String,
    #[serde(default)]
    pub auth_secret: Option<String>,
    #[serde(default)]
    pub clear_auth_secret: bool,
    #[serde(default)]
    pub auth_header_name: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub extra_headers: BTreeMap<String, String>,
    #[serde(default)]
    pub clear_extra_headers: bool,
    #[serde(default)]
    pub provider_options: Option<BTreeMap<String, Value>>,
    #[serde(default)]
    pub verify_ssl: Option<bool>,
    #[serde(default)]
    pub timeout_seconds: Option<i32>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub auto_schedule_enabled: Option<bool>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub max_vcpu_budget: Option<i32>,
    #[serde(default)]
    pub max_memory_mb_budget: Option<i32>,
    #[serde(default)]
    pub max_running_vms: Option<i32>,
    #[serde(default)]
    pub min_free_vcpu_reserve: Option<i32>,
    #[serde(default)]
    pub min_free_memory_mb_reserve: Option<i32>,
    #[serde(default)]
    pub max_cpu_usage_percent: Option<f64>,
    #[serde(default)]
    pub max_concurrent_booting: Option<i32>,
    #[serde(default)]
    pub idle_shutdown_minutes: Option<i32>,
    #[serde(default)]
    pub min_boot_hold_minutes: Option<i32>,
    #[serde(default)]
    pub boot_timeout_seconds: Option<i32>,
    #[serde(default)]
    pub graceful_shutdown_timeout_seconds: Option<i32>,
    #[serde(default)]
    pub warm_standby_count: Option<i32>,
}

impl From<HCIClusterRequest> for HCIClusterUpsertInput {
    fn from(b: HCIClusterRequest) -> Self {
        Self {
            name: b.name,
            provider_type: b.provider_type,
            base_url: b.base_url,
            auth_type: b.auth_type,
            auth_username: b.auth_username,
            auth_secret: b.auth_secret,
            clear_auth_secret: b.clear_auth_secret,
            auth_header_name: b.auth_header_name,
            extra_headers: b.extra_headers,
            clear_extra_headers: b.clear_extra_headers,
            provider_options: b.provider_options,
            verify_ssl: b.verify_ssl,
            timeout_seconds: b.timeout_seconds,
            enabled: b.enabled,
            auto_schedule_enabled: b.auto_schedule_enabled,
            description: b.description,
            max_vcpu_budget: b.max_vcpu_budget,
            max_memory_mb_budget: b.max_memory_mb_budget,
            max_running_vms: b.max_running_vms,
            min_free_vcpu_reserve: b.min_free_vcpu_reserve,
            min_free_memory_mb_reserve: b.min_free_memory_mb_reserve,
            max_cpu_usage_percent: b.max_cpu_usage_percent,
            max_concurrent_booting: b.max_concurrent_booting,
            idle_shutdown_minutes: b.idle_shutdown_minutes,
            min_boot_hold_minutes: b.min_boot_hold_minutes,
            boot_timeout_seconds: b.boot_timeout_seconds,
            graceful_shutdown_timeout_seconds: b.graceful_shutdown_timeout_seconds,
            warm_standby_count: b.warm_standby_count,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct HCIClusterTestResponse {
    pub health: ClusterHealth,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity: Option<domain::HCICapacitySnapshot>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct HCICapacityQuery {
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct HCIGroupsResponse {
    pub items: Vec<ServerGroup>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct HCIVMsResponse {
    pub items: Vec<ClusterVMItem>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct HCISyncRequest {
    #[serde(default)]
    pub auto_bind: bool,
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct HCIOpsQuery {
    #[serde(default = "default_limit_50")]
    pub limit: i32,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct HCIOpsResponse {
    pub items: Vec<domain::HCIPowerOperation>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct MachineHCIBindingRequest {
    #[serde(default)]
    pub cluster_id: String,
    #[serde(default)]
    pub vm_id: String,
    #[serde(default)]
    pub vm_name: String,
    #[serde(default)]
    pub power_policy: String,
    #[serde(default)]
    pub vcpu: i32,
    #[serde(default)]
    pub memory_mb: i32,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct MachinePowerActionRequest {
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct MachineConsoleCreateRequest {
    #[serde(default = "default_true")]
    pub auto_wake: bool,
    #[serde(default)]
    pub read_only: Option<bool>,
}

impl Default for MachineConsoleCreateRequest {
    fn default() -> Self {
        Self {
            auto_wake: true,
            read_only: None,
        }
    }
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct MachineConsoleHeartbeatRequest {
    #[serde(default)]
    pub read_only: Option<bool>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct HCIClusterSummaryItem {
    pub id: String,
    pub name: String,
    pub provider_type: String,
    pub enabled: bool,
    pub auto_schedule_enabled: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct HCIClusterSummaryResponse {
    pub items: Vec<HCIClusterSummaryItem>,
}

// --- 系统管理：超融合集群管理 ---

#[utoipa::path(
    get,
    path = "/api/v1/system/hci-clusters/provider-types",
    operation_id = "list-hci-provider-types",
    summary = "查询支持的超融合南向驱动与鉴权方式",
    tag = "HCI",
    responses((status = 200, body = HCIProviderTypesResponse))
)]
async fn list_hci_provider_types() -> Json<HCIProviderTypesResponse> {
    Json(HCIProviderTypesResponse {
        items: supported_provider_types(),
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/system/hci-clusters",
    operation_id = "list-hci-clusters",
    summary = "查询已接入的超融合集群列表",
    tag = "HCI",
    responses((status = 200, body = HCIClusterListResponse))
)]
async fn list_hci_clusters(
    State(state): State<AppState>,
) -> ApiResult<Json<HCIClusterListResponse>> {
    let items = state
        .hci()?
        .list_clusters()
        .await
        .map_err(|e| ApiError::internal(format!("查询超融合集群失败: {e}")))?;
    Ok(Json(HCIClusterListResponse { items }))
}

#[utoipa::path(
    post,
    path = "/api/v1/system/hci-clusters",
    operation_id = "create-hci-cluster",
    summary = "新增超融合集群配置",
    tag = "HCI",
    request_body = HCIClusterRequest,
    responses((status = 200, body = domain::HCICluster))
)]
async fn create_hci_cluster(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<HCIClusterRequest>,
) -> ApiResult<Json<domain::HCICluster>> {
    let c = state
        .hci()?
        .create_cluster(body.into())
        .await
        .map_err(|e| match e {
            ServiceError::Conflict(_) => ApiError::conflict("集群名称已存在"),
            other => ApiError::bad_request(other.to_string()),
        })?;
    Ok(Json(c))
}

#[utoipa::path(
    get,
    path = "/api/v1/system/hci-clusters/{cluster_id}",
    operation_id = "get-hci-cluster",
    summary = "查看超融合集群详情",
    tag = "HCI",
    params(("cluster_id" = String, Path, description = "集群 ID")),
    responses((status = 200, body = domain::HCICluster))
)]
async fn get_hci_cluster(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
) -> ApiResult<Json<domain::HCICluster>> {
    let c = state
        .hci()?
        .get_cluster(&cluster_id)
        .await
        .map_err(|e| ApiError::from_service_error(e, "超融合集群不存在"))?;
    Ok(Json(c))
}

#[utoipa::path(
    put,
    path = "/api/v1/system/hci-clusters/{cluster_id}",
    operation_id = "update-hci-cluster",
    summary = "更新超融合集群配置与弹性策略",
    tag = "HCI",
    params(("cluster_id" = String, Path, description = "集群 ID")),
    request_body = HCIClusterRequest,
    responses((status = 200, body = domain::HCICluster))
)]
async fn update_hci_cluster(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
    ApiJson(body): ApiJson<HCIClusterRequest>,
) -> ApiResult<Json<domain::HCICluster>> {
    let c = state
        .hci()?
        .update_cluster(&cluster_id, body.into())
        .await
        .map_err(|e| match e {
            ServiceError::NotFound(_) => ApiError::not_found("超融合集群不存在"),
            ServiceError::Conflict(_) => ApiError::conflict("集群名称已被占用"),
            other => ApiError::bad_request(other.to_string()),
        })?;
    Ok(Json(c))
}

#[utoipa::path(
    delete,
    path = "/api/v1/system/hci-clusters/{cluster_id}",
    operation_id = "delete-hci-cluster",
    summary = "删除超融合集群（force=true 时自动解绑关联测试机）",
    tag = "HCI",
    params(
        ("cluster_id" = String, Path, description = "集群 ID"),
        HCIClusterDeleteQuery
    ),
    responses((status = 200, body = SimpleAck))
)]
async fn delete_hci_cluster(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
    Query(q): Query<HCIClusterDeleteQuery>,
) -> ApiResult<Json<SimpleAck>> {
    state
        .hci()?
        .delete_cluster(&cluster_id, q.force)
        .await
        .map_err(|e| ApiError::from_service_error(e, "超融合集群不存在"))?;
    Ok(Json(SimpleAck {
        ok: true,
        message: "超融合集群已删除".to_string(),
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/system/hci-clusters/{cluster_id}/test",
    operation_id = "test-hci-cluster",
    summary = "测试超融合集群连通性、分组范围与算力容量",
    tag = "HCI",
    params(("cluster_id" = String, Path, description = "集群 ID")),
    responses((status = 200, body = HCIClusterTestResponse))
)]
async fn test_hci_cluster(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
) -> ApiResult<Json<HCIClusterTestResponse>> {
    let (health, capacity) = state
        .hci()?
        .test_cluster(&cluster_id)
        .await
        .map_err(|e| match e {
            ServiceError::NotFound(_) => ApiError::not_found("超融合集群不存在"),
            other => ApiError::bad_gateway(other.to_string()),
        })?;
    Ok(Json(HCIClusterTestResponse { health, capacity }))
}

#[utoipa::path(
    get,
    path = "/api/v1/system/hci-clusters/{cluster_id}/capacity",
    operation_id = "get-hci-cluster-capacity",
    summary = "查询超融合集群实时或缓存算力容量",
    tag = "HCI",
    params(
        ("cluster_id" = String, Path, description = "集群 ID"),
        HCICapacityQuery
    ),
    responses((status = 200, body = domain::HCICapacitySnapshot))
)]
async fn get_hci_cluster_capacity(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
    Query(q): Query<HCICapacityQuery>,
) -> ApiResult<Json<domain::HCICapacitySnapshot>> {
    let snap = state
        .hci()?
        .get_cluster_capacity(&cluster_id, q.refresh)
        .await
        .map_err(|e| match e {
            ServiceError::NotFound(_) => ApiError::not_found("超融合集群不存在"),
            other => ApiError::bad_gateway(other.to_string()),
        })?;
    Ok(Json(snap))
}

#[utoipa::path(
    get,
    path = "/api/v1/system/hci-clusters/{cluster_id}/groups",
    operation_id = "list-hci-cluster-groups",
    summary = "获取超融合集群云主机资源分组树",
    tag = "HCI",
    params(("cluster_id" = String, Path, description = "集群 ID")),
    responses((status = 200, body = HCIGroupsResponse))
)]
async fn list_hci_cluster_groups(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
) -> ApiResult<Json<HCIGroupsResponse>> {
    let items = state
        .hci()?
        .list_cluster_groups(&cluster_id)
        .await
        .map_err(|e| ApiError::bad_gateway(e.to_string()))?;
    Ok(Json(HCIGroupsResponse { items }))
}

#[utoipa::path(
    get,
    path = "/api/v1/system/hci-clusters/{cluster_id}/vms",
    operation_id = "list-hci-cluster-vms",
    summary = "查询超融合集群受控分组内的虚拟机清单与绑定状态",
    tag = "HCI",
    params(("cluster_id" = String, Path, description = "集群 ID")),
    responses((status = 200, body = HCIVMsResponse))
)]
async fn list_hci_cluster_vms(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
) -> ApiResult<Json<HCIVMsResponse>> {
    let items = state
        .hci()?
        .list_cluster_vms(&cluster_id)
        .await
        .map_err(|e| ApiError::bad_gateway(e.to_string()))?;
    Ok(Json(HCIVMsResponse { items }))
}

#[utoipa::path(
    post,
    path = "/api/v1/system/hci-clusters/{cluster_id}/sync",
    operation_id = "sync-hci-cluster",
    summary = "同步超融合虚拟机状态并可选执行 MAC 强一致自动绑定",
    tag = "HCI",
    params(("cluster_id" = String, Path, description = "集群 ID")),
    request_body = HCISyncRequest,
    responses((status = 200, body = SyncResult))
)]
async fn sync_hci_cluster(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
    OptJson(body): OptJson<HCISyncRequest>,
) -> ApiResult<Json<SyncResult>> {
    let res = state
        .hci()?
        .sync_cluster(&cluster_id, body.auto_bind)
        .await
        .map_err(|e| ApiError::bad_gateway(e.to_string()))?;
    Ok(Json(res))
}

#[utoipa::path(
    get,
    path = "/api/v1/system/hci-clusters/{cluster_id}/operations",
    operation_id = "list-hci-cluster-operations",
    summary = "查询超融合集群电源操作流水记录",
    tag = "HCI",
    params(
        ("cluster_id" = String, Path, description = "集群 ID"),
        HCIOpsQuery
    ),
    responses((status = 200, body = HCIOpsResponse))
)]
async fn list_hci_cluster_operations(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
    Query(q): Query<HCIOpsQuery>,
) -> ApiResult<Json<HCIOpsResponse>> {
    let limit = q.limit.clamp(1, 200) as usize;
    let items = state
        .hci()?
        .list_power_operations(&cluster_id, limit)
        .await
        .map_err(|e| ApiError::internal(format!("查询电源操作流水失败: {e}")))?;
    Ok(Json(HCIOpsResponse { items }))
}

#[utoipa::path(
    post,
    path = "/api/v1/system/hci-clusters/{cluster_id}/reconcile-preview",
    operation_id = "preview-hci-reconcile",
    summary = "弹性电源编排 Dry-Run 演练预览（无副作用）",
    tag = "HCI",
    params(("cluster_id" = String, Path, description = "集群 ID")),
    responses((status = 200, body = ReconcilePreviewResult))
)]
async fn preview_hci_reconcile(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
) -> ApiResult<Json<ReconcilePreviewResult>> {
    let res = state
        .hci()?
        .preview_reconcile(&cluster_id)
        .await
        .map_err(|e| ApiError::bad_gateway(e.to_string()))?;
    Ok(Json(res))
}

#[utoipa::path(
    post,
    path = "/api/v1/system/hci-clusters/{cluster_id}/reconcile",
    operation_id = "run-hci-reconcile",
    summary = "立即触发一轮超融合弹性电源编排",
    tag = "HCI",
    params(("cluster_id" = String, Path, description = "集群 ID")),
    responses((status = 200, body = ReconcilePreviewResult))
)]
async fn run_hci_reconcile(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
) -> ApiResult<Json<ReconcilePreviewResult>> {
    let res = state
        .hci()?
        .reconcile_cluster(&cluster_id)
        .await
        .map_err(|e| ApiError::bad_gateway(e.to_string()))?;
    Ok(Json(res))
}

// --- 测试机级超融合绑定、电源控制与远程控制台 ---

#[utoipa::path(
    get,
    path = "/api/v1/machines/hci/clusters",
    operation_id = "list-machine-hci-clusters",
    summary = "获取已启用的超融合集群摘要（供测试机绑定下拉选择）",
    tag = "Machines",
    responses((status = 200, body = HCIClusterSummaryResponse))
)]
async fn list_machine_hci_clusters(
    State(state): State<AppState>,
) -> ApiResult<Json<HCIClusterSummaryResponse>> {
    let clusters = state
        .hci()?
        .list_clusters()
        .await
        .map_err(|e| ApiError::internal(format!("查询超融合集群失败: {e}")))?;
    let items = clusters
        .into_iter()
        .filter(|c| c.enabled)
        .map(|c| HCIClusterSummaryItem {
            id: c.id,
            name: c.name,
            provider_type: c.provider_type,
            enabled: c.enabled,
            auto_schedule_enabled: c.auto_schedule_enabled,
        })
        .collect();
    Ok(Json(HCIClusterSummaryResponse { items }))
}

#[utoipa::path(
    get,
    path = "/api/v1/machines/hci/clusters/{cluster_id}/vms",
    operation_id = "list-machine-hci-cluster-vms",
    summary = "查询指定集群下的虚拟机清单（供测试机绑定下拉选择）",
    tag = "Machines",
    params(("cluster_id" = String, Path, description = "集群 ID")),
    responses((status = 200, body = HCIVMsResponse))
)]
async fn list_machine_hci_cluster_vms(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
) -> ApiResult<Json<HCIVMsResponse>> {
    let items = state
        .hci()?
        .list_cluster_vms(&cluster_id)
        .await
        .map_err(|e| ApiError::bad_gateway(e.to_string()))?;
    Ok(Json(HCIVMsResponse { items }))
}

#[utoipa::path(
    put,
    path = "/api/v1/machines/{machine_code}/hci-binding",
    operation_id = "update-machine-hci-binding",
    summary = "绑定或解绑测试机超融合虚拟机与电源策略",
    tag = "Machines",
    params(("machine_code" = String, Path, description = "机器码")),
    request_body = MachineHCIBindingRequest,
    responses((status = 200, body = domain::Machine))
)]
async fn update_machine_hci_binding(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(machine_code): Path<String>,
    ApiJson(body): ApiJson<MachineHCIBindingRequest>,
) -> ApiResult<Json<domain::Machine>> {
    let mut saved = state
        .hci()?
        .update_machine_hci_binding(
            &machine_code,
            MachineHCIBindingInput {
                cluster_id: body.cluster_id,
                vm_id: body.vm_id,
                vm_name: body.vm_name,
                power_policy: body.power_policy,
                vcpu: body.vcpu,
                memory_mb: body.memory_mb,
            },
        )
        .await
        .map_err(|e| ApiError::from_service_error(e, "机器不存在"))?;
    if let Some(ref bridge) = state.bridge {
        let uid = current_user_id(&current_user_from_ext(cur));
        if let Ok(enriched) = bridge.enrich_machine(&uid, saved.clone()).await {
            saved = enriched;
        }
    }
    Ok(Json(saved))
}

#[utoipa::path(
    post,
    path = "/api/v1/machines/{machine_code}/power-on",
    operation_id = "power-on-machine",
    summary = "手动拉起超融合测试机开机",
    tag = "Machines",
    params(("machine_code" = String, Path, description = "机器码")),
    request_body = MachinePowerActionRequest,
    responses((status = 200, body = domain::HCIPowerOperation))
)]
async fn power_on_machine(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(machine_code): Path<String>,
    OptJson(body): OptJson<MachinePowerActionRequest>,
) -> ApiResult<Json<domain::HCIPowerOperation>> {
    let uid = current_user_id(&current_user_from_ext(cur));
    let op = state
        .hci()?
        .power_on_machine(&machine_code, &body.reason, &uid)
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(Json(op))
}

#[utoipa::path(
    post,
    path = "/api/v1/machines/{machine_code}/power-off",
    operation_id = "power-off-machine",
    summary = "手动关闭超融合测试机（支持强制断电）",
    tag = "Machines",
    params(("machine_code" = String, Path, description = "机器码")),
    request_body = MachinePowerActionRequest,
    responses((status = 200, body = domain::HCIPowerOperation))
)]
async fn power_off_machine(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(machine_code): Path<String>,
    OptJson(body): OptJson<MachinePowerActionRequest>,
) -> ApiResult<Json<domain::HCIPowerOperation>> {
    let uid = current_user_id(&current_user_from_ext(cur));
    let op = state
        .hci()?
        .power_off_machine(&machine_code, body.force, &body.reason, &uid)
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(Json(op))
}

#[utoipa::path(
    post,
    path = "/api/v1/machines/{machine_code}/reboot",
    operation_id = "reboot-machine",
    summary = "手动重启超融合测试机（支持强制重启）",
    tag = "Machines",
    params(("machine_code" = String, Path, description = "机器码")),
    request_body = MachinePowerActionRequest,
    responses((status = 200, body = domain::HCIPowerOperation))
)]
async fn reboot_machine(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(machine_code): Path<String>,
    OptJson(body): OptJson<MachinePowerActionRequest>,
) -> ApiResult<Json<domain::HCIPowerOperation>> {
    let uid = current_user_id(&current_user_from_ext(cur));
    let op = state
        .hci()?
        .reboot_machine(&machine_code, body.force, &body.reason, &uid)
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(Json(op))
}

#[utoipa::path(
    post,
    path = "/api/v1/machines/{machine_code}/console",
    operation_id = "open-machine-console",
    summary = "创建超融合虚拟机同源 noVNC 远程控制台会话（支持关机自动唤醒与观摩只读）",
    tag = "Machines",
    params(("machine_code" = String, Path, description = "机器码")),
    request_body = MachineConsoleCreateRequest,
    responses((status = 200, body = CreateConsoleResult))
)]
async fn open_machine_console(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(machine_code): Path<String>,
    OptJson(body): OptJson<MachineConsoleCreateRequest>,
) -> ApiResult<Json<CreateConsoleResult>> {
    let uid = current_user_id(&current_user_from_ext(cur));
    let res = state
        .hci()?
        .open_machine_console(&machine_code, &uid, body.auto_wake, body.read_only)
        .await
        .map_err(|e| ApiError::from_service_error(e, "机器不存在"))?;
    Ok(Json(res))
}

#[utoipa::path(
    post,
    path = "/api/v1/machines/{machine_code}/console/{session_id}/heartbeat",
    operation_id = "heartbeat-machine-console",
    summary = "续约控制台防关机活跃保护锁并同步观摩只读模式",
    tag = "Machines",
    params(
        ("machine_code" = String, Path, description = "机器码"),
        ("session_id" = String, Path, description = "控制台会话 ID")
    ),
    request_body = MachineConsoleHeartbeatRequest,
    responses((status = 200, body = SimpleAck))
)]
async fn heartbeat_machine_console(
    State(state): State<AppState>,
    Path((_machine_code, session_id)): Path<(String, String)>,
    OptJson(body): OptJson<MachineConsoleHeartbeatRequest>,
) -> ApiResult<Json<SimpleAck>> {
    let sess = state
        .hci()?
        .console_proxy()
        .heartbeat_session(&session_id, body.read_only)
        .await;
    if sess.is_none() {
        return Err(ApiError::not_found("控制台会话已过期"));
    }
    Ok(Json(SimpleAck {
        ok: true,
        message: String::new(),
    }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/machines/{machine_code}/console/{session_id}",
    operation_id = "close-machine-console",
    summary = "关闭远程控制台会话并释放活跃保护锁",
    tag = "Machines",
    params(
        ("machine_code" = String, Path, description = "机器码"),
        ("session_id" = String, Path, description = "控制台会话 ID")
    ),
    responses((status = 200, body = SimpleAck))
)]
async fn close_machine_console(
    State(state): State<AppState>,
    Path((_machine_code, session_id)): Path<(String, String)>,
) -> ApiResult<Json<SimpleAck>> {
    state
        .hci()?
        .console_proxy()
        .close_session(&session_id)
        .await;
    Ok(Json(SimpleAck {
        ok: true,
        message: String::new(),
    }))
}

pub fn openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_hci_provider_types))
        .routes(routes!(list_hci_clusters, create_hci_cluster))
        .routes(routes!(
            get_hci_cluster,
            update_hci_cluster,
            delete_hci_cluster
        ))
        .routes(routes!(test_hci_cluster))
        .routes(routes!(get_hci_cluster_capacity))
        .routes(routes!(list_hci_cluster_groups))
        .routes(routes!(list_hci_cluster_vms))
        .routes(routes!(sync_hci_cluster))
        .routes(routes!(list_hci_cluster_operations))
        .routes(routes!(preview_hci_reconcile))
        .routes(routes!(run_hci_reconcile))
        .routes(routes!(list_machine_hci_clusters))
        .routes(routes!(list_machine_hci_cluster_vms))
        .routes(routes!(update_machine_hci_binding))
        .routes(routes!(power_on_machine))
        .routes(routes!(power_off_machine))
        .routes(routes!(reboot_machine))
        .routes(routes!(open_machine_console))
        .routes(routes!(heartbeat_machine_console))
        .routes(routes!(close_machine_console))
}

// --- 同源控制台 HTTP + WebSocket 反向代理 ---

async fn handle_console_proxy(
    state: AppState,
    session_id: String,
    subpath: String,
    req: Request,
) -> Response<Body> {
    let Ok(hci) = state.hci() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "HCI 未启用").into_response();
    };
    let proxy = hci.console_proxy();

    let is_ws = req
        .headers()
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));

    let raw_query = req.uri().query().map(|s| s.to_string());
    if is_ws {
        let (mut parts, _body) = req.into_parts();
        let headers = parts.headers.clone();
        match WebSocketUpgrade::from_request_parts(&mut parts, &state).await {
            Ok(ws) => {
                return proxy
                    .serve_websocket(ws, session_id, subpath, raw_query, headers)
                    .await;
            }
            Err(err) => return err.into_response(),
        }
    }

    let method = req.method().clone();
    let headers = req.headers().clone();
    let body_bytes = axum::body::to_bytes(req.into_body(), 16 * 1024 * 1024)
        .await
        .unwrap_or_default();
    proxy
        .serve_http(
            &session_id,
            &subpath,
            method,
            raw_query.as_deref(),
            &headers,
            body_bytes,
        )
        .await
}

pub fn raw_console_proxy_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/machines/console-proxy/{session_id}/entry",
            any(
                |State(state): State<AppState>, Path(sid): Path<String>, req: Request| async move {
                    handle_console_proxy(state, sid, "entry".to_string(), req).await
                },
            ),
        )
        .route(
            "/api/v1/machines/console-proxy/{session_id}/{*subpath}",
            any(
                |State(state): State<AppState>,
                 Path((sid, subpath)): Path<(String, String)>,
                 req: Request| async move {
                    let sub = subpath.trim_start_matches('/').to_string();
                    handle_console_proxy(state, sid, sub, req).await
                },
            ),
        )
}
