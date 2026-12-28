pub mod memory;
pub mod postgres;

use async_trait::async_trait;
use std::collections::HashMap;
use std::time::Duration;
use thiserror::Error;

use crate::domain;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("resource not found")]
    NotFound,
    #[error("resource conflict")]
    Conflict,
    #[error("{0}")]
    Other(String),
}

impl StoreError {
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::NotFound)
    }

    pub fn is_conflict(&self) -> bool {
        matches!(self, Self::Conflict)
    }
}

impl From<anyhow::Error> for StoreError {
    fn from(e: anyhow::Error) -> Self {
        Self::Other(e.to_string())
    }
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        Self::Other(e.to_string())
    }
}

pub type StoreResult<T> = Result<T, StoreError>;

pub const MIGRATIONS: &[(&str, &str)] = &[
    (
        "0001_init_core.sql",
        include_str!("../../migrations/0001_init_core.sql"),
    ),
    (
        "0002_ops_and_automation.sql",
        include_str!("../../migrations/0002_ops_and_automation.sql"),
    ),
    (
        "0003_triage_and_analytics.sql",
        include_str!("../../migrations/0003_triage_and_analytics.sql"),
    ),
    (
        "0004_rbac.sql",
        include_str!("../../migrations/0004_rbac.sql"),
    ),
    (
        "0005_task_hooks.sql",
        include_str!("../../migrations/0005_task_hooks.sql"),
    ),
    (
        "0006_runner_templates_and_cli_args.sql",
        include_str!("../../migrations/0006_runner_templates_and_cli_args.sql"),
    ),
    (
        "0007_legacy_ui_parity.sql",
        include_str!("../../migrations/0007_legacy_ui_parity.sql"),
    ),
    (
        "0008_command_shells.sql",
        include_str!("../../migrations/0008_command_shells.sql"),
    ),
    (
        "0009_machines_hci_and_alerts.sql",
        include_str!("../../migrations/0009_machines_hci_and_alerts.sql"),
    ),
    (
        "0010_hci_templates_and_clones.sql",
        include_str!("../../migrations/0010_hci_templates_and_clones.sql"),
    ),
    (
        "0011_agent_releases.sql",
        include_str!("../../migrations/0011_agent_releases.sql"),
    ),
    (
        "0012_performance_indexes.sql",
        include_str!("../../migrations/0012_performance_indexes.sql"),
    ),
    (
        "0013_ai_platform_primitives.sql",
        include_str!("../../migrations/0013_ai_platform_primitives.sql"),
    ),
    (
        "0014_template_pre_clone_exec.sql",
        include_str!("../../migrations/0014_template_pre_clone_exec.sql"),
    ),
    (
        "0015_high_concurrency_indexes.sql",
        include_str!("../../migrations/0015_high_concurrency_indexes.sql"),
    ),
    (
        "0016_ai_diagnostic_clone_ttl.sql",
        include_str!("../../migrations/0016_ai_diagnostic_clone_ttl.sql"),
    ),
    (
        "0017_ai_diagnostic_lease.sql",
        include_str!("../../migrations/0017_ai_diagnostic_lease.sql"),
    ),
    (
        "0018_task_git_commit.sql",
        include_str!("../../migrations/0018_task_git_commit.sql"),
    ),
    (
        "0019_hci_clone_durability.sql",
        include_str!("../../migrations/0019_hci_clone_durability.sql"),
    ),
];

pub fn migration_checksum(sql: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(sql.as_bytes());
    hex::encode(hasher.finalize())
}

/// 机器用户态元数据局部更新载荷（不触碰心跳、执行态、HCI 状态或 AI 租约）。
#[derive(Debug, Clone, Default)]
pub struct MachineMetadataPatch {
    pub name: Option<String>,
    pub description: Option<String>,
    pub hci_name_locked: Option<bool>,
    pub hci_power_policy: Option<String>,
}

