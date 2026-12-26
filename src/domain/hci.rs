use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use utoipa::ToSchema;

use crate::serde_helpers::{deserialize_null_default, is_false, is_zero_i32};

pub const HCI_POLICY_UNMANAGED: &str = "unmanaged";
pub const HCI_POLICY_ELASTIC: &str = "elastic";
pub const HCI_POLICY_ALWAYS_ON: &str = "always_on";
pub const HCI_POLICY_MANUAL: &str = "manual";

pub const HCI_POWER_RUNNING: &str = "running";
pub const HCI_POWER_STARTING: &str = "starting";
pub const HCI_POWER_STOPPING: &str = "stopping";
pub const HCI_POWER_STOPPED: &str = "stopped";
pub const HCI_POWER_SUSPENDED: &str = "suspended";
pub const HCI_POWER_UNKNOWN: &str = "unknown";

pub const HCI_PROVIDER_SANGFOR_SCP: &str = "sangfor_scp";
pub const HCI_PROVIDER_GENERIC_HTTP: &str = "generic_http";
pub const HCI_PROVIDER_MOCK: &str = "mock";

pub const HCI_CLONE_TYPE_LINK: &str = "link";
pub const HCI_CLONE_TYPE_FAST: &str = "fast";
pub const HCI_CLONE_TYPE_FULL: &str = "full";

pub const HCI_RECLAIM_KEEP_STOPPED: &str = "keep_stopped";
pub const HCI_RECLAIM_DELETE_AFTER_IDLE: &str = "delete_after_idle";

pub fn is_active_hci_operation_status(status: &str) -> bool {
    matches!(
        status,
        "pending" | "dispatched" | "graceful_stopping" | "waiting_ready"
    )
}

pub fn is_active_hci_clone_status(status: &str) -> bool {
    matches!(
        status,
        "pending" | "preparing_template" | "cloning" | "configuring" | "booting" | "waiting_claim"
    )
}

pub fn valid_hci_power_policy(policy: &str) -> bool {
    matches!(
        policy,
        HCI_POLICY_UNMANAGED | HCI_POLICY_ELASTIC | HCI_POLICY_ALWAYS_ON | HCI_POLICY_MANUAL
    )
}

pub fn valid_hci_clone_type(clone_type: &str) -> bool {
    matches!(
        clone_type,
        HCI_CLONE_TYPE_LINK | HCI_CLONE_TYPE_FAST | HCI_CLONE_TYPE_FULL
    )
}

pub fn valid_hci_reclaim_mode(mode: &str) -> bool {
    matches!(
        mode,
        HCI_RECLAIM_KEEP_STOPPED | HCI_RECLAIM_DELETE_AFTER_IDLE
    )
}

/// 超融合集群实时/缓存算力容量、单宿主机硬件上限及口径辅助观测指标。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct HCICapacitySnapshot {
    #[serde(default)]
    pub total_vcpu: i32,
    #[serde(default)]
    pub allocated_vcpu: i32,
    #[serde(default)]
    pub available_vcpu: i32,
    #[serde(default)]
    pub total_memory_mb: i32,
    #[serde(default)]
    pub allocated_memory_mb: i32,
    #[serde(default)]
    pub available_memory_mb: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_usage_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_usage_percent: Option<f64>,
    #[serde(default)]
    pub running_vm_count: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub max_host_vcpu: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub max_host_memory_mb: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub min_host_vcpu: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub min_host_memory_mb: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub physical_cpu_cores: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub logical_cpu_cores: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vcpu_allocated_all: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub az_quota_occupied: Option<i32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub vcpu_capacity_source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub vcpu_usage_source: String,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub host_count: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub host_allocation_max_total: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub host_mem_allocation_max_total: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub az_cpu_limit: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub az_cpu_total: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overview_cpu_limit: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overview_cpu_total: Option<i32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub overview_endpoint: String,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub allocatable_memory_mb: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realtime_available_vcpu: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampled_at: Option<DateTime<Utc>>,
}

/// 集群下已纳管测试机、模板、在途操作及平台预算占用实时汇总（与老版本 `_cluster_view` 对齐）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct HCIClusterManagedSummary {
    pub total: usize,
    pub running: usize,
    pub starting: usize,
    pub stopping: usize,
    pub stopped: usize,
    pub elastic: usize,
    pub always_on: usize,
    pub cloned: usize,
    pub templates: usize,
    pub active_operations: usize,
    pub managed_used_vcpu: i32,
    pub managed_used_memory_mb: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vcpu_budget_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_budget_percent: Option<f64>,
}

