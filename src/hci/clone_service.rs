use anyhow::{anyhow, Result};
use chrono::{Duration as ChronoDuration, Utc};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, RwLock as StdRwLock};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tracing::{info, warn};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::domain;
use crate::hci::{
    build_provider, is_hci_busy_retryable_error, is_hci_busy_retryable_message,
    normalize_power_state, AlertRaiser, CloneVMRequest, ConfigLoader, ErrorKind, Provider,
    ProviderError, ProviderTaskStatus, ResizeVMRequest,
};
use crate::serde_helpers::{deserialize_null_default, is_false, is_zero_i32};
use crate::store::Store;

const MAX_PROVIDER_BATCH_CLONE_COUNT: usize = 20;
const CLONE_TASK_POLL_INTERVAL: Duration = Duration::from_secs(2);
const CLONE_TASK_TIMEOUT: Duration = Duration::from_secs(900);
const SOURCE_VM_SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_secs(2);
const SOURCE_VM_GRACEFUL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(120);
const SOURCE_VM_FORCE_POWER_OFF_TIMEOUT: Duration = Duration::from_secs(60);
const CLONE_BUSY_RETRY_INTERVAL: Duration = Duration::from_secs(3);
const CLONE_BUSY_RETRY_TIMEOUT: Duration = Duration::from_secs(90);
const CLAIM_TIMEOUT_MIN_SECONDS: i64 = 600;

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