/// 机器执行/在线状态局部更新载荷（不触碰 AI 租约、用户元数据、HCI 绑定或资源历史）。
#[derive(Debug, Clone, Default)]
pub struct MachineExecutionPatch {
    pub agent_status: Option<String>,
    pub execution_status: Option<String>,
    pub current_execution_id: Option<String>,
    pub current_task_id: Option<String>,
    /// `None` 表示不修改；`Some(None)` 表示清空；`Some(Some(ts))` 表示设置（当 `only_if_idle_since_empty` 为 true 时仅在原值为空时写入）。
    pub hci_idle_since: Option<Option<chrono::DateTime<chrono::Utc>>>,
    pub only_if_idle_since_empty: bool,
    pub preserve_deleting: bool,
    pub preserve_maintenance: bool,
    pub preserve_ai_diag: bool,
    /// 仅当数据库当前 `last_heartbeat_at <= cutoff` 时才更新（防止失联扫表覆盖刚到达的新心跳）。
    pub require_heartbeat_before: Option<chrono::DateTime<chrono::Utc>>,
    /// 为 true 时若机器正被活跃 AI 会话占用（`TRIM(ai_diag_session_id) <> ''`），拒绝写入并返回 `Ok(false)`。
    pub reject_if_ai_leased: bool,
}

/// 原子占用 AI 排障测试机租约载荷。
#[derive(Debug, Clone)]
pub struct MachineAiLeaseAcquire {
    pub session_id: String,
    pub idle_ttl_minutes: i32,
    pub acquired_at: chrono::DateTime<chrono::Utc>,
}

/// 原子回滚 AI 排障测试机租约载荷。
#[derive(Debug, Clone)]
pub struct MachineAiLeaseRollback {
    pub expected_session_id: String,
    pub prev_execution_status: String,
    pub prev_session_id: String,
    pub prev_acquired_at: Option<chrono::DateTime<chrono::Utc>>,
    pub prev_released_at: Option<chrono::DateTime<chrono::Utc>>,
    pub prev_auto_destroy_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// 原子占用 AI 排障测试机租约结果。
#[derive(Debug, Clone)]
pub enum AiLeaseAcquireResult {
    Acquired(Box<domain::Machine>),
    Deleting,
    OccupiedBy(String),
}

/// 原子释放 AI 排障测试机租约结果。
#[derive(Debug, Clone)]
pub enum AiLeaseReleaseResult {
    Released {
        machine: Box<domain::Machine>,
        notify_pool: bool,
    },
    Deleting,
    OccupiedBy(String),
}

/// 原子释放 AI 排障测试机租约载荷。
#[derive(Debug, Clone)]
pub struct MachineAiLeaseRelease {
    pub session_id: String,
    pub released_at: chrono::DateTime<chrono::Utc>,
    pub idle_ttl_override: Option<i32>,
    pub min_ttl: i32,
    pub max_ttl: i32,
    pub default_ttl: i32,
}

/// 机器 HCI 侧字段局部更新载荷（不触碰心跳遥测、资源历史或无关元数据）。
#[derive(Debug, Clone, Default)]
pub struct MachineHciStatePatch {
    pub hci_cluster_id: Option<String>,
    pub hci_vm_id: Option<String>,
    pub hci_vm_name: Option<String>,
    pub hci_power_policy: Option<String>,
    pub hci_power_state: Option<String>,
    pub hci_vcpu: Option<i32>,
    pub hci_memory_mb: Option<i32>,
    pub hci_power_updated_at: Option<Option<chrono::DateTime<chrono::Utc>>>,
    pub hci_last_boot_at: Option<Option<chrono::DateTime<chrono::Utc>>>,
    pub hci_idle_since: Option<Option<chrono::DateTime<chrono::Utc>>>,
    pub hci_stopped_since: Option<Option<chrono::DateTime<chrono::Utc>>>,
    pub hci_boot_failures: Option<i32>,
    pub hci_backoff_until: Option<Option<chrono::DateTime<chrono::Utc>>>,
    pub hci_last_error: Option<String>,
    pub hci_template_id: Option<String>,
    pub hci_is_cloned: Option<bool>,
    pub name: Option<String>,
    pub os_type: Option<String>,
    pub hci_name_locked: Option<bool>,
    pub hci_clone_purpose: Option<String>,
    pub hci_auto_destroy_at: Option<Option<chrono::DateTime<chrono::Utc>>>,
    pub ai_diag_session_id: Option<String>,
    pub ai_diag_acquired_at: Option<Option<chrono::DateTime<chrono::Utc>>>,
    pub ai_diag_released_at: Option<Option<chrono::DateTime<chrono::Utc>>>,
    pub ai_diag_idle_ttl_minutes: Option<i32>,
    pub execution_status: Option<String>,
    /// 当 HCI 确认 VM 已关机时强制置为 offline，同时保留 `deleting` / `maintenance`。
    pub force_offline: bool,
}

/// 平台核心领域仓储抽象（PostgreSQL 与 Memory 双实现）。
#[async_trait]
pub trait Store: Send + Sync + 'static {
    // Frameworks
    async fn create_framework(&self, fw: domain::Framework) -> StoreResult<domain::Framework>;
    async fn update_framework(&self, fw: domain::Framework) -> StoreResult<domain::Framework>;
    async fn get_framework(&self, name: &str) -> StoreResult<domain::Framework>;
    async fn list_frameworks(&self) -> StoreResult<Vec<domain::Framework>>;
    async fn delete_framework(&self, name: &str) -> StoreResult<()>;

