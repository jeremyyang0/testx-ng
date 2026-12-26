use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::Duration;
use utoipa::ToSchema;

use crate::domain;
use crate::serde_helpers::{deserialize_null_default, is_false, is_zero_i32};

pub(super) const MAX_PROVIDER_BATCH_CLONE_COUNT: usize = 20;
pub(super) const CLONE_TASK_POLL_INTERVAL: Duration = Duration::from_secs(2);
pub(super) const CLONE_TASK_TIMEOUT: Duration = Duration::from_secs(900);
pub(super) const SOURCE_VM_SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_secs(2);
pub(super) const SOURCE_VM_GRACEFUL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(120);
pub(super) const SOURCE_VM_FORCE_POWER_OFF_TIMEOUT: Duration = Duration::from_secs(60);
pub(super) const CLONE_BUSY_RETRY_INTERVAL: Duration = Duration::from_secs(3);
pub(super) const CLONE_BUSY_RETRY_TIMEOUT: Duration = Duration::from_secs(90);
pub(super) const CLAIM_TIMEOUT_MIN_SECONDS: i64 = 600;
/// 克隆流水超时/失败后允许滞后认领（Late Claim）与孤儿回收的回溯窗口（小时）。
pub(super) const LATE_CLAIM_LOOKBACK_HOURS: i64 = 24;
pub(super) const TEMPLATE_PRE_CLONE_CMD_TIMEOUT_SECS: u64 = 600;
pub(super) const TEMPLATE_PRE_CLONE_OUTPUT_MAX_CHARS: usize = 8000;
pub(super) const TEMPLATE_PRE_CLONE_FAST_POLL_INTERVAL: Duration = Duration::from_millis(200);
pub(super) const TEMPLATE_PRE_CLONE_SLOW_POLL_INTERVAL: Duration = Duration::from_secs(2);

pub const HCI_CLONE_PURPOSE_AI_DIAGNOSTIC: &str = "ai_diagnostic";
pub const AI_DIAGNOSTIC_DEFAULT_TTL_MINUTES: i32 = 60;
pub const AI_DIAGNOSTIC_MIN_TTL_MINUTES: i32 = 10;
pub const AI_DIAGNOSTIC_MAX_TTL_MINUTES: i32 = 240;
/// 防止 AI 会话异常中断、永久忘记释放占用时的极端兜底安全上限（小时）。
pub const AI_DIAGNOSTIC_MAX_OCCUPIED_SAFETY_HOURS: i64 = 8;

#[derive(Debug, Clone, Default)]
pub struct AiDiagnosticCloneInput {
    pub task_id: String,
    pub ttl_minutes: Option<i32>,
    pub user_id: String,
    pub session_id: String,
    pub reason: String,
    pub project_ids: Option<Vec<String>>,
}

/// 处于克隆阶段 1（等待/执行模板机预命令/超融合存储克隆中）的状态。
/// 一旦进入 `configuring` / `booting` / `waiting_claim`，存储克隆已完成且源模板机锁已释放，
/// 不再占用 `max_concurrent_cloning` 并发窗口，避免后续轮次退化为按上线节奏零星补克隆。
pub(super) fn is_stage1_cloning_status(status: &str) -> bool {
    matches!(status, "pending" | "preparing_template" | "cloning")
}

/// 传给自动克隆规划器的物理实盘与平台预算双口径余量快照。
#[derive(Debug, Clone, Default)]
pub struct AutoCloneCapacity {
    pub phys_free_vcpu: i32,
    pub phys_free_mem: i32,
    pub budget_free_vcpu: i32,
    pub budget_free_mem: i32,
    pub budget_free_slots: i32,
    /// 本轮同步在超融合实盘确认处于开机状态的 VM ID 集合，避免已开机 `waiting_claim` 克隆机被二次扣减物理余量。
    pub running_vm_ids: HashSet<String>,
    /// `running_vm_ids` 是否来自本轮实时同步（演练预览 `dry_run` 时为 `false`，按 `waiting_claim` 近似已开机）。
    pub has_live_running_vm_ids: bool,
}

/// 集群动态克隆与改配核数/内存上限（单宿主机硬件上限 + 集群当前可配余量）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct CloneLimits {
    pub cluster_id: String,
    pub total_vcpu: i32,
    pub allocated_vcpu: i32,
    pub available_vcpu: i32,
    pub total_memory_mb: i32,
    pub allocated_memory_mb: i32,
    pub allocatable_memory_mb: i32,
    pub available_memory_mb: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_usage_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_usage_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cpu_usage_percent: Option<f64>,
    #[serde(default)]
    pub cpu_usage_blocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realtime_available_vcpu: Option<i32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub vcpu_capacity_source: String,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub physical_cpu_cores: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub logical_cpu_cores: i32,
    pub single_vm_max_vcpu: i32,
    pub single_vm_max_memory_mb: i32,
    pub cluster_free_vcpu: i32,
    pub cluster_free_memory_mb: i32,
    pub effective_max_vcpu: i32,
    pub effective_max_memory_mb: i32,
    pub in_flight_clone_count: usize,
    pub in_flight_clone_vcpu: i32,
    pub in_flight_clone_memory_mb: i32,
    pub has_capacity_snapshot: bool,
}

/// 附带实时克隆统计与剩余配额的动态克隆模板响应。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct TemplateWithStats {
    #[serde(flatten)]
    pub template: domain::HCIVmTemplate,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub project_names: Vec<String>,
    pub cloned_total: usize,
    pub cloned_running: usize,
    pub cloned_stopped: usize,
    pub active_cloning: usize,
    pub remaining_quota: usize,
}

/// 手工从模板触发克隆的入参。
#[derive(Debug, Clone, Default)]
pub struct ManualCloneInput {
    pub count: i32,
    pub clone_type: String,
    pub name_prefix: String,
    pub project_ids: Option<Vec<String>>,
    pub power_policy: String,
    pub reason: String,
    pub user_id: String,
}

/// 编排器规划出的单台自动动态克隆计划。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ReconcileClonePlanItem {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub operation_id: String,
    pub template_id: String,
    pub template_name: String,
    pub os_type: String,
    pub target_vm_name: String,
    pub vcpu: i32,
    pub memory_mb: i32,
    pub clone_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub for_task_id: String,
    pub reason: String,
}

/// 编排器规划出的单台克隆机自动销毁回收计划。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ReconcileReclaimPlanItem {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub operation_id: String,
    pub machine_code: String,
    pub machine_name: String,
    pub vm_id: String,
    pub template_id: String,
    pub template_name: String,
    pub stopped_hours: f64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub force_delete: bool,
    pub reason: String,
}

/// 批量销毁目标（兼容已认领克隆测试机与尚未认领的在途克隆 VM）。
#[derive(Debug, Clone, Default)]
pub struct BatchDestroyTarget {
    pub cluster_id: String,
    pub vm_id: String,
    pub vm_name: String,
    pub template_id: String,
    pub machine_code: String,
    pub mac_addresses: Vec<String>,
    pub vcpu: i32,
    pub memory_mb: i32,
    pub trigger_task_id: String,
}

/// 批量销毁中单台目标的执行结果。
#[derive(Debug, Clone, Default)]
pub struct BatchDestroyOutcome {
    pub machine_code: String,
    pub vm_id: String,
    pub ok: bool,
    pub error: String,
}

pub(super) enum PreCloneOutcome {
    Completed,
    Cancelled,
}

pub(super) enum AgentCmdOutcome {
    Succeeded(String),
    Cancelled(String),
    Failed(String, String),
}

pub(super) enum FinalizeOutcome {
    Ready,
    Cancelled(BatchDestroyTarget),
}
