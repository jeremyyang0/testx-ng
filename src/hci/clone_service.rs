use anyhow::{anyhow, Result};
use chrono::{Duration as ChronoDuration, Utc};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, RwLock as StdRwLock};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::domain;
use crate::hci::{
    build_provider, is_hci_busy_retryable_error, is_hci_busy_retryable_message,
    normalize_power_state, AlertRaiser, CloneVMRequest, ConfigLoader, ErrorKind, Provider,
    ProviderError, ProviderTaskStatus, ResizeVMRequest, VMInfo,
};
use crate::serde_helpers::{deserialize_null_default, is_false, is_zero_i32};
use crate::store::{Store, StoreError};

const MAX_PROVIDER_BATCH_CLONE_COUNT: usize = 20;
const CLONE_TASK_POLL_INTERVAL: Duration = Duration::from_secs(2);
const CLONE_TASK_TIMEOUT: Duration = Duration::from_secs(900);
const SOURCE_VM_SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_secs(2);
const SOURCE_VM_GRACEFUL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(120);
const SOURCE_VM_FORCE_POWER_OFF_TIMEOUT: Duration = Duration::from_secs(60);
const CLONE_BUSY_RETRY_INTERVAL: Duration = Duration::from_secs(3);
const CLONE_BUSY_RETRY_TIMEOUT: Duration = Duration::from_secs(90);
const CLAIM_TIMEOUT_MIN_SECONDS: i64 = 600;
/// 克隆流水超时/失败后允许滞后认领（Late Claim）与孤儿回收的回溯窗口（小时）。
const LATE_CLAIM_LOOKBACK_HOURS: i64 = 24;
const TEMPLATE_PRE_CLONE_CMD_TIMEOUT_SECS: u64 = 600;
const TEMPLATE_PRE_CLONE_OUTPUT_MAX_CHARS: usize = 8000;
const TEMPLATE_PRE_CLONE_FAST_POLL_INTERVAL: Duration = Duration::from_millis(200);
const TEMPLATE_PRE_CLONE_SLOW_POLL_INTERVAL: Duration = Duration::from_secs(2);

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
fn is_stage1_cloning_status(status: &str) -> bool {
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

enum PreCloneOutcome {
    Completed,
    Cancelled,
}

enum AgentCmdOutcome {
    Succeeded(String),
    Cancelled(String),
    Failed(String, String),
}

enum FinalizeOutcome {
    Ready,
    Cancelled(BatchDestroyTarget),
}

/// 超融合动态克隆、关机态改配、MAC 自动认领与双阶段自动回收引擎。
pub struct CloneService {
    repo: Arc<dyn Store>,
    load_config: ConfigLoader,
    alerts: Option<Arc<dyn AlertRaiser>>,
    http_client: reqwest::Client,
    dispatch_wake: StdRwLock<Option<Arc<Notify>>>,
    hci_wake: StdRwLock<Option<Arc<Notify>>>,
    task_pre_clone_locks: StdRwLock<HashMap<String, Arc<AsyncMutex<()>>>>,
    task_cancels: StdRwLock<HashMap<String, CancellationToken>>,
    source_vm_locks: StdRwLock<HashMap<String, Arc<AsyncMutex<()>>>>,
    capacity_refresh_locks: StdRwLock<HashMap<String, Arc<AsyncMutex<()>>>>,
    capacity_cache: StdRwLock<HashMap<String, (Instant, domain::HCICapacitySnapshot)>>,
    claim_mu: AsyncMutex<()>,
}

impl CloneService {
    pub fn new(
        repo: Arc<dyn Store>,
        load_config: ConfigLoader,
        alerts: Option<Arc<dyn AlertRaiser>>,
    ) -> Self {
        let http_client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            repo,
            load_config,
            alerts,
            http_client,
            dispatch_wake: StdRwLock::new(None),
            hci_wake: StdRwLock::new(None),
            task_pre_clone_locks: StdRwLock::new(HashMap::new()),
            task_cancels: StdRwLock::new(HashMap::new()),
            source_vm_locks: StdRwLock::new(HashMap::new()),
            capacity_refresh_locks: StdRwLock::new(HashMap::new()),
            capacity_cache: StdRwLock::new(HashMap::new()),
            claim_mu: AsyncMutex::new(()),
        }
    }

    pub fn set_dispatch_wake(&self, wake: Arc<Notify>) {
        *self.dispatch_wake.write().unwrap() = Some(wake);
    }

    pub fn set_hci_wake(&self, wake: Arc<Notify>) {
        *self.hci_wake.write().unwrap() = Some(wake);
    }

    fn notify_dispatcher(&self) {
        if let Some(w) = self.dispatch_wake.read().unwrap().as_ref() {
            w.notify_one();
        }
    }

    fn notify_hci(&self) {
        if let Some(w) = self.hci_wake.read().unwrap().as_ref() {
            w.notify_one();
        }
    }

    fn build_provider(&self, cluster: &domain::HCICluster) -> Result<Box<dyn Provider>> {
        let cfg = (self.load_config)(cluster)?;
        build_provider(cfg).map_err(|e| anyhow!("{e}"))
    }

    fn task_pre_clone_lock(&self, task_id: &str) -> Arc<AsyncMutex<()>> {
        if let Some(lock) = self.task_pre_clone_locks.read().unwrap().get(task_id).cloned() {
            return lock;
        }
        let mut map = self.task_pre_clone_locks.write().unwrap();
        map.entry(task_id.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    fn task_cancel_token(&self, task_id: &str) -> CancellationToken {
        if let Some(tok) = self.task_cancels.read().unwrap().get(task_id).cloned() {
            return tok;
        }
        let mut map = self.task_cancels.write().unwrap();
        map.entry(task_id.to_string())
            .or_insert_with(CancellationToken::new)
            .clone()
    }

    /// 立即触发指定任务的克隆取消令牌（唤醒并中断在途模板机执行/克隆等待）。
    pub fn cancel_task_token(&self, task_id: &str) {
        let tid = task_id.trim();
        if tid.is_empty() {
            return;
        }
        let tok = self.task_cancel_token(tid);
        tok.cancel();
    }

    async fn is_task_stopped(&self, task_id: &str) -> bool {
        let tid = task_id.trim();
        if tid.is_empty() {
            return false;
        }
        if self
            .task_cancels
            .read()
            .unwrap()
            .get(tid)
            .is_some_and(CancellationToken::is_cancelled)
        {
            return true;
        }
        match self.repo.get_task(tid).await {
            Ok(task) => domain::is_terminal_task_status(&task.status),
            Err(StoreError::NotFound) => true,
            Err(_) => false,
        }
    }

    async fn cancel_clone_operations(&self, op_ids: &[String], reason: &str) {
        let now = Utc::now();
        let msg: String = reason.chars().take(4000).collect();
        for oid in op_ids {
            if let Ok(mut op) = self.repo.get_hci_clone_operation(oid).await {
                if !matches!(op.status.as_str(), "succeeded" | "failed" | "cancelled") {
                    op.status = "cancelled".into();
                    op.completed_at = Some(now);
                    op.error_message = msg.clone();
                    let _ = self.repo.update_hci_clone_operation(op).await;
                }
            }
        }
    }

    fn source_vm_lock(&self, cluster_id: &str, source_vm_id: &str) -> Arc<AsyncMutex<()>> {
        let key = format!("{cluster_id}:{source_vm_id}");
        if let Some(lock) = self.source_vm_locks.read().unwrap().get(&key).cloned() {
            return lock;
        }
        let mut map = self.source_vm_locks.write().unwrap();
        map.entry(key)
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    fn capacity_refresh_lock(&self, cluster_id: &str) -> Arc<AsyncMutex<()>> {
        if let Some(lock) = self
            .capacity_refresh_locks
            .read()
            .unwrap()
            .get(cluster_id)
            .cloned()
        {
            return lock;
        }
        let mut map = self.capacity_refresh_locks.write().unwrap();
        map.entry(cluster_id.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    pub fn invalidate_capacity_cache(&self, cluster_id: &str) {
        self.capacity_cache.write().unwrap().remove(cluster_id);
    }

    /// 带单飞合并与短 TTL 缓存的远端容量拉取（`max_age == Duration::ZERO` 强制实盘刷新）。
    async fn fetch_capacity_with_cache(
        &self,
        cluster: &domain::HCICluster,
        max_age: Duration,
    ) -> Result<domain::HCICapacitySnapshot> {
        if !max_age.is_zero() {
            if let Some((ts, snap)) = self.capacity_cache.read().unwrap().get(&cluster.id).cloned() {
                if ts.elapsed() <= max_age {
                    return Ok(snap);
                }
            }
        }
        let lock = self.capacity_refresh_lock(&cluster.id);
        let _guard = lock.lock().await;
        if !max_age.is_zero() {
            if let Some((ts, snap)) = self.capacity_cache.read().unwrap().get(&cluster.id).cloned() {
                if ts.elapsed() <= max_age {
                    return Ok(snap);
                }
            }
        }
        let prov = self.build_provider(cluster)?;
        let live = prov.get_capacity().await.map_err(|e| anyhow!("{e}"))?;
        self.capacity_cache
            .write()
            .unwrap()
            .insert(cluster.id.clone(), (Instant::now(), live.clone()));
        let _ = self
            .repo
            .update_hci_cluster_sync_state(
                &cluster.id,
                Some(live.clone()),
                true,
                Some(Utc::now()),
                String::new(),
            )
            .await;
        Ok(live)
    }

    async fn raise_alert(
        &self,
        level: &str,
        fp: &str,
        title: &str,
        msg: &str,
        payload: BTreeMap<String, Value>,
    ) {
        if let Some(alerts) = &self.alerts {
            let _ = alerts.raise(level, "hci", fp, title, msg, payload).await;
        }
    }

    async fn resolve_alert(&self, fp: &str) {
        if let Some(alerts) = &self.alerts {
            let _ = alerts.resolve_by_fingerprint(fp, "hci_clone").await;
        }
    }

    /// 检测已纳管机器收到的注册/心跳 MAC 是否实际属于另一台动态克隆机（克隆机沿用了模板机 `machine_code`）。
    /// 命中时拒绝污染原模板机记录，触发明确告警；若克隆流水仍处于待认领阶段，将排障提示写入 `op.error_message`（不提前置失败）。
    pub async fn detect_cloned_machine_code_conflict(
        &self,
        existing: &domain::Machine,
        incoming_macs: &[String],
    ) -> Option<String> {
        if !existing.is_hci_managed() || incoming_macs.is_empty() {
            return None;
        }
        let (_, mut norm_incoming) = domain::normalize_mac_list("", incoming_macs);
        if norm_incoming.is_empty() {
            return None;
        }
        norm_incoming.sort();

        let active_ops = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default();

        let matched_active = active_ops.into_iter().find(|op| {
            op.action == "clone"
                && !op.new_vm_id.is_empty()
                && !op.new_mac_addresses.is_empty()
                && !(op.cluster_id == existing.hci_cluster_id && op.new_vm_id == existing.hci_vm_id)
                && domain::has_mac_intersection(&op.new_mac_addresses, &norm_incoming)
        });

        if let Some(mut op) = matched_active {
            let reason = format!(
                "检测到动态克隆机 {} ({}) 上报 MAC {:?} 沿用了已有机器 {} ({}) 的 machine_code，已拒绝覆盖模板机状态；请升级模板机 pzagent 或清理模板机 data/machine_code 后重试",
                op.target_vm_name,
                op.new_vm_id,
                norm_incoming,
                existing.display_name(),
                existing.machine_code,
            );
            // 仅在尚未写入冲突提示时回填 error_message，避免周期心跳重复刷新 op.updated_at 干扰认领超时计时
            if op.error_message.trim().is_empty()
                || !op.error_message.contains(&existing.machine_code)
            {
                op.error_message = reason.clone();
                let _ = self.repo.update_hci_clone_operation(op.clone()).await;
            }
            let mut payload = BTreeMap::new();
            payload.insert("cluster_id".into(), json!(op.cluster_id));
            payload.insert("operation_id".into(), json!(op.id));
            payload.insert("template_id".into(), json!(op.template_id));
            payload.insert("clone_vm_id".into(), json!(op.new_vm_id));
            payload.insert("clone_vm_name".into(), json!(op.target_vm_name));
            payload.insert("clone_macs".into(), json!(op.new_mac_addresses));
            payload.insert("conflict_machine_code".into(), json!(existing.machine_code));
            payload.insert("conflict_vm_id".into(), json!(existing.hci_vm_id));
            self.raise_alert(
                domain::ALERT_LEVEL_WARNING,
                &format!("hci:clone_machine_code_conflict:{}", op.id),
                &format!("动态克隆机沿用了模板机 machine_code（{}）", op.target_vm_name),
                &reason,
                payload,
            )
            .await;
            warn!(
                clone_vm_name = %op.target_vm_name,
                clone_vm_id = %op.new_vm_id,
                conflict_machine_code = %existing.machine_code,
                incoming_macs = ?norm_incoming,
                "拒绝动态克隆机冒用模板机 machine_code 注册/心跳"
            );
            return Some(reason);
        }

        // 即使克隆流水已超时失败或结束，若克隆机仍开机并用模板机 machine_code 发心跳，同样拦截以防模板机状态闪烁
        let recent_ops = self
            .repo
            .list_hci_clone_operations(&existing.hci_cluster_id, 200)
            .await
            .unwrap_or_default();
        let deleted_vm_ids: HashSet<String> = recent_ops
            .iter()
            .filter(|op| op.action == "delete" && op.status == "succeeded")
            .flat_map(|op| [op.new_vm_id.as_str(), op.source_vm_id.as_str()])
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .collect();

        for op in recent_ops {
            if op.action != "clone"
                || op.new_vm_id.is_empty()
                || op.new_mac_addresses.is_empty()
                || deleted_vm_ids.contains(&op.new_vm_id)
            {
                continue;
            }
            if op.cluster_id == existing.hci_cluster_id && op.new_vm_id == existing.hci_vm_id {
                continue;
            }
            if domain::has_mac_intersection(&op.new_mac_addresses, &norm_incoming) {
                let reason = format!(
                    "检测到动态克隆机 {} ({}) 上报 MAC {:?} 沿用了已有机器 {} ({}) 的 machine_code，已拒绝覆盖模板机状态；请清理克隆机 data/machine_code 后重启 pzagent",
                    op.target_vm_name,
                    op.new_vm_id,
                    norm_incoming,
                    existing.display_name(),
                    existing.machine_code,
                );
                let mut payload = BTreeMap::new();
                payload.insert("cluster_id".into(), json!(op.cluster_id));
                payload.insert("operation_id".into(), json!(op.id));
                payload.insert("template_id".into(), json!(op.template_id));
                payload.insert("clone_vm_id".into(), json!(op.new_vm_id));
                payload.insert("clone_vm_name".into(), json!(op.target_vm_name));
                payload.insert("clone_macs".into(), json!(op.new_mac_addresses));
                payload.insert("conflict_machine_code".into(), json!(existing.machine_code));
                payload.insert("conflict_vm_id".into(), json!(existing.hci_vm_id));
                self.raise_alert(
                    domain::ALERT_LEVEL_WARNING,
                    &format!("hci:clone_machine_code_conflict:{}", op.id),
                    &format!("动态克隆机沿用了模板机 machine_code（{}）", op.target_vm_name),
                    &reason,
                    payload,
                )
                .await;
                warn!(
                    clone_vm_name = %op.target_vm_name,
                    clone_vm_id = %op.new_vm_id,
                    conflict_machine_code = %existing.machine_code,
                    incoming_macs = ?norm_incoming,
                    "拦截已结束克隆流水的克隆机冒用模板机 machine_code"
                );
                return Some(reason);
            }
        }

        None
    }

    /// 计算集群的动态克隆与改配核数/内存上限（单宿主机硬件上限 + 集群当前可配余量）。
    pub async fn compute_cluster_clone_limits(
        &self,
        cluster: &domain::HCICluster,
        live_capacity: Option<&domain::HCICapacitySnapshot>,
        sync_remote: bool,
    ) -> Result<CloneLimits> {
        self.compute_cluster_clone_limits_inner(
            cluster,
            live_capacity,
            sync_remote,
            Duration::ZERO,
            None,
        )
        .await
    }

    async fn compute_cluster_clone_limits_inner(
        &self,
        cluster: &domain::HCICluster,
        live_capacity: Option<&domain::HCICapacitySnapshot>,
        sync_remote: bool,
        remote_cache_ttl: Duration,
        exclude_op_ids: Option<&HashSet<String>>,
    ) -> Result<CloneLimits> {
        let cap = if let Some(c) = live_capacity {
            Some(c.clone())
        } else if sync_remote {
            Some(
                self.fetch_capacity_with_cache(cluster, remote_cache_ttl)
                    .await?,
            )
        } else if let Some((_, cached)) = self
            .capacity_cache
            .read()
            .unwrap()
            .get(&cluster.id)
            .cloned()
        {
            Some(cached)
        } else {
            cluster.last_capacity_snapshot.clone()
        };

        let total_vcpu = cap.as_ref().map(|c| c.total_vcpu).unwrap_or(0);
        let allocated_vcpu = cap.as_ref().map(|c| c.allocated_vcpu).unwrap_or(0);
        let avail_vcpu = cap.as_ref().map(|c| c.available_vcpu).unwrap_or(0);
        let total_mem = cap.as_ref().map(|c| c.total_memory_mb).unwrap_or(0);
        let allocated_mem = cap.as_ref().map(|c| c.allocated_memory_mb).unwrap_or(0);
        let allocatable_mem = cap
            .as_ref()
            .map(|c| {
                if c.allocatable_memory_mb > 0 {
                    c.allocatable_memory_mb
                } else {
                    c.total_memory_mb
                }
            })
            .unwrap_or(0);
        let avail_mem = cap.as_ref().map(|c| c.available_memory_mb).unwrap_or(0);

        let raw_host_vcpu = cap.as_ref().map(|c| c.max_host_vcpu).unwrap_or(0);
        let raw_host_mem = cap.as_ref().map(|c| c.max_host_memory_mb).unwrap_or(0);
        let single_vm_max_vcpu = if raw_host_vcpu > 0 {
            raw_host_vcpu
        } else if total_vcpu > 0 {
            total_vcpu
        } else {
            64
        };
        let single_vm_max_memory_mb = if raw_host_mem > 0 {
            raw_host_mem
        } else if total_mem > 0 {
            total_mem
        } else {
            262_144
        };

        let machines = self.repo.list_machines().await.unwrap_or_default();
        let mut managed_used_vcpu = 0i32;
        let mut managed_used_mem = 0i32;
        for m in &machines {
            if m.hci_cluster_id == cluster.id
                && matches!(
                    m.hci_power_state.as_str(),
                    domain::HCI_POWER_RUNNING | domain::HCI_POWER_STARTING
                )
            {
                managed_used_vcpu += if m.hci_vcpu > 0 { m.hci_vcpu } else { 4 };
                managed_used_mem += if m.hci_memory_mb > 0 {
                    m.hci_memory_mb
                } else {
                    8192
                };
            }
        }

        let active_ops: Vec<domain::HCICloneOperation> = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|op| {
                op.cluster_id == cluster.id
                    && op.action == "clone"
                    && !exclude_op_ids.is_some_and(|ex| ex.contains(&op.id))
            })
            .collect();
        let in_flight_clone_vcpu: i32 = active_ops
            .iter()
            .map(|op| if op.target_vcpu > 0 { op.target_vcpu } else { 4 })
            .sum();
        let in_flight_clone_mem: i32 = active_ops
            .iter()
            .map(|op| {
                if op.target_memory_mb > 0 {
                    op.target_memory_mb
                } else {
                    8192
                }
            })
            .sum();
        // 已完成开机进入 waiting_claim 的克隆机已体现在超融合实盘 avail_vcpu/avail_mem 中，不再二次扣减物理余量
        let unbooted_in_flight_vcpu: i32 = active_ops
            .iter()
            .filter(|op| op.status != "waiting_claim")
            .map(|op| if op.target_vcpu > 0 { op.target_vcpu } else { 4 })
            .sum();
        let unbooted_in_flight_mem: i32 = active_ops
            .iter()
            .filter(|op| op.status != "waiting_claim")
            .map(|op| {
                if op.target_memory_mb > 0 {
                    op.target_memory_mb
                } else {
                    8192
                }
            })
            .sum();

        let mut cluster_free_vcpu =
            (avail_vcpu - cluster.min_free_vcpu_reserve.max(0) - unbooted_in_flight_vcpu).max(0);
        let mut cluster_free_mem =
            (avail_mem - cluster.min_free_memory_mb_reserve.max(0) - unbooted_in_flight_mem).max(0);

        if let Some(budget) = cluster.max_vcpu_budget {
            if budget > 0 {
                let budget_free = (budget - managed_used_vcpu - in_flight_clone_vcpu).max(0);
                cluster_free_vcpu = cluster_free_vcpu.min(budget_free);
            }
        }
        if let Some(budget) = cluster.max_memory_mb_budget {
            if budget > 0 {
                let budget_free = (budget - managed_used_mem - in_flight_clone_mem).max(0);
                cluster_free_mem = cluster_free_mem.min(budget_free);
            }
        }

        let effective_max_vcpu = if total_vcpu > 0 {
            single_vm_max_vcpu.min(cluster_free_vcpu)
        } else {
            single_vm_max_vcpu
        };
        let effective_max_mem = if total_mem > 0 {
            single_vm_max_memory_mb.min(cluster_free_mem)
        } else {
            single_vm_max_memory_mb
        };

        let cpu_usage_pct = cap.as_ref().and_then(|c| c.cpu_usage_percent);
        let mem_usage_pct = cap.as_ref().and_then(|c| c.memory_usage_percent);
        let max_cpu_pct = if cluster.max_cpu_usage_percent > 0.0 {
            Some(cluster.max_cpu_usage_percent)
        } else {
            None
        };
        let cpu_usage_blocked = match (cpu_usage_pct, max_cpu_pct) {
            (Some(pct), Some(limit)) => pct >= limit,
            _ => false,
        };

        Ok(CloneLimits {
            cluster_id: cluster.id.clone(),
            total_vcpu,
            allocated_vcpu,
            available_vcpu: avail_vcpu,
            total_memory_mb: total_mem,
            allocated_memory_mb: allocated_mem,
            allocatable_memory_mb: allocatable_mem,
            available_memory_mb: avail_mem,
            cpu_usage_percent: cpu_usage_pct,
            memory_usage_percent: mem_usage_pct,
            max_cpu_usage_percent: max_cpu_pct,
            cpu_usage_blocked,
            realtime_available_vcpu: cap.as_ref().and_then(|c| c.realtime_available_vcpu),
            vcpu_capacity_source: cap
                .as_ref()
                .map(|c| c.vcpu_capacity_source.clone())
                .unwrap_or_default(),
            physical_cpu_cores: cap.as_ref().map(|c| c.physical_cpu_cores).unwrap_or(0),
            logical_cpu_cores: cap.as_ref().map(|c| c.logical_cpu_cores).unwrap_or(0),
            single_vm_max_vcpu: single_vm_max_vcpu.max(1),
            single_vm_max_memory_mb: single_vm_max_memory_mb.max(512),
            cluster_free_vcpu: cluster_free_vcpu.max(0),
            cluster_free_memory_mb: cluster_free_mem.max(0),
            effective_max_vcpu: effective_max_vcpu.max(0),
            effective_max_memory_mb: effective_max_mem.max(0),
            in_flight_clone_count: active_ops.len(),
            in_flight_clone_vcpu,
            in_flight_clone_memory_mb: in_flight_clone_mem,
            has_capacity_snapshot: total_vcpu > 0 || total_mem > 0,
        })
    }

    /// 查询集群下的动态克隆模板清单并附带实时克隆计数与剩余配额统计。
    pub async fn list_cluster_templates_with_stats(
        &self,
        cluster_id: &str,
    ) -> Result<Vec<TemplateWithStats>> {
        let templates = self.repo.list_hci_vm_templates(cluster_id).await?;
        if templates.is_empty() {
            return Ok(Vec::new());
        }
        let machines = self.repo.list_machines().await.unwrap_or_default();
        let active_ops = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default();
        let projects = self.repo.list_projects().await.unwrap_or_default();
        let proj_names: HashMap<String, String> =
            projects.into_iter().map(|p| (p.id, p.name)).collect();

        let mut out = Vec::with_capacity(templates.len());
        for tpl in templates {
            let tpl_machines: Vec<&domain::Machine> = machines
                .iter()
                .filter(|m| {
                    m.hci_is_cloned
                        && m.hci_template_id == tpl.id
                        && m.hci_clone_purpose != HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
                })
                .collect();
            let tpl_active_ops = active_ops
                .iter()
                .filter(|op| {
                    op.template_id == tpl.id
                        && op.action == "clone"
                        && op.trigger_source != HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
                })
                .count();
            let cloned_running = tpl_machines
                .iter()
                .filter(|m| {
                    matches!(
                        m.hci_power_state.as_str(),
                        domain::HCI_POWER_RUNNING | domain::HCI_POWER_STARTING
                    )
                })
                .count();
            let cloned_stopped = tpl_machines
                .iter()
                .filter(|m| m.hci_power_state == domain::HCI_POWER_STOPPED)
                .count();
            let cloned_total = tpl_machines.len();
            let used_total = cloned_total + tpl_active_ops;
            let max_vms = tpl.max_cloned_vms.max(1) as usize;
            let remaining_quota = max_vms.saturating_sub(used_total);
            let p_names: Vec<String> = tpl
                .project_ids
                .iter()
                .filter_map(|pid| proj_names.get(pid).cloned())
                .collect();

            out.push(TemplateWithStats {
                template: tpl,
                project_names: p_names,
                cloned_total,
                cloned_running,
                cloned_stopped,
                active_cloning: tpl_active_ops,
                remaining_quota,
            });
        }
        Ok(out)
    }

    /// 校验集群容量上限与模板配额后，创建手工动态克隆操作并启动后台批量克隆任务。
    pub async fn request_manual_clone_from_template(
        self: &Arc<Self>,
        cluster_id: &str,
        template_id: &str,
        input: ManualCloneInput,
    ) -> Result<Vec<domain::HCICloneOperation>> {
        let cluster = self.repo.get_hci_cluster(cluster_id).await?;
        if !cluster.enabled {
            return Err(anyhow!("超融合集群已停用，无法克隆虚拟机"));
        }
        let tpl = self.repo.get_hci_vm_template(template_id).await?;
        if tpl.cluster_id != cluster.id {
            return Err(anyhow!("克隆模板不属于指定超融合集群"));
        }
        if !tpl.enabled {
            return Err(anyhow!("该克隆模板已停用"));
        }

        let target_count = input.count.max(1) as usize;
        let resolved_clone_type = if input.clone_type.trim().is_empty() {
            if tpl.clone_type.trim().is_empty() {
                domain::HCI_CLONE_TYPE_LINK.to_string()
            } else {
                tpl.clone_type.trim().to_ascii_lowercase()
            }
        } else {
            input.clone_type.trim().to_ascii_lowercase()
        };
        if !domain::valid_hci_clone_type(&resolved_clone_type) {
            return Err(anyhow!("不支持的克隆方式: {resolved_clone_type}"));
        }
        let resolved_policy = if input.power_policy.trim().is_empty() {
            if tpl.default_power_policy.trim().is_empty() {
                domain::HCI_POLICY_ELASTIC.to_string()
            } else {
                tpl.default_power_policy.trim().to_ascii_lowercase()
            }
        } else {
            input.power_policy.trim().to_ascii_lowercase()
        };
        if !matches!(
            resolved_policy.as_str(),
            domain::HCI_POLICY_ELASTIC | domain::HCI_POLICY_ALWAYS_ON | domain::HCI_POLICY_MANUAL
        ) {
            return Err(anyhow!("电源策略仅支持 elastic、always_on 或 manual"));
        }

        // 毫秒级受理：直接沿用模板已记录规格 + 本地缓存容量快照预检（不做阻塞远端 SCP 探测），
        // 真实源机规格同步与实盘余量复核下沉到后台异步克隆批次启动前执行。
        let target_vcpu = tpl.default_vcpu.max(1);
        let target_mem = tpl.default_memory_mb.max(512);

        let limits = self
            .compute_cluster_clone_limits_inner(&cluster, None, false, Duration::ZERO, None)
            .await?;
        if limits.has_capacity_snapshot {
            let total_req_vcpu = target_vcpu * target_count as i32;
            let total_req_mem = target_mem * target_count as i32;
            if total_req_vcpu > limits.cluster_free_vcpu {
                return Err(anyhow!(
                    "集群当前可配 vCPU 余量不足：本次需 {} 核（{} 台 × 模板 {} 核），当前可配余量仅 {} 核",
                    total_req_vcpu,
                    target_count,
                    target_vcpu,
                    limits.cluster_free_vcpu
                ));
            }
            if total_req_mem > limits.cluster_free_memory_mb {
                return Err(anyhow!(
                    "集群当前可配内存余量不足：本次需 {} MB（{} 台 × 模板 {} MB），当前可配余量仅 {} MB",
                    total_req_mem,
                    target_count,
                    target_mem,
                    limits.cluster_free_memory_mb
                ));
            }
        }

        let resolved_project_ids = input
            .project_ids
            .unwrap_or_else(|| tpl.project_ids.clone())
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>();
        let raw_prefix = if !input.name_prefix.trim().is_empty() {
            input.name_prefix.as_str()
        } else if !tpl.name_prefix.trim().is_empty() {
            tpl.name_prefix.as_str()
        } else {
            tpl.os_type.as_str()
        };
        let resolved_prefix = sanitize_name_prefix(raw_prefix);
        let op_reason = if !input.reason.trim().is_empty() {
            input.reason.trim().to_string()
        } else {
            format!(
                "管理员按模板「{}」手动克隆扩容（沿用模板 {}C/{}MB）",
                tpl.name, target_vcpu, target_mem
            )
        };

        let created_ops = {
            let _guard = self.claim_mu.lock().await;
            let all_machines = self.repo.list_machines().await.unwrap_or_default();
            let existing_cloned = all_machines
                .iter()
                .filter(|m| {
                    m.hci_is_cloned
                        && m.hci_template_id == tpl.id
                        && m.hci_clone_purpose != HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
                })
                .count();
            let active_ops = self
                .repo
                .list_active_hci_clone_operations()
                .await
                .unwrap_or_default();
            let active_tpl_ops = active_ops
                .iter()
                .filter(|op| {
                    op.template_id == tpl.id
                        && op.action == "clone"
                        && op.trigger_source != HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
                })
                .count();
            let cloning_tpl_ops = active_ops
                .iter()
                .filter(|op| {
                    op.template_id == tpl.id
                        && op.action == "clone"
                        && is_stage1_cloning_status(&op.status)
                })
                .count();
            let max_cloned = tpl.max_cloned_vms.max(1) as usize;
            let used_quota = existing_cloned + active_tpl_ops;
            let remaining_quota = max_cloned.saturating_sub(used_quota);
            if target_count > remaining_quota {
                return Err(anyhow!(
                    "超出模板最大克隆数上限（上限 {} 台，当前已有/在途 {} 台，最多还可克隆 {} 台）",
                    max_cloned,
                    used_quota,
                    remaining_quota
                ));
            }
            let max_conc = tpl.max_concurrent_cloning.max(1) as usize;
            let concurrent_free = max_conc.saturating_sub(cloning_tpl_ops);
            if target_count > concurrent_free {
                return Err(anyhow!(
                    "超出模板最大并发克隆限制（上限 {} 台，当前克隆中 {} 台，剩余并发槽位 {}）",
                    max_conc,
                    cloning_tpl_ops,
                    concurrent_free
                ));
            }

            let cluster_ops = self
                .repo
                .list_hci_clone_operations(&cluster.id, 500)
                .await
                .unwrap_or_default();
            let mut existing_names = HashSet::new();
            for m in &all_machines {
                if m.hci_cluster_id == cluster.id {
                    if !m.name.is_empty() {
                        existing_names.insert(m.name.clone());
                    }
                    if !m.hci_vm_name.is_empty() {
                        existing_names.insert(m.hci_vm_name.clone());
                    }
                }
            }
            for op in &cluster_ops {
                if !op.target_vm_name.is_empty() {
                    existing_names.insert(op.target_vm_name.clone());
                }
            }

            let vm_names = next_clone_vm_names(&resolved_prefix, target_count, &existing_names);
            let mut created = Vec::with_capacity(vm_names.len());
            for vm_name in vm_names {
                let op = domain::HCICloneOperation {
                    id: Uuid::new_v4().to_string(),
                    cluster_id: cluster.id.clone(),
                    template_id: tpl.id.clone(),
                    action: "clone".into(),
                    status: "pending".into(),
                    trigger_source: "manual".into(),
                    trigger_task_id: String::new(),
                    source_vm_id: tpl.source_vm_id.clone(),
                    source_snapshot_id: tpl.source_snapshot_id.clone(),
                    clone_type: resolved_clone_type.clone(),
                    target_vm_name: vm_name,
                    target_vcpu,
                    target_memory_mb: target_mem,
                    target_project_ids: resolved_project_ids.clone(),
                    target_power_policy: resolved_policy.clone(),
                    new_vm_id: String::new(),
                    new_mac_addresses: Vec::new(),
                    claimed_machine_code: String::new(),
                    provider_task_id: String::new(),
                    requested_by_user_id: input.user_id.clone(),
                    reason: op_reason.clone(),
                    error_message: String::new(),
                    ..Default::default()
                };
                created.push(self.repo.create_hci_clone_operation(op).await?);
            }
            created
        };

        let op_ids: Vec<String> = created_ops.iter().map(|o| o.id.clone()).collect();
        self.spawn_clone_batches(cluster.id.clone(), op_ids);
        Ok(created_ops)
    }

    /// 为 AI 排障按指定模板克隆 1 台临时诊断测试机：
    /// - **不受模板最大克隆数上限（`max_cloned_vms`）限制**；
    /// - **严格受超融合集群资源墙限制**（CPU 使用率红线、物理保留余量与 vCPU/内存预算上限）；
    /// - **强制绑定到期自动销毁时间（`auto_destroy_at`）**，防止 AI 忘记释放造成资源泄漏；
    /// - 认领上线后自动置入维护模式，不参与普通测试任务调度。
    pub async fn request_ai_diagnostic_clone(
        self: &Arc<Self>,
        template_id: &str,
        input: AiDiagnosticCloneInput,
    ) -> Result<domain::HCICloneOperation> {
        let tpl = self.repo.get_hci_vm_template(template_id).await?;
        if !tpl.enabled {
            return Err(anyhow!("该克隆模板已停用，无法克隆排障机"));
        }
        let cluster = self.repo.get_hci_cluster(&tpl.cluster_id).await?;
        if !cluster.enabled {
            return Err(anyhow!("所属超融合集群已停用，无法克隆排障机"));
        }

        let resolved_clone_type = if tpl.clone_type.trim().is_empty() {
            domain::HCI_CLONE_TYPE_LINK.to_string()
        } else {
            tpl.clone_type.trim().to_ascii_lowercase()
        };
        let target_vcpu = tpl.default_vcpu.max(1);
        let target_mem = tpl.default_memory_mb.max(512);
        let ttl_minutes = input
            .ttl_minutes
            .unwrap_or(AI_DIAGNOSTIC_DEFAULT_TTL_MINUTES)
            .clamp(AI_DIAGNOSTIC_MIN_TTL_MINUTES, AI_DIAGNOSTIC_MAX_TTL_MINUTES);

        // 严格校验超融合集群资源墙（含 CPU 使用率红线、物理保留余量与预算上限），绕过模板 max_cloned_vms 上限
        let limits = match self
            .compute_cluster_clone_limits_inner(&cluster, None, true, Duration::from_secs(15), None)
            .await
        {
            Ok(l) => l,
            Err(_) => {
                self.compute_cluster_clone_limits_inner(&cluster, None, false, Duration::ZERO, None)
                    .await?
            }
        };
        if limits.cpu_usage_blocked {
            return Err(anyhow!(
                "触发超融合资源墙拦截：集群「{}」当前 CPU 使用率 {:.1}% 已达或超过上限 {:.1}%，禁止克隆排障机",
                cluster.name,
                limits.cpu_usage_percent.unwrap_or(0.0),
                limits.max_cpu_usage_percent.unwrap_or(0.0)
            ));
        }
        if limits.has_capacity_snapshot {
            if target_vcpu > limits.cluster_free_vcpu {
                return Err(anyhow!(
                    "触发超融合资源墙拦截：集群「{}」可配 vCPU 余量不足（本次需 {} 核，当前可配余量仅 {} 核）",
                    cluster.name,
                    target_vcpu,
                    limits.cluster_free_vcpu
                ));
            }
            if target_mem > limits.cluster_free_memory_mb {
                return Err(anyhow!(
                    "触发超融合资源墙拦截：集群「{}」可配内存余量不足（本次需 {} MB，当前可配余量仅 {} MB）",
                    cluster.name,
                    target_mem,
                    limits.cluster_free_memory_mb
                ));
            }
        }

        let resolved_project_ids = input
            .project_ids
            .unwrap_or_else(|| tpl.project_ids.clone())
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>();
        let base_prefix = if !tpl.name_prefix.trim().is_empty() {
            tpl.name_prefix.as_str()
        } else {
            tpl.os_type.as_str()
        };
        let resolved_prefix = sanitize_name_prefix(&format!("ai-diag-{base_prefix}"));
        // op.auto_destroy_at 仅用于克隆开机/认领超时前的孤儿 VM 回收兜底；
        // 认领上线并被 AI 会话占用后，机器本身的销毁倒计时将在 AI 释放占用时起算（idle_ttl_minutes）。
        let orphan_deadline = Utc::now() + ChronoDuration::minutes(ttl_minutes.max(60) as i64);
        let req_session_id = input.session_id.trim().to_string();
        let op_reason = if !input.reason.trim().is_empty() {
            input.reason.trim().to_string()
        } else {
            format!(
                "AI 排障按模板「{}」临时克隆（释放占用后闲置 {} 分钟自动销毁）",
                tpl.name, ttl_minutes
            )
        };

        let created = {
            let _guard = self.claim_mu.lock().await;
            let all_machines = self.repo.list_machines().await.unwrap_or_default();
            let cluster_ops = self
                .repo
                .list_hci_clone_operations(&cluster.id, 500)
                .await
                .unwrap_or_default();
            let mut existing_names = HashSet::new();
            for m in &all_machines {
                if m.hci_cluster_id == cluster.id {
                    if !m.name.is_empty() {
                        existing_names.insert(m.name.clone());
                    }
                    if !m.hci_vm_name.is_empty() {
                        existing_names.insert(m.hci_vm_name.clone());
                    }
                }
            }
            for op in &cluster_ops {
                if !op.target_vm_name.is_empty() {
                    existing_names.insert(op.target_vm_name.clone());
                }
            }
            let vm_name = next_clone_vm_names(&resolved_prefix, 1, &existing_names)
                .into_iter()
                .next()
                .unwrap_or_else(|| format!("{resolved_prefix}-1"));

            let op = domain::HCICloneOperation {
                id: Uuid::new_v4().to_string(),
                cluster_id: cluster.id.clone(),
                template_id: tpl.id.clone(),
                action: "clone".into(),
                status: "pending".into(),
                trigger_source: HCI_CLONE_PURPOSE_AI_DIAGNOSTIC.into(),
                trigger_task_id: input.task_id.trim().to_string(),
                source_vm_id: tpl.source_vm_id.clone(),
                source_snapshot_id: tpl.source_snapshot_id.clone(),
                clone_type: resolved_clone_type,
                target_vm_name: vm_name,
                target_vcpu,
                target_memory_mb: target_mem,
                target_project_ids: resolved_project_ids,
                target_power_policy: domain::HCI_POLICY_MANUAL.into(),
                new_vm_id: String::new(),
                new_mac_addresses: Vec::new(),
                claimed_machine_code: String::new(),
                provider_task_id: String::new(),
                requested_by_user_id: input.user_id,
                reason: op_reason,
                error_message: String::new(),
                auto_destroy_at: Some(orphan_deadline),
                idle_ttl_minutes: ttl_minutes,
                requested_by_session_id: req_session_id,
                ..Default::default()
            };
            self.repo.create_hci_clone_operation(op).await?
        };

        self.spawn_clone_batches(cluster.id.clone(), vec![created.id.clone()]);
        Ok(created)
    }

    pub fn spawn_clone_batches(self: &Arc<Self>, cluster_id: String, op_ids: Vec<String>) {
        for chunk in op_ids.chunks(MAX_PROVIDER_BATCH_CLONE_COUNT) {
            let svc = Arc::clone(self);
            let cid = cluster_id.clone();
            let batch_ids = chunk.to_vec();
            tokio::spawn(async move {
                if let Err(err) = svc.execute_clone_batch(&cid, &batch_ids).await {
                    warn!(cluster_id = %cid, error = %err, "后台动态克隆批次执行失败");
                }
            });
        }
    }

    /// 执行同源同批克隆操作：阶段 1（源机加锁关机 + 原生 count=N 批量克隆）→ 阶段 2（并发联网/归组/开机/认领）。
    pub async fn execute_clone_batch(
        self: &Arc<Self>,
        cluster_id: &str,
        op_ids: &[String],
    ) -> Result<()> {
        if op_ids.is_empty() {
            return Ok(());
        }
        let cluster = match self.repo.get_hci_cluster(cluster_id).await {
            Ok(c) => c,
            Err(_) => {
                self.fail_clone_operations(op_ids, "关联超融合集群不存在").await;
                return Err(anyhow!("关联超融合集群不存在"));
            }
        };
        let provider: Arc<dyn Provider> = match self.build_provider(&cluster) {
            Ok(p) => Arc::from(p),
            Err(err) => {
                self.fail_clone_operations(op_ids, &err.to_string()).await;
                return Err(err);
            }
        };

        let mut ops = Vec::new();
        for oid in op_ids {
            if let Ok(op) = self.repo.get_hci_clone_operation(oid).await {
                if !matches!(
                    op.status.as_str(),
                    "succeeded" | "failed" | "cancelled" | "waiting_claim"
                ) {
                    ops.push(op);
                }
            }
        }
        if ops.is_empty() {
            return Ok(());
        }

        let source_vm_id = ops[0].source_vm_id.clone();
        let template_id = ops[0].template_id.clone();
        let target_group_id = if !template_id.is_empty() {
            self.repo
                .get_hci_vm_template(&template_id)
                .await
                .ok()
                .map(|t| t.target_group_id)
                .filter(|g| !g.trim().is_empty())
        } else {
            None
        };

        let mut phase2_items: Vec<(String, String)> = Vec::new();
        let mut aborted_phase1_targets: Vec<BatchDestroyTarget> = Vec::new();

        // 若为任务触发且配置了「模板机执行」，按全局锁顺序 Level-1(task_pre_clone_lock) → Level-2(source_vm_lock) 加锁，
        // 保证同一任务即便产生多个克隆批次，模板机预执行也严格只执行一次且无死锁。
        let auto_task_id: Option<String> = ops
            .first()
            .filter(|op| op.trigger_source == "auto_demand" && !op.trigger_task_id.is_empty())
            .map(|op| op.trigger_task_id.clone());

        if let Some(ref tid) = auto_task_id {
            if self.is_task_stopped(tid).await {
                let ids: Vec<String> = ops.iter().map(|o| o.id.clone()).collect();
                self.cancel_clone_operations(&ids, "任务已停止，自动取消剩余克隆任务")
                    .await;
                return Ok(());
            }
        }

        let _task_pre_clone_guard = if let Some(ref tid) = auto_task_id {
            let needs_lock = self
                .repo
                .get_task(tid)
                .await
                .ok()
                .map(|t| {
                    !domain::is_terminal_task_status(&t.status)
                        && !t.template_pre_clone_script.trim().is_empty()
                        && !t.template_pre_clone_done
                })
                .unwrap_or(false);
            if needs_lock {
                let lock = self.task_pre_clone_lock(tid);
                Some(lock.lock_owned().await)
            } else {
                None
            }
        } else {
            None
        };

        // 阶段 1：按 (cluster_id, source_vm_id) 加锁，确保必要时先拉起模板机执行预命令并关机，再以 count=N 一次克隆
        {
            let src_lock = self.source_vm_lock(cluster_id, &source_vm_id);
            let _lock_guard = src_lock.lock().await;

            // 拿到锁后重新核验任务与操作状态，防止排队等待锁期间任务已被取消/终止
            let mut phase1_ops = Vec::new();
            let now = Utc::now();
            for stale_op in ops {
                let Ok(mut op) = self.repo.get_hci_clone_operation(&stale_op.id).await else {
                    continue;
                };
                if matches!(
                    op.status.as_str(),
                    "succeeded" | "failed" | "cancelled" | "waiting_claim"
                ) {
                    continue;
                }
                if !op.new_vm_id.is_empty()
                    && matches!(op.status.as_str(), "configuring" | "booting")
                {
                    phase2_items.push((op.id.clone(), op.new_vm_id.clone()));
                    continue;
                }
                if op.started_at.is_none() {
                    op.started_at = Some(now);
                }
                phase1_ops.push(op);
            }

            if !phase1_ops.is_empty() {
                let mut leader = phase1_ops[0].clone();
                let batch_count = phase1_ops.len();
                let phase1_ids: Vec<String> = phase1_ops.iter().map(|o| o.id.clone()).collect();
                let phase1_id_set: HashSet<String> = phase1_ids.iter().cloned().collect();

                if let Some(ref tid) = auto_task_id {
                    if self.is_task_stopped(tid).await {
                        self.cancel_clone_operations(
                            &phase1_ids,
                            "任务已停止，自动取消剩余克隆任务",
                        )
                        .await;
                        return Ok(());
                    }
                }

                // 若触发任务配置了「模板机执行」，在克隆前先拉起模板机执行完并关机（同任务仅生效一次）
                if leader.trigger_source == "auto_demand" && !leader.trigger_task_id.is_empty() {
                    if let Ok(task) = self.repo.get_task(&leader.trigger_task_id).await {
                        if domain::is_terminal_task_status(&task.status) {
                            self.cancel_clone_operations(
                                &phase1_ids,
                                "任务已停止，自动取消剩余克隆任务",
                            )
                            .await;
                            return Ok(());
                        }
                        if !task.template_pre_clone_script.trim().is_empty() {
                            if task.template_pre_clone_status == "failed" {
                                let msg = "该任务的模板机执行已失败，已中止自动克隆";
                                self.fail_clone_operations(&phase1_ids, msg).await;
                                return Err(anyhow!(msg));
                            }
                            if !task.template_pre_clone_done {
                                for op in &mut phase1_ops {
                                    op.status = "preparing_template".into();
                                    let _ = self.repo.update_hci_clone_operation(op.clone()).await;
                                }
                                let _ = self
                                    .repo
                                    .update_task_template_pre_clone(
                                        &task.id,
                                        "running",
                                        false,
                                        None,
                                        "",
                                    )
                                    .await;

                                let cancel_tok = self.task_cancel_token(&task.id);
                                match self
                                    .execute_template_pre_clone(
                                        &cluster,
                                        provider.as_ref(),
                                        &source_vm_id,
                                        &task,
                                        &leader.id,
                                        &cancel_tok,
                                    )
                                    .await
                                {
                                    Ok(PreCloneOutcome::Completed) => {}
                                    Ok(PreCloneOutcome::Cancelled) => {
                                        self.cancel_clone_operations(
                                            &phase1_ids,
                                            "任务已停止，已中止模板机执行并取消后续克隆",
                                        )
                                        .await;
                                        return Ok(());
                                    }
                                    Err(err) => {
                                        if self.is_task_stopped(&task.id).await {
                                            self.cancel_clone_operations(
                                                &phase1_ids,
                                                "任务已停止，已中止模板机执行并取消后续克隆",
                                            )
                                            .await;
                                            return Ok(());
                                        }
                                        let msg = err.to_string();
                                        self.fail_clone_operations(&phase1_ids, &msg).await;
                                        self.handle_template_pre_clone_failure(
                                            &cluster,
                                            &source_vm_id,
                                            &task,
                                            &msg,
                                        )
                                        .await;
                                        return Err(err);
                                    }
                                }
                            }
                        }
                    }
                }

                // 模板机执行并关机后、发起实际克隆前再次校验任务是否已被取消/终止
                if let Some(ref tid) = auto_task_id {
                    if self.is_task_stopped(tid).await {
                        self.cancel_clone_operations(
                            &phase1_ids,
                            "任务已停止，取消后续克隆操作",
                        )
                        .await;
                        return Ok(());
                    }
                }

                for op in &mut phase1_ops {
                    op.status = "cloning".into();
                    let _ = self.repo.update_hci_clone_operation(op.clone()).await;
                }
                leader.status = "cloning".into();

                // 异步后台实盘规格同步与实时容量复核（不阻塞前台点击；超限时将流水精准置 failed 并写明原因）
                let mut verified_vcpu = leader.target_vcpu.max(1);
                let mut verified_mem = leader.target_memory_mb.max(512);
                if let Ok(src_vm) = provider.get_vm(&source_vm_id).await {
                    let v = src_vm.vcpu.max(1);
                    let m = src_vm.memory_mb.max(512);
                    verified_vcpu = v;
                    verified_mem = m;
                    if !template_id.is_empty() {
                        if let Ok(mut tpl) = self.repo.get_hci_vm_template(&template_id).await {
                            if tpl.default_vcpu != v
                                || tpl.default_memory_mb != m
                                || (!src_vm.name.is_empty() && tpl.source_vm_name.is_empty())
                            {
                                if !src_vm.name.is_empty() {
                                    tpl.source_vm_name = src_vm.name.clone();
                                }
                                tpl.default_vcpu = v;
                                tpl.min_vcpu = tpl.min_vcpu.min(v).max(1);
                                tpl.max_vcpu = tpl.max_vcpu.max(v);
                                tpl.default_memory_mb = m;
                                tpl.min_memory_mb = tpl.min_memory_mb.min(m).max(512);
                                tpl.max_memory_mb = tpl.max_memory_mb.max(m);
                                let _ = self.repo.update_hci_vm_template(tpl).await;
                            }
                        }
                    }
                    if leader.target_vcpu != v || leader.target_memory_mb != m {
                        leader.target_vcpu = v;
                        leader.target_memory_mb = m;
                        for oid in &phase1_ids {
                            if let Ok(mut op) = self.repo.get_hci_clone_operation(oid).await {
                                op.target_vcpu = v;
                                op.target_memory_mb = m;
                                let _ = self.repo.update_hci_clone_operation(op).await;
                            }
                        }
                    }
                }
                if matches!(
                    leader.trigger_source.as_str(),
                    "manual" | HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
                ) {
                    match self
                        .compute_cluster_clone_limits_inner(
                            &cluster,
                            None,
                            true,
                            Duration::from_secs(15),
                            Some(&phase1_id_set),
                        )
                        .await
                    {
                        Ok(live_limits) => {
                            if live_limits.cpu_usage_blocked {
                                let msg = format!(
                                    "后台实盘复核失败：触发超融合资源墙拦截，集群当前 CPU 使用率 {:.1}% 已达上限 {:.1}%",
                                    live_limits.cpu_usage_percent.unwrap_or(0.0),
                                    live_limits.max_cpu_usage_percent.unwrap_or(0.0)
                                );
                                self.fail_clone_operations(&phase1_ids, &msg).await;
                                return Err(anyhow!(msg));
                            }
                            if live_limits.has_capacity_snapshot {
                                let total_req_vcpu = verified_vcpu * batch_count as i32;
                                let total_req_mem = verified_mem * batch_count as i32;
                                if total_req_vcpu > live_limits.cluster_free_vcpu {
                                    let msg = format!(
                                        "后台实盘复核失败：集群当前可配 vCPU 余量不足，本次需 {} 核（{} 台 × {} 核），实盘可配余量仅 {} 核",
                                        total_req_vcpu,
                                        batch_count,
                                        verified_vcpu,
                                        live_limits.cluster_free_vcpu
                                    );
                                    self.fail_clone_operations(&phase1_ids, &msg).await;
                                    return Err(anyhow!(msg));
                                }
                                if total_req_mem > live_limits.cluster_free_memory_mb {
                                    let msg = format!(
                                        "后台实盘复核失败：集群当前可配内存余量不足，本次需 {} MB（{} 台 × {} MB），实盘可配余量仅 {} MB",
                                        total_req_mem,
                                        batch_count,
                                        verified_mem,
                                        live_limits.cluster_free_memory_mb
                                    );
                                    self.fail_clone_operations(&phase1_ids, &msg).await;
                                    return Err(anyhow!(msg));
                                }
                            }
                        }
                        Err(err) => {
                            warn!(
                                cluster_id = %cluster.id,
                                error = %err,
                                "后台克隆前实盘容量复核拉取失败，沿用预检结果继续执行"
                            );
                        }
                    }
                }

                let batch_name = leader.target_vm_name.clone();
                let busy_deadline = Instant::now() + CLONE_BUSY_RETRY_TIMEOUT;
                let mut clone_attempt = 0u32;
                let mut pre_clone_vm_ids: HashSet<String> = HashSet::new();

                let phase1_res: Result<Vec<String>> = loop {
                    if let Some(ref tid) = auto_task_id {
                        if self.is_task_stopped(tid).await {
                            self.cancel_clone_operations(
                                &phase1_ids,
                                "任务已停止，自动取消剩余克隆任务",
                            )
                            .await;
                            return Ok(());
                        }
                    }
                    let req_token = if clone_attempt == 0 {
                        leader.id.clone()
                    } else {
                        format!("{}:r{clone_attempt}", leader.id)
                    };

                    let step_res: Result<Vec<String>, ProviderError> = async {
                        self.ensure_source_vm_stopped_before_clone(
                            &cluster,
                            provider.as_ref(),
                            &source_vm_id,
                            &req_token,
                        )
                        .await?;

                        if let Some(ref tid) = auto_task_id {
                            if self.is_task_stopped(tid).await {
                                return Ok(Vec::new());
                            }
                        }

                        if batch_count > 1 {
                            if let Ok(vms) = provider.list_vms().await {
                                pre_clone_vm_ids = vms.into_iter().map(|v| v.vm_id).collect();
                            }
                        }

                        let short_id = &leader.id[..leader.id.len().min(8)];
                        let desc = if batch_count == 1 {
                            format!("TestX 动态克隆 ({short_id})")
                        } else {
                            format!("TestX 批量动态克隆 x{batch_count} ({short_id})")
                        };
                        let clone_res = provider
                            .clone_vm(CloneVMRequest {
                                source_vm_id: source_vm_id.clone(),
                                name: batch_name.clone(),
                                count: batch_count as i32,
                                clone_type: leader.clone_type.clone(),
                                snapshot_id: if leader.source_snapshot_id.is_empty() {
                                    None
                                } else {
                                    Some(leader.source_snapshot_id.clone())
                                },
                                group_id: target_group_id.clone(),
                                power_on: false,
                                connect_network: true,
                                description: desc,
                                request_id: req_token.clone(),
                            })
                            .await?;

                        let mut vm_ids: Vec<String> = clone_res
                            .vm_ids
                            .into_iter()
                            .map(|u| u.trim().to_string())
                            .filter(|u| !u.is_empty())
                            .collect();
                        let provider_task_id = clone_res.provider_task_id;

                        for (idx, oid) in phase1_ids.iter().enumerate() {
                            if let Ok(mut op) = self.repo.get_hci_clone_operation(oid).await {
                                op.provider_task_id = provider_task_id.clone();
                                if let Some(vid) = vm_ids.get(idx) {
                                    op.new_vm_id = vid.clone();
                                }
                                let _ = self.repo.update_hci_clone_operation(op).await;
                            }
                        }

                        let task_status = poll_provider_task(
                            provider.as_ref(),
                            &provider_task_id,
                            CLONE_TASK_TIMEOUT,
                        )
                        .await?;

                        if vm_ids.len() < batch_count {
                            if batch_count == 1 {
                                if let Some(ref ts) = task_status {
                                    if !ts.object_id.trim().is_empty() {
                                        vm_ids.push(ts.object_id.trim().to_string());
                                    }
                                }
                            }
                            if vm_ids.len() < batch_count {
                                let all_vms = provider.list_vms().await.unwrap_or_default();
                                let mut used_ids: HashSet<String> =
                                    vm_ids.iter().cloned().collect();
                                used_ids.insert(source_vm_id.clone());
                                if batch_count == 1 {
                                    let matched: Vec<_> = all_vms
                                        .into_iter()
                                        .filter(|v| {
                                            v.name == batch_name && !used_ids.contains(&v.vm_id)
                                        })
                                        .collect();
                                    if matched.len() == 1 {
                                        vm_ids.push(matched[0].vm_id.clone());
                                    }
                                } else {
                                    let target_names: HashSet<String> = phase1_ops
                                        .iter()
                                        .map(|o| o.target_vm_name.clone())
                                        .collect();
                                    let mut newly: Vec<_> = all_vms
                                        .into_iter()
                                        .filter(|v| {
                                            !used_ids.contains(&v.vm_id)
                                                && !pre_clone_vm_ids.contains(&v.vm_id)
                                        })
                                        .collect();
                                    newly.sort_by(|a, b| {
                                        let pa = if target_names.contains(&a.name)
                                            || a.name.starts_with(&batch_name)
                                        {
                                            0
                                        } else {
                                            1
                                        };
                                        let pb = if target_names.contains(&b.name)
                                            || b.name.starts_with(&batch_name)
                                        {
                                            0
                                        } else {
                                            1
                                        };
                                        pa.cmp(&pb)
                                            .then_with(|| a.name.cmp(&b.name))
                                            .then_with(|| a.vm_id.cmp(&b.vm_id))
                                    });
                                    for cand in newly {
                                        if vm_ids.len() >= batch_count {
                                            break;
                                        }
                                        vm_ids.push(cand.vm_id);
                                    }
                                }
                            }
                        }

                        if vm_ids.is_empty() {
                            return Err(ProviderError::new(
                                ErrorKind::Permanent,
                                "克隆任务完成但未能识别新创建的虚拟机 ID",
                            ));
                        }
                        Ok(vm_ids)
                    }
                    .await;

                    match step_res {
                        Ok(ids) => {
                            break Ok(ids);
                        }
                        Err(err)
                            if (err.kind == ErrorKind::Transient
                                || is_hci_busy_retryable_error(&err))
                                && Instant::now() < busy_deadline =>
                        {
                            clone_attempt += 1;
                            for oid in &phase1_ids {
                                if let Ok(mut op) = self.repo.get_hci_clone_operation(oid).await {
                                    if op.status == "cloning" {
                                        op.provider_task_id.clear();
                                        op.new_vm_id.clear();
                                        let _ = self.repo.update_hci_clone_operation(op).await;
                                    }
                                }
                            }
                            info!(
                                batch_name = %batch_name,
                                attempt = clone_attempt,
                                error = %err,
                                "动态克隆遇到源虚拟机忙碌/锁定，稍后自动重试"
                            );
                            tokio::time::sleep(CLONE_BUSY_RETRY_INTERVAL).await;
                            continue;
                        }
                        Err(err) => break Err(anyhow!("{err}")),
                    }
                };

                match phase1_res {
                    Ok(vm_ids) => {
                        let task_stopped_now = match auto_task_id.as_deref() {
                            Some(tid) => self.is_task_stopped(tid).await,
                            None => false,
                        };
                        if task_stopped_now {
                            let now_cancel = Utc::now();
                            for (idx, oid) in phase1_ids.iter().enumerate() {
                                let vid_opt = vm_ids.get(idx).cloned();
                                if let Ok(mut op) = self.repo.get_hci_clone_operation(oid).await {
                                    if let Some(ref vid) = vid_opt {
                                        op.new_vm_id = vid.clone();
                                    }
                                    op.status = "cancelled".into();
                                    op.completed_at = Some(now_cancel);
                                    op.error_message =
                                        "任务在克隆阶段已停止，自动取消并彻底删除刚克隆出的虚拟机"
                                            .into();
                                    let _ = self.repo.update_hci_clone_operation(op.clone()).await;
                                    if let Some(vid) = vid_opt {
                                        aborted_phase1_targets.push(BatchDestroyTarget {
                                            cluster_id: cluster.id.clone(),
                                            vm_id: vid,
                                            vm_name: op.target_vm_name,
                                            template_id: op.template_id,
                                            machine_code: String::new(),
                                            mac_addresses: op.new_mac_addresses,
                                            vcpu: op.target_vcpu,
                                            memory_mb: op.target_memory_mb,
                                            trigger_task_id: op.trigger_task_id,
                                        });
                                    }
                                }
                            }
                            // 兼容 vm_ids 数量大于 phase1_ids 的罕见边界，同样纳入清理避免孤儿 VM
                            for extra_vid in vm_ids.iter().skip(phase1_ids.len()) {
                                aborted_phase1_targets.push(BatchDestroyTarget {
                                    cluster_id: cluster.id.clone(),
                                    vm_id: extra_vid.clone(),
                                    vm_name: leader.target_vm_name.clone(),
                                    template_id: leader.template_id.clone(),
                                    machine_code: String::new(),
                                    mac_addresses: Vec::new(),
                                    vcpu: leader.target_vcpu,
                                    memory_mb: leader.target_memory_mb,
                                    trigger_task_id: leader.trigger_task_id.clone(),
                                });
                            }
                        } else {
                            let mut unmatched = Vec::new();
                            for (idx, oid) in phase1_ids.iter().enumerate() {
                                if let Some(vid) = vm_ids.get(idx) {
                                    if let Ok(mut op) =
                                        self.repo.get_hci_clone_operation(oid).await
                                    {
                                        op.status = "configuring".into();
                                        op.new_vm_id = vid.clone();
                                        let _ = self.repo.update_hci_clone_operation(op).await;
                                    }
                                    phase2_items.push((oid.clone(), vid.clone()));
                                } else {
                                    unmatched.push(oid.clone());
                                }
                            }
                            if !unmatched.is_empty() {
                                self.fail_clone_operations(
                                    &unmatched,
                                    &format!(
                                        "批量克隆返回虚拟机数量不足（期望 {} 台，实际识别 {} 台）",
                                        batch_count,
                                        vm_ids.len()
                                    ),
                                )
                                .await;
                            }
                        }
                    }
                    Err(err) => {
                        if let Some(ref tid) = auto_task_id {
                            if self.is_task_stopped(tid).await {
                                self.cancel_clone_operations(
                                    &phase1_ids,
                                    "任务已停止，自动取消克隆任务",
                                )
                                .await;
                                return Ok(());
                            }
                        }
                        self.fail_clone_operations(&phase1_ids, &err.to_string())
                            .await;
                        return Err(err);
                    }
                }
            }
        } // 释放源模板机锁，后续批次可立刻开始阶段 1 克隆
        drop(_task_pre_clone_guard);

        // 阶段 1 存储克隆已完成且所有操作已退出 cloning 状态：立即唤醒编排器，无缝接棒下一批满额并发克隆
        if !phase2_items.is_empty() && aborted_phase1_targets.is_empty() {
            self.notify_hci();
        }

        // 若任务在阶段 1 克隆途中被取消/终止，释放模板机锁后立即批量彻底删除刚产出的克隆机（跳过阶段 2 开机）
        if !aborted_phase1_targets.is_empty() {
            let _ = self
                .destroy_targets_batch(
                    aborted_phase1_targets,
                    true,
                    "任务在克隆阶段已停止，自动彻底删除刚创建的克隆虚拟机",
                    "",
                    "task_abort",
                )
                .await;
            return Ok(());
        }

        // 阶段 2：全批克隆机并发联网校验、归组、采集 MAC、开机并等待 MAC 自动认领
        if !phase2_items.is_empty() {
            let futs = phase2_items.into_iter().map(|(oid, vid)| {
                let prov = Arc::clone(&provider);
                let gid = target_group_id.clone();
                let svc = Arc::clone(self);
                async move {
                    let r = svc
                        .finalize_single_cloned_vm(prov.as_ref(), &oid, &vid, gid.as_deref())
                        .await;
                    (oid, r)
                }
            });
            let results = join_all(futs).await;
            let mut aborted_phase2_targets = Vec::new();
            for (oid, res) in results {
                match res {
                    Ok(FinalizeOutcome::Ready) => {}
                    Ok(FinalizeOutcome::Cancelled(target)) => {
                        aborted_phase2_targets.push(target);
                    }
                    Err(err) => {
                        self.fail_clone_operations(&[oid], &err.to_string()).await;
                    }
                }
            }
            if !aborted_phase2_targets.is_empty() {
                let _ = self
                    .destroy_targets_batch(
                        aborted_phase2_targets,
                        true,
                        "任务在配置/开机阶段已停止，自动彻底删除克隆虚拟机",
                        "",
                        "task_abort",
                    )
                    .await;
            }
        }
        Ok(())
    }

    async fn execute_template_pre_clone(
        &self,
        cluster: &domain::HCICluster,
        provider: &dyn Provider,
        source_vm_id: &str,
        task: &domain::Task,
        request_id: &str,
        cancel_token: &CancellationToken,
    ) -> Result<PreCloneOutcome> {
        if cancel_token.is_cancelled() || self.is_task_stopped(&task.id).await {
            let _ = self
                .repo
                .update_task_template_pre_clone(
                    &task.id,
                    "cancelled",
                    false,
                    Some(Utc::now()),
                    "任务已停止，已取消模板机执行",
                )
                .await;
            return Ok(PreCloneOutcome::Cancelled);
        }

        let rendered_cmd = crate::service::framework_service::render_command_template(
            &task.template_pre_clone_script,
            &task.params,
            &task.retry_targets,
            &task.branch,
        );
        let trimmed_cmd = rendered_cmd.trim().to_string();
        if trimmed_cmd.is_empty() {
            let _ = self
                .repo
                .update_task_template_pre_clone(
                    &task.id,
                    "succeeded",
                    true,
                    Some(Utc::now()),
                    "",
                )
                .await;
            return Ok(PreCloneOutcome::Completed);
        }

        let src_vm = provider
            .get_vm(source_vm_id)
            .await
            .map_err(|e| anyhow!("读取源模板虚拟机失败: {e}"))?;
        let vm_label = if src_vm.name.trim().is_empty() {
            source_vm_id.to_string()
        } else {
            src_vm.name.clone()
        };
        let initial_state = normalize_power_state(&src_vm.power_state);

        // 先检查源模板机是否正承载活跃测试任务，避免打断正在运行的任务
        let machines = self.repo.list_machines().await.unwrap_or_default();
        let initial_bound = find_source_vm_machine(&machines, &cluster.id, source_vm_id, &src_vm);
        if let Some(ref m) = initial_bound {
            let active_allocs = self
                .repo
                .list_active_allocations()
                .await
                .unwrap_or_default();
            let has_lease = active_allocs.iter().any(|a| a.machine_code == m.machine_code);
            if has_lease
                || !m.current_task_id.is_empty()
                || !m.current_execution_id.is_empty()
                || matches!(
                    m.execution_status.as_str(),
                    "preparing" | "running" | "stopping"
                )
            {
                return Err(anyhow!(
                    "模板机执行失败：源模板机「{}」当前正有活跃任务运行，无法执行克隆前命令",
                    vm_label
                ));
            }
        }

        let mut booted_by_us = false;
        if initial_state != domain::HCI_POWER_RUNNING {
            if cancel_token.is_cancelled() || self.is_task_stopped(&task.id).await {
                let _ = self
                    .repo
                    .update_task_template_pre_clone(
                        &task.id,
                        "cancelled",
                        false,
                        Some(Utc::now()),
                        "任务已停止，已取消模板机开机与预执行",
                    )
                    .await;
                return Ok(PreCloneOutcome::Cancelled);
            }
            let boot_started_at = Utc::now();
            if let Some(mut m) = initial_bound.clone() {
                m.hci_power_state = domain::HCI_POWER_STARTING.into();
                m.hci_last_boot_at = Some(boot_started_at);
                m.hci_power_updated_at = Some(boot_started_at);
                // 关机态拉起前先将旧 online 标记清为 offline，防止误用关机前残留心跳
                if m.agent_status == "online" {
                    m.agent_status = "offline".into();
                }
                let _ = self.repo.upsert_machine(m).await;
            }
            info!(
                task_id = %task.id,
                source_vm_id = %source_vm_id,
                vm_name = %vm_label,
                "模板机执行：克隆前先拉起源模板虚拟机"
            );
            let power_res = provider
                .power_on(source_vm_id, &format!("{request_id}:tpl-boot"))
                .await
                .map_err(|e| anyhow!("模板机执行失败：拉起源模板机「{vm_label}」失败: {e}"))?;
            booted_by_us = true;
            if !power_res.provider_task_id.is_empty() {
                let poll_res = tokio::select! {
                    biased;
                    _ = cancel_token.cancelled() => None,
                    r = poll_provider_task(
                        provider,
                        &power_res.provider_task_id,
                        Duration::from_secs(180),
                    ) => Some(r),
                };
                match poll_res {
                    None => {
                        let _ = self
                            .ensure_source_vm_stopped_before_clone(
                                cluster,
                                provider,
                                source_vm_id,
                                &format!("{request_id}:tpl-boot-cancel-stop"),
                            )
                            .await;
                        let _ = self
                            .repo
                            .update_task_template_pre_clone(
                                &task.id,
                                "cancelled",
                                false,
                                Some(Utc::now()),
                                "任务已停止，已安全关闭源模板机并中止后续克隆",
                            )
                            .await;
                        return Ok(PreCloneOutcome::Cancelled);
                    }
                    Some(Err(err)) => {
                        let _ = self
                            .ensure_source_vm_stopped_before_clone(
                                cluster,
                                provider,
                                source_vm_id,
                                &format!("{request_id}:tpl-boot-fail-stop"),
                            )
                            .await;
                        return Err(anyhow!(
                            "模板机执行失败：等待源模板机「{vm_label}」开机任务完成失败: {err}"
                        ));
                    }
                    Some(Ok(_)) => {}
                }
            }
        }

        // 等待模板机 PZAgent 上线并就绪（支持任务停止时即时中断并关机源模板机）
        let boot_timeout = Duration::from_secs(cluster.boot_timeout_seconds.max(30) as u64);
        let ready_res = self
            .wait_source_vm_agent_ready(
                cluster,
                provider,
                source_vm_id,
                &vm_label,
                boot_timeout,
                &task.id,
                cancel_token,
            )
            .await;

        let target_machine = match ready_res {
            Ok(Some(m)) => m,
            Ok(None) => {
                let _ = self
                    .ensure_source_vm_stopped_before_clone(
                        cluster,
                        provider,
                        source_vm_id,
                        &format!("{request_id}:tpl-wait-cancel-stop"),
                    )
                    .await;
                let _ = self
                    .repo
                    .update_task_template_pre_clone(
                        &task.id,
                        "cancelled",
                        false,
                        Some(Utc::now()),
                        "任务已停止，已安全关闭源模板机并中止后续克隆",
                    )
                    .await;
                return Ok(PreCloneOutcome::Cancelled);
            }
            Err(err) => {
                let _ = self
                    .ensure_source_vm_stopped_before_clone(
                        cluster,
                        provider,
                        source_vm_id,
                        &format!("{request_id}:tpl-wait-fail-stop"),
                    )
                    .await;
                let _ = self
                    .repo
                    .update_task_template_pre_clone(
                        &task.id,
                        "failed",
                        false,
                        Some(Utc::now()),
                        &truncate_tail_chars(&err.to_string(), TEMPLATE_PRE_CLONE_OUTPUT_MAX_CHARS),
                    )
                    .await;
                return Err(err);
            }
        };

        if cancel_token.is_cancelled() || self.is_task_stopped(&task.id).await {
            let _ = self
                .ensure_source_vm_stopped_before_clone(
                    cluster,
                    provider,
                    source_vm_id,
                    &format!("{request_id}:tpl-pre-cmd-cancel-stop"),
                )
                .await;
            let _ = self
                .repo
                .update_task_template_pre_clone(
                    &task.id,
                    "cancelled",
                    false,
                    Some(Utc::now()),
                    "任务已停止，已安全关闭源模板机并中止后续克隆",
                )
                .await;
            return Ok(PreCloneOutcome::Cancelled);
        }

        // 在模板机上执行预命令（流式读取 NDJSON，任务被停止时立即向 PZAgent 发取消并关机）
        let cmd_timeout_secs: u64 = if task.timeout_seconds > 0 {
            (task.timeout_seconds as u64).clamp(60, 1800)
        } else {
            TEMPLATE_PRE_CLONE_CMD_TIMEOUT_SECS
        };
        let shell_norm = domain::normalize_shell(&task.template_pre_clone_shell);
        let shell_str = if shell_norm.is_empty() {
            "auto"
        } else {
            shell_norm
        };

        info!(
            task_id = %task.id,
            source_vm_id = %source_vm_id,
            machine_code = %target_machine.machine_code,
            shell = %shell_str,
            booted_by_us = booted_by_us,
            "模板机执行：源模板机 PZAgent 已就绪，开始执行克隆前命令"
        );

        let exec_res = self
            .run_agent_debug_command(
                &target_machine,
                &trimmed_cmd,
                shell_str,
                cmd_timeout_secs,
                &task.id,
                cancel_token,
            )
            .await;

        // 无论预命令成功、取消还是失败，均先安全关机模板机（避免源机残留开机状态）
        let stop_res = self
            .ensure_source_vm_stopped_before_clone(
                cluster,
                provider,
                source_vm_id,
                &format!("{request_id}:tpl-post-stop"),
            )
            .await;

        match exec_res {
            AgentCmdOutcome::Succeeded(output) => {
                if cancel_token.is_cancelled() || self.is_task_stopped(&task.id).await {
                    let stored_out = truncate_tail_chars(
                        &format!("{output}\n\n[已取消] 任务已停止，不再继续克隆"),
                        TEMPLATE_PRE_CLONE_OUTPUT_MAX_CHARS,
                    );
                    let _ = self
                        .repo
                        .update_task_template_pre_clone(
                            &task.id,
                            "cancelled",
                            false,
                            Some(Utc::now()),
                            &stored_out,
                        )
                        .await;
                    return Ok(PreCloneOutcome::Cancelled);
                }
                if let Err(stop_err) = stop_res {
                    let msg = format!(
                        "模板机预命令已执行成功，但关闭源模板机「{vm_label}」失败，已中止克隆: {stop_err}"
                    );
                    let stored_out = if output.trim().is_empty() {
                        msg.clone()
                    } else {
                        truncate_tail_chars(
                            &format!("{output}\n\n[关机失败] {stop_err}"),
                            TEMPLATE_PRE_CLONE_OUTPUT_MAX_CHARS,
                        )
                    };
                    let _ = self
                        .repo
                        .update_task_template_pre_clone(
                            &task.id,
                            "failed",
                            false,
                            Some(Utc::now()),
                            &stored_out,
                        )
                        .await;
                    return Err(anyhow!(msg));
                }
                let stored_out =
                    truncate_tail_chars(&output, TEMPLATE_PRE_CLONE_OUTPUT_MAX_CHARS);
                let _ = self
                    .repo
                    .update_task_template_pre_clone(
                        &task.id,
                        "succeeded",
                        true,
                        Some(Utc::now()),
                        &stored_out,
                    )
                    .await;
                info!(
                    task_id = %task.id,
                    source_vm_id = %source_vm_id,
                    machine_code = %target_machine.machine_code,
                    "模板机执行完成并已关机，即将开始克隆机器"
                );
                Ok(PreCloneOutcome::Completed)
            }
            AgentCmdOutcome::Cancelled(output) => {
                if let Err(stop_err) = stop_res {
                    warn!(
                        task_id = %task.id,
                        source_vm_id = %source_vm_id,
                        error = %stop_err,
                        "任务取消后尝试关机源模板机仍异常"
                    );
                }
                let combined_out = if output.trim().is_empty() {
                    "任务已停止，已中止模板机执行并关闭源模板机".to_string()
                } else {
                    truncate_tail_chars(
                        &format!("{output}\n\n[已取消] 任务已停止，已中止模板机执行并关闭源模板机"),
                        TEMPLATE_PRE_CLONE_OUTPUT_MAX_CHARS,
                    )
                };
                let _ = self
                    .repo
                    .update_task_template_pre_clone(
                        &task.id,
                        "cancelled",
                        false,
                        Some(Utc::now()),
                        &combined_out,
                    )
                    .await;
                info!(
                    task_id = %task.id,
                    source_vm_id = %source_vm_id,
                    "任务已停止，已中止模板机执行并关闭源模板机"
                );
                Ok(PreCloneOutcome::Cancelled)
            }
            AgentCmdOutcome::Failed(err_msg, output) => {
                if let Err(stop_err) = stop_res {
                    warn!(
                        task_id = %task.id,
                        source_vm_id = %source_vm_id,
                        error = %stop_err,
                        "模板机预命令失败后尝试关机源模板机仍异常"
                    );
                }
                let combined_out = if output.trim().is_empty() {
                    err_msg.clone()
                } else {
                    truncate_tail_chars(
                        &format!("{output}\n\n[错误] {err_msg}"),
                        TEMPLATE_PRE_CLONE_OUTPUT_MAX_CHARS,
                    )
                };
                let _ = self
                    .repo
                    .update_task_template_pre_clone(
                        &task.id,
                        "failed",
                        false,
                        Some(Utc::now()),
                        &combined_out,
                    )
                    .await;
                Err(anyhow!(err_msg))
            }
        }
    }

    async fn wait_source_vm_agent_ready(
        &self,
        cluster: &domain::HCICluster,
        provider: &dyn Provider,
        source_vm_id: &str,
        vm_label: &str,
        timeout: Duration,
        task_id: &str,
        cancel_token: &CancellationToken,
    ) -> Result<Option<domain::Machine>> {
        let deadline = Instant::now() + timeout;
        let mut attempt = 0u32;
        loop {
            if cancel_token.is_cancelled() || self.is_task_stopped(task_id).await {
                return Ok(None);
            }
            let cur_vm = provider.get_vm(source_vm_id).await.ok();
            let machines = self.repo.list_machines().await.unwrap_or_default();
            let matched = cur_vm
                .as_ref()
                .and_then(|vm| find_source_vm_machine(&machines, &cluster.id, source_vm_id, vm))
                .or_else(|| {
                    machines
                        .iter()
                        .find(|m| m.hci_cluster_id == cluster.id && m.hci_vm_id == source_vm_id)
                        .cloned()
                });

            if let Some(m) = matched {
                if m.agent_status == "online"
                    && !m.advertise_host.trim().is_empty()
                    && m.api_port > 0
                {
                    let base = format_agent_base_url(&m.advertise_host, m.api_port);
                    // 真实 PZAgent 暴露 /api/v1/agent/health；若返回 404 则兼容回退 /healthz
                    let primary_url = format!("{base}/api/v1/agent/health");
                    let ready = match self
                        .http_client
                        .get(&primary_url)
                        .timeout(Duration::from_secs(3))
                        .send()
                        .await
                    {
                        Ok(resp) if resp.status().is_success() => true,
                        Ok(resp) if resp.status() == reqwest::StatusCode::NOT_FOUND => {
                            let legacy_url = format!("{base}/healthz");
                            self.http_client
                                .get(&legacy_url)
                                .timeout(Duration::from_secs(3))
                                .send()
                                .await
                                .is_ok_and(|r| r.status().is_success())
                        }
                        _ => false,
                    };
                    if ready {
                        return Ok(Some(m));
                    }
                }
            }

            if Instant::now() >= deadline {
                return Err(anyhow!(
                    "模板机执行失败：源模板机「{}」拉起超过 {} 秒仍未检测到 PZAgent 在线就绪（请确认模板机已安装并自启 PZAgent 且网络互通）",
                    vm_label,
                    timeout.as_secs()
                ));
            }
            attempt = attempt.saturating_add(1);
            let sleep_dur = if attempt <= 10 {
                TEMPLATE_PRE_CLONE_FAST_POLL_INTERVAL
            } else {
                TEMPLATE_PRE_CLONE_SLOW_POLL_INTERVAL
            };
            tokio::select! {
                biased;
                _ = cancel_token.cancelled() => return Ok(None),
                _ = tokio::time::sleep(sleep_dur) => {}
            }
        }
    }

    async fn run_agent_debug_command(
        &self,
        machine: &domain::Machine,
        command: &str,
        shell: &str,
        timeout_secs: u64,
        task_id: &str,
        cancel_token: &CancellationToken,
    ) -> AgentCmdOutcome {
        let base_url = format_agent_base_url(&machine.advertise_host, machine.api_port);
        let url = format!("{base_url}/api/v1/agent/debug/commands");
        let body = json!({
            "command": command,
            "shell": shell,
            "timeout_seconds": timeout_secs,
        });
        let send_res = tokio::select! {
            biased;
            _ = cancel_token.cancelled() => {
                return AgentCmdOutcome::Cancelled(String::new());
            }
            res = self
                .http_client
                .post(&url)
                .json(&body)
                .timeout(Duration::from_secs(timeout_secs + 30))
                .send() => res,
        };
        let mut resp = match send_res {
            Ok(r) => r,
            Err(e) => {
                if cancel_token.is_cancelled() || self.is_task_stopped(task_id).await {
                    return AgentCmdOutcome::Cancelled(String::new());
                }
                return AgentCmdOutcome::Failed(
                    format!(
                        "模板机执行失败：调用模板机 {} PZAgent 命令接口异常: {e}",
                        machine.display_name()
                    ),
                    String::new(),
                );
            }
        };

        let status = resp.status();
        if !status.is_success() {
            let body_text = resp.text().await.unwrap_or_default();
            let short = truncate_tail_chars(body_text.trim(), 1000);
            return AgentCmdOutcome::Failed(
                format!(
                    "模板机执行失败：PZAgent 返回 HTTP {}: {}",
                    status.as_u16(),
                    short
                ),
                body_text,
            );
        }

        let mut rc: Option<i32> = None;
        let mut timed_out = false;
        let mut killed = false;
        let mut errs: Vec<String> = Vec::new();
        let mut out = String::new();
        let mut agent_exec_id = String::new();
        let mut line_buf = String::new();

        let process_line = |raw_line: &str,
                                rc: &mut Option<i32>,
                                timed_out: &mut bool,
                                killed: &mut bool,
                                errs: &mut Vec<String>,
                                out: &mut String,
                                agent_exec_id: &mut String| {
            let line = raw_line.trim();
            if line.is_empty() {
                return;
            }
            let Ok(Value::Object(evt)) = serde_json::from_str::<Value>(line) else {
                out.push_str(line);
                out.push('\n');
                return;
            };
            let kind = evt.get("type").and_then(Value::as_str).unwrap_or("");
            match kind {
                "started" => {
                    if let Some(eid) = evt.get("execution_id").and_then(Value::as_str) {
                        if !eid.trim().is_empty() {
                            *agent_exec_id = eid.trim().to_string();
                        }
                    }
                }
                "stdout" | "stderr" => {
                    if let Some(data) = evt.get("data").and_then(Value::as_str) {
                        out.push_str(data);
                    }
                }
                "error" => {
                    let msg = evt
                        .get("message")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("执行异常")
                        .to_string();
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(&msg);
                    out.push('\n');
                    errs.push(msg);
                }
                "exit" => {
                    if let Some(code) = evt.get("return_code").and_then(Value::as_i64) {
                        *rc = Some(code as i32);
                    }
                }
                "done" => {
                    *timed_out = evt
                        .get("timed_out")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    *killed = evt.get("killed").and_then(Value::as_bool).unwrap_or(false);
                }
                _ => {}
            }
        };

        loop {
            let next_chunk = tokio::select! {
                biased;
                _ = cancel_token.cancelled() => {
                    if !agent_exec_id.is_empty() {
                        let cancel_url = format!(
                            "{base_url}/api/v1/agent/debug/commands/{}/cancel",
                            url::form_urlencoded::byte_serialize(agent_exec_id.as_bytes())
                                .collect::<String>()
                        );
                        let _ = self
                            .http_client
                            .post(&cancel_url)
                            .timeout(Duration::from_secs(3))
                            .send()
                            .await;
                    }
                    return AgentCmdOutcome::Cancelled(out);
                }
                chunk = resp.chunk() => chunk,
            };
            match next_chunk {
                Ok(Some(bytes)) => {
                    line_buf.push_str(&String::from_utf8_lossy(&bytes));
                    while let Some(pos) = line_buf.find('\n') {
                        let raw_line: String = line_buf.drain(..=pos).collect();
                        process_line(
                            &raw_line,
                            &mut rc,
                            &mut timed_out,
                            &mut killed,
                            &mut errs,
                            &mut out,
                            &mut agent_exec_id,
                        );
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    if cancel_token.is_cancelled() || self.is_task_stopped(task_id).await {
                        return AgentCmdOutcome::Cancelled(out);
                    }
                    errs.push(format!("读取 PZAgent 命令流异常: {e}"));
                    break;
                }
            }
        }
        if !line_buf.trim().is_empty() {
            process_line(
                &line_buf,
                &mut rc,
                &mut timed_out,
                &mut killed,
                &mut errs,
                &mut out,
                &mut agent_exec_id,
            );
        }

        if cancel_token.is_cancelled() || self.is_task_stopped(task_id).await {
            return AgentCmdOutcome::Cancelled(out);
        }
        if errs.is_empty() && !timed_out && !killed && rc == Some(0) {
            return AgentCmdOutcome::Succeeded(out);
        }

        let detail = if timed_out {
            format!("模板机执行命令超时（>{timeout_secs}s）")
        } else if killed {
            "模板机执行命令被中止".to_string()
        } else if !errs.is_empty() {
            format!("模板机执行命令出错：{}", errs.join("; "))
        } else if let Some(code) = rc {
            format!("模板机执行命令失败（退出码 {code}）")
        } else {
            "模板机执行命令未返回退出码".to_string()
        };
        let snippet = truncate_tail_chars(out.trim(), 400);
        let full_err = if snippet.is_empty() {
            detail
        } else {
            format!("{detail} | 输出摘要: {snippet}")
        };
        AgentCmdOutcome::Failed(full_err, out)
    }

    async fn handle_template_pre_clone_failure(
        &self,
        cluster: &domain::HCICluster,
        source_vm_id: &str,
        task: &domain::Task,
        err_msg: &str,
    ) {
        let mut payload = BTreeMap::new();
        payload.insert("cluster_id".into(), json!(cluster.id));
        payload.insert("source_vm_id".into(), json!(source_vm_id));
        payload.insert("task_id".into(), json!(task.id));
        payload.insert("task_name".into(), json!(task.name));
        self.raise_alert(
            domain::ALERT_LEVEL_WARNING,
            &format!("hci:template_pre_clone_failed:{}", task.id),
            &format!("模板机执行失败（任务：{}）", task.name),
            err_msg,
            payload,
        )
        .await;

        // 若任务仍处于 queued、无活跃租约、且项目机器池中没有其他可承接该任务的非模板源机器，
        // 则直接置任务 failed，避免任务无限期卡在 queued 等待克隆。
        let Ok(mut latest) = self.repo.get_task(&task.id).await else {
            return;
        };
        if latest.status != "queued" {
            return;
        }
        let allocs = self
            .repo
            .list_allocations_by_task(&task.id)
            .await
            .unwrap_or_default();
        if !allocs.is_empty() {
            return;
        }
        let Ok(proj) = self.repo.get_project(&latest.project_id).await else {
            return;
        };
        let all_machines = self.repo.list_machines().await.unwrap_or_default();
        let has_other_candidate = all_machines.iter().any(|m| {
            if !proj.machine_codes.iter().any(|c| c == &m.machine_code) {
                return false;
            }
            if m.hci_cluster_id == cluster.id && m.hci_vm_id == source_vm_id {
                return false;
            }
            if !latest.target_os_types.is_empty()
                && !latest
                    .target_os_types
                    .iter()
                    .any(|os| os.trim().eq_ignore_ascii_case(m.os_type.trim()))
            {
                return false;
            }
            let online_candidate = m.agent_status == "online"
                && !matches!(m.execution_status.as_str(), "maintenance" | "deleting");
            let wakeable_candidate = m.is_hci_managed()
                && m.execution_status != "deleting"
                && m.effective_hci_power_policy() != domain::HCI_POLICY_UNMANAGED
                && matches!(
                    m.hci_power_state.as_str(),
                    domain::HCI_POWER_STOPPED
                        | domain::HCI_POWER_STARTING
                        | domain::HCI_POWER_RUNNING
                );
            online_candidate || wakeable_candidate
        });
        if !has_other_candidate {
            let now = Utc::now();
            latest.status = "failed".into();
            latest.result = "failed".into();
            latest.error_message = err_msg.chars().take(2000).collect();
            latest.completed_at = Some(now);
            let tid = latest.id.clone();
            let _ = self.repo.update_task(latest).await;
            self.cancel_task_token(&tid);
        }
    }

    async fn ensure_source_vm_stopped_before_clone(
        &self,
        cluster: &domain::HCICluster,
        provider: &dyn Provider,
        source_vm_id: &str,
        request_id: &str,
    ) -> Result<(), ProviderError> {
        let src_vm = provider.get_vm(source_vm_id).await?;
        let state = normalize_power_state(&src_vm.power_state);
        let machines = self.repo.list_machines().await.unwrap_or_default();
        let bound_machine = machines
            .into_iter()
            .find(|m| m.hci_cluster_id == cluster.id && m.hci_vm_id == source_vm_id);

        if state == domain::HCI_POWER_STOPPED {
            if let Some(m) = bound_machine {
                self.mark_bound_source_vm_stopped(m).await;
            }
            return Ok(());
        }

        if let Some(ref m) = bound_machine {
            let active_allocs = self
                .repo
                .list_active_allocations()
                .await
                .unwrap_or_default();
            let has_lease = active_allocs.iter().any(|a| a.machine_code == m.machine_code);
            if has_lease
                || !m.current_task_id.is_empty()
                || !m.current_execution_id.is_empty()
                || matches!(
                    m.execution_status.as_str(),
                    "preparing" | "running" | "stopping"
                )
            {
                return Err(ProviderError::new(
                    ErrorKind::Transient,
                    format!(
                        "源模板虚拟机「{}」当前正有活跃任务运行，暂缓关机克隆并将自动重试",
                        if src_vm.name.is_empty() {
                            source_vm_id
                        } else {
                            src_vm.name.as_str()
                        }
                    ),
                ));
            }
            let mut upd = m.clone();
            upd.hci_power_state = domain::HCI_POWER_STOPPING.into();
            upd.hci_power_updated_at = Some(Utc::now());
            let _ = self.repo.upsert_machine(upd).await;
        }

        info!(
            source_vm_id = %source_vm_id,
            state = %state,
            "源模板虚拟机当前非关机态，克隆前先执行优雅关机"
        );

        let graceful_timeout = Duration::from_secs(
            (cluster.graceful_shutdown_timeout_seconds.max(15) as u64)
                .min(SOURCE_VM_GRACEFUL_SHUTDOWN_TIMEOUT.as_secs()),
        );

        if state != domain::HCI_POWER_STOPPING {
            let stop_res = provider
                .shutdown(
                    source_vm_id,
                    &format!("{request_id}:src-stop"),
                    "动态克隆前先将源模板机优雅关机",
                )
                .await?;
            if !stop_res.provider_task_id.is_empty() {
                if let Err(err) = poll_provider_task(
                    provider,
                    &stop_res.provider_task_id,
                    graceful_timeout,
                )
                .await
                {
                    warn!(
                        source_vm_id = %source_vm_id,
                        task_id = %stop_res.provider_task_id,
                        error = %err,
                        "等待源模板机优雅关机异步任务未完成，继续核验电源态并按需升级强制断电"
                    );
                }
            }
            if stop_res.already_in_state
                || normalize_power_state(&stop_res.power_state) == domain::HCI_POWER_STOPPED
            {
                if let Ok(cur) = provider.get_vm(source_vm_id).await {
                    if normalize_power_state(&cur.power_state) == domain::HCI_POWER_STOPPED {
                        if let Some(m) = bound_machine {
                            self.mark_bound_source_vm_stopped(m).await;
                        }
                        return Ok(());
                    }
                }
            }
        }

        let mut stopped = wait_vm_stopped(provider, source_vm_id, graceful_timeout).await?;

        if !stopped {
            warn!(
                source_vm_id = %source_vm_id,
                "源模板虚拟机优雅关机超时，升级为强制断电后再克隆"
            );
            let force_res = provider
                .power_off(
                    source_vm_id,
                    &format!("{request_id}:src-force-off"),
                    "动态克隆前源模板机优雅关机超时，强制断电",
                )
                .await?;
            if !force_res.provider_task_id.is_empty() {
                let _ = poll_provider_task(
                    provider,
                    &force_res.provider_task_id,
                    SOURCE_VM_FORCE_POWER_OFF_TIMEOUT,
                )
                .await;
            }
            stopped =
                wait_vm_stopped(provider, source_vm_id, SOURCE_VM_FORCE_POWER_OFF_TIMEOUT).await?;
        }

        if !stopped {
            return Err(ProviderError::new(
                ErrorKind::Transient,
                format!("源模板虚拟机「{source_vm_id}」关机超时，暂缓克隆并将稍后自动重试"),
            ));
        }

        if let Some(m) = bound_machine {
            self.mark_bound_source_vm_stopped(m).await;
        }
        Ok(())
    }

    async fn mark_bound_source_vm_stopped(&self, mut m: domain::Machine) {
        let now = Utc::now();
        m.hci_power_state = domain::HCI_POWER_STOPPED.into();
        m.hci_idle_since = None;
        if m.hci_stopped_since.is_none() {
            m.hci_stopped_since = Some(now);
        }
        m.hci_power_updated_at = Some(now);
        if m.agent_status != "offline" {
            m.agent_status = "offline".into();
        }
        if !matches!(m.execution_status.as_str(), "maintenance" | "deleting") {
            m.execution_status = "unknown".into();
        }
        let _ = self.repo.upsert_machine(m).await;
    }

    async fn finalize_single_cloned_vm(
        self: &Arc<Self>,
        provider: &dyn Provider,
        op_id: &str,
        new_vm_id: &str,
        target_group_id: Option<&str>,
    ) -> Result<FinalizeOutcome> {
        let initial_op = self.repo.get_hci_clone_operation(op_id).await.ok();
        let auto_task_id = initial_op
            .as_ref()
            .filter(|op| op.trigger_source == "auto_demand" && !op.trigger_task_id.is_empty())
            .map(|op| op.trigger_task_id.clone());

        let make_cancel_target = |op_opt: Option<domain::HCICloneOperation>, macs: Vec<String>| {
            let op = op_opt.unwrap_or_default();
            BatchDestroyTarget {
                cluster_id: op.cluster_id,
                vm_id: new_vm_id.to_string(),
                vm_name: op.target_vm_name,
                template_id: op.template_id,
                machine_code: String::new(),
                mac_addresses: if macs.is_empty() {
                    op.new_mac_addresses
                } else {
                    macs
                },
                vcpu: op.target_vcpu,
                memory_mb: op.target_memory_mb,
                trigger_task_id: op.trigger_task_id,
            }
        };

        if let Some(ref tid) = auto_task_id {
            if self.is_task_stopped(tid).await {
                self.cancel_clone_operations(&[op_id.to_string()], "任务已停止，跳过配置开机并彻底删除克隆虚拟机")
                    .await;
                let latest = self.repo.get_hci_clone_operation(op_id).await.ok();
                return Ok(FinalizeOutcome::Cancelled(make_cancel_target(
                    latest.or(initial_op),
                    Vec::new(),
                )));
            }
        }

        let vm_before = provider
            .get_vm(new_vm_id)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        let (_, initial_macs) = domain::normalize_mac_list("", &vm_before.mac_addresses);

        if let Ok(mut op) = self.repo.get_hci_clone_operation(op_id).await {
            if vm_before.vcpu > 0 {
                op.target_vcpu = vm_before.vcpu;
            }
            if vm_before.memory_mb > 0 {
                op.target_memory_mb = vm_before.memory_mb;
            }
            if !initial_macs.is_empty() {
                op.new_mac_addresses = initial_macs.clone();
            }
            let _ = self.repo.update_hci_clone_operation(op).await;
        }

        // 确保网卡连接 (connect=1, DHCP) 与归组，不改 CPU/内存
        if let Ok(resize_res) = provider
            .resize_vm(
                new_vm_id,
                ResizeVMRequest {
                    vcpu: None,
                    memory_mb: None,
                    sockets: None,
                    name: None,
                    group_id: target_group_id.map(str::to_string),
                    ensure_network_connected: true,
                    request_id: format!("{op_id}:network"),
                },
            )
            .await
        {
            if !resize_res.provider_task_id.is_empty() {
                let _ = poll_provider_task(
                    provider,
                    &resize_res.provider_task_id,
                    Duration::from_secs(180),
                )
                .await;
            }
        }

        if let Some(ref tid) = auto_task_id {
            if self.is_task_stopped(tid).await {
                self.cancel_clone_operations(&[op_id.to_string()], "任务已停止，跳过开机并彻底删除克隆虚拟机")
                    .await;
                let latest = self.repo.get_hci_clone_operation(op_id).await.ok();
                return Ok(FinalizeOutcome::Cancelled(make_cancel_target(
                    latest.or(initial_op),
                    initial_macs,
                )));
            }
        }

        let _ = provider
            .ensure_vm_group(new_vm_id, target_group_id, &format!("{op_id}:group"))
            .await;

        let vm_after = provider
            .get_vm(new_vm_id)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        let (_, after_macs) = domain::normalize_mac_list("", &vm_after.mac_addresses);
        let final_macs = if !after_macs.is_empty() {
            after_macs
        } else {
            initial_macs
        };

        if let Ok(mut op) = self.repo.get_hci_clone_operation(op_id).await {
            if op.status == "cancelled" {
                return Ok(FinalizeOutcome::Cancelled(make_cancel_target(
                    Some(op),
                    final_macs,
                )));
            }
            op.status = "booting".into();
            op.new_vm_id = new_vm_id.to_string();
            if vm_after.vcpu > 0 {
                op.target_vcpu = vm_after.vcpu;
            }
            if vm_after.memory_mb > 0 {
                op.target_memory_mb = vm_after.memory_mb;
            }
            op.new_mac_addresses = final_macs.clone();
            let _ = self.repo.update_hci_clone_operation(op).await;
        }

        if let Some(ref tid) = auto_task_id {
            if self.is_task_stopped(tid).await {
                self.cancel_clone_operations(&[op_id.to_string()], "任务已停止，取消开机并彻底删除克隆虚拟机")
                    .await;
                let latest = self.repo.get_hci_clone_operation(op_id).await.ok();
                return Ok(FinalizeOutcome::Cancelled(make_cancel_target(
                    latest.or(initial_op),
                    final_macs,
                )));
            }
        }

        let power_res = provider
            .power_on(new_vm_id, &format!("{op_id}:start"))
            .await
            .map_err(|e| anyhow!("{e}"))?;

        if let Some(ref tid) = auto_task_id {
            if self.is_task_stopped(tid).await {
                self.cancel_clone_operations(&[op_id.to_string()], "任务已停止，自动断电并彻底删除刚开机的克隆虚拟机")
                    .await;
                let latest = self.repo.get_hci_clone_operation(op_id).await.ok();
                return Ok(FinalizeOutcome::Cancelled(make_cancel_target(
                    latest.or(initial_op),
                    final_macs,
                )));
            }
        }

        if let Ok(mut op) = self.repo.get_hci_clone_operation(op_id).await {
            if !matches!(op.status.as_str(), "succeeded" | "failed" | "cancelled") {
                if !power_res.provider_task_id.is_empty() {
                    op.provider_task_id = power_res.provider_task_id;
                }
                op.status = "waiting_claim".into();
                op.new_mac_addresses = final_macs.clone();
                let _ = self.repo.update_hci_clone_operation(op).await;
            } else if op.status == "cancelled" {
                return Ok(FinalizeOutcome::Cancelled(make_cancel_target(
                    Some(op),
                    final_macs,
                )));
            }
        }

        // 若开机期间 Agent 已率先注册但当时 MAC 尚未落库，兜底尝试认领一次
        if !final_macs.is_empty() {
            let machines = self.repo.list_machines().await.unwrap_or_default();
            for cand in machines {
                if !cand.is_hci_managed() {
                    if self
                        .claim_cloned_machine(&cand.machine_code)
                        .await
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            }
        }
        Ok(FinalizeOutcome::Ready)
    }

    async fn fail_clone_operations(&self, op_ids: &[String], error: &str) {
        let now = Utc::now();
        let err_msg: String = error.chars().take(4000).collect();
        let mut changed = false;
        for oid in op_ids {
            if let Ok(mut op) = self.repo.get_hci_clone_operation(oid).await {
                if !matches!(
                    op.status.as_str(),
                    "succeeded" | "failed" | "cancelled" | "waiting_claim"
                ) {
                    op.status = "failed".into();
                    op.completed_at = Some(now);
                    op.error_message = err_msg.clone();
                    let _ = self.repo.update_hci_clone_operation(op).await;
                    changed = true;
                }
            }
        }
        if changed {
            self.notify_hci();
        }
    }

    /// 结合超融合实时 VM 列表补采未认领克隆单的缺失/变更 MAC，并对尚未认领或被 `auto_bind` 误绑的机器执行一次兜底认领/修复。
    pub async fn reconcile_clone_ops_with_vms(
        self: &Arc<Self>,
        cluster_id: &str,
        vms: &[VMInfo],
    ) -> usize {
        if vms.is_empty() {
            return 0;
        }
        let vm_by_id: HashMap<&str, &VMInfo> =
            vms.iter().map(|v| (v.vm_id.as_str(), v)).collect();
        let now = Utc::now();
        let lookback_cutoff = now - ChronoDuration::hours(LATE_CLAIM_LOOKBACK_HOURS);

        let mut candidate_ops: Vec<domain::HCICloneOperation> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        if let Ok(active) = self.repo.list_active_hci_clone_operations().await {
            for op in active {
                if op.cluster_id == cluster_id
                    && op.action == "clone"
                    && op.claimed_machine_code.is_empty()
                    && !op.new_vm_id.is_empty()
                    && seen_ids.insert(op.id.clone())
                {
                    candidate_ops.push(op);
                }
            }
        }
        if let Ok(recent) = self.repo.list_hci_clone_operations(cluster_id, 500).await {
            for op in recent {
                if op.cluster_id == cluster_id
                    && op.action == "clone"
                    && matches!(op.status.as_str(), "failed" | "cancelled")
                    && op.claimed_machine_code.is_empty()
                    && !op.new_vm_id.is_empty()
                    && op.created_at >= lookback_cutoff
                    && seen_ids.insert(op.id.clone())
                {
                    candidate_ops.push(op);
                }
            }
        }
        if candidate_ops.is_empty() {
            return 0;
        }

        let mut unclaimed_vm_ids: HashSet<String> = HashSet::new();
        for mut op in candidate_ops {
            unclaimed_vm_ids.insert(op.new_vm_id.clone());
            if let Some(vm) = vm_by_id.get(op.new_vm_id.as_str()) {
                let (_, live_macs) = domain::normalize_mac_list("", &vm.mac_addresses);
                let (_, mut existing_macs) = domain::normalize_mac_list("", &op.new_mac_addresses);
                let mut changed = false;
                for mac in live_macs {
                    if !existing_macs.iter().any(|m| m == &mac) {
                        existing_macs.push(mac);
                        changed = true;
                    }
                }
                if op.target_vm_name.trim().is_empty() && !vm.name.trim().is_empty() {
                    op.target_vm_name = vm.name.trim().to_string();
                    changed = true;
                }
                if changed {
                    op.new_mac_addresses = existing_macs;
                    let _ = self.repo.update_hci_clone_operation(op).await;
                }
            }
        }

        let machines = self.repo.list_machines().await.unwrap_or_default();
        let mut changed_count = 0usize;
        for m in machines {
            let needs_claim = !m.is_hci_managed()
                || (!m.hci_is_cloned
                    && m.hci_cluster_id == cluster_id
                    && unclaimed_vm_ids.contains(&m.hci_vm_id));
            if !needs_claim {
                continue;
            }
            if self
                .claim_cloned_machine(&m.machine_code)
                .await
                .unwrap_or(false)
            {
                changed_count += 1;
            }
        }
        changed_count
    }

    /// 返回集群内需被通用 `auto_bind` 避让的未认领克隆 VM ID 与 MAC 集合（涵盖活跃单与近期未认领的 `failed`/`cancelled` 单）。
    pub async fn collect_unclaimed_clone_guards(
        &self,
        cluster_id: &str,
    ) -> (HashSet<String>, HashSet<String>) {
        let mut vm_ids: HashSet<String> = HashSet::new();
        let mut macs: HashSet<String> = HashSet::new();
        let cutoff = Utc::now() - ChronoDuration::hours(LATE_CLAIM_LOOKBACK_HOURS);

        let mut push_op = |op: &domain::HCICloneOperation| {
            if op.cluster_id != cluster_id || op.action != "clone" || !op.claimed_machine_code.is_empty() {
                return;
            }
            if !op.new_vm_id.trim().is_empty() {
                vm_ids.insert(op.new_vm_id.trim().to_string());
            }
            for raw_mac in &op.new_mac_addresses {
                let norm = domain::normalize_mac_address(raw_mac);
                if !norm.is_empty() {
                    macs.insert(norm);
                }
            }
        };

        if let Ok(active) = self.repo.list_active_hci_clone_operations().await {
            for op in &active {
                push_op(op);
            }
        }
        if let Ok(recent) = self.repo.list_hci_clone_operations(cluster_id, 500).await {
            for op in &recent {
                if matches!(op.status.as_str(), "failed" | "cancelled") && op.created_at >= cutoff {
                    push_op(op);
                }
            }
        }
        (vm_ids, macs)
    }

    /// 在机器注册、心跳或集群同步时按 MAC（兼容未升级旧 Agent 的 4 格式 MAC-MD5）或已误绑 `vm_id` 自动认领动态克隆机：
    /// - 优先匹配活跃克隆单（`cloning` / `configuring` / `booting` / `waiting_claim`）；
    /// - 活跃单未命中时回查近期（24h 内）未认领的 `failed` / `cancelled` 克隆单，杜绝迟到开机或误绑导致未改名、丢失动态克隆机标签。
    pub async fn claim_cloned_machine(self: &Arc<Self>, machine_code: &str) -> Result<bool> {
        let mut stale_destroy_target: Option<BatchDestroyTarget> = None;
        let mut ai_diag_maint_target: Option<(String, String, i32)> = None;
        let claimed = {
            let _guard = self.claim_mu.lock().await;
            let Ok(mut machine) = self.repo.get_machine(machine_code).await else {
                return Ok(false);
            };
            if machine.hci_is_cloned {
                return Ok(false);
            }
            let already_managed = machine.is_hci_managed();
            let now = Utc::now();
            let lookback_cutoff = now - ChronoDuration::hours(LATE_CLAIM_LOOKBACK_HOURS);

            let active_ops = self.repo.list_active_hci_clone_operations().await?;
            let mut active_candidates: Vec<domain::HCICloneOperation> = active_ops
                .into_iter()
                .filter(|op| {
                    op.action == "clone"
                        && matches!(
                            op.status.as_str(),
                            "cloning" | "configuring" | "booting" | "waiting_claim"
                        )
                        && op.claimed_machine_code.is_empty()
                        && !op.new_vm_id.is_empty()
                })
                .collect();
            active_candidates.sort_by_key(|op| op.created_at);

            let active_ids: HashSet<String> =
                active_candidates.iter().map(|o| o.id.clone()).collect();
            let recent_cluster_filter = if already_managed {
                machine.hci_cluster_id.as_str()
            } else {
                ""
            };
            let mut late_candidates: Vec<domain::HCICloneOperation> = self
                .repo
                .list_hci_clone_operations(recent_cluster_filter, 500)
                .await
                .unwrap_or_default()
                .into_iter()
                .filter(|op| {
                    !active_ids.contains(&op.id)
                        && op.action == "clone"
                        && matches!(op.status.as_str(), "failed" | "cancelled")
                        && op.claimed_machine_code.is_empty()
                        && !op.new_vm_id.is_empty()
                        && op.created_at >= lookback_cutoff
                })
                .collect();
            late_candidates.sort_by(|a, b| b.created_at.cmp(&a.created_at));

            let mut all_candidates = active_candidates;
            all_candidates.extend(late_candidates);
            if all_candidates.is_empty() {
                return Ok(false);
            }

            let (_, machine_macs_vec) =
                domain::normalize_mac_list(&machine.mac_address, &machine.mac_addresses);
            let machine_macs: HashSet<String> = machine_macs_vec.into_iter().collect();
            let code_lower = machine.machine_code.trim().to_ascii_lowercase();

            let mut matched_op: Option<domain::HCICloneOperation> = None;
            for op in all_candidates {
                if op.new_vm_id == op.source_vm_id {
                    continue;
                }
                if already_managed {
                    // 已被通用 auto_bind 误绑的机器：仅按 (hci_cluster_id, hci_vm_id) 精确匹配对应克隆单，绝不误伤源模板机或常驻机
                    if op.cluster_id == machine.hci_cluster_id && op.new_vm_id == machine.hci_vm_id
                    {
                        matched_op = Some(op);
                        break;
                    }
                    continue;
                }
                let (_, op_macs_vec) = domain::normalize_mac_list("", &op.new_mac_addresses);
                let op_macs: HashSet<String> = op_macs_vec.into_iter().collect();
                if op_macs.is_empty() {
                    continue;
                }
                if !machine_macs.is_empty() && machine_macs.iter().any(|m| op_macs.contains(m)) {
                    matched_op = Some(op);
                    break;
                }
                if machine_macs.is_empty() && !code_lower.is_empty() {
                    let mut candidates = HashSet::new();
                    for mac in &op_macs {
                        candidates.extend(domain::mac_machine_code_candidates(mac));
                    }
                    if candidates.contains(&code_lower) {
                        matched_op = Some(op);
                        break;
                    }
                }
            }

            let Some(mut op) = matched_op else {
                return Ok(false);
            };
            let was_late_recovery = matches!(op.status.as_str(), "failed" | "cancelled");

            let is_stale_cancelled = op.status == "cancelled"
                || (op.trigger_source == "auto_demand"
                    && !op.trigger_task_id.is_empty()
                    && self.is_task_stopped(&op.trigger_task_id).await);

            // 若该克隆单已取消或所属任务已停止：只要机器没有承载活跃任务租约，拒绝入池、删除幽灵记录并异步彻底销毁超融合 VM
            let active_allocs_busy = if is_stale_cancelled {
                let active_allocs = self
                    .repo
                    .list_active_allocations()
                    .await
                    .unwrap_or_default();
                active_allocs
                    .iter()
                    .any(|a| a.machine_code == machine.machine_code)
                    || !machine.current_task_id.is_empty()
                    || !machine.current_execution_id.is_empty()
                    || matches!(
                        machine.execution_status.as_str(),
                        "preparing" | "running" | "stopping"
                    )
            } else {
                false
            };

            if is_stale_cancelled && !active_allocs_busy {
                op.status = "cancelled".into();
                op.completed_at = Some(now);
                op.error_message =
                    "克隆单已取消或所属任务已停止，拒绝认领入池并自动彻底删除该克隆虚拟机".into();
                let _ = self.repo.update_hci_clone_operation(op.clone()).await;
                let _ = self.repo.delete_machine(&machine.machine_code).await;
                stale_destroy_target = Some(BatchDestroyTarget {
                    cluster_id: op.cluster_id,
                    vm_id: op.new_vm_id,
                    vm_name: op.target_vm_name,
                    template_id: op.template_id,
                    machine_code: String::new(),
                    mac_addresses: op.new_mac_addresses,
                    vcpu: op.target_vcpu,
                    memory_mb: op.target_memory_mb,
                    trigger_task_id: op.trigger_task_id,
                });
                true
            } else {
                // 防御性检查：避免重复认领同一个 vm_id
                let all_machines = self.repo.list_machines().await.unwrap_or_default();
                if all_machines.iter().any(|other| {
                    other.machine_code != machine.machine_code
                        && other.hci_cluster_id == op.cluster_id
                        && other.hci_vm_id == op.new_vm_id
                }) {
                    return Ok(false);
                }

                let tpl_opt = if !op.template_id.is_empty() {
                    self.repo.get_hci_vm_template(&op.template_id).await.ok()
                } else {
                    None
                };
                let tpl_os_type = tpl_opt
                    .as_ref()
                    .map(|t| t.os_type.trim().to_string())
                    .unwrap_or_default();

                let is_ai_diag = op.trigger_source == HCI_CLONE_PURPOSE_AI_DIAGNOSTIC;
                let resolved_target_name = if !op.target_vm_name.trim().is_empty() {
                    op.target_vm_name.trim().to_string()
                } else if !machine.hci_vm_name.trim().is_empty() {
                    machine.hci_vm_name.trim().to_string()
                } else {
                    machine.name.clone()
                };
                machine.hci_cluster_id = op.cluster_id.clone();
                machine.hci_vm_id = op.new_vm_id.clone();
                machine.hci_vm_name = resolved_target_name.clone();
                if !resolved_target_name.is_empty() {
                    machine.name = resolved_target_name.clone();
                    machine.hci_name_locked = true;
                }
                machine.hci_is_cloned = true;
                machine.hci_template_id = op.template_id.clone();
                if is_ai_diag {
                    let idle_ttl = if op.idle_ttl_minutes > 0 {
                        op.idle_ttl_minutes.clamp(
                            AI_DIAGNOSTIC_MIN_TTL_MINUTES,
                            AI_DIAGNOSTIC_MAX_TTL_MINUTES,
                        )
                    } else {
                        AI_DIAGNOSTIC_DEFAULT_TTL_MINUTES
                    };
                    machine.hci_clone_purpose = HCI_CLONE_PURPOSE_AI_DIAGNOSTIC.into();
                    machine.execution_status = "maintenance".into();
                    machine.ai_diag_idle_ttl_minutes = idle_ttl;
                    let req_sid = op.requested_by_session_id.trim();
                    if !req_sid.is_empty() {
                        // 认领上线后直接由发起克隆的 AI 会话占用；销毁倒计时从 AI 释放占用时再起算
                        machine.ai_diag_session_id = req_sid.to_string();
                        machine.ai_diag_acquired_at = Some(now);
                        machine.ai_diag_released_at = None;
                        machine.hci_auto_destroy_at = None;
                    } else {
                        // 未绑定会话 ID 时视为已处于待复用/待回收态
                        machine.ai_diag_session_id.clear();
                        machine.ai_diag_acquired_at = None;
                        machine.ai_diag_released_at = Some(now);
                        machine.hci_auto_destroy_at = op.auto_destroy_at.or_else(|| {
                            Some(now + ChronoDuration::minutes(idle_ttl as i64))
                        });
                    }
                }
                machine.hci_power_policy = if op.target_power_policy.is_empty() {
                    domain::HCI_POLICY_ELASTIC.into()
                } else {
                    op.target_power_policy.clone()
                };
                machine.hci_power_state = if machine.agent_status == "online" {
                    domain::HCI_POWER_RUNNING.into()
                } else {
                    domain::HCI_POWER_STARTING.into()
                };
                machine.hci_vcpu = op.target_vcpu.max(1);
                machine.hci_memory_mb = op.target_memory_mb.max(512);
                if machine.hci_last_boot_at.is_none() {
                    machine.hci_last_boot_at = Some(now);
                }
                machine.hci_stopped_since = None;
                machine.hci_power_updated_at = Some(now);
                machine.hci_last_error.clear();
                if !tpl_os_type.is_empty()
                    && (machine.os_type.trim().is_empty()
                        || machine.os_type.trim().eq_ignore_ascii_case("unknown"))
                {
                    machine.os_type = tpl_os_type;
                }
                let is_online = machine.agent_status == "online";
                if is_ai_diag && !machine.advertise_host.trim().is_empty() && machine.api_port > 0 {
                    ai_diag_maint_target = Some((
                        machine.machine_code.clone(),
                        machine.advertise_host.trim().to_string(),
                        machine.api_port,
                    ));
                }
                self.repo.upsert_machine(machine.clone()).await?;

                // 合并下单快照与模板当前勾选的关联项目（模板未勾选且下单未指定则不绑定任何项目）
                let mut desired_project_ids: Vec<String> = Vec::new();
                for pid in &op.target_project_ids {
                    let trimmed = pid.trim();
                    if !trimmed.is_empty() && !desired_project_ids.iter().any(|p| p == trimmed) {
                        desired_project_ids.push(trimmed.to_string());
                    }
                }
                if let Some(ref tpl) = tpl_opt {
                    for pid in &tpl.project_ids {
                        let trimmed = pid.trim();
                        if !trimmed.is_empty()
                            && !desired_project_ids.iter().any(|p| p == trimmed)
                        {
                            desired_project_ids.push(trimmed.to_string());
                        }
                    }
                }
                if !desired_project_ids.is_empty() {
                    let proj_map = self.repo.list_machine_project_map().await.unwrap_or_default();
                    let mut merged: Vec<String> = proj_map
                        .get(&machine.machine_code)
                        .cloned()
                        .unwrap_or_default();
                    for pid in &desired_project_ids {
                        if !merged.iter().any(|p| p == pid) {
                            merged.push(pid.clone());
                        }
                    }
                    if let Err(err) = self
                        .repo
                        .set_machine_projects(&machine.machine_code, &merged)
                        .await
                    {
                        warn!(
                            machine_code = %machine.machine_code,
                            template_id = %op.template_id,
                            project_ids = ?merged,
                            error = %err,
                            "动态克隆机认领后绑定关联项目失败"
                        );
                    }
                }

                op.claimed_machine_code = machine.machine_code.clone();
                op.status = "succeeded".into();
                op.completed_at = Some(now);
                op.error_message.clear();
                self.repo.update_hci_clone_operation(op.clone()).await?;
                self.resolve_alert(&format!("hci:clone_machine_code_conflict:{}", op.id))
                    .await;
                self.resolve_alert(&format!("hci:clone_timeout:{}", op.id))
                    .await;

                info!(
                    target_vm_name = %resolved_target_name,
                    vm_id = %op.new_vm_id,
                    machine_code = %machine.machine_code,
                    ai_diagnostic = is_ai_diag,
                    late_claim = was_late_recovery,
                    repaired_from_autobind = already_managed,
                    "动态克隆机已通过 MAC/VM 自动认领入池"
                );
                if is_online && !is_ai_diag {
                    self.notify_dispatcher();
                }
                true
            }
        };

        if let Some((mc, host, port)) = ai_diag_maint_target {
            tokio::spawn(async move {
                let url = format!("{}/api/v1/agent/maintenance", format_agent_base_url(&host, port));
                let client = reqwest::Client::builder()
                    .no_proxy()
                    .timeout(Duration::from_secs(10))
                    .build()
                    .unwrap_or_else(|_| reqwest::Client::new());
                if let Err(err) = client
                    .post(&url)
                    .json(&serde_json::json!({
                        "enabled": true,
                        "reason": "AI 排障专用克隆机（自动进入维护模式，到期自动销毁）",
                    }))
                    .send()
                    .await
                {
                    warn!(machine_code = %mc, error = %err, "AI 排障克隆机认领后自动通知 PZAgent 进入维护模式失败");
                }
            });
        }

        if let Some(target) = stale_destroy_target {
            let svc = Arc::clone(self);
            tokio::spawn(async move {
                let _ = svc
                    .destroy_targets_batch(
                        vec![target],
                        true,
                        "任务已停止，拒绝认领并自动彻底删除该克隆虚拟机",
                        "",
                        "task_abort",
                    )
                    .await;
            });
        }

        Ok(claimed)
    }

    /// 关机状态下调整已绑定超融合虚拟机的 CPU 核数与内存大小。
    pub async fn request_machine_resize(
        &self,
        machine_code: &str,
        vcpu: i32,
        memory_mb: i32,
        reason: &str,
        user_id: &str,
    ) -> Result<(domain::Machine, domain::HCICloneOperation)> {
        let target_vcpu = vcpu.max(1);
        let target_mem = memory_mb.max(512);

        let mut machine = self.repo.get_machine(machine_code).await?;
        if !machine.is_hci_managed() {
            return Err(anyhow!("该机器尚未绑定超融合虚拟机，无法调整核数与内存"));
        }
        if machine.hci_power_state != domain::HCI_POWER_STOPPED {
            return Err(anyhow!("请先将虚拟机安全关机后再调整核数与内存"));
        }
        let active_allocs = self.repo.list_active_allocations().await.unwrap_or_default();
        if active_allocs.iter().any(|a| a.machine_code == machine.machine_code)
            || !machine.current_task_id.is_empty()
            || !machine.current_execution_id.is_empty()
        {
            return Err(anyhow!("该机器当前有活跃任务或租约，禁止调整规格"));
        }
        let active_power = self
            .repo
            .list_active_hci_power_operations()
            .await
            .unwrap_or_default();
        if active_power
            .iter()
            .any(|p| p.machine_code == machine.machine_code)
        {
            return Err(anyhow!("该机器当前有进行中的电源操作，请稍候再调整规格"));
        }

        let cluster = self.repo.get_hci_cluster(&machine.hci_cluster_id).await?;
        if !cluster.enabled {
            return Err(anyhow!("关联的超融合集群已停用"));
        }
        let limits = self
            .compute_cluster_clone_limits(&cluster, None, true)
            .await?;
        if target_vcpu > limits.single_vm_max_vcpu {
            return Err(anyhow!(
                "目标 vCPU ({} 核) 超过超融合单宿主机可配核数上限 ({} 核)",
                target_vcpu,
                limits.single_vm_max_vcpu
            ));
        }
        if target_mem > limits.single_vm_max_memory_mb {
            return Err(anyhow!(
                "目标内存 ({} MB) 超过超融合单宿主机可配内存上限 ({} MB)",
                target_mem,
                limits.single_vm_max_memory_mb
            ));
        }
        if limits.total_vcpu > 0 && target_vcpu > limits.total_vcpu {
            return Err(anyhow!(
                "目标 vCPU ({} 核) 超过集群总可分配核数 ({} 核)",
                target_vcpu,
                limits.total_vcpu
            ));
        }

        if !machine.hci_template_id.is_empty() {
            if let Ok(tpl) = self.repo.get_hci_vm_template(&machine.hci_template_id).await {
                if target_vcpu < tpl.min_vcpu || target_vcpu > tpl.max_vcpu {
                    return Err(anyhow!(
                        "目标 vCPU ({}) 超出所属模板允许范围 [{}, {}]",
                        target_vcpu,
                        tpl.min_vcpu,
                        tpl.max_vcpu
                    ));
                }
                if target_mem < tpl.min_memory_mb || target_mem > tpl.max_memory_mb {
                    return Err(anyhow!(
                        "目标内存 ({}MB) 超出所属模板允许范围 [{}MB, {}MB]",
                        target_mem,
                        tpl.min_memory_mb,
                        tpl.max_memory_mb
                    ));
                }
            }
        }

        let provider = self.build_provider(&cluster)?;
        let now = Utc::now();
        let op_id = Uuid::new_v4().to_string();
        let mut op = self
            .repo
            .create_hci_clone_operation(domain::HCICloneOperation {
                id: op_id.clone(),
                cluster_id: cluster.id.clone(),
                template_id: machine.hci_template_id.clone(),
                action: "resize".into(),
                status: "configuring".into(),
                trigger_source: "manual".into(),
                source_vm_id: machine.hci_vm_id.clone(),
                target_vm_name: if !machine.hci_vm_name.is_empty() {
                    machine.hci_vm_name.clone()
                } else {
                    machine.display_name().to_string()
                },
                target_vcpu,
                target_memory_mb: target_mem,
                new_vm_id: machine.hci_vm_id.clone(),
                claimed_machine_code: machine.machine_code.clone(),
                requested_by_user_id: user_id.to_string(),
                reason: if !reason.trim().is_empty() {
                    reason.trim().to_string()
                } else {
                    format!("关机态调整规格为 {target_vcpu}C / {target_mem}MB")
                },
                started_at: Some(now),
                ..Default::default()
            })
            .await?;

        let resize_res = provider
            .resize_vm(
                &machine.hci_vm_id,
                ResizeVMRequest {
                    vcpu: Some(target_vcpu),
                    memory_mb: Some(target_mem),
                    sockets: None,
                    name: None,
                    group_id: None,
                    ensure_network_connected: false,
                    request_id: op_id.clone(),
                },
            )
            .await;

        let res = match resize_res {
            Ok(r) => {
                if !r.provider_task_id.is_empty() {
                    if let Err(err) = poll_provider_task(
                        provider.as_ref(),
                        &r.provider_task_id,
                        Duration::from_secs(180),
                    )
                    .await
                    {
                        op.status = "failed".into();
                        op.completed_at = Some(Utc::now());
                        op.error_message = err.to_string();
                        let _ = self.repo.update_hci_clone_operation(op).await;
                        return Err(anyhow!("{err}"));
                    }
                }
                r
            }
            Err(err) => {
                op.status = "failed".into();
                op.completed_at = Some(Utc::now());
                op.error_message = err.to_string();
                let _ = self.repo.update_hci_clone_operation(op).await;
                return Err(anyhow!("{err}"));
            }
        };

        let done_at = Utc::now();
        machine.hci_vcpu = target_vcpu;
        machine.hci_memory_mb = target_mem;
        machine.hci_power_updated_at = Some(done_at);
        machine.hci_last_error.clear();
        let updated_machine = self.repo.upsert_machine(machine).await?;

        op.status = "succeeded".into();
        op.completed_at = Some(done_at);
        op.provider_task_id = res.provider_task_id;
        op.error_message.clear();
        self.repo.update_hci_clone_operation(op.clone()).await?;
        Ok((updated_machine, op))
    }

    async fn ensure_safe_to_destroy_cloned_machine(
        &self,
        machine: &domain::Machine,
    ) -> Result<()> {
        self.ensure_safe_to_destroy_cloned_machine_for_task(machine, None)
            .await
    }

    async fn ensure_safe_to_destroy_cloned_machine_for_task(
        &self,
        machine: &domain::Machine,
        allow_stopped_task_id: Option<&str>,
    ) -> Result<()> {
        if !machine.hci_is_cloned {
            return Err(anyhow!(
                "安全保护拦截：仅允许销毁由平台动态克隆生成的机器，禁止删除存量物理/虚拟机"
            ));
        }
        if !machine.is_hci_managed() {
            return Err(anyhow!("该机器未绑定超融合虚拟机"));
        }
        let templates = self
            .repo
            .list_hci_vm_templates(&machine.hci_cluster_id)
            .await
            .unwrap_or_default();
        if templates
            .iter()
            .any(|t| t.source_vm_id == machine.hci_vm_id)
        {
            return Err(anyhow!(
                "安全保护拦截：该虚拟机被配置为克隆模板源机，禁止销毁"
            ));
        }
        let active_allocs = self.repo.list_active_allocations().await.unwrap_or_default();
        let has_blocking_lease = match allow_stopped_task_id {
            Some(stopped_tid) => active_allocs
                .iter()
                .any(|a| a.machine_code == machine.machine_code && a.task_id != stopped_tid),
            None => active_allocs
                .iter()
                .any(|a| a.machine_code == machine.machine_code),
        };
        let has_blocking_machine_task = match allow_stopped_task_id {
            Some(stopped_tid) => {
                (!machine.current_task_id.is_empty() && machine.current_task_id != stopped_tid)
                    || (machine.current_task_id.is_empty()
                        && !machine.current_execution_id.is_empty())
            }
            None => {
                !machine.current_task_id.is_empty()
                    || !machine.current_execution_id.is_empty()
                    || matches!(
                        machine.execution_status.as_str(),
                        "preparing" | "running" | "stopping"
                    )
            }
        };
        if has_blocking_lease || has_blocking_machine_task {
            return Err(anyhow!("该机器当前有运行中的任务或活跃租约，禁止销毁"));
        }
        if allow_stopped_task_id.is_none() && machine.execution_status == "deleting" {
            return Err(anyhow!("该机器当前正在删除中，请勿重复操作"));
        }
        if allow_stopped_task_id.is_none() {
            let active_power = self
                .repo
                .list_active_hci_power_operations()
                .await
                .unwrap_or_default();
            if active_power
                .iter()
                .any(|p| p.machine_code == machine.machine_code)
            {
                return Err(anyhow!("该机器当前有进行中的超融合电源操作，请稍候再试"));
            }
            if machine
                .hci_console_active_until
                .map(|u| u > Utc::now())
                .unwrap_or(false)
            {
                return Err(anyhow!("该机器当前正处于远程控制台活跃保护期，禁止销毁"));
            }
        }
        Ok(())
    }

    async fn mark_machine_deleting(&self, machine: &domain::Machine) {
        let mut upd = machine.clone();
        upd.execution_status = "deleting".into();
        upd.current_task_id.clear();
        upd.current_execution_id.clear();
        upd.hci_idle_since = None;
        let _ = self.repo.upsert_machine(upd).await;
    }

    async fn restore_machine_after_delete_failure(&self, machine_code: &str, err_msg: &str) {
        if machine_code.trim().is_empty() {
            return;
        }
        if let Ok(mut m) = self.repo.get_machine(machine_code).await {
            if m.execution_status == "deleting" {
                m.execution_status = if m.agent_status == "online" {
                    "idle".into()
                } else {
                    "unknown".into()
                };
            }
            m.hci_last_error = err_msg.chars().take(500).collect();
            let _ = self.repo.upsert_machine(m).await;
        }
    }

    /// 校验铁律门禁后创建动态克隆机销毁操作并启动后台断电删除。
    pub async fn request_destroy_cloned_machine(
        self: &Arc<Self>,
        machine_code: &str,
        force_delete: bool,
        reason: &str,
        user_id: &str,
        trigger_source: &str,
    ) -> Result<domain::HCICloneOperation> {
        let created = {
            let _guard = self.claim_mu.lock().await;
            let machine = self.repo.get_machine(machine_code).await?;

            let active_ops = self
                .repo
                .list_active_hci_clone_operations()
                .await
                .unwrap_or_default();
            if let Some(existing) = active_ops.into_iter().find(|op| {
                op.action == "delete" && op.claimed_machine_code == machine.machine_code
            }) {
                self.mark_machine_deleting(&machine).await;
                return Ok(existing);
            }

            self.ensure_safe_to_destroy_cloned_machine(&machine).await?;
            self.mark_machine_deleting(&machine).await;

            let cluster = self.repo.get_hci_cluster(&machine.hci_cluster_id).await?;
            let op = domain::HCICloneOperation {
                id: Uuid::new_v4().to_string(),
                cluster_id: cluster.id.clone(),
                template_id: machine.hci_template_id.clone(),
                action: "delete".into(),
                status: "pending".into(),
                trigger_source: if trigger_source.is_empty() {
                    "manual".into()
                } else {
                    trigger_source.to_string()
                },
                source_vm_id: machine.hci_vm_id.clone(),
                target_vm_name: if !machine.hci_vm_name.is_empty() {
                    machine.hci_vm_name.clone()
                } else {
                    machine.display_name().to_string()
                },
                target_vcpu: machine.hci_vcpu.max(1),
                target_memory_mb: machine.hci_memory_mb.max(512),
                new_vm_id: machine.hci_vm_id.clone(),
                claimed_machine_code: machine.machine_code.clone(),
                requested_by_user_id: user_id.to_string(),
                reason: if !reason.trim().is_empty() {
                    reason.trim().to_string()
                } else {
                    "销毁动态克隆测试机并回收超融合资源".into()
                },
                ..Default::default()
            };
            self.repo.create_hci_clone_operation(op).await?
        };

        let svc = Arc::clone(self);
        let op_id = created.id.clone();
        tokio::spawn(async move {
            if let Err(err) = svc.execute_delete_operation(&op_id, force_delete).await {
                warn!(op_id = %op_id, error = %err, "后台销毁动态克隆机失败");
            }
        });

        Ok(created)
    }

    /// 校验铁律门禁后同步断电并删除超融合动态克隆机（含平台机器记录清理），失败时不孤立超融合虚拟机。
    pub async fn destroy_cloned_machine_now(
        self: &Arc<Self>,
        machine_code: &str,
        force_delete: bool,
        reason: &str,
        user_id: &str,
        trigger_source: &str,
    ) -> Result<domain::HCICloneOperation> {
        let created = {
            let _guard = self.claim_mu.lock().await;
            let machine = self.repo.get_machine(machine_code).await?;

            let active_ops = self
                .repo
                .list_active_hci_clone_operations()
                .await
                .unwrap_or_default();
            if let Some(existing) = active_ops.into_iter().find(|op| {
                op.action == "delete" && op.claimed_machine_code == machine.machine_code
            }) {
                self.mark_machine_deleting(&machine).await;
                existing
            } else {
                self.ensure_safe_to_destroy_cloned_machine(&machine).await?;
                self.mark_machine_deleting(&machine).await;
                let cluster = self.repo.get_hci_cluster(&machine.hci_cluster_id).await?;
                let op = domain::HCICloneOperation {
                    id: Uuid::new_v4().to_string(),
                    cluster_id: cluster.id.clone(),
                    template_id: machine.hci_template_id.clone(),
                    action: "delete".into(),
                    status: "pending".into(),
                    trigger_source: if trigger_source.is_empty() {
                        "manual".into()
                    } else {
                        trigger_source.to_string()
                    },
                    source_vm_id: machine.hci_vm_id.clone(),
                    target_vm_name: if !machine.hci_vm_name.is_empty() {
                        machine.hci_vm_name.clone()
                    } else {
                        machine.display_name().to_string()
                    },
                    target_vcpu: machine.hci_vcpu.max(1),
                    target_memory_mb: machine.hci_memory_mb.max(512),
                    new_vm_id: machine.hci_vm_id.clone(),
                    claimed_machine_code: machine.machine_code.clone(),
                    requested_by_user_id: user_id.to_string(),
                    reason: if !reason.trim().is_empty() {
                        reason.trim().to_string()
                    } else {
                        "删除测试机时一并彻底删除超融合克隆虚拟机".into()
                    },
                    ..Default::default()
                };
                self.repo.create_hci_clone_operation(op).await?
            }
        };

        self.execute_delete_operation(&created.id, force_delete).await?;
        let final_op = self
            .repo
            .get_hci_clone_operation(&created.id)
            .await
            .unwrap_or(created);
        Ok(final_op)
    }

    /// 执行动态克隆机销毁：若仍开机先强断电，再调用超融合 DELETE 并清理平台机器记录。
    pub async fn execute_delete_operation(&self, op_id: &str, force_delete: bool) -> Result<()> {
        let mut op = self.repo.get_hci_clone_operation(op_id).await?;
        if matches!(op.status.as_str(), "succeeded" | "failed" | "cancelled") {
            return Ok(());
        }
        op.status = "configuring".into();
        if op.started_at.is_none() {
            op.started_at = Some(Utc::now());
        }
        self.repo.update_hci_clone_operation(op.clone()).await?;

        let cluster = match self.repo.get_hci_cluster(&op.cluster_id).await {
            Ok(c) => c,
            Err(_) => {
                op.status = "failed".into();
                op.completed_at = Some(Utc::now());
                op.error_message = "关联超融合集群不存在".into();
                let _ = self.repo.update_hci_clone_operation(op).await;
                return Err(anyhow!("关联超融合集群不存在"));
            }
        };
        let provider = match self.build_provider(&cluster) {
            Ok(p) => p,
            Err(err) => {
                op.status = "failed".into();
                op.completed_at = Some(Utc::now());
                op.error_message = err.to_string();
                let _ = self.repo.update_hci_clone_operation(op).await;
                return Err(err);
            }
        };

        let vm_id = if !op.new_vm_id.is_empty() {
            op.new_vm_id.clone()
        } else {
            op.source_vm_id.clone()
        };

        let run_res: Result<String> = async {
            match provider.get_vm(&vm_id).await {
                Ok(remote) => {
                    if matches!(
                        normalize_power_state(&remote.power_state).as_str(),
                        domain::HCI_POWER_RUNNING | domain::HCI_POWER_STARTING
                    ) {
                        let off_res = provider
                            .power_off(&vm_id, &format!("{op_id}:off"), "销毁动态克隆机前断电")
                            .await
                            .map_err(|e| anyhow!("{e}"))?;
                        if !off_res.provider_task_id.is_empty() {
                            let _ = poll_provider_task(
                                provider.as_ref(),
                                &off_res.provider_task_id,
                                Duration::from_secs(60),
                            )
                            .await;
                        }
                        let _ =
                            wait_vm_stopped(provider.as_ref(), &vm_id, Duration::from_secs(30))
                                .await;
                    }
                }
                Err(err) if err.is_not_found() => {}
                Err(err) => return Err(anyhow!("{err}")),
            }

            let del_res = provider
                .delete_vm(&vm_id, force_delete, op_id)
                .await
                .map_err(|e| anyhow!("{e}"))?;
            if !del_res.provider_task_id.is_empty() {
                poll_provider_task(
                    provider.as_ref(),
                    &del_res.provider_task_id,
                    Duration::from_secs(180),
                )
                .await
                .map_err(|e| anyhow!("{e}"))?;
            }
            Ok(del_res.provider_task_id)
        }
        .await;

        match run_res {
            Ok(provider_task_id) => {
                if !op.claimed_machine_code.is_empty() {
                    if let Ok(m) = self.repo.get_machine(&op.claimed_machine_code).await {
                        if m.hci_is_cloned {
                            let _ = self.repo.delete_machine(&m.machine_code).await;
                        }
                    }
                }
                op.status = "succeeded".into();
                op.completed_at = Some(Utc::now());
                op.provider_task_id = provider_task_id;
                op.error_message.clear();
                let _ = self.repo.update_hci_clone_operation(op).await;
                Ok(())
            }
            Err(err) => {
                let err_str = err.to_string();
                self.restore_machine_after_delete_failure(&op.claimed_machine_code, &err_str)
                    .await;
                op.status = "failed".into();
                op.completed_at = Some(Utc::now());
                op.error_message = err_str.chars().take(4000).collect();
                let _ = self.repo.update_hci_clone_operation(op).await;
                Err(err)
            }
        }
    }

    /// 批量销毁动态克隆测试机：按集群分组执行「阶段 1 原生批量断电关机 → 阶段 2 并发彻底删除（不进回收站）→ 阶段 3 清理平台记录」。
    pub async fn destroy_cloned_machines_batch(
        &self,
        machine_codes: &[String],
        force_delete: bool,
        reason: &str,
        user_id: &str,
        trigger_source: &str,
    ) -> Vec<BatchDestroyOutcome> {
        let mut outcomes: Vec<BatchDestroyOutcome> = Vec::new();
        let mut targets: Vec<BatchDestroyTarget> = Vec::new();

        {
            let _guard = self.claim_mu.lock().await;
            let mut seen_codes: HashSet<String> = HashSet::new();
            for raw in machine_codes {
                let code = raw.trim();
                if code.is_empty() || !seen_codes.insert(code.to_string()) {
                    continue;
                }
                let machine = match self.repo.get_machine(code).await {
                    Ok(m) => m,
                    Err(_) => {
                        outcomes.push(BatchDestroyOutcome {
                            machine_code: code.to_string(),
                            vm_id: String::new(),
                            ok: false,
                            error: "机器不存在".into(),
                        });
                        continue;
                    }
                };
                if let Err(err) = self.ensure_safe_to_destroy_cloned_machine(&machine).await {
                    outcomes.push(BatchDestroyOutcome {
                        machine_code: machine.machine_code,
                        vm_id: machine.hci_vm_id,
                        ok: false,
                        error: err.to_string(),
                    });
                    continue;
                }
                self.mark_machine_deleting(&machine).await;
                let (_, macs) =
                    domain::normalize_mac_list(&machine.mac_address, &machine.mac_addresses);
                targets.push(BatchDestroyTarget {
                    cluster_id: machine.hci_cluster_id.clone(),
                    vm_id: machine.hci_vm_id.clone(),
                    vm_name: if !machine.hci_vm_name.is_empty() {
                        machine.hci_vm_name.clone()
                    } else {
                        machine.display_name().to_string()
                    },
                    template_id: machine.hci_template_id.clone(),
                    machine_code: machine.machine_code.clone(),
                    mac_addresses: macs,
                    vcpu: machine.hci_vcpu.max(1),
                    memory_mb: machine.hci_memory_mb.max(512),
                    trigger_task_id: String::new(),
                });
            }
        }

        if !targets.is_empty() {
            let batch_res = self
                .destroy_targets_batch(targets, force_delete, reason, user_id, trigger_source)
                .await;
            outcomes.extend(batch_res);
        }
        outcomes
    }

    /// 两阶段批量销毁超融合虚拟机（同时兼容已认领机器与未认领克隆 VM）：
    /// - 阶段 1：按集群一次性查询状态 + 原生批量强断电 (`POST /servers/action poweroff_servers_action`) + 批量等停机；
    /// - 阶段 2：`force_delete=true` 时高并发调用 `DELETE /servers/{id} {"force":1}` 跳过回收站一步彻底删除并并发等任务收敛；
    /// - 阶段 3：清理平台机器记录与幽灵未绑定 MAC 记录，落库 `HCICloneOperation(action="delete")`。
    pub async fn destroy_targets_batch(
        &self,
        targets: Vec<BatchDestroyTarget>,
        force_delete: bool,
        reason: &str,
        user_id: &str,
        trigger_source: &str,
    ) -> Vec<BatchDestroyOutcome> {
        if targets.is_empty() {
            return Vec::new();
        }

        // 按 (cluster_id, vm_id) 去重
        let mut dedup: Vec<BatchDestroyTarget> = Vec::with_capacity(targets.len());
        let mut seen: HashSet<(String, String)> = HashSet::new();
        for t in targets {
            if t.cluster_id.trim().is_empty() || t.vm_id.trim().is_empty() {
                continue;
            }
            if seen.insert((t.cluster_id.clone(), t.vm_id.clone())) {
                dedup.push(t);
            }
        }
        if dedup.is_empty() {
            return Vec::new();
        }

        // 为每台目标创建/复用 delete 流水
        let mut by_cluster: BTreeMap<String, Vec<(BatchDestroyTarget, Option<domain::HCICloneOperation>)>> =
            BTreeMap::new();
        let active_ops = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default();
        let now = Utc::now();
        let clean_trigger = if trigger_source.trim().is_empty() {
            "manual"
        } else {
            trigger_source.trim()
        };
        let clean_reason = if reason.trim().is_empty() {
            "批量彻底删除超融合克隆虚拟机"
        } else {
            reason.trim()
        };

        for target in dedup {
            let existing = active_ops.iter().find(|op| {
                op.action == "delete"
                    && op.cluster_id == target.cluster_id
                    && (op.new_vm_id == target.vm_id || op.source_vm_id == target.vm_id)
            });
            let op_opt = if let Some(ex) = existing {
                let mut upd = ex.clone();
                upd.status = "configuring".into();
                if upd.started_at.is_none() {
                    upd.started_at = Some(now);
                }
                let _ = self.repo.update_hci_clone_operation(upd.clone()).await;
                Some(upd)
            } else {
                let op = domain::HCICloneOperation {
                    id: Uuid::new_v4().to_string(),
                    cluster_id: target.cluster_id.clone(),
                    template_id: target.template_id.clone(),
                    action: "delete".into(),
                    status: "configuring".into(),
                    trigger_source: clean_trigger.into(),
                    trigger_task_id: target.trigger_task_id.clone(),
                    source_vm_id: target.vm_id.clone(),
                    target_vm_name: if !target.vm_name.is_empty() {
                        target.vm_name.clone()
                    } else {
                        target.vm_id.clone()
                    },
                    target_vcpu: target.vcpu.max(1),
                    target_memory_mb: target.memory_mb.max(512),
                    new_vm_id: target.vm_id.clone(),
                    new_mac_addresses: target.mac_addresses.clone(),
                    claimed_machine_code: target.machine_code.clone(),
                    requested_by_user_id: user_id.to_string(),
                    reason: clean_reason.into(),
                    started_at: Some(now),
                    ..Default::default()
                };
                self.repo.create_hci_clone_operation(op).await.ok()
            };
            by_cluster
                .entry(target.cluster_id.clone())
                .or_default()
                .push((target, op_opt));
        }

        let mut all_outcomes: Vec<BatchDestroyOutcome> = Vec::new();
        for (cluster_id, items) in by_cluster {
            let cluster = match self.repo.get_hci_cluster(&cluster_id).await {
                Ok(c) => c,
                Err(_) => {
                    for (t, op_opt) in items {
                        self.restore_machine_after_delete_failure(
                            &t.machine_code,
                            "关联超融合集群不存在",
                        )
                        .await;
                        if let Some(mut op) = op_opt {
                            op.status = "failed".into();
                            op.completed_at = Some(Utc::now());
                            op.error_message = "关联超融合集群不存在".into();
                            let _ = self.repo.update_hci_clone_operation(op).await;
                        }
                        all_outcomes.push(BatchDestroyOutcome {
                            machine_code: t.machine_code,
                            vm_id: t.vm_id,
                            ok: false,
                            error: "关联超融合集群不存在".into(),
                        });
                    }
                    continue;
                }
            };
            let provider: Arc<dyn Provider> = match self.build_provider(&cluster) {
                Ok(p) => Arc::from(p),
                Err(err) => {
                    let msg = err.to_string();
                    for (t, op_opt) in items {
                        self.restore_machine_after_delete_failure(&t.machine_code, &msg)
                            .await;
                        if let Some(mut op) = op_opt {
                            op.status = "failed".into();
                            op.completed_at = Some(Utc::now());
                            op.error_message = msg.clone();
                            let _ = self.repo.update_hci_clone_operation(op).await;
                        }
                        all_outcomes.push(BatchDestroyOutcome {
                            machine_code: t.machine_code,
                            vm_id: t.vm_id,
                            ok: false,
                            error: msg.clone(),
                        });
                    }
                    continue;
                }
            };

            // 铁律二次防护：严禁删除任何克隆模板源机
            let source_vm_ids: HashSet<String> = self
                .repo
                .list_hci_vm_templates(&cluster_id)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|t| t.source_vm_id)
                .filter(|id| !id.is_empty())
                .collect();

            let mut safe_items: Vec<(BatchDestroyTarget, Option<domain::HCICloneOperation>)> =
                Vec::with_capacity(items.len());
            for (t, op_opt) in items {
                if source_vm_ids.contains(&t.vm_id) {
                    let msg = "安全保护拦截：禁止销毁克隆模板源虚拟机".to_string();
                    self.restore_machine_after_delete_failure(&t.machine_code, &msg)
                        .await;
                    if let Some(mut op) = op_opt {
                        op.status = "failed".into();
                        op.completed_at = Some(Utc::now());
                        op.error_message = msg.clone();
                        let _ = self.repo.update_hci_clone_operation(op).await;
                    }
                    all_outcomes.push(BatchDestroyOutcome {
                        machine_code: t.machine_code,
                        vm_id: t.vm_id,
                        ok: false,
                        error: msg,
                    });
                } else {
                    safe_items.push((t, op_opt));
                }
            }
            if safe_items.is_empty() {
                continue;
            }

            let batch_req_id = format!("bdel-{}", &Uuid::new_v4().simple().to_string()[..8]);
            let all_vm_ids: Vec<String> = safe_items.iter().map(|(t, _)| t.vm_id.clone()).collect();

            // 阶段 1：一次性批量拉取电源态 → 原生批量断电关机 → 批量轮询等待全部停机
            let need_stop_ids: Vec<String> = match provider.batch_get_vms(&all_vm_ids).await {
                Ok(live_map) => all_vm_ids
                    .iter()
                    .filter(|vid| {
                        live_map
                            .get(*vid)
                            .map(|vm| {
                                normalize_power_state(&vm.power_state) != domain::HCI_POWER_STOPPED
                            })
                            .unwrap_or(false)
                    })
                    .cloned()
                    .collect(),
                Err(_) => all_vm_ids.clone(),
            };
            if !need_stop_ids.is_empty() {
                info!(
                    cluster_id = %cluster_id,
                    count = need_stop_ids.len(),
                    "批量销毁阶段 1：发起原生批量强断电关机"
                );
                if let Err(err) = provider
                    .batch_power_off(&need_stop_ids, &batch_req_id, clean_reason)
                    .await
                {
                    warn!(
                        cluster_id = %cluster_id,
                        error = %err,
                        "批量断电存在部分异常，继续核验停机状态并尝试删除已关机节点"
                    );
                }
                wait_vms_stopped_batch(
                    provider.as_ref(),
                    &need_stop_ids,
                    Duration::from_secs(60),
                    &batch_req_id,
                )
                .await;
            }

            // 阶段 2：全批关机后并发彻底删除（force=true 直接跳过回收站一步彻底删除）
            info!(
                cluster_id = %cluster_id,
                count = safe_items.len(),
                force_delete = force_delete,
                "批量销毁阶段 2：并发发起超融合删除"
            );
            let mut per_item_res: Vec<Result<String, String>> =
                vec![Ok(String::new()); safe_items.len()];

            if force_delete {
                let mut pending_tasks: Vec<(usize, String)> = Vec::new();
                for chunk_start in (0..safe_items.len()).step_by(8) {
                    let chunk_end = (chunk_start + 8).min(safe_items.len());
                    let futs = (chunk_start..chunk_end).map(|idx| {
                        let prov = Arc::clone(&provider);
                        let vid = safe_items[idx].0.vm_id.clone();
                        let req_id = safe_items[idx]
                            .1
                            .as_ref()
                            .map(|o| o.id.clone())
                            .unwrap_or_else(|| format!("{batch_req_id}:{idx}"));
                        async move {
                            let r = delete_vm_with_busy_retry(prov.as_ref(), &vid, true, &req_id)
                                .await;
                            (idx, r)
                        }
                    });
                    for (idx, res) in join_all(futs).await {
                        match res {
                            Ok(del_res) => {
                                if !del_res.provider_task_id.is_empty() {
                                    pending_tasks.push((idx, del_res.provider_task_id.clone()));
                                }
                                per_item_res[idx] = Ok(del_res.provider_task_id);
                            }
                            Err(err) => {
                                per_item_res[idx] = Err(err.to_string());
                            }
                        }
                    }
                }

                // 并发轮询全部超融合异步彻底删除任务
                for chunk in pending_tasks.chunks(8) {
                    let futs = chunk.iter().map(|(idx, task_id)| {
                        let prov = Arc::clone(&provider);
                        let idx = *idx;
                        let tid = task_id.clone();
                        async move {
                            let r = poll_provider_task(
                                prov.as_ref(),
                                &tid,
                                Duration::from_secs(180),
                            )
                            .await;
                            (idx, r)
                        }
                    });
                    for (idx, res) in join_all(futs).await {
                        if let Err(err) = res {
                            per_item_res[idx] = Err(err.to_string());
                        }
                    }
                }
            } else {
                if let Err(err) = provider
                    .batch_soft_delete_vms(&all_vm_ids, &batch_req_id)
                    .await
                {
                    let msg = err.to_string();
                    for slot in &mut per_item_res {
                        *slot = Err(msg.clone());
                    }
                }
            }

            // 阶段 3：清理平台数据库记录与未绑定幽灵 MAC 记录
            let all_machines_after = self.repo.list_machines().await.unwrap_or_default();
            for ((target, op_opt), res) in safe_items.into_iter().zip(per_item_res.into_iter()) {
                match res {
                    Ok(provider_task_id) => {
                        if !target.machine_code.is_empty() {
                            if let Ok(m) = self.repo.get_machine(&target.machine_code).await {
                                if m.hci_is_cloned {
                                    let _ = self.repo.delete_machine(&m.machine_code).await;
                                }
                            }
                        }
                        // 同步清理同 (cluster_id, vm_id) 的克隆机器或刚上线但尚未认领的幽灵 MAC 机器
                        let (_, target_macs) =
                            domain::normalize_mac_list("", &target.mac_addresses);
                        for m in &all_machines_after {
                            if m.machine_code == target.machine_code {
                                continue;
                            }
                            let same_cloned_vm = m.hci_is_cloned
                                && m.hci_cluster_id == target.cluster_id
                                && m.hci_vm_id == target.vm_id;
                            let ghost_unbound_mac = !m.is_hci_managed() && !target_macs.is_empty() && {
                                let (_, mm) =
                                    domain::normalize_mac_list(&m.mac_address, &m.mac_addresses);
                                !mm.is_empty() && domain::has_mac_intersection(&target_macs, &mm)
                            };
                            if same_cloned_vm || ghost_unbound_mac {
                                let _ = self.repo.delete_machine(&m.machine_code).await;
                            }
                        }
                        if let Some(mut op) = op_opt {
                            op.status = "succeeded".into();
                            op.completed_at = Some(Utc::now());
                            op.provider_task_id = provider_task_id;
                            op.error_message.clear();
                            let _ = self.repo.update_hci_clone_operation(op).await;
                        }
                        all_outcomes.push(BatchDestroyOutcome {
                            machine_code: target.machine_code,
                            vm_id: target.vm_id,
                            ok: true,
                            error: String::new(),
                        });
                    }
                    Err(err_msg) => {
                        self.restore_machine_after_delete_failure(&target.machine_code, &err_msg)
                            .await;
                        if let Some(mut op) = op_opt {
                            op.status = "failed".into();
                            op.completed_at = Some(Utc::now());
                            op.error_message = err_msg.chars().take(4000).collect();
                            let _ = self.repo.update_hci_clone_operation(op).await;
                        }
                        all_outcomes.push(BatchDestroyOutcome {
                            machine_code: target.machine_code,
                            vm_id: target.vm_id,
                            ok: false,
                            error: err_msg,
                        });
                    }
                }
            }
        }

        all_outcomes
    }

    /// 内部收集并取消指定已停止任务的全部剩余克隆单，返回需彻底销毁的克隆 VM 目标清单。
    async fn prepare_stopped_task_cleanup(
        &self,
        task_id: &str,
        destroy_claimed: bool,
        reason: &str,
    ) -> Vec<BatchDestroyTarget> {
        let tid = task_id.trim();
        if tid.is_empty() {
            return Vec::new();
        }
        self.cancel_task_token(tid);

        let _guard = self.claim_mu.lock().await;
        let ops = match self.repo.list_hci_clone_operations_by_task(tid).await {
            Ok(list) => list,
            Err(_) => return Vec::new(),
        };
        if ops.is_empty() {
            return Vec::new();
        }

        let now = Utc::now();
        let cancel_msg = if reason.trim().is_empty() {
            "任务已停止，自动取消剩余克隆任务并彻底删除相关已克隆机".to_string()
        } else {
            format!("任务已停止（{}），自动取消剩余克隆任务", reason.trim())
        };

        let mut targets: Vec<BatchDestroyTarget> = Vec::new();
        let mut seen_vms: HashSet<(String, String)> = HashSet::new();

        for mut op in ops {
            if op.action != "clone" {
                continue;
            }
            if domain::is_active_hci_clone_status(&op.status) {
                op.status = "cancelled".into();
                op.completed_at = Some(now);
                op.error_message = cancel_msg.clone();
                let _ = self.repo.update_hci_clone_operation(op.clone()).await;
            }

            // 1. 已认领入池的本任务克隆机：仅在任务取消/异常终止 (`destroy_claimed == true`) 时彻底删除
            if !op.claimed_machine_code.is_empty() {
                if !destroy_claimed {
                    continue;
                }
                let Ok(mut machine) = self.repo.get_machine(&op.claimed_machine_code).await else {
                    // 平台机器记录已被清理，但若超融合 VM ID 仍存在也尝试兜底核验删除
                    if !op.new_vm_id.is_empty()
                        && seen_vms.insert((op.cluster_id.clone(), op.new_vm_id.clone()))
                    {
                        targets.push(BatchDestroyTarget {
                            cluster_id: op.cluster_id.clone(),
                            vm_id: op.new_vm_id.clone(),
                            vm_name: op.target_vm_name.clone(),
                            template_id: op.template_id.clone(),
                            machine_code: String::new(),
                            mac_addresses: op.new_mac_addresses.clone(),
                            vcpu: op.target_vcpu,
                            memory_mb: op.target_memory_mb,
                            trigger_task_id: tid.to_string(),
                        });
                    }
                    continue;
                };
                if let Err(err) = self
                    .ensure_safe_to_destroy_cloned_machine_for_task(&machine, Some(tid))
                    .await
                {
                    warn!(
                        task_id = %tid,
                        machine_code = %machine.machine_code,
                        error = %err,
                        "任务停止后跳过销毁该已克隆机（安全保护或正被其他任务占用）"
                    );
                    continue;
                }

                // 立即释放仅属于当前已停止任务的活跃租约，避免自锁阻塞销毁
                if let Ok(task_allocs) = self.repo.list_allocations_by_task(tid).await {
                    for mut a in task_allocs {
                        if a.machine_code == machine.machine_code
                            && matches!(a.status.as_str(), "allocated" | "running" | "cancelling")
                        {
                            a.status = "cancelled".into();
                            if a.failure_reason.is_empty() {
                                a.failure_reason = "任务已停止，回收并销毁动态克隆机".into();
                            }
                            a.released_at = Some(now);
                            let _ = self.repo.update_allocation(a).await;
                        }
                    }
                }
                // 立即将机器置为 deleting（删除中），禁止后续调度器向该机派发新任务
                machine.current_task_id.clear();
                machine.current_execution_id.clear();
                machine.execution_status = "deleting".into();
                machine.hci_idle_since = None;
                let _ = self.repo.upsert_machine(machine.clone()).await;

                if seen_vms.insert((machine.hci_cluster_id.clone(), machine.hci_vm_id.clone())) {
                    let (_, mut macs) =
                        domain::normalize_mac_list(&machine.mac_address, &machine.mac_addresses);
                    if macs.is_empty() {
                        macs = op.new_mac_addresses.clone();
                    }
                    targets.push(BatchDestroyTarget {
                        cluster_id: machine.hci_cluster_id.clone(),
                        vm_id: machine.hci_vm_id.clone(),
                        vm_name: if !machine.hci_vm_name.is_empty() {
                            machine.hci_vm_name.clone()
                        } else {
                            machine.display_name().to_string()
                        },
                        template_id: machine.hci_template_id.clone(),
                        machine_code: machine.machine_code.clone(),
                        mac_addresses: macs,
                        vcpu: machine.hci_vcpu.max(1),
                        memory_mb: machine.hci_memory_mb.max(512),
                        trigger_task_id: tid.to_string(),
                    });
                }
            } else if !op.new_vm_id.is_empty() {
                // 2. 尚未认领入池但已在超融合侧创建出的克隆 VM：无论取消/异常终止还是已完成均需彻底清理
                if seen_vms.insert((op.cluster_id.clone(), op.new_vm_id.clone())) {
                    targets.push(BatchDestroyTarget {
                        cluster_id: op.cluster_id.clone(),
                        vm_id: op.new_vm_id.clone(),
                        vm_name: op.target_vm_name.clone(),
                        template_id: op.template_id.clone(),
                        machine_code: String::new(),
                        mac_addresses: op.new_mac_addresses.clone(),
                        vcpu: op.target_vcpu,
                        memory_mb: op.target_memory_mb,
                        trigger_task_id: tid.to_string(),
                    });
                }
            }
        }

        targets
    }

    /// 任务停止（取消或异常终止）时调用：同步取消全部在途克隆单与预执行令牌，并后台批量断电彻底删除相关已克隆机。
    pub async fn on_task_stopped(
        self: &Arc<Self>,
        task_id: &str,
        destroy_claimed: bool,
        reason: &str,
    ) {
        let targets = self
            .prepare_stopped_task_cleanup(task_id, destroy_claimed, reason)
            .await;
        if targets.is_empty() {
            return;
        }
        info!(
            task_id = %task_id,
            destroy_claimed = destroy_claimed,
            vm_count = targets.len(),
            "任务已停止，后台批量断电并彻底删除关联克隆机"
        );
        let svc = Arc::clone(self);
        let clean_reason = if reason.trim().is_empty() {
            "任务已停止，自动彻底删除该任务关联的全部克隆机".to_string()
        } else {
            format!("任务已停止（{}），自动彻底删除关联克隆机", reason.trim())
        };
        tokio::spawn(async move {
            let _ = svc
                .destroy_targets_batch(targets, true, &clean_reason, "", "task_abort")
                .await;
        });
    }

    /// 同步等待版任务停止克隆清理（主要用于自动化测试或需要等待销毁完成的场景）。
    pub async fn cleanup_stopped_task_clones_now(
        &self,
        task_id: &str,
        destroy_claimed: bool,
        reason: &str,
    ) -> Vec<BatchDestroyOutcome> {
        let targets = self
            .prepare_stopped_task_cleanup(task_id, destroy_claimed, reason)
            .await;
        if targets.is_empty() {
            return Vec::new();
        }
        let clean_reason = if reason.trim().is_empty() {
            "任务已停止，自动彻底删除该任务关联的全部克隆机".to_string()
        } else {
            format!("任务已停止（{}），自动彻底删除关联克隆机", reason.trim())
        };
        self.destroy_targets_batch(targets, true, &clean_reason, "", "task_abort")
            .await
    }

    /// 收敛超时的动态克隆等待认领操作并产生告警（不静默删 VM 以便人工排障），
    /// 同时巡检兜底清理已停止任务的残留活跃克隆单。
    pub async fn converge_in_flight_clones(
        self: &Arc<Self>,
        cluster: &domain::HCICluster,
        dry_run: bool,
    ) -> Result<()> {
        let active_ops = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default();
        let now = Utc::now();
        let claim_timeout = ChronoDuration::seconds(
            CLAIM_TIMEOUT_MIN_SECONDS.max((cluster.boot_timeout_seconds.max(60) as i64) * 2),
        );

        let mut stopped_task_ids: HashMap<String, bool> = HashMap::new();
        for op in &active_ops {
            if op.cluster_id != cluster.id
                || op.action != "clone"
                || op.trigger_source != "auto_demand"
                || op.trigger_task_id.is_empty()
            {
                continue;
            }
            if stopped_task_ids.contains_key(&op.trigger_task_id) {
                continue;
            }
            match self.repo.get_task(&op.trigger_task_id).await {
                Ok(t) if domain::is_terminal_task_status(&t.status) => {
                    stopped_task_ids.insert(
                        op.trigger_task_id.clone(),
                        domain::is_aborted_task_status(&t.status),
                    );
                }
                Err(StoreError::NotFound) => {
                    stopped_task_ids.insert(op.trigger_task_id.clone(), true);
                }
                _ => {}
            }
        }
        if !dry_run && !stopped_task_ids.is_empty() {
            for (tid, destroy_claimed) in &stopped_task_ids {
                self.on_task_stopped(tid, *destroy_claimed, "巡检发现任务已停止，兜底清理残留克隆")
                    .await;
            }
        }

        for mut op in active_ops {
            if op.cluster_id != cluster.id
                || op.action != "clone"
                || op.status != "waiting_claim"
            {
                continue;
            }
            if stopped_task_ids.contains_key(&op.trigger_task_id) {
                continue;
            }
            let ref_time = op.started_at.unwrap_or(op.created_at).max(op.updated_at);
            if now - ref_time < claim_timeout {
                continue;
            }
            let err = format!(
                "克隆虚拟机 {} ({}) 开机超过 {} 秒仍未收到 PZAgent 按 MAC 注册认领",
                op.target_vm_name,
                op.new_vm_id,
                claim_timeout.num_seconds()
            );
            if !dry_run {
                op.status = "failed".into();
                op.completed_at = Some(now);
                op.error_message = err.clone();
                let _ = self.repo.update_hci_clone_operation(op.clone()).await;

                let mut payload = BTreeMap::new();
                payload.insert("cluster_id".into(), json!(cluster.id));
                payload.insert("template_id".into(), json!(op.template_id));
                payload.insert("operation_id".into(), json!(op.id));
                payload.insert("vm_id".into(), json!(op.new_vm_id));
                payload.insert("mac_addresses".into(), json!(op.new_mac_addresses));
                self.raise_alert(
                    domain::ALERT_LEVEL_WARNING,
                    &format!("hci:clone_timeout:{}", op.id),
                    "超融合动态克隆机上线认领超时",
                    &err,
                    payload,
                )
                .await;
            }
        }
        Ok(())
    }

    /// 存量关机机拉完后仍有缺口时，按已启用自动扩容的模板规划动态克隆。
    #[allow(clippy::too_many_arguments)]
    pub async fn plan_auto_clones(
        self: &Arc<Self>,
        cluster: &domain::HCICluster,
        unfulfilled_demands: &[(domain::Task, i32)],
        cluster_machines: &[domain::Machine],
        capacity: AutoCloneCapacity,
        cpu_overheated: bool,
        dry_run: bool,
    ) -> Result<(Vec<ReconcileClonePlanItem>, Vec<String>, i32, i32, i32)> {
        let mut planned_clones = Vec::new();
        let mut blocked_reasons = Vec::new();
        let initial_eff_vcpu = capacity.phys_free_vcpu.min(capacity.budget_free_vcpu);
        let initial_eff_mem = capacity.phys_free_mem.min(capacity.budget_free_mem);
        if unfulfilled_demands.is_empty() {
            return Ok((
                planned_clones,
                blocked_reasons,
                initial_eff_vcpu,
                initial_eff_mem,
                capacity.budget_free_slots,
            ));
        }

        let templates: Vec<domain::HCIVmTemplate> = self
            .repo
            .list_hci_vm_templates(&cluster.id)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|t| t.enabled && t.auto_scale_enabled)
            .collect();
        if templates.is_empty() {
            return Ok((
                planned_clones,
                blocked_reasons,
                initial_eff_vcpu,
                initial_eff_mem,
                capacity.budget_free_slots,
            ));
        }

        let active_clone_ops: Vec<domain::HCICloneOperation> = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|op| op.cluster_id == cluster.id && op.action == "clone")
            .collect();
        let all_cluster_ops = self
            .repo
            .list_hci_clone_operations(&cluster.id, 500)
            .await
            .unwrap_or_default();

        let mut existing_names: HashSet<String> = HashSet::new();
        for m in cluster_machines {
            if !m.name.is_empty() {
                existing_names.insert(m.name.clone());
            }
            if !m.hci_vm_name.is_empty() {
                existing_names.insert(m.hci_vm_name.clone());
            }
        }
        for op in &all_cluster_ops {
            if !op.target_vm_name.is_empty() {
                existing_names.insert(op.target_vm_name.clone());
            }
        }

        let mut cloned_count_by_tpl: HashMap<String, usize> = HashMap::new();
        let mut machines_by_code: HashMap<String, &domain::Machine> = HashMap::new();
        for m in cluster_machines {
            machines_by_code.insert(m.machine_code.clone(), m);
            if m.hci_is_cloned
                && !m.hci_template_id.is_empty()
                && m.hci_clone_purpose != HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
            {
                *cloned_count_by_tpl
                    .entry(m.hci_template_id.clone())
                    .or_insert(0) += 1;
            }
        }

        // total_active_by_tpl：全部未认领在途（含 booting/waiting_claim），用于扣减任务缺口、模板总额与平台人工预算
        // cloning_by_tpl / stage1_busy_sources：仅阶段 1 存储克隆中，用于控制 max_concurrent_cloning 与整批满额克隆
        let mut total_active_by_tpl: HashMap<String, usize> = HashMap::new();
        let mut cloning_by_tpl: HashMap<String, usize> = HashMap::new();
        let mut stage1_busy_sources: HashSet<String> = HashSet::new();
        for op in &active_clone_ops {
            if !op.template_id.is_empty() && op.trigger_source != HCI_CLONE_PURPOSE_AI_DIAGNOSTIC {
                *total_active_by_tpl
                    .entry(op.template_id.clone())
                    .or_insert(0) += 1;
                if is_stage1_cloning_status(&op.status) {
                    *cloning_by_tpl.entry(op.template_id.clone()).or_insert(0) += 1;
                }
            }
            if is_stage1_cloning_status(&op.status) && !op.source_vm_id.is_empty() {
                stage1_busy_sources.insert(op.source_vm_id.clone());
            }
        }
        let mut unclaimed_in_flight_by_tpl = total_active_by_tpl.clone();

        let mut succeeded_ops_by_task_tpl: HashMap<(String, String), Vec<&domain::HCICloneOperation>> =
            HashMap::new();
        for op in &all_cluster_ops {
            if op.action == "clone"
                && op.status == "succeeded"
                && !op.template_id.is_empty()
                && !op.trigger_task_id.is_empty()
                && !op.claimed_machine_code.is_empty()
            {
                succeeded_ops_by_task_tpl
                    .entry((op.trigger_task_id.clone(), op.template_id.clone()))
                    .or_default()
                    .push(op);
            }
        }

        // 物理实盘余量仅扣减“尚未在超融合实盘开机”的在途克隆，避免已开机 waiting_claim VM 被重复扣减；
        // 平台人工预算与最大运行 VM 槽位则扣减全部未认领在途克隆（因尚未入池绑定到 machines）
        let mut unbooted_vcpu = 0i32;
        let mut unbooted_mem = 0i32;
        let mut all_in_flight_vcpu = 0i32;
        let mut all_in_flight_mem = 0i32;
        for o in &active_clone_ops {
            let v = if o.target_vcpu > 0 { o.target_vcpu } else { 4 };
            let m = if o.target_memory_mb > 0 {
                o.target_memory_mb
            } else {
                8192
            };
            all_in_flight_vcpu += v;
            all_in_flight_mem += m;
            let already_running_in_provider = if capacity.has_live_running_vm_ids {
                !o.new_vm_id.is_empty() && capacity.running_vm_ids.contains(&o.new_vm_id)
            } else {
                o.status == "waiting_claim"
            };
            if !already_running_in_provider {
                unbooted_vcpu += v;
                unbooted_mem += m;
            }
        }
        let mut rem_phys_vcpu = (capacity.phys_free_vcpu - unbooted_vcpu).max(0);
        let mut rem_phys_mem = (capacity.phys_free_mem - unbooted_mem).max(0);
        let mut rem_budget_vcpu = (capacity.budget_free_vcpu - all_in_flight_vcpu).max(0);
        let mut rem_budget_mem = (capacity.budget_free_mem - all_in_flight_mem).max(0);
        let mut rem_vcpu = rem_phys_vcpu.min(rem_budget_vcpu);
        let mut rem_mem = rem_phys_mem.min(rem_budget_mem);
        let mut rem_slots = (capacity.budget_free_slots - active_clone_ops.len() as i32).max(0);

        let mut auto_batches_by_key: HashMap<(String, String, String, String, String), Vec<String>> =
            HashMap::new();
        let mut planned_tpl_by_source: HashMap<String, String> = HashMap::new();

        for (task, orig_shortfall) in unfulfilled_demands {
            let mut shortfall = *orig_shortfall;
            if shortfall <= 0 {
                continue;
            }
            if self.is_task_stopped(&task.id).await {
                continue;
            }
            let has_pre_clone_script = !task.template_pre_clone_script.trim().is_empty();
            if has_pre_clone_script && task.template_pre_clone_status == "failed" {
                blocked_reasons.push(format!(
                    "任务「{}」的模板机执行已失败，已暂停自动克隆，请排查后重跑任务",
                    task.name
                ));
                continue;
            }
            let pre_clone_in_flight = has_pre_clone_script
                && !task.template_pre_clone_done
                && (task.template_pre_clone_status == "running"
                    || active_clone_ops.iter().any(|op| {
                        op.trigger_task_id == task.id
                            && matches!(op.status.as_str(), "pending" | "preparing_template")
                    }));
            if pre_clone_in_flight {
                blocked_reasons.push(format!(
                    "任务「{}」正在执行模板机克隆前命令，待执行完成并关机后再继续克隆",
                    task.name
                ));
                continue;
            }
            let target_os_list: Vec<String> = task
                .target_os_types
                .iter()
                .map(|o| o.trim().to_ascii_lowercase())
                .filter(|o| !o.is_empty())
                .collect();

            let matching_templates: Vec<&domain::HCIVmTemplate> = templates
                .iter()
                .filter(|tpl| {
                    let os_ok = target_os_list.is_empty()
                        || target_os_list.contains(&tpl.os_type.trim().to_ascii_lowercase());
                    // 严格项目授权：克隆模板未勾选任何项目则代表不绑定任何项目，不参与自动克隆
                    let proj_ok = !task.project_id.trim().is_empty()
                        && !tpl.project_ids.is_empty()
                        && tpl
                            .project_ids
                            .iter()
                            .any(|pid| pid.trim() == task.project_id.trim());
                    os_ok && proj_ok
                })
                .collect();
            if matching_templates.is_empty() {
                continue;
            }

            // 跨全部匹配模板统一扣减本轮前已在途克隆供给，避免多模板场景重复克隆
            for tpl in &matching_templates {
                if shortfall <= 0 {
                    break;
                }
                let in_flight_same = *unclaimed_in_flight_by_tpl.get(&tpl.id).unwrap_or(&0) as i32;
                if in_flight_same > 0 {
                    let used = shortfall.min(in_flight_same);
                    unclaimed_in_flight_by_tpl
                        .insert(tpl.id.clone(), (in_flight_same - used) as usize);
                    shortfall -= used;
                }
            }
            if shortfall <= 0 {
                continue;
            }

            for tpl in matching_templates {
                if shortfall <= 0 {
                    break;
                }
                let before_planned = planned_clones.len();

                // 防失控循环克隆熔断：已克隆上线机器实际 Agent 上报的 os_type 与任务目标系统不匹配时立即停止继续克隆
                if !target_os_list.is_empty() {
                    let mut mismatched: Option<&domain::Machine> = None;
                    if let Some(prev_ops) =
                        succeeded_ops_by_task_tpl.get(&(task.id.clone(), tpl.id.clone()))
                    {
                        for prev in prev_ops {
                            if let Some(claimed_m) = machines_by_code.get(&prev.claimed_machine_code)
                            {
                                if matches!(
                                    claimed_m.hci_power_state.as_str(),
                                    domain::HCI_POWER_RUNNING | domain::HCI_POWER_STARTING
                                ) && matches!(
                                    claimed_m.agent_status.as_str(),
                                    "online" | "starting"
                                ) && !target_os_list
                                    .contains(&claimed_m.os_type.trim().to_ascii_lowercase())
                                {
                                    mismatched = Some(*claimed_m);
                                    break;
                                }
                            }
                        }
                    }
                    if let Some(mm) = mismatched {
                        blocked_reasons.push(format!(
                            "模板「{}」配置系统标识为「{}」，但已克隆上线机器「{}」实际 Agent 上报系统为「{}」，与任务目标系统不匹配，已暂停继续自动克隆，请核对克隆模板的系统标识",
                            tpl.name,
                            tpl.os_type,
                            mm.display_name(),
                            mm.os_type
                        ));
                        continue;
                    }
                }

                // 若同一源模板机当前已有上一轮阶段 1 克隆批次正在执行（持有 source_vm_lock），
                // 或本轮已由另一模板占用该源模板机，则等待其释放锁后立即整批满额克隆，
                // 避免在途中穿插规划零星小批次导致后续退化为 1~2 台逐批克隆（同模板多任务仍可合并进同一满额批次）
                let other_tpl_claimed_source = !tpl.source_vm_id.is_empty()
                    && planned_tpl_by_source
                        .get(&tpl.source_vm_id)
                        .is_some_and(|owner| owner != &tpl.id);
                if !tpl.source_vm_id.is_empty()
                    && (stage1_busy_sources.contains(&tpl.source_vm_id) || other_tpl_claimed_source)
                {
                    let cur_cloning = *cloning_by_tpl.get(&tpl.id).unwrap_or(&0);
                    blocked_reasons.push(format!(
                        "模板「{}」源模板机正在执行上一批克隆（当前克隆中 {} 台），完成后将立即接棒下一批满额并发克隆",
                        tpl.name, cur_cloning
                    ));
                    continue;
                }

                while shortfall > 0 {
                    let used_total = *cloned_count_by_tpl.get(&tpl.id).unwrap_or(&0)
                        + *total_active_by_tpl.get(&tpl.id).unwrap_or(&0);
                    let max_vms = tpl.max_cloned_vms.max(1) as usize;
                    if used_total >= max_vms {
                        blocked_reasons.push(format!(
                            "模板「{}」已达最大克隆数上限 ({} 台)",
                            tpl.name, max_vms
                        ));
                        break;
                    }
                    let max_conc = tpl.max_concurrent_cloning.max(1) as usize;
                    if *cloning_by_tpl.get(&tpl.id).unwrap_or(&0) >= max_conc {
                        blocked_reasons.push(format!(
                            "模板「{}」已达最大并发克隆限制 ({} 台)",
                            tpl.name, max_conc
                        ));
                        break;
                    }
                    if cpu_overheated {
                        blocked_reasons.push("集群物理 CPU 使用率触及熔断线，暂缓自动克隆".into());
                        break;
                    }

                    let req_vcpu = tpl.default_vcpu.max(1);
                    let req_mem = tpl.default_memory_mb.max(512);
                    if rem_slots <= 0 || rem_vcpu < req_vcpu || rem_mem < req_mem {
                        blocked_reasons.push(format!(
                            "算力不足无法自动克隆「{}」（需 {}C/{}MB，当前剩余可配 {}C/{}MB）",
                            tpl.name,
                            req_vcpu,
                            req_mem,
                            rem_vcpu.max(0),
                            rem_mem.max(0)
                        ));
                        break;
                    }

                    let prefix = if !tpl.name_prefix.trim().is_empty() {
                        tpl.name_prefix.as_str()
                    } else {
                        tpl.os_type.as_str()
                    };
                    let vm_name = next_clone_vm_names(prefix, 1, &existing_names)
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| format!("auto-{}", &Uuid::new_v4().simple().to_string()[..6]));
                    existing_names.insert(vm_name.clone());

                    let clone_type = if tpl.clone_type.is_empty() {
                        domain::HCI_CLONE_TYPE_LINK.to_string()
                    } else {
                        tpl.clone_type.clone()
                    };
                    let clone_reason = if has_pre_clone_script && !task.template_pre_clone_done {
                        format!(
                            "为任务「{}」({}) 自动按模板「{}」克隆扩容 ({}C/{}MB，克隆前执行模板机命令)",
                            task.name, tpl.os_type, tpl.name, req_vcpu, req_mem
                        )
                    } else {
                        format!(
                            "为任务「{}」({}) 自动按模板「{}」克隆扩容 ({}C/{}MB)",
                            task.name, tpl.os_type, tpl.name, req_vcpu, req_mem
                        )
                    };
                    // 配置了「模板机执行」时，必须基于模板机最新磁盘状态克隆，不能回退到旧快照
                    let effective_snapshot_id = if has_pre_clone_script {
                        String::new()
                    } else {
                        tpl.source_snapshot_id.clone()
                    };
                    let mut op_id = String::new();
                    if !dry_run {
                        op_id = Uuid::new_v4().to_string();
                        let mut proj_ids = tpl.project_ids.clone();
                        if !task.project_id.is_empty() && !proj_ids.contains(&task.project_id) {
                            proj_ids.push(task.project_id.clone());
                        }
                        let op = domain::HCICloneOperation {
                            id: op_id.clone(),
                            cluster_id: cluster.id.clone(),
                            template_id: tpl.id.clone(),
                            action: "clone".into(),
                            status: "pending".into(),
                            trigger_source: "auto_demand".into(),
                            trigger_task_id: task.id.clone(),
                            source_vm_id: tpl.source_vm_id.clone(),
                            source_snapshot_id: effective_snapshot_id.clone(),
                            clone_type: clone_type.clone(),
                            target_vm_name: vm_name.clone(),
                            target_vcpu: req_vcpu,
                            target_memory_mb: req_mem,
                            target_project_ids: proj_ids,
                            target_power_policy: if tpl.default_power_policy.is_empty() {
                                domain::HCI_POLICY_ELASTIC.into()
                            } else {
                                tpl.default_power_policy.clone()
                            },
                            reason: clone_reason.clone(),
                            ..Default::default()
                        };
                        if self.repo.create_hci_clone_operation(op).await.is_ok() {
                            let task_batch_key = if has_pre_clone_script {
                                task.id.clone()
                            } else {
                                String::new()
                            };
                            let batch_key = (
                                tpl.id.clone(),
                                tpl.source_vm_id.clone(),
                                effective_snapshot_id,
                                clone_type.clone(),
                                task_batch_key,
                            );
                            auto_batches_by_key
                                .entry(batch_key)
                                .or_default()
                                .push(op_id.clone());
                        }
                    }

                    *total_active_by_tpl.entry(tpl.id.clone()).or_insert(0) += 1;
                    *cloning_by_tpl.entry(tpl.id.clone()).or_insert(0) += 1;
                    rem_phys_vcpu = (rem_phys_vcpu - req_vcpu).max(0);
                    rem_phys_mem = (rem_phys_mem - req_mem).max(0);
                    rem_budget_vcpu = (rem_budget_vcpu - req_vcpu).max(0);
                    rem_budget_mem = (rem_budget_mem - req_mem).max(0);
                    rem_vcpu = rem_phys_vcpu.min(rem_budget_vcpu);
                    rem_mem = rem_phys_mem.min(rem_budget_mem);
                    rem_slots -= 1;
                    shortfall -= 1;
                    planned_clones.push(ReconcileClonePlanItem {
                        operation_id: op_id,
                        template_id: tpl.id.clone(),
                        template_name: tpl.name.clone(),
                        os_type: tpl.os_type.clone(),
                        target_vm_name: vm_name,
                        vcpu: req_vcpu,
                        memory_mb: req_mem,
                        clone_type,
                        for_task_id: task.id.clone(),
                        reason: clone_reason,
                    });
                }
                if planned_clones.len() > before_planned && !tpl.source_vm_id.is_empty() {
                    planned_tpl_by_source
                        .entry(tpl.source_vm_id.clone())
                        .or_insert_with(|| tpl.id.clone());
                }
                // 若任务尚未完成「模板机执行」，首轮仅围绕首个命中的模板规划串行执行与克隆，
                // 避免同时向多台不同源模板机并发建单。
                if has_pre_clone_script
                    && !task.template_pre_clone_done
                    && planned_clones.len() > before_planned
                {
                    break;
                }
            }
        }

        if !dry_run {
            for (_, batch_ids) in auto_batches_by_key {
                self.spawn_clone_batches(cluster.id.clone(), batch_ids);
            }
        }

        Ok((
            planned_clones,
            blocked_reasons,
            rem_vcpu,
            rem_mem,
            rem_slots,
        ))
    }

    /// 第二阶段回收：对配置为 `delete_after_idle` 的模板，将已关机超期的动态克隆机安全销毁回收。
    pub async fn plan_cloned_machine_reclaims(
        self: &Arc<Self>,
        cluster: &domain::HCICluster,
        cluster_machines: &[domain::Machine],
        busy_machines: &HashSet<String>,
        active_power_codes: &HashSet<String>,
        dry_run: bool,
    ) -> Result<Vec<ReconcileReclaimPlanItem>> {
        let all_templates = self
            .repo
            .list_hci_vm_templates(&cluster.id)
            .await
            .unwrap_or_default();
        let all_source_vm_ids: HashSet<String> = all_templates
            .iter()
            .map(|t| t.source_vm_id.clone())
            .filter(|id| !id.is_empty())
            .collect();
        let reclaim_tpls: HashMap<String, domain::HCIVmTemplate> = all_templates
            .into_iter()
            .filter(|t| t.reclaim_mode == domain::HCI_RECLAIM_DELETE_AFTER_IDLE)
            .map(|t| (t.id.clone(), t))
            .collect();
        if reclaim_tpls.is_empty() {
            return Ok(Vec::new());
        }

        let active_del_codes: HashSet<String> = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|op| op.cluster_id == cluster.id && op.action == "delete")
            .map(|op| op.claimed_machine_code)
            .collect();

        let now = Utc::now();
        let mut planned = Vec::new();
        for m in cluster_machines {
            if !m.hci_is_cloned || m.hci_template_id.is_empty() {
                continue;
            }
            // AI 排障专用克隆机或当前正被 AI 会话占用的机器，统一由 AI 排障回收看门狗管理
            if m.hci_clone_purpose == HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
                || !m.ai_diag_session_id.trim().is_empty()
            {
                continue;
            }
            let Some(tpl) = reclaim_tpls.get(&m.hci_template_id) else {
                continue;
            };
            if all_source_vm_ids.contains(&m.hci_vm_id) {
                continue;
            }
            if m.hci_power_state != domain::HCI_POWER_STOPPED {
                continue;
            }
            if busy_machines.contains(&m.machine_code)
                || active_power_codes.contains(&m.machine_code)
                || active_del_codes.contains(&m.machine_code)
                || !m.current_task_id.is_empty()
                || !m.current_execution_id.is_empty()
            {
                continue;
            }
            if m.hci_console_active_until.map(|u| u > now).unwrap_or(false) {
                continue;
            }
            let Some(stopped_since) = m.hci_stopped_since else {
                continue;
            };
            let threshold = ChronoDuration::hours(tpl.reclaim_idle_hours.max(1) as i64);
            if now - stopped_since < threshold {
                continue;
            }

            let stopped_hours =
                (((now - stopped_since).num_seconds() as f64 / 3600.0) * 10.0).round() / 10.0;
            let reason = format!(
                "动态克隆机 {} 已关机闲置 {:.1} 小时（超过模板「{}」回收阈值 {} 小时），自动销毁回收",
                m.display_name(),
                stopped_hours,
                tpl.name,
                tpl.reclaim_idle_hours.max(1)
            );
            let mut op_id = String::new();
            if !dry_run {
                if let Ok(op) = self
                    .request_destroy_cloned_machine(
                        &m.machine_code,
                        tpl.reclaim_force_delete,
                        &reason,
                        "",
                        "auto_reclaim",
                    )
                    .await
                {
                    op_id = op.id;
                }
            }
            planned.push(ReconcileReclaimPlanItem {
                operation_id: op_id,
                machine_code: m.machine_code.clone(),
                machine_name: m.display_name().to_string(),
                vm_id: m.hci_vm_id.clone(),
                template_id: tpl.id.clone(),
                template_name: tpl.name.clone(),
                stopped_hours,
                force_delete: tpl.reclaim_force_delete,
                reason,
            });
        }

        Ok(planned)
    }

    /// 强制销毁已超过 `hci_auto_destroy_at` 时限的 AI 排障克隆机与超时未认领的孤儿排障克隆 VM，
    /// 防止 AI 忘记释放造成超融合资源泄漏。返回本次发起销毁的目标数量。
    pub async fn reap_expired_ai_diagnostic_clones(self: &Arc<Self>) -> usize {
        let now = Utc::now();
        let mut targets: Vec<BatchDestroyTarget> = Vec::new();
        let mut seen_vms: HashSet<(String, String)> = HashSet::new();

        let mut source_vm_ids: HashSet<(String, String)> = HashSet::new();
        if let Ok(clusters) = self.repo.list_hci_clusters().await {
            for c in clusters {
                if let Ok(tpls) = self.repo.list_hci_vm_templates(&c.id).await {
                    for t in tpls {
                        if !t.source_vm_id.is_empty() {
                            source_vm_ids.insert((t.cluster_id, t.source_vm_id));
                        }
                    }
                }
            }
        }

        let active_alloc_machines: HashSet<String> = self
            .repo
            .list_active_allocations()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|a| a.machine_code)
            .collect();

        let active_ops = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default();
        let active_del_codes: HashSet<String> = active_ops
            .iter()
            .filter(|op| op.action == "delete")
            .map(|op| op.claimed_machine_code.clone())
            .collect();

        // 1) 扫描已释放占用且到达销毁时间的克隆机（以及被 AI 会话遗忘超 8 小时的 AI 排障克隆机极端兜底）
        let machines = self.repo.list_machines().await.unwrap_or_default();
        for m in machines {
            if !m.hci_is_cloned || !m.is_hci_managed() {
                continue;
            }
            let occupied = !m.ai_diag_session_id.trim().is_empty();
            let expired = if !occupied {
                // 正常路径：AI 已释放占用，且销毁倒计时（从释放占用时刻起算）已到期且无其他 AI 会话接手占用
                m.hci_auto_destroy_at.is_some_and(|exp| exp <= now)
            } else {
                // 极端兜底：仅针对 AI 克隆机且同一会话异常占用超过 8 小时仍未释放，防永久泄漏
                m.hci_clone_purpose == HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
                    && m.ai_diag_acquired_at.is_some_and(|acq| {
                        now - acq >= ChronoDuration::hours(AI_DIAGNOSTIC_MAX_OCCUPIED_SAFETY_HOURS)
                    })
            };
            if !expired {
                continue;
            }
            if m.execution_status == "deleting"
                || active_del_codes.contains(&m.machine_code)
                || active_alloc_machines.contains(&m.machine_code)
                || !m.current_task_id.is_empty()
                || !m.current_execution_id.is_empty()
            {
                continue;
            }
            if source_vm_ids.contains(&(m.hci_cluster_id.clone(), m.hci_vm_id.clone())) {
                continue;
            }
            if seen_vms.insert((m.hci_cluster_id.clone(), m.hci_vm_id.clone())) {
                self.mark_machine_deleting(&m).await;
                let (_, macs) = domain::normalize_mac_list(&m.mac_address, &m.mac_addresses);
                let vm_name = m.display_name().to_string();
                targets.push(BatchDestroyTarget {
                    cluster_id: m.hci_cluster_id,
                    vm_id: m.hci_vm_id,
                    vm_name,
                    template_id: m.hci_template_id,
                    machine_code: m.machine_code,
                    mac_addresses: macs,
                    vcpu: m.hci_vcpu,
                    memory_mb: m.hci_memory_mb,
                    trigger_task_id: String::new(),
                });
            }
        }

        // 2) 扫描已过期但尚未认领入池的 AI 排障克隆操作（防止开机失败/Agent 未上线形成孤儿 VM）
        for mut op in active_ops {
            if op.action != "clone" || op.trigger_source != HCI_CLONE_PURPOSE_AI_DIAGNOSTIC {
                continue;
            }
            let Some(exp) = op.auto_destroy_at else {
                continue;
            };
            if exp > now {
                continue;
            }
            op.status = "cancelled".into();
            op.completed_at = Some(now);
            op.error_message = "AI 排障克隆机已到达最大使用期限，自动取消并回收虚拟机".into();
            let _ = self.repo.update_hci_clone_operation(op.clone()).await;

            if !op.new_vm_id.is_empty()
                && !source_vm_ids.contains(&(op.cluster_id.clone(), op.new_vm_id.clone()))
                && seen_vms.insert((op.cluster_id.clone(), op.new_vm_id.clone()))
            {
                targets.push(BatchDestroyTarget {
                    cluster_id: op.cluster_id,
                    vm_id: op.new_vm_id,
                    vm_name: op.target_vm_name,
                    template_id: op.template_id,
                    machine_code: op.claimed_machine_code,
                    mac_addresses: op.new_mac_addresses,
                    vcpu: op.target_vcpu,
                    memory_mb: op.target_memory_mb,
                    trigger_task_id: op.trigger_task_id,
                });
            }
        }

        let count = targets.len();
        if count > 0 {
            info!(
                count,
                "检测到已超过使用期限的 AI 排障克隆机，开始自动强制销毁释放资源"
            );
            let _ = self
                .destroy_targets_batch(
                    targets,
                    true,
                    "AI 排障克隆机超过最大使用期限，自动强制销毁释放超融合资源",
                    "system",
                    "ai_ttl_expired",
                )
                .await;
        }
        count
    }
}