    // Projects
    async fn create_project(&self, proj: domain::Project) -> StoreResult<domain::Project>;
    async fn update_project(&self, proj: domain::Project) -> StoreResult<domain::Project>;
    /// 更新项目字段；当 `sync_machine_codes == false` 时仅更新项目元数据，绝不覆写并发修改的机器绑定。
    async fn update_project_fields(
        &self,
        proj: domain::Project,
        sync_machine_codes: bool,
    ) -> StoreResult<domain::Project>;
    async fn delete_project(&self, id: &str) -> StoreResult<()>;
    async fn get_project(&self, id: &str) -> StoreResult<domain::Project>;
    async fn list_projects(&self) -> StoreResult<Vec<domain::Project>>;

    // Machines & Allocations
    async fn upsert_machine(&self, m: domain::Machine) -> StoreResult<domain::Machine>;
    /// Agent 注册/心跳专用局部 upsert：绝不覆写 AI 排障租约、HCI 绑定/电源策略、控制台锁或用户备注。
    async fn upsert_machine_agent_heartbeat(
        &self,
        m: domain::Machine,
        is_register: bool,
    ) -> StoreResult<domain::Machine>;
    /// 局部更新机器用户态元数据（名称、备注、锁定标志、电源策略）。
    async fn update_machine_metadata(
        &self,
        machine_code: &str,
        patch: MachineMetadataPatch,
    ) -> StoreResult<domain::Machine>;
    /// 局部更新机器执行/在线态，支持保留 `deleting`/`maintenance`/AI 租约与心跳时间戳守卫。
    async fn update_machine_execution_state(
        &self,
        machine_code: &str,
        patch: MachineExecutionPatch,
    ) -> StoreResult<bool>;
    /// 原子占用 AI 排障租约（清除销毁倒计时并置入维护态）。
    async fn acquire_ai_diagnostic_lease(
        &self,
        machine_code: &str,
        lease: MachineAiLeaseAcquire,
    ) -> StoreResult<AiLeaseAcquireResult>;
    /// 原子回滚 AI 排障预占用。
    async fn rollback_ai_diagnostic_lease(
        &self,
        machine_code: &str,
        rollback: MachineAiLeaseRollback,
    ) -> StoreResult<()>;
    /// 原子释放 AI 排障租约，返回释放状态与是否需要唤醒常规调度池。
    async fn release_ai_diagnostic_lease(
        &self,
        machine_code: &str,
        release: MachineAiLeaseRelease,
    ) -> StoreResult<AiLeaseReleaseResult>;
    /// 单列更新控制台防自动关机租期。
    async fn update_machine_console_activity(
        &self,
        machine_code: &str,
        active_until: Option<chrono::DateTime<chrono::Utc>>,
    ) -> StoreResult<()>;
    /// 局部更新机器 HCI 字段（不覆写 Agent 实时心跳与遥测）。
    async fn update_machine_hci_state(
        &self,
        machine_code: &str,
        patch: MachineHciStatePatch,
    ) -> StoreResult<domain::Machine>;
    async fn get_machine(&self, machine_code: &str) -> StoreResult<domain::Machine>;
    async fn list_machines(&self) -> StoreResult<Vec<domain::Machine>>;
    async fn delete_machine(&self, machine_code: &str) -> StoreResult<()>;
    async fn set_machine_projects(
        &self,
        machine_code: &str,
        project_ids: &[String],
    ) -> StoreResult<()>;
    /// 原子追加机器与项目的关联（与 `update_project_fields` 同锁序，不丢并发修改）。
    async fn add_machine_projects(
        &self,
        machine_code: &str,
        project_ids: &[String],
    ) -> StoreResult<()>;
    /// 原子移除机器与指定项目的关联。
    async fn remove_machine_projects(
        &self,
        machine_code: &str,
        project_ids: &[String],
    ) -> StoreResult<()>;
    async fn list_machine_project_map(&self) -> StoreResult<HashMap<String, Vec<String>>>;
    async fn list_tasks_by_machine(
        &self,
        machine_code: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::Task>>;

    // User Machine Favorites
    async fn list_favorite_machine_codes(&self, user_id: &str) -> StoreResult<Vec<String>>;
    async fn add_favorite_machine(&self, user_id: &str, machine_code: &str) -> StoreResult<()>;
    async fn remove_favorite_machine(&self, user_id: &str, machine_code: &str) -> StoreResult<()>;

    // HCI Clusters & Power Operations
    async fn create_hci_cluster(
        &self,
        cluster: domain::HCICluster,
    ) -> StoreResult<domain::HCICluster>;
    async fn update_hci_cluster(
        &self,
        cluster: domain::HCICluster,
    ) -> StoreResult<domain::HCICluster>;
    /// 仅更新集群运行态同步字段（容量快照、同步时间、最近错误），绝不覆盖用户保存的算力预算与护栏配置。
    async fn update_hci_cluster_sync_state(
        &self,
        id: &str,
        capacity_snapshot: Option<domain::HCICapacitySnapshot>,
        update_capacity: bool,
        last_synced_at: Option<chrono::DateTime<chrono::Utc>>,
        last_error: String,
    ) -> StoreResult<()>;
    async fn get_hci_cluster(&self, id: &str) -> StoreResult<domain::HCICluster>;
    async fn list_hci_clusters(&self) -> StoreResult<Vec<domain::HCICluster>>;
    async fn delete_hci_cluster(&self, id: &str) -> StoreResult<()>;

    async fn create_hci_power_operation(
        &self,
        op: domain::HCIPowerOperation,
    ) -> StoreResult<domain::HCIPowerOperation>;
    async fn update_hci_power_operation(&self, op: domain::HCIPowerOperation) -> StoreResult<()>;
    async fn get_hci_power_operation(&self, id: &str) -> StoreResult<domain::HCIPowerOperation>;
    async fn list_hci_power_operations(
        &self,
        cluster_id: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::HCIPowerOperation>>;
    async fn list_active_hci_power_operations(&self)
        -> StoreResult<Vec<domain::HCIPowerOperation>>;

    // HCI Dynamic Clone Templates & Operations
    async fn create_hci_vm_template(
        &self,
        tpl: domain::HCIVmTemplate,
    ) -> StoreResult<domain::HCIVmTemplate>;
    async fn update_hci_vm_template(
        &self,
        tpl: domain::HCIVmTemplate,
    ) -> StoreResult<domain::HCIVmTemplate>;
    async fn get_hci_vm_template(&self, id: &str) -> StoreResult<domain::HCIVmTemplate>;
    async fn list_hci_vm_templates(
        &self,
        cluster_id: &str,
    ) -> StoreResult<Vec<domain::HCIVmTemplate>>;
    async fn delete_hci_vm_template(&self, id: &str) -> StoreResult<()>;

    async fn create_hci_clone_operation(
        &self,
        op: domain::HCICloneOperation,
    ) -> StoreResult<domain::HCICloneOperation>;
    async fn update_hci_clone_operation(&self, op: domain::HCICloneOperation) -> StoreResult<()>;
    async fn get_hci_clone_operation(&self, id: &str) -> StoreResult<domain::HCICloneOperation>;
    async fn list_hci_clone_operations(
        &self,
        cluster_id: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::HCICloneOperation>>;
    async fn list_hci_clone_operations_by_task(
        &self,
        task_id: &str,
    ) -> StoreResult<Vec<domain::HCICloneOperation>>;
    async fn list_active_hci_clone_operations(&self)
        -> StoreResult<Vec<domain::HCICloneOperation>>;

    // System Alerts
    async fn upsert_system_alert(
        &self,
        alert: domain::SystemAlert,
    ) -> StoreResult<domain::SystemAlert>;
    async fn get_system_alert(&self, id: &str) -> StoreResult<domain::SystemAlert>;
    async fn list_system_alerts(
        &self,
        status: &str,
        source: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::SystemAlert>>;
    async fn resolve_system_alert(
        &self,
        id: &str,
        resolved_by: &str,
    ) -> StoreResult<domain::SystemAlert>;
    async fn resolve_system_alerts_batch(
        &self,
        ids: &[String],
        resolved_by: &str,
    ) -> StoreResult<usize>;
    async fn count_open_system_alerts(&self) -> StoreResult<usize>;

    // Allocations
    async fn create_allocation(&self, alloc: domain::Allocation)
        -> StoreResult<domain::Allocation>;
    async fn get_allocation(&self, id: &str) -> StoreResult<domain::Allocation>;
    async fn update_allocation(&self, alloc: domain::Allocation) -> StoreResult<()>;
    async fn list_allocations_by_task(&self, task_id: &str)
        -> StoreResult<Vec<domain::Allocation>>;
    async fn list_allocations_by_tasks(
        &self,
        task_ids: &[String],
    ) -> StoreResult<Vec<domain::Allocation>>;
    async fn list_active_allocations(&self) -> StoreResult<Vec<domain::Allocation>>;

    // Tasks, Cases & Platform-Native xrun Queue
    async fn create_task(&self, task: domain::Task) -> StoreResult<domain::Task>;
    async fn get_task(&self, id: &str) -> StoreResult<domain::Task>;
    async fn update_task(&self, task: domain::Task) -> StoreResult<()>;
    /// 局部更新任务报告链接（不触碰任务状态与完成时间，避免报告上传与任务取消竞态回退终态）。
    async fn update_task_result_url(&self, task_id: &str, result_url: &str) -> StoreResult<()>;
    /// 局部更新任务用例统计进度，并在非终态时单调推进至 `running`（绝不覆写已进入终态的任务）。
    async fn update_task_case_progress(
        &self,
        task_id: &str,
        summary: &domain::TaskCaseSummary,
        promote_to_running: bool,
    ) -> StoreResult<()>;
    /// 局部更新自定义协调器信息（仅在任务未终态时生效）。
    async fn update_task_coordinator_info(
        &self,
        task_id: &str,
        info: &domain::CoordinatorInfo,
    ) -> StoreResult<()>;
    async fn update_task_template_pre_clone(
        &self,
        task_id: &str,
        status: &str,
        done: bool,
        executed_at: Option<chrono::DateTime<chrono::Utc>>,
        output: &str,
    ) -> StoreResult<()>;
    /// 原子记录任务的 Git Commit（仅当当前为空时写入，防止并发上报或状态回写覆盖）。
    async fn update_task_git_commit(&self, task_id: &str, git_commit: &str) -> StoreResult<bool>;
    async fn delete_task(&self, id: &str) -> StoreResult<()>;
    async fn list_tasks(&self) -> StoreResult<Vec<domain::Task>>;
    async fn list_active_tasks(&self) -> StoreResult<Vec<domain::Task>>;
    async fn list_tasks_page(
        &self,
        query: &domain::TaskPageQuery,
    ) -> StoreResult<domain::TaskPageResult>;
    async fn list_tasks_by_template(&self, template_id: &str) -> StoreResult<Vec<domain::Task>>;

    async fn register_cases(
        &self,
        task_id: &str,
        items: &[domain::CaseResult],
        is_final: bool,
    ) -> StoreResult<(usize, usize, String)>;
    async fn claim_batch(
        &self,
        task_id: &str,
        allocation_id: &str,
        machine_code: &str,
        max_batch_size: usize,
        lease_ttl: Duration,
    ) -> StoreResult<domain::BatchClaimResult>;
    async fn heartbeat_batch(
        &self,
        task_id: &str,
        batch_id: &str,
        allocation_id: &str,
        extend_ttl: Duration,
        watchdog: domain::BatchWatchdogLimits,
    ) -> StoreResult<domain::BatchHeartbeatResult>;
    async fn settle_batch(
        &self,
        task_id: &str,
        batch_id: &str,
        input: &domain::BatchSettleInput,
    ) -> StoreResult<(domain::BatchSettleResult, domain::TaskCaseSummary)>;
    async fn release_batch(
        &self,
        task_id: &str,
        batch_id: &str,
        only_unfinished: bool,
    ) -> StoreResult<usize>;
    async fn release_allocation_batches(
        &self,
        task_id: &str,
        allocation_id: &str,
    ) -> StoreResult<usize>;

    async fn batch_upsert_cases(
        &self,
        task_id: &str,
        items: &[domain::CaseResult],
    ) -> StoreResult<(usize, usize, domain::TaskCaseSummary)>;
    async fn summarize_task_cases(&self, task_id: &str) -> StoreResult<domain::TaskCaseSummary>;
    async fn list_cases_by_task(&self, task_id: &str) -> StoreResult<Vec<domain::CaseResult>>;
    async fn list_cases_by_task_page(
        &self,
        task_id: &str,
        query: &domain::CasePageQuery,
    ) -> StoreResult<domain::CasePageResult>;

    // Shards
    async fn save_shard(
        &self,
        meta: domain::ShardMeta,
        payload: &[u8],
    ) -> StoreResult<domain::ShardMeta>;
    async fn list_shards(&self, task_id: &str, kind: &str) -> StoreResult<Vec<domain::ShardMeta>>;
    async fn get_shard(
        &self,
        task_id: &str,
        shard_id: &str,
    ) -> StoreResult<(domain::ShardMeta, Vec<u8>)>;

    // Run Tokens
    async fn create_run_token(&self, tok: domain::RunToken) -> StoreResult<()>;
    async fn get_run_token_by_hash(&self, token_hash: &str) -> StoreResult<domain::RunToken>;
    async fn revoke_run_tokens_by_task(&self, task_id: &str, reason: &str) -> StoreResult<()>;
    async fn revoke_run_tokens_by_allocation(
        &self,
        allocation_id: &str,
        reason: &str,
    ) -> StoreResult<()>;

    // Logs
    async fn append_log_batch(&self, batch: domain::LogBatch) -> StoreResult<i64>;
    async fn append_log_batch_returning(
        &self,
        batch: domain::LogBatch,
    ) -> StoreResult<(i64, Option<domain::LogBatch>)>;
    async fn list_logs_by_task(&self, task_id: &str) -> StoreResult<Vec<domain::LogBatch>>;
    async fn query_logs_by_task(
        &self,
        task_id: &str,
        query: &domain::LogQuery,
    ) -> StoreResult<domain::LogPageResult>;
    async fn prune_expired_log_batches(
        &self,
        before: chrono::DateTime<chrono::Utc>,
    ) -> StoreResult<u64>;

    // Git Credentials
    async fn create_git_credential(
        &self,
        cred: domain::GitCredential,
    ) -> StoreResult<domain::GitCredential>;
    async fn get_git_credential(&self, id: &str) -> StoreResult<domain::GitCredential>;
    async fn list_git_credentials(&self) -> StoreResult<Vec<domain::GitCredential>>;
    async fn delete_git_credential(&self, id: &str) -> StoreResult<()>;

    // Notification Webhooks
    async fn create_webhook(
        &self,
        hook: domain::NotificationWebhook,
    ) -> StoreResult<domain::NotificationWebhook>;
    async fn update_webhook(
        &self,
        hook: domain::NotificationWebhook,
    ) -> StoreResult<domain::NotificationWebhook>;
    async fn get_webhook(&self, id: &str) -> StoreResult<domain::NotificationWebhook>;
    async fn list_webhooks(&self) -> StoreResult<Vec<domain::NotificationWebhook>>;
    async fn delete_webhook(&self, id: &str) -> StoreResult<()>;

    // Task Templates & Cron
    async fn create_template(&self, tpl: domain::TaskTemplate)
        -> StoreResult<domain::TaskTemplate>;
    async fn update_template(&self, tpl: domain::TaskTemplate)
        -> StoreResult<domain::TaskTemplate>;
    async fn get_template(&self, id: &str) -> StoreResult<domain::TaskTemplate>;
    async fn list_templates(&self) -> StoreResult<Vec<domain::TaskTemplate>>;
    async fn delete_template(&self, id: &str) -> StoreResult<()>;

    // Failure Analysis & Quality Triage
    async fn upsert_failure_analysis(
        &self,
        fa: domain::FailureAnalysis,
    ) -> StoreResult<domain::FailureAnalysis>;
    async fn get_failure_analysis(&self, task_id: &str) -> StoreResult<domain::FailureAnalysis>;
    async fn list_failure_analyses(&self) -> StoreResult<Vec<domain::FailureAnalysis>>;
    async fn compute_analytics_overview(
        &self,
        days: i32,
        project_id: &str,
    ) -> StoreResult<domain::AnalyticsOverview>;

    // RBAC Users, Roles, API Catalog & Casbin Rules
    async fn create_user(&self, user: domain::User) -> StoreResult<domain::User>;
    async fn update_user(&self, user: domain::User) -> StoreResult<domain::User>;
    async fn get_user(&self, id: &str) -> StoreResult<domain::User>;
    async fn get_user_by_username(&self, username: &str) -> StoreResult<domain::User>;
    async fn list_users(&self) -> StoreResult<Vec<domain::User>>;
    async fn delete_user(&self, id: &str) -> StoreResult<()>;

    async fn create_role(&self, role: domain::Role) -> StoreResult<domain::Role>;
    async fn update_role(&self, role: domain::Role) -> StoreResult<domain::Role>;
    async fn get_role(&self, id: &str) -> StoreResult<domain::Role>;
    async fn get_role_by_code(&self, code: &str) -> StoreResult<domain::Role>;
    async fn list_roles(&self) -> StoreResult<Vec<domain::Role>>;
    async fn delete_role(&self, id: &str) -> StoreResult<()>;

    async fn sync_api_routes(&self, routes: &[domain::APIRoute]) -> StoreResult<usize>;
    async fn list_api_routes(&self) -> StoreResult<Vec<domain::APIRoute>>;

    async fn load_casbin_rules(&self) -> StoreResult<Vec<domain::CasbinRule>>;
    async fn save_casbin_rules(&self, rules: &[domain::CasbinRule]) -> StoreResult<()>;
    async fn add_casbin_rule(&self, rule: domain::CasbinRule) -> StoreResult<()>;
    async fn remove_casbin_rule(&self, rule: domain::CasbinRule) -> StoreResult<()>;
    async fn remove_filtered_casbin_rules(
        &self,
        ptype: &str,
        field_index: usize,
        field_values: &[String],
    ) -> StoreResult<()>;

    // PZAgent Releases & Artifacts
    async fn list_agent_releases(&self) -> StoreResult<Vec<domain::AgentRelease>>;
    async fn get_agent_release(&self, version: &str) -> StoreResult<domain::AgentRelease>;
    async fn get_active_agent_release(&self) -> StoreResult<Option<domain::AgentRelease>>;
    async fn upsert_agent_release(
        &self,
        release: domain::AgentRelease,
    ) -> StoreResult<domain::AgentRelease>;
    async fn set_active_agent_release(&self, version: &str) -> StoreResult<domain::AgentRelease>;
    async fn delete_agent_release(&self, version: &str) -> StoreResult<()>;
    async fn upsert_agent_release_artifact(
        &self,
        artifact: domain::AgentReleaseArtifact,
    ) -> StoreResult<domain::AgentReleaseArtifact>;
    async fn get_agent_release_artifact(
        &self,
        version: &str,
        os: &str,
        arch: &str,
    ) -> StoreResult<domain::AgentReleaseArtifact>;
    async fn delete_agent_release_artifact(
        &self,
        version: &str,
        os: &str,
        arch: &str,
    ) -> StoreResult<()>;
    async fn increment_agent_release_download(&self, id: &str) -> StoreResult<()>;

    // Unified Command Action Audits (AI/Workspace HITL Approvals)
    async fn create_command_action_audit(
        &self,
        audit: domain::CommandActionAudit,
    ) -> StoreResult<domain::CommandActionAudit>;
    async fn get_command_action_audit(&self, id: &str) -> StoreResult<domain::CommandActionAudit>;
    async fn claim_command_action_audit(
        &self,
        id: &str,
        allowed_statuses: &[&str],
    ) -> StoreResult<domain::CommandActionAudit>;
    async fn update_command_action_audit(
        &self,
        audit: domain::CommandActionAudit,
    ) -> StoreResult<domain::CommandActionAudit>;
    async fn list_command_action_audits(
        &self,
        session_id: &str,
        user_id: &str,
        limit: i64,
        approval_only: bool,
    ) -> StoreResult<Vec<domain::CommandActionAudit>>;

    /// 若底层为 PostgreSQL 存储，返回连接池供只读语义分析事务使用；内存实现返回 None。
    fn pg_pool(&self) -> Option<&sqlx::PgPool> {
        None
    }
}
