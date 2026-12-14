use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use utoipa::ToSchema;

use crate::serde_helpers::{deserialize_null_default, is_zero_i32};

pub const HCI_POLICY_UNMANAGED: &str = "unmanaged";
pub const HCI_POLICY_ELASTIC: &str = "elastic";
pub const HCI_POLICY_ALWAYS_ON: &str = "always_on";
pub const HCI_POLICY_MANUAL: &str = "manual";

pub const HCI_POWER_RUNNING: &str = "running";
pub const HCI_POWER_STARTING: &str = "starting";
pub const HCI_POWER_STOPPING: &str = "stopping";
pub const HCI_POWER_STOPPED: &str = "stopped";
pub const HCI_POWER_UNKNOWN: &str = "unknown";

pub const HCI_PROVIDER_SANGFOR_SCP: &str = "sangfor_scp";
pub const HCI_PROVIDER_GENERIC_HTTP: &str = "generic_http";
pub const HCI_PROVIDER_MOCK: &str = "mock";

pub fn is_active_hci_operation_status(status: &str) -> bool {
    matches!(
        status,
        "pending" | "dispatched" | "graceful_stopping" | "waiting_ready"
    )
}

pub fn valid_hci_power_policy(policy: &str) -> bool {
    matches!(
        policy,
        HCI_POLICY_UNMANAGED | HCI_POLICY_ELASTIC | HCI_POLICY_ALWAYS_ON | HCI_POLICY_MANUAL
    )
}

/// 超融合集群实时/缓存算力容量与单宿主机规格上限。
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampled_at: Option<DateTime<Utc>>,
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