fn format_agent_base_url(host: &str, port: i32) -> String {
    let h = host.trim();
    if h.contains(':') && !h.starts_with('[') {
        format!("http://[{h}]:{port}")
    } else {
        format!("http://{h}:{port}")
    }
}

fn truncate_tail_chars(s: &str, max_chars: usize) -> String {
    let total = s.chars().count();
    if total <= max_chars {
        return s.to_string();
    }
    let skip = total - max_chars;
    let tail: String = s.chars().skip(skip).collect();
    format!("...[已截断前部输出]...\n{tail}")
}

fn find_source_vm_machine(
    machines: &[domain::Machine],
    cluster_id: &str,
    source_vm_id: &str,
    src_vm: &crate::hci::VMInfo,
) -> Option<domain::Machine> {
    if let Some(m) = machines
        .iter()
        .find(|m| m.hci_cluster_id == cluster_id && m.hci_vm_id == source_vm_id)
    {
        return Some(m.clone());
    }
    let (_, vm_macs) = domain::normalize_mac_list("", &src_vm.mac_addresses);
    if !vm_macs.is_empty() {
        if let Some(m) = machines.iter().find(|m| {
            (m.hci_vm_id.is_empty() || m.hci_vm_id == source_vm_id) && {
                let (_, m_macs) = domain::normalize_mac_list(&m.mac_address, &m.mac_addresses);
                !m_macs.is_empty() && domain::has_mac_intersection(&vm_macs, &m_macs)
            }
        }) {
            return Some(m.clone());
        }
    }
    if !src_vm.ip_addresses.is_empty() {
        if let Some(m) = machines.iter().find(|m| {
            (m.hci_vm_id.is_empty() || m.hci_vm_id == source_vm_id)
                && !m.advertise_host.trim().is_empty()
                && src_vm
                    .ip_addresses
                    .iter()
                    .any(|ip| ip.trim().eq_ignore_ascii_case(m.advertise_host.trim()))
        }) {
            return Some(m.clone());
        }
    }
    None
}