/// 超融合动态克隆、关机态改配、MAC 自动认领与双阶段自动回收引擎。
pub struct CloneService {
    repo: Arc<dyn Store>,
    load_config: ConfigLoader,
    alerts: Option<Arc<dyn AlertRaiser>>,
    dispatch_wake: StdRwLock<Option<Arc<Notify>>>,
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
        Self {
            repo,
            load_config,
            alerts,
            dispatch_wake: StdRwLock::new(None),
            source_vm_locks: StdRwLock::new(HashMap::new()),
            capacity_refresh_locks: StdRwLock::new(HashMap::new()),
            capacity_cache: StdRwLock::new(HashMap::new()),
            claim_mu: AsyncMutex::new(()),
        }
    }

    pub fn set_dispatch_wake(&self, wake: Arc<Notify>) {
        *self.dispatch_wake.write().unwrap() = Some(wake);
    }

    fn notify_dispatcher(&self) {
        if let Some(w) = self.dispatch_wake.read().unwrap().as_ref() {
            w.notify_one();
        }
    }

    fn build_provider(&self, cluster: &domain::HCICluster) -> Result<Box<dyn Provider>> {
        let cfg = (self.load_config)(cluster)?;
        build_provider(cfg).map_err(|e| anyhow!("{e}"))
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
        let mut updated = cluster.clone();
        updated.last_capacity_snapshot = Some(live.clone());
        updated.last_synced_at = Some(Utc::now());
        updated.last_error.clear();
        let _ = self.repo.update_hci_cluster(updated).await;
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

        let mut cluster_free_vcpu =
            (avail_vcpu - cluster.min_free_vcpu_reserve.max(0) - in_flight_clone_vcpu).max(0);
        let mut cluster_free_mem =
            (avail_mem - cluster.min_free_memory_mb_reserve.max(0) - in_flight_clone_mem).max(0);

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
                .filter(|m| m.hci_is_cloned && m.hci_template_id == tpl.id)
                .collect();
            let tpl_active_ops = active_ops
                .iter()
                .filter(|op| op.template_id == tpl.id && op.action == "clone")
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
                .filter(|m| m.hci_is_cloned && m.hci_template_id == tpl.id)
                .count();
            let active_ops = self
                .repo
                .list_active_hci_clone_operations()
                .await
                .unwrap_or_default();
            let active_tpl_ops = active_ops
                .iter()
                .filter(|op| op.template_id == tpl.id && op.action == "clone")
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
            let concurrent_free = max_conc.saturating_sub(active_tpl_ops);
            if target_count > concurrent_free {
                return Err(anyhow!(
                    "超出模板最大并发克隆限制（上限 {} 台，当前在途 {} 台，剩余并发槽位 {}）",
                    max_conc,
                    active_tpl_ops,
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
    pub async fn execute_clone_batch(&self, cluster_id: &str, op_ids: &[String]) -> Result<()> {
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

        // 阶段 1：按 (cluster_id, source_vm_id) 加锁，确保源机先关机且同批以 count=N 一次克隆
        {
            let src_lock = self.source_vm_lock(cluster_id, &source_vm_id);
            let _lock_guard = src_lock.lock().await;

            let now = Utc::now();
            let mut phase1_ops = Vec::new();
            for mut op in ops {
                if !op.new_vm_id.is_empty()
                    && matches!(op.status.as_str(), "configuring" | "booting")
                {
                    phase2_items.push((op.id.clone(), op.new_vm_id.clone()));
                    continue;
                }
                op.status = "cloning".into();
                if op.started_at.is_none() {
                    op.started_at = Some(now);
                }
                let _ = self.repo.update_hci_clone_operation(op.clone()).await;
                phase1_ops.push(op);
            }

            if !phase1_ops.is_empty() {
                let mut leader = phase1_ops[0].clone();
                let batch_count = phase1_ops.len();
                let phase1_ids: Vec<String> = phase1_ops.iter().map(|o| o.id.clone()).collect();
                let phase1_id_set: HashSet<String> = phase1_ids.iter().cloned().collect();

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
                if leader.trigger_source == "manual" {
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
                        Ok(live_limits) if live_limits.has_capacity_snapshot => {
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
                        Ok(_) => {}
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
                        let mut unmatched = Vec::new();
                        for (idx, oid) in phase1_ids.iter().enumerate() {
                            if let Some(vid) = vm_ids.get(idx) {
                                if let Ok(mut op) = self.repo.get_hci_clone_operation(oid).await {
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
                    Err(err) => {
                        self.fail_clone_operations(&phase1_ids, &err.to_string())
                            .await;
                        return Err(err);
                    }
                }
            }
        } // 释放源模板机锁，后续批次可立刻开始阶段 1 克隆

        // 阶段 2：全批克隆机并发联网校验、归组、采集 MAC、开机并等待 MAC 自动认领
        if !phase2_items.is_empty() {
            let futs = phase2_items.into_iter().map(|(oid, vid)| {
                let prov = Arc::clone(&provider);
                let gid = target_group_id.clone();
                async move {
                    let r = self
                        .finalize_single_cloned_vm(prov.as_ref(), &oid, &vid, gid.as_deref())
                        .await;
                    (oid, r)
                }
            });
            let results = join_all(futs).await;
            for (oid, res) in results {
                if let Err(err) = res {
                    self.fail_clone_operations(&[oid], &err.to_string()).await;
                }
            }
        }
        Ok(())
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

        if state != domain::HCI_POWER_STOPPING {
            let stop_res = provider
                .shutdown(
                    source_vm_id,
                    &format!("{request_id}:src-stop"),
                    "动态克隆前先将源模板机优雅关机",
                )
                .await?;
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

        let graceful_timeout = Duration::from_secs(
            (cluster.graceful_shutdown_timeout_seconds.max(15) as u64)
                .min(SOURCE_VM_GRACEFUL_SHUTDOWN_TIMEOUT.as_secs()),
        );
        let mut stopped = wait_vm_stopped(provider, source_vm_id, graceful_timeout).await?;

        if !stopped {
            warn!(
                source_vm_id = %source_vm_id,
                "源模板虚拟机优雅关机超时，升级为强制断电后再克隆"
            );
            let _ = provider
                .power_off(
                    source_vm_id,
                    &format!("{request_id}:src-force-off"),
                    "动态克隆前源模板机优雅关机超时，强制断电",
                )
                .await?;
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
        if m.execution_status != "maintenance" {
            m.execution_status = "unknown".into();
        }
        let _ = self.repo.upsert_machine(m).await;
    }

    async fn finalize_single_cloned_vm(
        &self,
        provider: &dyn Provider,
        op_id: &str,
        new_vm_id: &str,
        target_group_id: Option<&str>,
    ) -> Result<()> {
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

        let power_res = provider
            .power_on(new_vm_id, &format!("{op_id}:start"))
            .await
            .map_err(|e| anyhow!("{e}"))?;

        if let Ok(mut op) = self.repo.get_hci_clone_operation(op_id).await {
            if !matches!(op.status.as_str(), "succeeded" | "failed" | "cancelled") {
                if !power_res.provider_task_id.is_empty() {
                    op.provider_task_id = power_res.provider_task_id;
                }
                op.status = "waiting_claim".into();
                op.new_mac_addresses = final_macs.clone();
                let _ = self.repo.update_hci_clone_operation(op).await;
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
        Ok(())
    }

    async fn fail_clone_operations(&self, op_ids: &[String], error: &str) {
        let now = Utc::now();
        let err_msg: String = error.chars().take(4000).collect();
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
                }
            }
        }
    }

    /// 在机器注册或心跳时按 MAC（兼容未升级旧 Agent 的 4 格式 MAC-MD5）自动认领动态克隆机。
    pub async fn claim_cloned_machine(&self, machine_code: &str) -> Result<bool> {
        let _guard = self.claim_mu.lock().await;
        let Ok(mut machine) = self.repo.get_machine(machine_code).await else {
            return Ok(false);
        };
        if machine.is_hci_managed() {
            return Ok(false);
        }

        let active_ops = self.repo.list_active_hci_clone_operations().await?;
        let mut pending_ops: Vec<domain::HCICloneOperation> = active_ops
            .into_iter()
            .filter(|op| {
                op.action == "clone"
                    && matches!(op.status.as_str(), "configuring" | "booting" | "waiting_claim")
                    && op.claimed_machine_code.is_empty()
                    && !op.new_vm_id.is_empty()
                    && !op.new_mac_addresses.is_empty()
            })
            .collect();
        if pending_ops.is_empty() {
            return Ok(false);
        }
        pending_ops.sort_by_key(|op| op.created_at);

        let (_, machine_macs_vec) =
            domain::normalize_mac_list(&machine.mac_address, &machine.mac_addresses);
        let machine_macs: HashSet<String> = machine_macs_vec.into_iter().collect();
        let code_lower = machine.machine_code.trim().to_ascii_lowercase();

        let mut matched_op: Option<domain::HCICloneOperation> = None;
        for op in pending_ops {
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

        // 防御性检查：避免重复认领同一个 vm_id
        let all_machines = self.repo.list_machines().await.unwrap_or_default();
        if all_machines.iter().any(|other| {
            other.machine_code != machine.machine_code
                && other.hci_cluster_id == op.cluster_id
                && other.hci_vm_id == op.new_vm_id
        }) {
            return Ok(false);
        }

        let tpl_os_type = if !op.template_id.is_empty() {
            self.repo
                .get_hci_vm_template(&op.template_id)
                .await
                .ok()
                .map(|t| t.os_type.trim().to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };

        let now = Utc::now();
        machine.hci_cluster_id = op.cluster_id.clone();
        machine.hci_vm_id = op.new_vm_id.clone();
        machine.hci_vm_name = op.target_vm_name.clone();
        machine.name = op.target_vm_name.clone();
        machine.hci_name_locked = true;
        machine.hci_is_cloned = true;
        machine.hci_template_id = op.template_id.clone();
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
        machine.hci_last_boot_at = Some(now);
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
        self.repo.upsert_machine(machine.clone()).await?;

        if !op.target_project_ids.is_empty() {
            let proj_map = self.repo.list_machine_project_map().await.unwrap_or_default();
            let mut merged: Vec<String> = proj_map
                .get(&machine.machine_code)
                .cloned()
                .unwrap_or_default();
            for pid in &op.target_project_ids {
                if !pid.trim().is_empty() && !merged.contains(pid) {
                    merged.push(pid.clone());
                }
            }
            let _ = self
                .repo
                .set_machine_projects(&machine.machine_code, &merged)
                .await;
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
            target_vm_name = %op.target_vm_name,
            vm_id = %op.new_vm_id,
            machine_code = %machine.machine_code,
            "动态克隆机已通过 MAC 自动认领入池"
        );
        if is_online {
            self.notify_dispatcher();
        }
        Ok(true)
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
        if active_allocs.iter().any(|a| a.machine_code == machine.machine_code)
            || !machine.current_task_id.is_empty()
            || !machine.current_execution_id.is_empty()
            || matches!(
                machine.execution_status.as_str(),
                "preparing" | "running" | "stopping"
            )
        {
            return Err(anyhow!("该机器当前有运行中的任务或活跃租约，禁止销毁"));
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
            return Err(anyhow!("该机器当前有进行中的超融合电源操作，请稍候再试"));
        }
        if machine
            .hci_console_active_until
            .map(|u| u > Utc::now())
            .unwrap_or(false)
        {
            return Err(anyhow!("该机器当前正处于远程控制台活跃保护期，禁止销毁"));
        }
        Ok(())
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
            self.ensure_safe_to_destroy_cloned_machine(&machine).await?;

            let active_ops = self
                .repo
                .list_active_hci_clone_operations()
                .await
                .unwrap_or_default();
            if let Some(existing) = active_ops.into_iter().find(|op| {
                op.action == "delete" && op.claimed_machine_code == machine.machine_code
            }) {
                return Ok(existing);
            }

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
                        let _ = provider
                            .power_off(&vm_id, &format!("{op_id}:off"), "销毁动态克隆机前断电")
                            .await
                            .map_err(|e| anyhow!("{e}"))?;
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
                op.status = "failed".into();
                op.completed_at = Some(Utc::now());
                op.error_message = err.to_string().chars().take(4000).collect();
                let _ = self.repo.update_hci_clone_operation(op).await;
                Err(err)
            }
        }
    }

    /// 收敛超时的动态克隆等待认领操作并产生告警（不静默删 VM 以便人工排障）。
    pub async fn converge_in_flight_clones(
        &self,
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

        for mut op in active_ops {
            if op.cluster_id != cluster.id
                || op.action != "clone"
                || op.status != "waiting_claim"
            {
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
        eff_free_vcpu: i32,
        eff_free_mem: i32,
        eff_free_slots: i32,
        cpu_overheated: bool,
        dry_run: bool,
    ) -> Result<(Vec<ReconcileClonePlanItem>, Vec<String>, i32, i32, i32)> {
        let mut planned_clones = Vec::new();
        let mut blocked_reasons = Vec::new();
        if unfulfilled_demands.is_empty() {
            return Ok((
                planned_clones,
                blocked_reasons,
                eff_free_vcpu,
                eff_free_mem,
                eff_free_slots,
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
                eff_free_vcpu,
                eff_free_mem,
                eff_free_slots,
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
            if m.hci_is_cloned && !m.hci_template_id.is_empty() {
                *cloned_count_by_tpl
                    .entry(m.hci_template_id.clone())
                    .or_insert(0) += 1;
            }
        }

        let mut active_by_tpl: HashMap<String, usize> = HashMap::new();
        for op in &active_clone_ops {
            if !op.template_id.is_empty() {
                *active_by_tpl.entry(op.template_id.clone()).or_insert(0) += 1;
            }
        }
        let mut unclaimed_in_flight_by_tpl = active_by_tpl.clone();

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

        let in_flight_vcpu: i32 = active_clone_ops
            .iter()
            .map(|o| if o.target_vcpu > 0 { o.target_vcpu } else { 4 })
            .sum();
        let in_flight_mem: i32 = active_clone_ops
            .iter()
            .map(|o| {
                if o.target_memory_mb > 0 {
                    o.target_memory_mb
                } else {
                    8192
                }
            })
            .sum();
        let mut rem_vcpu = (eff_free_vcpu - in_flight_vcpu).max(0);
        let mut rem_mem = (eff_free_mem - in_flight_mem).max(0);
        let mut rem_slots = (eff_free_slots - active_clone_ops.len() as i32).max(0);

        let mut auto_batches_by_key: HashMap<(String, String, String, String), Vec<String>> =
            HashMap::new();

        for (task, orig_shortfall) in unfulfilled_demands {
            let mut shortfall = *orig_shortfall;
            if shortfall <= 0 {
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
                    let proj_ok =
                        tpl.project_ids.is_empty() || tpl.project_ids.contains(&task.project_id);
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

                while shortfall > 0 {
                    let used_total = *cloned_count_by_tpl.get(&tpl.id).unwrap_or(&0)
                        + *active_by_tpl.get(&tpl.id).unwrap_or(&0);
                    let max_vms = tpl.max_cloned_vms.max(1) as usize;
                    if used_total >= max_vms {
                        blocked_reasons.push(format!(
                            "模板「{}」已达最大克隆数上限 ({} 台)",
                            tpl.name, max_vms
                        ));
                        break;
                    }
                    let max_conc = tpl.max_concurrent_cloning.max(1) as usize;
                    if *active_by_tpl.get(&tpl.id).unwrap_or(&0) >= max_conc {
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
                    let clone_reason = format!(
                        "为任务「{}」({}) 自动按模板「{}」克隆扩容 ({}C/{}MB)",
                        task.name, tpl.os_type, tpl.name, req_vcpu, req_mem
                    );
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
                            source_snapshot_id: tpl.source_snapshot_id.clone(),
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
                            let batch_key = (
                                tpl.id.clone(),
                                tpl.source_vm_id.clone(),
                                tpl.source_snapshot_id.clone(),
                                clone_type.clone(),
                            );
                            auto_batches_by_key
                                .entry(batch_key)
                                .or_default()
                                .push(op_id.clone());
                        }
                    }

                    *active_by_tpl.entry(tpl.id.clone()).or_insert(0) += 1;
                    rem_vcpu -= req_vcpu;
                    rem_mem -= req_mem;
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
