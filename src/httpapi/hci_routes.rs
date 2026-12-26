use axum::body::Body;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{FromRequestParts, Path, Query, Request, State};
use axum::http::{header, Response, StatusCode};
use axum::response::IntoResponse;
use axum::routing::any;
use axum::{Extension, Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::domain;
use crate::hci::{
    supported_provider_types, CloneLimits, ClusterHealth, ManualCloneInput, ProviderTypeOption,
    ReconcilePreviewResult, ServerGroup, SyncResult, TemplateWithStats, VMSnapshotInfo,
};
use crate::httpapi::{
    current_user_from_ext, current_user_id, default_limit_50, default_true, ApiError, ApiJson,
    ApiResult, AppState, CurrentUser, OptJson, SimpleAck,
};
use crate::serde_helpers::deserialize_null_default;
use crate::service::{
    ClusterVMItem, CreateConsoleResult, HCIClusterUpsertInput, HCIVmTemplateUpsertInput,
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
    #[serde(default)]
    pub default_policy: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct HCISnapshotsResponse {
    pub items: Vec<VMSnapshotInfo>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct HCITemplatesResponse {
    pub items: Vec<TemplateWithStats>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct HCIVmTemplateRequest {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub source_vm_id: String,
    #[serde(default)]
    pub source_vm_name: String,
    #[serde(default)]
    pub source_snapshot_id: Option<String>,
    #[serde(default)]
    pub source_snapshot_name: Option<String>,
    #[serde(default)]
    pub os_type: String,
    #[serde(default)]
    pub clone_type: String,
    #[serde(default)]
    pub name_prefix: String,
    #[serde(default)]
    pub project_ids: Option<Vec<String>>,
    #[serde(default)]
    pub target_group_id: Option<String>,
    #[serde(default)]
    pub default_power_policy: String,
    #[serde(default)]
    pub default_vcpu: Option<i32>,
    #[serde(default)]
    pub min_vcpu: Option<i32>,
    #[serde(default)]
    pub max_vcpu: Option<i32>,
    #[serde(default)]
    pub default_memory_mb: Option<i32>,
    #[serde(default)]
    pub min_memory_mb: Option<i32>,
    #[serde(default)]
    pub max_memory_mb: Option<i32>,
    #[serde(default)]
    pub max_cloned_vms: Option<i32>,
    #[serde(default)]
    pub max_concurrent_cloning: Option<i32>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub auto_scale_enabled: Option<bool>,
    #[serde(default)]
    pub reclaim_mode: String,
    #[serde(default)]
    pub reclaim_idle_hours: Option<i32>,
    #[serde(default)]
    pub reclaim_force_delete: Option<bool>,
    #[serde(default)]
    pub description: Option<String>,
}

impl From<HCIVmTemplateRequest> for HCIVmTemplateUpsertInput {
    fn from(b: HCIVmTemplateRequest) -> Self {
        Self {
            name: b.name,
            source_vm_id: b.source_vm_id,
            source_vm_name: b.source_vm_name,
            source_snapshot_id: b.source_snapshot_id,
            source_snapshot_name: b.source_snapshot_name,
            os_type: b.os_type,
            clone_type: b.clone_type,
            name_prefix: b.name_prefix,
            project_ids: b.project_ids,
            target_group_id: b.target_group_id,
            default_power_policy: b.default_power_policy,
            default_vcpu: b.default_vcpu,
            min_vcpu: b.min_vcpu,
            max_vcpu: b.max_vcpu,
            default_memory_mb: b.default_memory_mb,
            min_memory_mb: b.min_memory_mb,
            max_memory_mb: b.max_memory_mb,
            max_cloned_vms: b.max_cloned_vms,
            max_concurrent_cloning: b.max_concurrent_cloning,
            enabled: b.enabled,
            auto_scale_enabled: b.auto_scale_enabled,
            reclaim_mode: b.reclaim_mode,
            reclaim_idle_hours: b.reclaim_idle_hours,
            reclaim_force_delete: b.reclaim_force_delete,
            description: b.description,
        }
    }
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct HCIManualCloneRequest {
    #[serde(default)]
    pub count: i32,
    #[serde(default)]
    pub clone_type: String,
    #[serde(default)]
    pub name_prefix: String,
    #[serde(default)]
    pub project_ids: Option<Vec<String>>,
    #[serde(default)]
    pub power_policy: String,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct HCICloneOpsResponse {
    pub items: Vec<domain::HCICloneOperation>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct MachineHCISpecRequest {
    pub vcpu: i32,
    pub memory_mb: i32,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MachineHCISpecResponse {
    pub machine: domain::Machine,
    pub operation: domain::HCICloneOperation,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct MachineHCIDestroyQuery {
    #[serde(default)]
    pub force_delete: bool,
    #[serde(default)]
    pub reason: String,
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

#[derive(Debug, Default, Deserialize, Serialize, ToSchema)]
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

#[derive(Debug, Default, Deserialize, Serialize, ToSchema)]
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
    /// 控制台通道选择：`auto`（默认，超融合优先，未绑定则自动走 Agent 内置 RFB）、`hci`、`agent`
    #[serde(default)]
    pub channel: Option<String>,
}

impl Default for MachineConsoleCreateRequest {
    fn default() -> Self {
        Self {
            auto_wake: true,
            read_only: None,
            channel: None,
        }
    }
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct MachineConsoleHeartbeatRequest {
    #[serde(default)]
    pub read_only: Option<bool>,
    /// 触发一次非增量 VNC 全帧刷新（FramebufferUpdateRequest incremental=0，只读安全）
    #[serde(default)]
    pub refresh_frame: bool,
    /// 触发一次无害显示器唤醒（发送 Shift_L 轻触 + 全帧刷新；仅非观摩只读模式生效）
    #[serde(default)]
    pub wake_display: bool,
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
            other => ApiError::from_service_error(other, ""),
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
            other => ApiError::from_service_error(other, "超融合集群不存在"),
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
    let default_policy = if body.default_policy.trim().is_empty() {
        None
    } else {
        Some(body.default_policy.as_str())
    };
    let res = state
        .hci()?
        .sync_cluster(&cluster_id, body.auto_bind, default_policy)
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

#[utoipa::path(
    get,
    path = "/api/v1/system/hci-clusters/{cluster_id}/clone-limits",
    operation_id = "get-hci-clone-limits",
    summary = "查询集群动态克隆与改配核数/内存上限（单宿主机上限 + 实时余量）",
    tag = "HCI",
    params(
        ("cluster_id" = String, Path, description = "集群 ID"),
        HCICapacityQuery
    ),
    responses((status = 200, body = CloneLimits))
)]
async fn get_hci_clone_limits(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
    Query(q): Query<HCICapacityQuery>,
) -> ApiResult<Json<CloneLimits>> {
    let limits = state
        .hci()?
        .get_clone_limits(&cluster_id, q.refresh)
        .await
        .map_err(|e| match e {
            ServiceError::NotFound(_) => ApiError::not_found("超融合集群不存在"),
            other => ApiError::bad_gateway(other.to_string()),
        })?;
    Ok(Json(limits))
}

#[utoipa::path(
    get,
    path = "/api/v1/system/hci-clusters/{cluster_id}/vms/{vm_id}/snapshots",
    operation_id = "list-hci-vm-snapshots",
    summary = "查询超融合虚拟机可用快照列表",
    tag = "HCI",
    params(
        ("cluster_id" = String, Path, description = "集群 ID"),
        ("vm_id" = String, Path, description = "虚拟机 ID")
    ),
    responses((status = 200, body = HCISnapshotsResponse))
)]
async fn list_hci_vm_snapshots(
    State(state): State<AppState>,
    Path((cluster_id, vm_id)): Path<(String, String)>,
) -> ApiResult<Json<HCISnapshotsResponse>> {
    let items = state
        .hci()?
        .list_vm_snapshots(&cluster_id, &vm_id)
        .await
        .map_err(|e| ApiError::bad_gateway(e.to_string()))?;
    Ok(Json(HCISnapshotsResponse { items }))
}

#[utoipa::path(
    get,
    path = "/api/v1/system/hci-clusters/{cluster_id}/templates",
    operation_id = "list-hci-vm-templates",
    summary = "查询集群动态克隆模板列表与实时克隆配额统计",
    tag = "HCI",
    params(("cluster_id" = String, Path, description = "集群 ID")),
    responses((status = 200, body = HCITemplatesResponse))
)]
async fn list_hci_vm_templates(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
) -> ApiResult<Json<HCITemplatesResponse>> {
    let items = state
        .hci()?
        .list_templates(&cluster_id)
        .await
        .map_err(|e| ApiError::from_service_error(e, "超融合集群不存在"))?;
    Ok(Json(HCITemplatesResponse { items }))
}

#[utoipa::path(
    post,
    path = "/api/v1/system/hci-clusters/{cluster_id}/templates",
    operation_id = "create-hci-vm-template",
    summary = "新增超融合动态克隆模板",
    tag = "HCI",
    params(("cluster_id" = String, Path, description = "集群 ID")),
    request_body = HCIVmTemplateRequest,
    responses((status = 200, body = domain::HCIVmTemplate))
)]
async fn create_hci_vm_template(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
    ApiJson(body): ApiJson<HCIVmTemplateRequest>,
) -> ApiResult<Json<domain::HCIVmTemplate>> {
    let tpl = state
        .hci()?
        .create_template(&cluster_id, body.into())
        .await
        .map_err(|e| match e {
            ServiceError::NotFound(_) => ApiError::not_found("超融合集群不存在"),
            ServiceError::Conflict(_) => ApiError::conflict("同集群下模板名称已存在"),
            other => ApiError::from_service_error(other, "超融合集群不存在"),
        })?;
    Ok(Json(tpl))
}

#[utoipa::path(
    put,
    path = "/api/v1/system/hci-clusters/{cluster_id}/templates/{template_id}",
    operation_id = "update-hci-vm-template",
    summary = "更新超融合动态克隆模板配置",
    tag = "HCI",
    params(
        ("cluster_id" = String, Path, description = "集群 ID"),
        ("template_id" = String, Path, description = "克隆模板 ID")
    ),
    request_body = HCIVmTemplateRequest,
    responses((status = 200, body = domain::HCIVmTemplate))
)]
async fn update_hci_vm_template(
    State(state): State<AppState>,
    Path((cluster_id, template_id)): Path<(String, String)>,
    ApiJson(body): ApiJson<HCIVmTemplateRequest>,
) -> ApiResult<Json<domain::HCIVmTemplate>> {
    let tpl = state
        .hci()?
        .update_template(&cluster_id, &template_id, body.into())
        .await
        .map_err(|e| match e {
            ServiceError::NotFound(_) => ApiError::not_found("克隆模板不存在"),
            ServiceError::Conflict(_) => ApiError::conflict("同集群下模板名称已存在"),
            other => ApiError::from_service_error(other, "克隆模板不存在"),
        })?;
    Ok(Json(tpl))
}

#[utoipa::path(
    delete,
    path = "/api/v1/system/hci-clusters/{cluster_id}/templates/{template_id}",
    operation_id = "delete-hci-vm-template",
    summary = "删除超融合动态克隆模板",
    tag = "HCI",
    params(
        ("cluster_id" = String, Path, description = "集群 ID"),
        ("template_id" = String, Path, description = "克隆模板 ID")
    ),
    responses((status = 200, body = SimpleAck))
)]
async fn delete_hci_vm_template(
    State(state): State<AppState>,
    Path((cluster_id, template_id)): Path<(String, String)>,
) -> ApiResult<Json<SimpleAck>> {
    state
        .hci()?
        .delete_template(&cluster_id, &template_id)
        .await
        .map_err(|e| ApiError::from_service_error(e, "克隆模板不存在"))?;
    Ok(Json(SimpleAck {
        ok: true,
        message: "克隆模板已删除".to_string(),
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/system/hci-clusters/{cluster_id}/templates/{template_id}/clone",
    operation_id = "manual-clone-hci-template",
    summary = "按动态克隆模板发起一次或批量克隆扩容",
    tag = "HCI",
    params(
        ("cluster_id" = String, Path, description = "集群 ID"),
        ("template_id" = String, Path, description = "克隆模板 ID")
    ),
    request_body = HCIManualCloneRequest,
    responses((status = 200, body = HCICloneOpsResponse))
)]
async fn manual_clone_hci_template(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path((cluster_id, template_id)): Path<(String, String)>,
    OptJson(body): OptJson<HCIManualCloneRequest>,
) -> ApiResult<Json<HCICloneOpsResponse>> {
    let uid = current_user_id(&current_user_from_ext(cur));
    let items = state
        .hci()?
        .manual_clone_from_template(
            &cluster_id,
            &template_id,
            ManualCloneInput {
                count: body.count.max(1),
                clone_type: body.clone_type,
                name_prefix: body.name_prefix,
                project_ids: body.project_ids,
                power_policy: body.power_policy,
                reason: body.reason,
                user_id: uid,
            },
        )
        .await
        .map_err(|e| ApiError::from_service_error(e, "克隆模板不存在"))?;
    Ok(Json(HCICloneOpsResponse { items }))
}

#[utoipa::path(
    get,
    path = "/api/v1/system/hci-clusters/{cluster_id}/clone-operations",
    operation_id = "list-hci-clone-operations",
    summary = "查询超融合集群动态克隆、改配与销毁回收流水",
    tag = "HCI",
    params(
        ("cluster_id" = String, Path, description = "集群 ID"),
        HCIOpsQuery
    ),
    responses((status = 200, body = HCICloneOpsResponse))
)]
async fn list_hci_clone_operations(
    State(state): State<AppState>,
    Path(cluster_id): Path<String>,
    Query(q): Query<HCIOpsQuery>,
) -> ApiResult<Json<HCICloneOpsResponse>> {
    let limit = q.limit.clamp(1, 200) as usize;
    let items = state
        .hci()?
        .list_clone_operations(&cluster_id, limit)
        .await
        .map_err(|e| ApiError::internal(format!("查询克隆操作流水失败: {e}")))?;
    Ok(Json(HCICloneOpsResponse { items }))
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
    let res = state
        .commands()?
        .run(
            "machine.hci_binding",
            &crate::httpapi::struct_to_payload(&body, &[("machine_code", json!(machine_code))]),
            &crate::httpapi::commands::web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let machine: domain::Machine = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(machine))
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
    let res = state
        .commands()?
        .run(
            "machine.power_on",
            &crate::httpapi::struct_to_payload(&body, &[("machine_code", json!(machine_code))]),
            &crate::httpapi::commands::web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let op: domain::HCIPowerOperation = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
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
    let res = state
        .commands()?
        .run(
            "machine.power_off",
            &crate::httpapi::struct_to_payload(&body, &[("machine_code", json!(machine_code))]),
            &crate::httpapi::commands::web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let op: domain::HCIPowerOperation = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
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
    let res = state
        .commands()?
        .run(
            "machine.reboot",
            &crate::httpapi::struct_to_payload(&body, &[("machine_code", json!(machine_code))]),
            &crate::httpapi::commands::web_command_context(&state, cur),
        )
        .await
        .map_err(ApiError::from_command_error)?;
    let op: domain::HCIPowerOperation = serde_json::from_value(res.data.unwrap_or_default())
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(op))
}

#[utoipa::path(
    post,
    path = "/api/v1/machines/{machine_code}/console",
    operation_id = "open-machine-console",
    summary = "创建同源远程桌面会话（支持超融合 noVNC 与 PZAgent 内置 RFB 双通道及观摩只读）",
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
    let agent_meta = state
        .bridge
        .as_ref()
        .and_then(|b| b.get_agent_console_meta(&machine_code));
    let res = state
        .hci()?
        .open_machine_console(
            &machine_code,
            &uid,
            body.auto_wake,
            body.read_only,
            body.channel.as_deref(),
            agent_meta,
        )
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
    let proxy = state.hci()?.console_proxy();
    let sess = proxy.heartbeat_session(&session_id, body.read_only).await;
    if sess.is_none() {
        return Err(ApiError::not_found("控制台会话已过期"));
    }
    if body.wake_display {
        let _ = proxy.trigger_console_action(&session_id, true).await;
    } else if body.refresh_frame {
        let _ = proxy.trigger_console_action(&session_id, false).await;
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

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct MachineTerminalCreateRequest {
    /// 指定 Shell（auto / powershell / cmd / pwsh / bash / sh）
    #[serde(default)]
    pub shell: Option<String>,
    /// 初始工作目录（留空使用 PZAgent 默认工作区）
    #[serde(default)]
    pub cwd: Option<String>,
    /// 初始列宽（20~500）
    #[serde(default)]
    pub cols: Option<u16>,
    /// 初始行数（5~200）
    #[serde(default)]
    pub rows: Option<u16>,
    /// 可选：附着到目标机已存在的托管交互终端会话 ID（用于只读围观或接管 AI 终端）
    #[serde(default)]
    pub attach_session_id: Option<String>,
    /// 可选：附着模式是否为只读围观（默认 false）
    #[serde(default)]
    pub readonly: Option<bool>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MachineTerminalSessionResponse {
    pub session_id: String,
    pub machine_code: String,
    pub machine_name: String,
    pub proxy_url: String,
    pub protocol: String,
    pub shell: String,
    pub expires_at: DateTime<Utc>,
}

#[utoipa::path(
    post,
    path = "/api/v1/machines/{machine_code}/terminal",
    operation_id = "open-machine-terminal",
    summary = "创建测试机交互式远程终端 WebSocket 代理会话（ConPTY / POSIX PTY / Win7 兼容）",
    tag = "Machines",
    params(("machine_code" = String, Path, description = "机器码")),
    request_body = MachineTerminalCreateRequest,
    responses((status = 200, body = MachineTerminalSessionResponse))
)]
async fn open_machine_terminal(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(machine_code): Path<String>,
    OptJson(body): OptJson<MachineTerminalCreateRequest>,
) -> ApiResult<Json<MachineTerminalSessionResponse>> {
    let uid = current_user_id(&current_user_from_ext(cur));
    let bridge = state.bridge()?;
    let m = bridge
        .get_machine(&machine_code)
        .await
        .map_err(|e| ApiError::from_service_error(e, "机器不存在"))?;
    if m.agent_status != "online" || m.advertise_host.trim().is_empty() || m.api_port <= 0 {
        return Err(ApiError::bad_request(
            "目标机 PZAgent 当前离线或未上报有效控制面地址，无法开启交互式终端",
        ));
    }
    let console_token = bridge
        .get_agent_console_meta(&machine_code)
        .map(|meta| meta.console_token)
        .unwrap_or_default();
    if console_token.trim().is_empty() {
        return Err(ApiError::bad_request(
            "目标机 PZAgent 暂未上报交互终端鉴权票据，请将 PZAgent 升级至 1.3.0 及以上版本",
        ));
    }
    let requested_shell = body
        .shell
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| {
            if m.os_type.eq_ignore_ascii_case("linux") {
                "bash".to_string()
            } else {
                "powershell".to_string()
            }
        });
    let sess = state
        .hci()?
        .console_proxy()
        .create_agent_terminal_session_with_attach(
            &m,
            &console_token,
            &uid,
            Some(&requested_shell),
            body.cwd.as_deref(),
            body.cols,
            body.rows,
            body.attach_session_id.as_deref(),
            body.readonly.unwrap_or(false),
        )
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?;

    Ok(Json(MachineTerminalSessionResponse {
        session_id: sess.session_id.clone(),
        machine_code: sess.machine_code.clone(),
        machine_name: sess.machine_name.clone(),
        proxy_url: sess.ws_proxy_url(),
        protocol: sess.protocol.clone(),
        shell: requested_shell,
        expires_at: sess.expires_at,
    }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/machines/{machine_code}/terminal/{session_id}",
    operation_id = "close-machine-terminal",
    summary = "关闭测试机交互式远程终端会话并释放活跃保护锁",
    tag = "Machines",
    params(
        ("machine_code" = String, Path, description = "机器码"),
        ("session_id" = String, Path, description = "终端会话 ID")
    ),
    responses((status = 200, body = SimpleAck))
)]
async fn close_machine_terminal(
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

#[utoipa::path(
    put,
    path = "/api/v1/machines/{machine_code}/hci-spec",
    operation_id = "resize-machine-hci-spec",
    summary = "关机态调整测试机超融合虚拟机 CPU 核数与内存大小",
    tag = "Machines",
    params(("machine_code" = String, Path, description = "机器码")),
    request_body = MachineHCISpecRequest,
    responses((status = 200, body = MachineHCISpecResponse))
)]
async fn resize_machine_hci_spec(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(machine_code): Path<String>,
    ApiJson(body): ApiJson<MachineHCISpecRequest>,
) -> ApiResult<Json<MachineHCISpecResponse>> {
    let uid = current_user_id(&current_user_from_ext(cur));
    let (mut machine, operation) = state
        .hci()?
        .resize_machine_spec(&machine_code, body.vcpu, body.memory_mb, &body.reason, &uid)
        .await
        .map_err(|e| ApiError::from_service_error(e, "机器不存在"))?;
    if let Some(ref bridge) = state.bridge {
        if let Ok(enriched) = bridge.enrich_machine(&uid, machine.clone()).await {
            machine = enriched;
        }
    }
    Ok(Json(MachineHCISpecResponse { machine, operation }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/machines/{machine_code}/hci-clone",
    operation_id = "destroy-machine-hci-clone",
    summary = "安全销毁动态克隆生成的测试机（铁律禁止销毁存量机与模板源机）",
    tag = "Machines",
    params(
        ("machine_code" = String, Path, description = "机器码"),
        MachineHCIDestroyQuery
    ),
    responses((status = 200, body = domain::HCICloneOperation))
)]
async fn destroy_machine_hci_clone(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    Path(machine_code): Path<String>,
    Query(q): Query<MachineHCIDestroyQuery>,
) -> ApiResult<Json<domain::HCICloneOperation>> {
    let uid = current_user_id(&current_user_from_ext(cur));
    let op = state
        .hci()?
        .destroy_cloned_machine(&machine_code, q.force_delete, &q.reason, &uid)
        .await
        .map_err(|e| ApiError::from_service_error(e, "机器不存在"))?;
    Ok(Json(op))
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
        .routes(routes!(get_hci_clone_limits))
        .routes(routes!(list_hci_vm_snapshots))
        .routes(routes!(list_hci_vm_templates, create_hci_vm_template))
        .routes(routes!(update_hci_vm_template, delete_hci_vm_template))
        .routes(routes!(manual_clone_hci_template))
        .routes(routes!(list_hci_clone_operations))
        .routes(routes!(list_machine_hci_clusters))
        .routes(routes!(list_machine_hci_cluster_vms))
        .routes(routes!(update_machine_hci_binding))
        .routes(routes!(resize_machine_hci_spec))
        .routes(routes!(destroy_machine_hci_clone))
        .routes(routes!(power_on_machine))
        .routes(routes!(power_off_machine))
        .routes(routes!(reboot_machine))
        .routes(routes!(open_machine_console))
        .routes(routes!(heartbeat_machine_console))
        .routes(routes!(close_machine_console))
        .routes(routes!(open_machine_terminal))
        .routes(routes!(close_machine_terminal))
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