async fn poll_provider_task(
    provider: &dyn Provider,
    task_id: &str,
    timeout: Duration,
) -> Result<Option<ProviderTaskStatus>, ProviderError> {
    if task_id.trim().is_empty() {
        return Ok(None);
    }
    let deadline = Instant::now() + timeout.max(Duration::from_secs(5));
    loop {
        let Some(status) = provider.get_task(task_id).await? else {
            return Ok(None);
        };
        if status.status == "succeeded" {
            return Ok(Some(status));
        }
        if status.status == "failed" {
            let err_msg = if status.message.is_empty() {
                format!("超融合异步任务失败: {task_id}")
            } else {
                status.message
            };
            if is_hci_busy_retryable_message(&err_msg) {
                return Err(ProviderError::new(ErrorKind::Transient, err_msg));
            }
            return Err(ProviderError::new(ErrorKind::Permanent, err_msg));
        }
        if Instant::now() >= deadline {
            return Err(ProviderError::new(
                ErrorKind::Permanent,
                format!("等待超融合异步任务超时 ({}s): {task_id}", timeout.as_secs()),
            ));
        }
        tokio::time::sleep(CLONE_TASK_POLL_INTERVAL).await;
    }
}

async fn wait_vm_stopped(
    provider: &dyn Provider,
    vm_id: &str,
    timeout: Duration,
) -> Result<bool, ProviderError> {
    let deadline = Instant::now() + timeout.max(Duration::from_millis(50));
    loop {
        let cur = provider.get_vm(vm_id).await?;
        if normalize_power_state(&cur.power_state) == domain::HCI_POWER_STOPPED {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep(SOURCE_VM_SHUTDOWN_POLL_INTERVAL).await;
    }
}

/// 批量等待一组 VM 进入停机态（或已不存在）；超过 20s 仍未停机的个体补发一次单机强断电兜底。
async fn wait_vms_stopped_batch(
    provider: &dyn Provider,
    vm_ids: &[String],
    timeout: Duration,
    request_id: &str,
) {
    if vm_ids.is_empty() {
        return;
    }
    let started = Instant::now();
    let deadline = started + timeout.max(Duration::from_secs(5));
    let mut remaining: HashSet<String> = vm_ids.iter().cloned().collect();
    let mut retried_single = false;

    loop {
        if remaining.is_empty() {
            return;
        }
        let query_ids: Vec<String> = remaining.iter().cloned().collect();
        if let Ok(live) = provider.batch_get_vms(&query_ids).await {
            remaining.retain(|vid| match live.get(vid) {
                None => false, // 已不存在视为无需再等关机
                Some(vm) => normalize_power_state(&vm.power_state) != domain::HCI_POWER_STOPPED,
            });
        }
        if remaining.is_empty() || Instant::now() >= deadline {
            return;
        }
        if !retried_single && started.elapsed() >= Duration::from_secs(20) {
            retried_single = true;
            let stragglers: Vec<String> = remaining.iter().cloned().collect();
            for (idx, vid) in stragglers.into_iter().enumerate() {
                let _ = provider
                    .power_off(
                        &vid,
                        &format!("{request_id}:straggler:{idx}"),
                        "批量销毁等待关机超时，单机补发强断电",
                    )
                    .await;
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// 带短暂忙碌重试的 VM 删除（处理断电后超融合网关瞬间返回 423/正在关机锁冲突的窗口期）。
async fn delete_vm_with_busy_retry(
    provider: &dyn Provider,
    vm_id: &str,
    force: bool,
    request_id: &str,
) -> Result<crate::hci::DeleteVMResult, ProviderError> {
    let mut last_err: Option<ProviderError> = None;
    for attempt in 0..4u32 {
        let req = if attempt == 0 {
            request_id.to_string()
        } else {
            format!("{request_id}:dr{attempt}")
        };
        match provider.delete_vm(vm_id, force, &req).await {
            Ok(res) => return Ok(res),
            Err(err) if err.is_not_found() => {
                return Ok(crate::hci::DeleteVMResult {
                    accepted: true,
                    already_deleted: true,
                    provider_task_id: String::new(),
                    message: "虚拟机已不存在".into(),
                });
            }
            Err(err) if (err.is_transient() || is_hci_busy_retryable_error(&err)) && attempt < 3 => {
                last_err = Some(err);
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            Err(err) => return Err(err),
        }
    }
    Err(last_err.unwrap_or_else(|| {
        ProviderError::new(ErrorKind::Transient, format!("删除虚拟机 {vm_id} 重试失败"))
    }))
}

fn sanitize_name_prefix(prefix: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in prefix.trim().chars() {
        let ok = ch.is_ascii_alphanumeric()
            || matches!(ch, '.' | '_' | '-')
            || ('\u{4e00}'..='\u{9fff}').contains(&ch);
        if ok {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    let base = if trimmed.is_empty() { "auto-vm" } else { trimmed };
    base.chars().take(48).collect()
}

fn next_clone_vm_names(prefix: &str, count: usize, existing: &HashSet<String>) -> Vec<String> {
    let safe = sanitize_name_prefix(prefix);
    let mut lower_existing: HashSet<String> = existing
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let mut names = Vec::with_capacity(count);
    let mut seq = 1usize;
    while names.len() < count {
        let cand = if seq <= 9999 {
            format!("{safe}-{seq:03}")
        } else {
            format!("{safe}-{}", &Uuid::new_v4().simple().to_string()[..6])
        };
        if lower_existing.insert(cand.to_ascii_lowercase()) {
            names.push(cand);
        }
        seq += 1;
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hci::{ClusterConfig, ConfigLoader};
    use crate::store::memory::MemoryStore;

    fn make_clone_service(repo: Arc<dyn Store>) -> Arc<CloneService> {
        let loader: ConfigLoader = Arc::new(|c| {
            Ok(ClusterConfig {
                cluster: c.clone(),
                plain_auth_secret: String::new(),
                extra_headers: BTreeMap::new(),
            })
        });
        Arc::new(CloneService::new(repo, loader, None))
    }

    #[tokio::test]
    async fn late_claim_repairs_timed_out_failed_clone_and_autobind_hijack_and_backfills_mac() {
        let repo_mem = Arc::new(MemoryStore::new());
        let repo: Arc<dyn Store> = repo_mem.clone();
        let svc = make_clone_service(Arc::clone(&repo));
        let now = Utc::now();

        let cluster = repo
            .create_hci_cluster(domain::HCICluster {
                id: "cluster-1".into(),
                name: "测试超融合".into(),
                provider_type: "mock".into(),
                enabled: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let tpl = repo
            .create_hci_vm_template(domain::HCIVmTemplate {
                id: "tpl-1".into(),
                cluster_id: cluster.id.clone(),
                name: "Win10模板".into(),
                source_vm_id: "vm-src".into(),
                source_vm_name: "WIN-TPL-SRC".into(),
                name_prefix: "win10-auto".into(),
                os_type: "windows".into(),
                project_ids: vec!["proj-1".into()],
                enabled: true,
                ..Default::default()
            })
            .await
            .unwrap();

        // 1) 认领超时已置 failed 的手动克隆单，机器晚到注册后仍能自动改名 + 打上 hci_is_cloned 标签
        let op_late = repo
            .create_hci_clone_operation(domain::HCICloneOperation {
                id: "op-late".into(),
                cluster_id: cluster.id.clone(),
                template_id: tpl.id.clone(),
                action: "clone".into(),
                status: "failed".into(),
                trigger_source: "manual".into(),
                source_vm_id: "vm-src".into(),
                target_vm_name: "win10-auto-001".into(),
                target_vcpu: 4,
                target_memory_mb: 8192,
                new_vm_id: "vm-clone-1".into(),
                new_mac_addresses: vec!["aa:bb:cc:00:00:01".into()],
                error_message: "开机超时未认领".into(),
                created_at: now - ChronoDuration::minutes(20),
                ..Default::default()
            })
            .await
            .unwrap();
        repo.upsert_machine(domain::Machine {
            machine_code: "m-late".into(),
            name: "WIN-TPL-SRC".into(),
            hostname: "WIN-TPL-SRC".into(),
            mac_address: "aa:bb:cc:00:00:01".into(),
            mac_addresses: vec!["aa:bb:cc:00:00:01".into()],
            agent_status: "online".into(),
            execution_status: "idle".into(),
            ..Default::default()
        })
        .await
        .unwrap();

        assert!(svc.claim_cloned_machine("m-late").await.unwrap());
        let m_late = repo.get_machine("m-late").await.unwrap();
        assert_eq!(m_late.name, "win10-auto-001");
        assert!(m_late.hci_is_cloned);
        assert!(m_late.hci_name_locked);
        assert_eq!(m_late.hci_vm_id, "vm-clone-1");
        assert_eq!(m_late.hci_template_id, tpl.id);
        let op_late_after = repo.get_hci_clone_operation(&op_late.id).await.unwrap();
        assert_eq!(op_late_after.status, "succeeded");
        assert_eq!(op_late_after.claimed_machine_code, "m-late");

        // 2) 已被通用 auto_bind 抢绑（有 hci_vm_id 但未改名且 hci_is_cloned=false）的克隆机自动修复，且绝不误伤源模板机
        repo.create_hci_clone_operation(domain::HCICloneOperation {
            id: "op-hijack".into(),
            cluster_id: cluster.id.clone(),
            template_id: tpl.id.clone(),
            action: "clone".into(),
            status: "failed".into(),
            trigger_source: "manual".into(),
            source_vm_id: "vm-src".into(),
            target_vm_name: "win10-auto-002".into(),
            target_vcpu: 4,
            target_memory_mb: 8192,
            new_vm_id: "vm-clone-2".into(),
            new_mac_addresses: vec!["aa:bb:cc:00:00:02".into()],
            created_at: now - ChronoDuration::minutes(15),
            ..Default::default()
        })
        .await
        .unwrap();
        repo.upsert_machine(domain::Machine {
            machine_code: "m-hijacked".into(),
            name: "WIN-TPL-SRC".into(),
            hostname: "WIN-TPL-SRC".into(),
            hci_cluster_id: cluster.id.clone(),
            hci_vm_id: "vm-clone-2".into(),
            hci_vm_name: "win10-auto-002".into(),
            hci_is_cloned: false,
            agent_status: "online".into(),
            execution_status: "idle".into(),
            ..Default::default()
        })
        .await
        .unwrap();
        repo.upsert_machine(domain::Machine {
            machine_code: "m-source-tpl".into(),
            name: "WIN-TPL-SRC".into(),
            hostname: "WIN-TPL-SRC".into(),
            hci_cluster_id: cluster.id.clone(),
            hci_vm_id: "vm-src".into(),
            hci_vm_name: "WIN-TPL-SRC".into(),
            hci_is_cloned: false,
            agent_status: "offline".into(),
            execution_status: "unknown".into(),
            ..Default::default()
        })
        .await
        .unwrap();

        // 3) 关机态 MAC 采空（new_mac_addresses=[]）的克隆单，在集群同步时由实时 VM 列表补采 MAC 并立即完成认领
        repo.create_hci_clone_operation(domain::HCICloneOperation {
            id: "op-empty-mac".into(),
            cluster_id: cluster.id.clone(),
            template_id: tpl.id.clone(),
            action: "clone".into(),
            status: "waiting_claim".into(),
            trigger_source: "manual".into(),
            source_vm_id: "vm-src".into(),
            target_vm_name: "win10-auto-003".into(),
            target_vcpu: 4,
            target_memory_mb: 8192,
            new_vm_id: "vm-clone-3".into(),
            new_mac_addresses: vec![],
            created_at: now - ChronoDuration::minutes(5),
            ..Default::default()
        })
        .await
        .unwrap();
        repo.upsert_machine(domain::Machine {
            machine_code: "m-backfill-mac".into(),
            name: "WIN-TPL-SRC".into(),
            hostname: "WIN-TPL-SRC".into(),
            mac_address: "aa:bb:cc:00:00:03".into(),
            mac_addresses: vec!["aa:bb:cc:00:00:03".into()],
            agent_status: "online".into(),
            execution_status: "idle".into(),
            ..Default::default()
        })
        .await
        .unwrap();

        let live_vms = vec![
            VMInfo {
                vm_id: "vm-clone-2".into(),
                name: "win10-auto-002".into(),
                mac_addresses: vec!["aa:bb:cc:00:00:02".into()],
                power_state: domain::HCI_POWER_RUNNING.into(),
                ..Default::default()
            },
            VMInfo {
                vm_id: "vm-clone-3".into(),
                name: "win10-auto-003".into(),
                mac_addresses: vec!["aa:bb:cc:00:00:03".into()],
                power_state: domain::HCI_POWER_RUNNING.into(),
                ..Default::default()
            },
        ];
        let reconciled = svc
            .reconcile_clone_ops_with_vms(&cluster.id, &live_vms)
            .await;
        assert_eq!(reconciled, 2);

        let m_hijacked = repo.get_machine("m-hijacked").await.unwrap();
        assert_eq!(m_hijacked.name, "win10-auto-002");
        assert!(m_hijacked.hci_is_cloned);
        assert_eq!(m_hijacked.hci_template_id, tpl.id);

        let m_backfill = repo.get_machine("m-backfill-mac").await.unwrap();
        assert_eq!(m_backfill.name, "win10-auto-003");
        assert!(m_backfill.hci_is_cloned);
        assert_eq!(m_backfill.hci_vm_id, "vm-clone-3");

        // 源模板机不受影响
        let m_src = repo.get_machine("m-source-tpl").await.unwrap();
        assert_eq!(m_src.name, "WIN-TPL-SRC");
        assert!(!m_src.hci_is_cloned);

        // 4) 已取消的克隆单残留开机机器：空闲态拒绝入池并立即清理幽灵记录
        repo.create_hci_clone_operation(domain::HCICloneOperation {
            id: "op-cancelled".into(),
            cluster_id: cluster.id.clone(),
            template_id: tpl.id.clone(),
            action: "clone".into(),
            status: "cancelled".into(),
            trigger_source: "auto_demand".into(),
            trigger_task_id: "stopped-task-1".into(),
            source_vm_id: "vm-src".into(),
            target_vm_name: "win10-auto-004".into(),
            new_vm_id: "vm-clone-4".into(),
            new_mac_addresses: vec!["aa:bb:cc:00:00:04".into()],
            created_at: now - ChronoDuration::minutes(10),
            ..Default::default()
        })
        .await
        .unwrap();
        repo.upsert_machine(domain::Machine {
            machine_code: "m-ghost".into(),
            name: "WIN-TPL-SRC".into(),
            hostname: "WIN-TPL-SRC".into(),
            mac_address: "aa:bb:cc:00:00:04".into(),
            mac_addresses: vec!["aa:bb:cc:00:00:04".into()],
            agent_status: "online".into(),
            execution_status: "idle".into(),
            ..Default::default()
        })
        .await
        .unwrap();

        assert!(svc.claim_cloned_machine("m-ghost").await.unwrap());
        assert!(repo.get_machine("m-ghost").await.is_err());
    }
}