/// 超融合集群配置与算力预算策略（凭据密文永不通过 JSON 暴露）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct HCICluster {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub provider_type: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub auth_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub auth_username: String,
    #[serde(skip)]
    pub auth_secret_ciphertext: String,
    #[serde(skip)]
    pub auth_secret_nonce: String,
    #[serde(default)]
    pub has_auth_secret: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub auth_header_name: String,
    #[serde(skip)]
    pub extra_headers_ciphertext: String,
    #[serde(skip)]
    pub extra_headers_nonce: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub extra_header_keys: Vec<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub provider_options: BTreeMap<String, Value>,
    #[serde(default)]
    pub verify_ssl: bool,
    #[serde(default)]
    pub timeout_seconds: i32,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub auto_schedule_enabled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_vcpu_budget: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_memory_mb_budget: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_running_vms: Option<i32>,
    #[serde(default)]
    pub min_free_vcpu_reserve: i32,
    #[serde(default)]
    pub min_free_memory_mb_reserve: i32,
    #[serde(default)]
    pub max_cpu_usage_percent: f64,
    #[serde(default)]
    pub max_concurrent_booting: i32,
    #[serde(default)]
    pub idle_shutdown_minutes: i32,
    #[serde(default)]
    pub min_boot_hold_minutes: i32,
    #[serde(default)]
    pub boot_timeout_seconds: i32,
    #[serde(default)]
    pub graceful_shutdown_timeout_seconds: i32,
    #[serde(default)]
    pub warm_standby_count: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_capacity_snapshot: Option<HCICapacitySnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_synced_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_error: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_summary: Option<HCIClusterManagedSummary>,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}

/// 单次虚拟机电源编排或人工开关机操作的完整流水。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct HCIPowerOperation {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub cluster_id: String,
    #[serde(default)]
    pub machine_code: String,
    #[serde(default)]
    pub vm_id: String,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub trigger_source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub trigger_task_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider_task_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub requested_by_user_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error_message: String,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}

/// 超融合动态克隆虚拟机模板（按系统/项目声明克隆源、核数内存范围、并发配额与双阶段回收策略）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct HCIVmTemplate {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub cluster_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub os_type: String,
    #[serde(default)]
    pub source_vm_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_vm_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_snapshot_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_snapshot_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target_group_id: String,
    #[serde(default)]
    pub clone_type: String,
    #[serde(default)]
    pub name_prefix: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub project_ids: Vec<String>,
    #[serde(default)]
    pub default_vcpu: i32,
    #[serde(default)]
    pub min_vcpu: i32,
    #[serde(default)]
    pub max_vcpu: i32,
    #[serde(default)]
    pub default_memory_mb: i32,
    #[serde(default)]
    pub min_memory_mb: i32,
    #[serde(default)]
    pub max_memory_mb: i32,
    #[serde(default)]
    pub allow_downgrade_vcpu: bool,
    #[serde(default)]
    pub max_cloned_vms: i32,
    #[serde(default)]
    pub max_concurrent_cloning: i32,
    #[serde(default)]
    pub auto_scale_enabled: bool,
    #[serde(default)]
    pub default_power_policy: String,
    #[serde(default)]
    pub reclaim_mode: String,
    #[serde(default)]
    pub reclaim_idle_hours: i32,
    #[serde(default)]
    pub reclaim_force_delete: bool,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
    // 聚合展示字段（由服务层统计填充）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_names: Vec<String>,
    #[serde(default)]
    pub cloned_total: usize,
    #[serde(default)]
    pub cloned_running: usize,
    #[serde(default)]
    pub cloned_stopped: usize,
    #[serde(default)]
    pub active_cloning: usize,
    #[serde(default)]
    pub remaining_quota: usize,
}

/// 超融合动态克隆、规格改配与回收销毁异步操作流水（承载新机上线前的 MAC 自动认领上下文）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct HCICloneOperation {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub cluster_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template_id: String,
    #[serde(default)]
    pub action: String, // clone / resize / delete
    #[serde(default)]
    pub status: String, // pending / cloning / configuring / booting / waiting_claim / succeeded / failed / cancelled
    #[serde(default)]
    pub trigger_source: String, // manual / auto_demand / auto_reclaim
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub trigger_task_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_vm_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_snapshot_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub clone_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target_vm_name: String,
    #[serde(default)]
    pub target_vcpu: i32,
    #[serde(default)]
    pub target_memory_mb: i32,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub target_project_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target_power_policy: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub new_vm_id: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub new_mac_addresses: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub claimed_machine_code: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider_task_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub requested_by_user_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error_message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_destroy_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub idle_ttl_minutes: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub requested_by_session_id: String,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
    // 聚合展示字段
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub claimed_machine_name: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub force_delete: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub batch_key: String,
}
