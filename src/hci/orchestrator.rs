use anyhow::{anyhow, Result};
use async_trait::async_trait;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, RwLock as StdRwLock};
use std::time::Duration;
use tokio::sync::{Mutex, Notify};
use tokio_util::sync::CancellationToken;
use tracing::warn;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::domain;
use crate::hci::{
    build_provider, normalize_power_state, option_bool, option_string, CloneService, ClusterConfig,
    Provider, ReconcileClonePlanItem, ReconcileReclaimPlanItem, VMInfo,
};
use crate::serde_helpers::deserialize_null_default;
use crate::store::{MachineHciStatePatch, Store, StoreError};

/// 解耦编排器与告警服务，便于单元测试注入与替换。
#[async_trait]
pub trait AlertRaiser: Send + Sync {
    async fn raise(
        &self,
        level: &str,
        source: &str,
        fingerprint: &str,
        title: &str,
        message: &str,
        payload: BTreeMap<String, Value>,
    ) -> Result<domain::SystemAlert>;
    async fn resolve_by_fingerprint(&self, fingerprint: &str, resolved_by: &str) -> Result<()>;
}

pub type ConfigLoader = Arc<dyn Fn(&domain::HCICluster) -> Result<ClusterConfig> + Send + Sync>;

/// 自动绑定命中的单条映射结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SyncBoundItem {
    pub machine_code: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub machine_name: String,
    pub vm_id: String,
    pub vm_name: String,
    pub match_by: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub matched_mac: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub power_state: String,
}

/// 同步中确认已在超融合侧被删除并安全清理的机器记录。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct DeletedMachineItem {
    pub machine_code: String,
    pub machine_name: String,
    pub vm_id: String,
    pub vm_name: String,
    pub reason: String,
}

/// 集群库存同步与自动绑定的结构化结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SyncResult {
    pub cluster_id: String,
    pub cluster_name: String,
    pub synced_vms: usize,
    pub updated_machines: usize,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub auto_bound: Vec<SyncBoundItem>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub unbound_deleted: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub deleted_machines: Vec<DeletedMachineItem>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub missing_vm_codes: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub mac_mismatches: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<domain::HCICapacitySnapshot>,
    /// 本次同步在超融合实盘确认处于开机状态的 VM ID 集合（仅内部编排使用，避免重复扣减已开机未认领克隆机算力）。
    #[serde(skip)]
    pub running_vm_ids: HashSet<String>,
}

/// 一次编排（或 Dry-Run 预览）计划执行的单台虚拟机动作。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ReconcilePlanItem {
    pub machine_code: String,
    pub machine_name: String,
    pub vm_id: String,
    pub os_type: String,
    pub vcpu: i32,
    pub memory_mb: i32,
    pub action: String,
    pub trigger_source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub trigger_task_id: String,
    pub reason: String,
}

/// 编排演练预览或实际执行后的决策摘要。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ReconcilePreviewResult {
    pub cluster_id: String,
    pub cluster_name: String,
    pub dry_run: bool,
    pub auto_schedule_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<domain::HCICapacitySnapshot>,
    pub effective_free_vcpu: i32,
    pub effective_free_memory_mb: i32,
    pub running_managed_count: i32,
    pub booting_count: i32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub planned_boots: Vec<ReconcilePlanItem>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub planned_evictions: Vec<ReconcilePlanItem>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub planned_idle_shutdowns: Vec<ReconcilePlanItem>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub planned_clones: Vec<ReconcileClonePlanItem>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub planned_reclaims: Vec<ReconcileReclaimPlanItem>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub deleted_machines: Vec<DeletedMachineItem>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub blocked_reasons: Vec<String>,
}

struct TaskDemand {
    task: domain::Task,
    project: domain::Project,
    shortfall: i32,
}

/// 负责超融合集群状态巡检、MAC 强一致同步、电源操作状态机推进、动态克隆与弹性算力编排。
pub struct Orchestrator {
    repo: Arc<dyn Store>,
    load_config: ConfigLoader,
    alerts: Option<Arc<dyn AlertRaiser>>,
    clone_service: Arc<CloneService>,
    interval: Duration,
    wake: Arc<Notify>,
    reconcile_mu: Mutex<()>,
    dispatch_wake: StdRwLock<Option<Arc<Notify>>>,
}

impl Orchestrator {
    pub fn new(
        repo: Arc<dyn Store>,
        load_config: ConfigLoader,
        alerts: Option<Arc<dyn AlertRaiser>>,
        interval: Duration,
    ) -> Self {
        let interval = if interval < Duration::from_secs(2) {
            Duration::from_secs(10)
        } else {
            interval
        };
        let wake = Arc::new(Notify::new());
        let clone_service = Arc::new(CloneService::new(
            Arc::clone(&repo),
            Arc::clone(&load_config),
            alerts.clone(),
        ));
        clone_service.set_hci_wake(Arc::clone(&wake));
        Self {
            repo,
            load_config,
            alerts,
            clone_service,
            interval,
            wake,
            reconcile_mu: Mutex::new(()),
            dispatch_wake: StdRwLock::new(None),
        }
    }

    pub fn clone_service(&self) -> Arc<CloneService> {
        Arc::clone(&self.clone_service)
    }

    pub fn wake_handle(&self) -> Arc<Notify> {
        self.wake.clone()
    }

    pub fn set_dispatch_wake(&self, wake: Arc<Notify>) {
        self.clone_service.set_dispatch_wake(Arc::clone(&wake));
        *self.dispatch_wake.write().unwrap() = Some(wake);
    }

    pub fn notify(&self) {
        self.wake.notify_one();
    }

    pub(crate) fn notify_dispatcher(&self) {
        if let Some(w) = self.dispatch_wake.read().unwrap().as_ref() {
            w.notify_one();
        }
    }

    pub async fn run(&self, cancel: CancellationToken) {
        let mut ticker = tokio::time::interval(self.interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        ticker.tick().await;
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = self.wake.notified() => {
                    self.reconcile_all().await;
                }
                _ = ticker.tick() => {
                    self.reconcile_all().await;
                }
            }
        }
    }

    pub async fn reconcile_all(&self) {
        let _ = self.clone_service.reap_expired_ai_diagnostic_clones().await;
        let Ok(clusters) = self.repo.list_hci_clusters().await else {
            return;
        };
        for c in clusters {
            if !c.enabled {
                continue;
            }
            match self.reconcile_cluster(&c.id, false).await {
                Ok(preview) => {
                    if !preview.blocked_reasons.is_empty()
                        && preview.planned_boots.is_empty()
                        && preview.planned_clones.is_empty()
                    {
                        warn!(
                            cluster_id = %c.id,
                            cluster = %c.name,
                            blocked_reasons = ?preview.blocked_reasons,
                            "超融合集群巡检编排存在阻塞，本轮未能拉起或克隆机器"
                        );
                    }
                }
                Err(err) => {
                    warn!(cluster_id = %c.id, cluster = %c.name, error = %err, "超融合集群巡检编排失败");
                }
            }
        }
    }

    fn build_provider(&self, cluster: &domain::HCICluster) -> Result<Box<dyn Provider>> {
        let cfg = (self.load_config)(cluster)?;
        build_provider(cfg).map_err(|e| anyhow!("{e}"))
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
            let _ = alerts.resolve_by_fingerprint(fp, "system").await;
        }
    }

    /// 写回超融合侧变更采用行锁局部更新，绝不覆写 Agent 实时心跳、用户备注、控制台租期或 AI 排障租约。
    async fn upsert_machine_preserving_agent(
        &self,
        target: domain::Machine,
        force_offline: bool,
    ) -> Result<domain::Machine> {
        let power_policy = target.effective_hci_power_policy().to_string();
        let patch = MachineHciStatePatch {
            hci_cluster_id: Some(target.hci_cluster_id),
            hci_vm_id: Some(target.hci_vm_id),
            hci_vm_name: Some(target.hci_vm_name),
            hci_power_policy: Some(power_policy),
            hci_power_state: Some(target.hci_power_state),
            hci_vcpu: Some(target.hci_vcpu),
            hci_memory_mb: Some(target.hci_memory_mb),
            hci_power_updated_at: Some(target.hci_power_updated_at),
            hci_last_boot_at: Some(target.hci_last_boot_at),
            hci_idle_since: Some(target.hci_idle_since),
            hci_stopped_since: Some(target.hci_stopped_since),
            hci_boot_failures: Some(target.hci_boot_failures),
            hci_backoff_until: Some(target.hci_backoff_until),
            hci_last_error: Some(target.hci_last_error),
            force_offline,
            ..Default::default()
        };
        Ok(self
            .repo
            .update_machine_hci_state(&target.machine_code, patch)
            .await?)
    }

    pub async fn sync_cluster(
        &self,
        cluster_id: &str,
        auto_bind: bool,
        default_policy: Option<&str>,
    ) -> Result<SyncResult> {
        let _guard = self.reconcile_mu.lock().await;
        self.sync_cluster_locked(cluster_id, auto_bind, default_policy)
            .await
    }

    async fn sync_cluster_locked(
        &self,
        cluster_id: &str,
        auto_bind: bool,
        explicit_policy: Option<&str>,
    ) -> Result<SyncResult> {
        let cluster = self.repo.get_hci_cluster(cluster_id).await?;
        let prov = self.build_provider(&cluster)?;

        let now = Utc::now();
        let cap_res = prov.get_capacity().await;
        let vms = match prov.list_vms().await {
            Ok(v) => v,
            Err(err) => {
                let _ = self
                    .repo
                    .update_hci_cluster_sync_state(cluster_id, None, false, None, err.to_string())
                    .await;
                return Err(anyhow!("{err}"));
            }
        };

        let (cap_opt, sync_err) = match &cap_res {
            Ok(snap) => (Some(snap.clone()), String::new()),
            Err(err) => (None, format!("采集集群容量告警: {err}")),
        };
        let _ = self
            .repo
            .update_hci_cluster_sync_state(
                cluster_id,
                cap_opt.clone(),
                cap_opt.is_some(),
                Some(now),
                sync_err,
            )
            .await;

        let running_vm_ids: HashSet<String> = vms
            .iter()
            .filter(|v| normalize_power_state(&v.power_state) == domain::HCI_POWER_RUNNING)
            .map(|v| v.vm_id.clone())
            .collect();

        let mut res = SyncResult {
            cluster_id: cluster.id.clone(),
            cluster_name: cluster.name.clone(),
            synced_vms: vms.len(),
            updated_machines: 0,
            auto_bound: Vec::new(),
            unbound_deleted: Vec::new(),
            deleted_machines: Vec::new(),
            missing_vm_codes: Vec::new(),
            mac_mismatches: Vec::new(),
            capacity: cap_opt,
            running_vm_ids,
        };

        let mut vm_by_id: HashMap<String, VMInfo> = HashMap::with_capacity(vms.len());
        let mut cluster_has_macs = false;
        for vm in &vms {
            if !vm.mac_addresses.is_empty() {
                cluster_has_macs = true;
            }
            vm_by_id.insert(vm.vm_id.clone(), vm.clone());
        }

        let mut machines = self.repo.list_machines().await?;
        let active_allocs = self
            .repo
            .list_active_allocations()
            .await
            .unwrap_or_default();
        let busy_codes: HashSet<String> =
            active_allocs.into_iter().map(|a| a.machine_code).collect();
        let active_power_ops = self
            .repo
            .list_active_hci_power_operations()
            .await
            .unwrap_or_default();
        let mut active_op_by_code: HashMap<String, domain::HCIPowerOperation> = HashMap::new();
        for op in active_power_ops {
            active_op_by_code.insert(op.machine_code.clone(), op);
        }

        let mut bound_vm_ids: HashMap<String, String> = HashMap::new();
        for m in &machines {
            if m.hci_cluster_id == cluster.id && !m.hci_vm_id.is_empty() {
                bound_vm_ids.insert(m.hci_vm_id.clone(), m.machine_code.clone());
            }
        }

        let mut deleted_codes: HashSet<String> = HashSet::new();

        // 1. 刷新已绑定机器电源态、规格、MAC 一致性校验与三态外部删机感知
        for m in &mut machines {
            if m.hci_cluster_id != cluster.id || m.hci_vm_id.is_empty() {
                continue;
            }
            let Some(vm) = vm_by_id.get(&m.hci_vm_id) else {
                // 三态远端核实：仅明确确认已删除/在回收站 (Some(true)) 才清理，移至其他分组 (Some(false)) 或网络异常 (None) 保守保留
                match prov.check_vm_deleted(&m.hci_vm_id).await {
                    Some(true) => {
                        let old_vm_id = m.hci_vm_id.clone();
                        let old_vm_name = m.hci_vm_name.clone();
                        let disp = m.display_name().to_string();
                        let is_busy = busy_codes.contains(&m.machine_code)
                            || !m.current_task_id.is_empty()
                            || !m.current_execution_id.is_empty()
                            || matches!(
                                m.execution_status.as_str(),
                                "preparing" | "running" | "stopping"
                            );
                        if is_busy {
                            let defer_msg =
                                "超融合侧虚拟机已删除，待当前任务或租约结束后自动同步删除";
                            m.hci_power_state = domain::HCI_POWER_UNKNOWN.into();
                            m.hci_last_error = defer_msg.into();
                            m.hci_power_updated_at = Some(now);
                            let _ = self.upsert_machine_preserving_agent(m.clone(), false).await;
                            res.missing_vm_codes.push(m.machine_code.clone());
                            let mut payload = BTreeMap::new();
                            payload.insert("cluster_id".into(), json!(cluster.id));
                            payload.insert("machine_code".into(), json!(m.machine_code));
                            payload.insert("vm_id".into(), json!(old_vm_id));
                            self.raise_alert(
                                domain::ALERT_LEVEL_WARNING,
                                &format!("hci:vm_deleted_deferred:{}", m.machine_code),
                                &format!("超融合虚拟机已被删除，暂缓清理测试机（{disp}）"),
                                &format!(
                                    "集群「{}」中的虚拟机 {} ({}) 已确认删除，但测试机 {} 当前有活跃任务/租约，待结束后将自动同步删除。",
                                    cluster.name, old_vm_name, old_vm_id, m.machine_code
                                ),
                                payload,
                            )
                            .await;
                        } else {
                            // 取消残留活跃电源操作
                            if let Some(mut act_op) = active_op_by_code.remove(&m.machine_code) {
                                act_op.status = "cancelled".into();
                                act_op.error_message =
                                    "超融合侧虚拟机已删除，自动取消电源操作".into();
                                act_op.completed_at = Some(now);
                                let _ = self.repo.update_hci_power_operation(act_op).await;
                            }
                            // 停用引用该源 VM 的动态克隆模板
                            if let Ok(tpls) = self.repo.list_hci_vm_templates(&cluster.id).await {
                                for mut tpl in tpls {
                                    if tpl.source_vm_id == old_vm_id && tpl.enabled {
                                        tpl.enabled = false;
                                        tpl.auto_scale_enabled = false;
                                        let _ = self.repo.update_hci_vm_template(tpl).await;
                                    }
                                }
                            }
                            let _ = self.repo.delete_machine(&m.machine_code).await;
                            bound_vm_ids.remove(&old_vm_id);
                            deleted_codes.insert(m.machine_code.clone());
                            res.unbound_deleted.push(m.machine_code.clone());
                            res.deleted_machines.push(DeletedMachineItem {
                                machine_code: m.machine_code.clone(),
                                machine_name: disp.clone(),
                                vm_id: old_vm_id.clone(),
                                vm_name: old_vm_name.clone(),
                                reason: format!("超融合侧虚拟机 {old_vm_id} 已删除或移入回收站，已自动清理平台机器记录"),
                            });
                            let mut payload = BTreeMap::new();
                            payload.insert("cluster_id".into(), json!(cluster.id));
                            payload.insert("machine_code".into(), json!(m.machine_code));
                            payload.insert("vm_id".into(), json!(old_vm_id));
                            self.raise_alert(
                                domain::ALERT_LEVEL_WARNING,
                                &format!("hci:vm_deleted:{}", m.machine_code),
                                &format!("超融合虚拟机已删除并同步移除测试机（{disp}）"),
                                &format!(
                                    "集群「{}」中的虚拟机 {} ({}) 已确认删除，平台已安全清理闲置测试机 {}。",
                                    cluster.name, old_vm_name, old_vm_id, m.machine_code
                                ),
                                payload,
                            )
                            .await;
                        }
                    }
                    Some(false) | None => {
                        res.missing_vm_codes.push(m.machine_code.clone());
                    }
                }
                continue;
            };

            if !m.mac_addresses.is_empty() && !vm.mac_addresses.is_empty() {
                let fp = format!("hci:mac_mismatch:{}", m.machine_code);
                if !domain::has_mac_intersection(&m.mac_addresses, &vm.mac_addresses) {
                    res.mac_mismatches.push(m.machine_code.clone());
                    let mut payload = BTreeMap::new();
                    payload.insert("cluster_id".into(), json!(cluster.id));
                    payload.insert("machine_code".into(), json!(m.machine_code));
                    payload.insert("vm_id".into(), json!(vm.vm_id));
                    payload.insert("agent_macs".into(), json!(m.mac_addresses));
                    payload.insert("vm_macs".into(), json!(vm.mac_addresses));
                    self.raise_alert(
                        domain::ALERT_LEVEL_WARNING,
                        &fp,
                        &format!("机器 MAC 与超融合 VM 不一致（{}）", m.display_name()),
                        &format!(
                            "机器 {} 上报 MAC {:?} 与集群「{}」VM {} ({}) 的 MAC {:?} 不匹配，请人工核对，平台未自动解绑。",
                            m.machine_code, m.mac_addresses, cluster.name, vm.name, vm.vm_id, vm.mac_addresses
                        ),
                        payload,
                    )
                    .await;
                } else {
                    self.resolve_alert(&fp).await;
                }
            }

            m.hci_vm_name = vm.name.clone();
            if vm.vcpu > 0 {
                m.hci_vcpu = vm.vcpu;
            }
            if vm.memory_mb > 0 {
                m.hci_memory_mb = vm.memory_mb;
            }
            let prev_state = m.hci_power_state.clone();
            let preserve_starting = should_preserve_starting_state(
                m,
                &vm.power_state,
                cluster.boot_timeout_seconds,
                now,
            );
            if !preserve_starting {
                m.hci_power_state = vm.power_state.clone();
            }
            m.hci_power_updated_at = Some(now);

            if vm.power_state == domain::HCI_POWER_STOPPED {
                if m.hci_stopped_since.is_none() || prev_state != domain::HCI_POWER_STOPPED {
                    m.hci_stopped_since = Some(now);
                }
                m.hci_idle_since = None;
                // 超融合已确认关机，立即收敛 Agent 离线状态，避免等心跳超时才标记离线
                if m.agent_status != "offline" {
                    m.agent_status = "offline".into();
                }
                if !matches!(m.execution_status.as_str(), "maintenance" | "deleting") {
                    m.execution_status = "unknown".into();
                }
            } else if vm.power_state == domain::HCI_POWER_RUNNING {
                m.hci_stopped_since = None;
                if m.agent_status == "online"
                    && m.execution_status == "idle"
                    && m.hci_idle_since.is_none()
                {
                    m.hci_idle_since = Some(now);
                }
            }
            let force_offline = vm.power_state == domain::HCI_POWER_STOPPED;
            let _ = self
                .upsert_machine_preserving_agent(m.clone(), force_offline)
                .await;
            res.updated_machines += 1;
        }

        if !deleted_codes.is_empty() {
            machines.retain(|m| !deleted_codes.contains(&m.machine_code));
        }

        // 1.5 在通用自动绑定之前：用超融合实时 VM 列表补采未认领克隆单的缺失/变更 MAC，
        // 并对尚未认领（含超时晚到）或此前被通用 auto_bind 误绑的克隆机执行补认领与改名修复。
        let clone_reconciled = self
            .clone_service
            .reconcile_clone_ops_with_vms(&cluster.id, &vms)
            .await;
        if clone_reconciled > 0 {
            machines = self.repo.list_machines().await?;
            bound_vm_ids.clear();
            for m in &machines {
                if m.hci_cluster_id == cluster.id && !m.hci_vm_id.is_empty() {
                    bound_vm_ids.insert(m.hci_vm_id.clone(), m.machine_code.clone());
                }
            }
        }

        // 2. 自动绑定存量未托管机器（MAC 强一致 + 旧版 Agent 4 格式 MAC-MD5 反推 + 无 MAC 集群回退 IP/主机名）
        let should_auto_bind =
            auto_bind || option_bool(&cluster.provider_options, "auto_bind_enabled", false);
        if should_auto_bind {
            let mut default_policy = explicit_policy
                .map(|p| p.trim().to_ascii_lowercase())
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| {
                    option_string(&cluster.provider_options, "auto_bind_default_policy")
                        .to_ascii_lowercase()
                });
            if !domain::valid_hci_power_policy(&default_policy)
                || default_policy == domain::HCI_POLICY_UNMANAGED
            {
                default_policy = domain::HCI_POLICY_ELASTIC.into();
            }

            // 避让正在动态克隆流水中及近期（24h 内）未认领的 failed/cancelled 克隆 VM/MAC，
            // 彻底杜绝通用 auto_bind 抢绑导致未改名与丢失 hci_is_cloned/template/项目关联
            let (in_flight_clone_vm_ids, in_flight_clone_macs) = self
                .clone_service
                .collect_unclaimed_clone_guards(&cluster.id)
                .await;

            let mut mac_to_vms: HashMap<String, Vec<VMInfo>> = HashMap::new();
            let mut mac_md5_to_vms: HashMap<String, Vec<VMInfo>> = HashMap::new();
            let mut ip_to_vms: HashMap<String, Vec<VMInfo>> = HashMap::new();
            let mut host_to_vms: HashMap<String, Vec<VMInfo>> = HashMap::new();
            for vm in &vms {
                if bound_vm_ids.contains_key(&vm.vm_id)
                    || in_flight_clone_vm_ids.contains(&vm.vm_id)
                    || vm
                        .mac_addresses
                        .iter()
                        .map(|raw| domain::normalize_mac_address(raw))
                        .any(|norm| !norm.is_empty() && in_flight_clone_macs.contains(&norm))
                {
                    continue;
                }
                for raw_mac in &vm.mac_addresses {
                    let norm = domain::normalize_mac_address(raw_mac);
                    if norm.is_empty() {
                        continue;
                    }
                    mac_to_vms.entry(norm.clone()).or_default().push(vm.clone());
                    for digest in domain::mac_machine_code_candidates(&norm) {
                        mac_md5_to_vms.entry(digest).or_default().push(vm.clone());
                    }
                }
                if !cluster_has_macs {
                    for ip in &vm.ip_addresses {
                        let ip_t = ip.trim().to_ascii_lowercase();
                        if !ip_t.is_empty() {
                            ip_to_vms.entry(ip_t).or_default().push(vm.clone());
                        }
                    }
                    for h in [&vm.hostname, &vm.name] {
                        let key = h.trim().to_ascii_lowercase();
                        if !key.is_empty() {
                            host_to_vms.entry(key).or_default().push(vm.clone());
                        }
                    }
                }
            }

            // 统计未绑定机器侧 MAC 唯一性，避免异常重复 MAC 机器抢占同一 VM
            let mut machine_mac_owners: HashMap<String, HashSet<String>> = HashMap::new();
            for m in &machines {
                if m.is_hci_managed() {
                    continue;
                }
                let (_, norm_macs) = domain::normalize_mac_list(&m.mac_address, &m.mac_addresses);
                for mac in norm_macs {
                    machine_mac_owners
                        .entry(mac)
                        .or_default()
                        .insert(m.machine_code.clone());
                }
            }

            for m in &mut machines {
                if m.is_hci_managed() {
                    continue;
                }
                let mut matched_vm: Option<VMInfo> = None;
                let mut match_by = "";
                let mut matched_mac = String::new();

                let (_, machine_macs) =
                    domain::normalize_mac_list(&m.mac_address, &m.mac_addresses);
                if !machine_macs.is_empty() {
                    let mut hits: HashMap<String, (VMInfo, String)> = HashMap::new();
                    let mut ambiguous = false;
                    for mac in &machine_macs {
                        if machine_mac_owners
                            .get(mac)
                            .map(|owners| owners.len() > 1)
                            .unwrap_or(false)
                        {
                            ambiguous = true;
                            break;
                        }
                        if let Some(list) = mac_to_vms.get(mac) {
                            let cands = filter_unbound_vms(list, &bound_vm_ids);
                            if cands.len() > 1 {
                                ambiguous = true;
                                break;
                            }
                            if let Some(vm) = cands.into_iter().next() {
                                hits.insert(vm.vm_id.clone(), (vm, mac.clone()));
                            }
                        }
                    }
                    if !ambiguous && hits.len() == 1 {
                        if let Some((vm, mac)) = hits.into_values().next() {
                            matched_vm = Some(vm);
                            matched_mac = mac;
                            match_by = "mac";
                        }
                    }
                } else {
                    // 未上报明文 MAC 时：使用旧版 MD5 与 pzagent-ng 的 ng-<sha256[:16]> 反推 machine_code
                    let code_key = m.machine_code.trim().to_ascii_lowercase();
                    if !code_key.is_empty() {
                        if let Some(list) = mac_md5_to_vms.get(&code_key) {
                            let mut uniq: HashMap<String, VMInfo> = HashMap::new();
                            for vm in filter_unbound_vms(list, &bound_vm_ids) {
                                uniq.insert(vm.vm_id.clone(), vm);
                            }
                            if uniq.len() == 1 {
                                matched_vm = uniq.into_values().next();
                                match_by = "mac_md5";
                            }
                        }
                    }
                }

                if matched_vm.is_none() && !cluster_has_macs {
                    let ip = m.advertise_host.trim().to_ascii_lowercase();
                    if !ip.is_empty() {
                        if let Some(list) = ip_to_vms.get(&ip) {
                            let cands = filter_unbound_vms(list, &bound_vm_ids);
                            if cands.len() == 1 {
                                matched_vm = Some(cands[0].clone());
                                match_by = "ip";
                            }
                        }
                    }
                    if matched_vm.is_none() {
                        for label in [&m.hostname, &m.name] {
                            let hk = label.trim().to_ascii_lowercase();
                            if hk.is_empty() {
                                continue;
                            }
                            if let Some(list) = host_to_vms.get(&hk) {
                                let cands = filter_unbound_vms(list, &bound_vm_ids);
                                if cands.len() == 1 {
                                    matched_vm = Some(cands[0].clone());
                                    match_by = "hostname";
                                    break;
                                }
                            }
                        }
                    }
                }

                let Some(vm) = matched_vm else {
                    continue;
                };
                m.hci_cluster_id = cluster.id.clone();
                m.hci_vm_id = vm.vm_id.clone();
                m.hci_vm_name = vm.name.clone();
                m.hci_power_policy = default_policy.clone();
                m.hci_power_state = vm.power_state.clone();
                m.hci_vcpu = vm.vcpu.max(1);
                m.hci_memory_mb = vm.memory_mb.max(512);
                m.hci_power_updated_at = Some(now);
                m.hci_last_error.clear();
                if vm.power_state == domain::HCI_POWER_STOPPED {
                    m.hci_stopped_since = Some(now);
                    m.hci_idle_since = None;
                    if m.agent_status != "offline" {
                        m.agent_status = "offline".into();
                    }
                    if !matches!(m.execution_status.as_str(), "maintenance" | "deleting") {
                        m.execution_status = "unknown".into();
                    }
                }
                let force_offline = vm.power_state == domain::HCI_POWER_STOPPED;
                if self
                    .upsert_machine_preserving_agent(m.clone(), force_offline)
                    .await
                    .is_ok()
                {
                    bound_vm_ids.insert(vm.vm_id.clone(), m.machine_code.clone());
                    res.auto_bound.push(SyncBoundItem {
                        machine_code: m.machine_code.clone(),
                        machine_name: m.display_name().to_string(),
                        vm_id: vm.vm_id,
                        vm_name: vm.name,
                        match_by: match_by.into(),
                        matched_mac,
                        power_state: m.hci_power_state.clone(),
                    });
                }
            }
        }

        Ok(res)
    }

    pub async fn reconcile_cluster(
        &self,
        cluster_id: &str,
        dry_run: bool,
    ) -> Result<ReconcilePreviewResult> {
        let _guard = self.reconcile_mu.lock().await;
        let mut cluster = self.repo.get_hci_cluster(cluster_id).await?;

        let mut preview = ReconcilePreviewResult {
            cluster_id: cluster.id.clone(),
            cluster_name: cluster.name.clone(),
            dry_run,
            auto_schedule_enabled: cluster.auto_schedule_enabled,
            ..Default::default()
        };

        let (cap_snap, synced_running_vm_ids) = if !dry_run {
            let sync_res = self.sync_cluster_locked(cluster_id, false, None).await?;
            preview.deleted_machines = sync_res.deleted_machines;
            if let Ok(refreshed) = self.repo.get_hci_cluster(cluster_id).await {
                cluster = refreshed;
            }
            (sync_res.capacity, sync_res.running_vm_ids)
        } else {
            let live = match self.build_provider(&cluster) {
                Ok(prov) => prov.get_capacity().await.ok(),
                Err(_) => None,
            };
            (
                live.or_else(|| cluster.last_capacity_snapshot.clone()),
                HashSet::new(),
            )
        };
        preview.capacity = cap_snap.clone();

        if !dry_run {
            self.progress_active_power_ops_locked(&cluster).await;
            let _ = self
                .clone_service
                .converge_in_flight_clones(&cluster, false)
                .await;
        }

        let machines = self.repo.list_machines().await?;
        let active_allocs = self
            .repo
            .list_active_allocations()
            .await
            .unwrap_or_default();
        let active_ops = self
            .repo
            .list_active_hci_power_operations()
            .await
            .unwrap_or_default();

        let mut busy_machines: HashSet<String> = HashSet::with_capacity(active_allocs.len());
        let mut active_count_by_task: HashMap<String, i32> = HashMap::new();
        for a in &active_allocs {
            busy_machines.insert(a.machine_code.clone());
            *active_count_by_task.entry(a.task_id.clone()).or_insert(0) += 1;
        }
        // 正在执行「模板机预命令」或克隆中的源模板机受保护，禁止巡检触发自动关机、驱逐或重复开机
        let preparing_source_vm_ids: HashSet<String> = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|op| {
                op.cluster_id == cluster.id
                    && op.action == "clone"
                    && matches!(
                        op.status.as_str(),
                        "pending" | "preparing_template" | "cloning"
                    )
                    && !op.source_vm_id.is_empty()
            })
            .map(|op| op.source_vm_id)
            .collect();
        // 正在删除中的机器同样受保护，禁止巡检触发自动开机、关机或驱逐
        for m in &machines {
            if m.execution_status == "deleting" {
                busy_machines.insert(m.machine_code.clone());
            }
        }
        if !preparing_source_vm_ids.is_empty() {
            for m in &machines {
                if m.hci_cluster_id == cluster.id && preparing_source_vm_ids.contains(&m.hci_vm_id)
                {
                    busy_machines.insert(m.machine_code.clone());
                }
            }
        }

        let mut active_op_by_machine: HashMap<String, domain::HCIPowerOperation> =
            HashMap::with_capacity(active_ops.len());
        let mut booting_count = 0i32;
        let mut booting_vcpu = 0i32;
        let mut booting_mem_mb = 0i32;
        for op in active_ops {
            if op.cluster_id == cluster.id
                && matches!(op.action.as_str(), "power_on" | "reboot" | "force_reboot")
            {
                booting_count += 1;
            }
            active_op_by_machine.insert(op.machine_code.clone(), op);
        }

        let now = Utc::now();
        let all_machines = machines;
        let mut cluster_machines = Vec::new();
        let mut running_managed_count = 0i32;
        let mut running_managed_vcpu = 0i32;
        let mut running_managed_mem_mb = 0i32;

        for m in &all_machines {
            if m.hci_cluster_id != cluster.id || m.hci_vm_id.is_empty() {
                continue;
            }
            if m.hci_power_state == domain::HCI_POWER_RUNNING
                || m.hci_power_state == domain::HCI_POWER_STARTING
            {
                running_managed_count += 1;
                running_managed_vcpu += m.hci_vcpu.max(1);
                running_managed_mem_mb += m.hci_memory_mb.max(1024);
            }
            if let Some(op) = active_op_by_machine.get(&m.machine_code) {
                if op.action == "power_on" && m.hci_power_state == domain::HCI_POWER_STOPPED {
                    booting_vcpu += m.hci_vcpu.max(1);
                    booting_mem_mb += m.hci_memory_mb.max(1024);
                }
            }
            cluster_machines.push(m.clone());
        }

        let mut phys_free_vcpu = 100_000;
        let mut phys_free_mem_mb = 100_000_000;
        if let Some(ref snap) = cap_snap {
            phys_free_vcpu =
                (snap.available_vcpu - cluster.min_free_vcpu_reserve - booting_vcpu).max(0);
            phys_free_mem_mb =
                (snap.available_memory_mb - cluster.min_free_memory_mb_reserve - booting_mem_mb)
                    .max(0);
        }
        let mut budget_free_vcpu = match cluster.max_vcpu_budget {
            Some(budget) if budget > 0 => (budget - running_managed_vcpu - booting_vcpu).max(0),
            _ => 100_000,
        };
        let mut budget_free_mem_mb = match cluster.max_memory_mb_budget {
            Some(budget) if budget > 0 => (budget - running_managed_mem_mb - booting_mem_mb).max(0),
            _ => 100_000_000,
        };
        let mut eff_free_vcpu = phys_free_vcpu.min(budget_free_vcpu);
        let mut eff_free_mem_mb = phys_free_mem_mb.min(budget_free_mem_mb);
        let mut eff_free_slots = match cluster.max_running_vms {
            Some(cap) if cap > 0 => (cap - running_managed_count - booting_count).max(0),
            _ => 10_000,
        };

        preview.effective_free_vcpu = eff_free_vcpu;
        preview.effective_free_memory_mb = eff_free_mem_mb;
        preview.running_managed_count = running_managed_count;
        preview.booting_count = booting_count;

        if !cluster.auto_schedule_enabled {
            preview
                .blocked_reasons
                .push("集群未开启自动弹性开关机编排（auto_schedule_enabled=false）".into());
            return Ok(preview);
        }

        let cpu_overheated = cap_snap
            .as_ref()
            .and_then(|s| s.cpu_usage_percent)
            .map(|pct| cluster.max_cpu_usage_percent > 0.0 && pct >= cluster.max_cpu_usage_percent)
            .unwrap_or(false);
        if cpu_overheated {
            if let Some(pct) = cap_snap.as_ref().and_then(|s| s.cpu_usage_percent) {
                preview.blocked_reasons.push(format!(
                    "集群物理 CPU 使用率 {:.1}% 已达到熔断线 {:.1}%，暂停自动开机",
                    pct, cluster.max_cpu_usage_percent
                ));
            }
        }

        let demands = self.collect_task_demands(&active_count_by_task).await;
        let demand_task_ids: Vec<String> = demands.iter().map(|d| d.task.id.clone()).collect();
        let mut failed_workers_by_task: HashMap<String, HashSet<String>> = HashMap::new();
        if !demand_task_ids.is_empty() {
            if let Ok(allocs) = self.repo.list_allocations_by_tasks(&demand_task_ids).await {
                for a in allocs {
                    if a.role == "worker" && a.status == "failed" {
                        failed_workers_by_task
                            .entry(a.task_id)
                            .or_default()
                            .insert(a.machine_code);
                    }
                }
            }
        }
        let cluster_templates: HashMap<String, domain::HCIVmTemplate> = self
            .repo
            .list_hci_vm_templates(&cluster.id)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|t| (t.id.clone(), t))
            .collect();
        let mut demanded_os: HashSet<String> = HashSet::new();
        for d in &demands {
            for os_name in &d.task.target_os_types {
                demanded_os.insert(os_name.trim().to_ascii_lowercase());
            }
        }

        let mut planned_boot_codes: HashSet<String> = HashSet::new();
        let mut planned_evict_codes: HashSet<String> = HashSet::new();
        let mut healed_online_codes: HashSet<String> = HashSet::new();
        let mut reserved_supply_codes: HashSet<String> = HashSet::new();
        let mut unfulfilled_demands: Vec<(domain::Task, i32)> = Vec::new();
        let mut unfulfilled_demand_indices: Vec<usize> = Vec::new();
        let mut healed_online_binding = false;

        for (demand_idx, d) in demands.iter().enumerate() {
            let mut remaining = d.shortfall;
            let failed_for_task = failed_workers_by_task.get(&d.task.id);

            // 先扣减项目机器池内已在线空闲且满足任务约束的可用机（避免刚认领上线或等待派发窗口内反复补克隆/重复开机）
            if remaining > 0 {
                for m in &all_machines {
                    if remaining <= 0 {
                        break;
                    }
                    if busy_machines.contains(&m.machine_code)
                        || reserved_supply_codes.contains(&m.machine_code)
                        || active_op_by_machine.contains_key(&m.machine_code)
                        || failed_for_task.is_some_and(|set| set.contains(&m.machine_code))
                        || m.agent_status != "online"
                        || m.execution_status != "idle"
                    {
                        continue;
                    }
                    if m.is_hci_managed()
                        && (m.hci_power_state == domain::HCI_POWER_STOPPING
                            || m.hci_power_state == domain::HCI_POWER_STOPPED)
                    {
                        continue;
                    }
                    if !matches_task_machine_scope(m, &d.project, &d.task)
                        || !machine_satisfies_task_screen(m, &d.task, now)
                    {
                        continue;
                    }
                    reserved_supply_codes.insert(m.machine_code.clone());
                    remaining -= 1;
                }
            }

            // 再扣减项目机器池内正在开机中的匹配机器，避免在等待 Agent 上线期间继续唤醒或克隆多余机器
            if remaining > 0 {
                for m in &all_machines {
                    if remaining <= 0 {
                        break;
                    }
                    if busy_machines.contains(&m.machine_code)
                        || reserved_supply_codes.contains(&m.machine_code)
                        || failed_for_task.is_some_and(|set| set.contains(&m.machine_code))
                        || !m.is_hci_managed()
                        || m.agent_status == "online"
                        || matches!(m.execution_status.as_str(), "maintenance" | "deleting")
                    {
                        continue;
                    }
                    let is_booting = m.hci_power_state == domain::HCI_POWER_STARTING
                        || active_op_by_machine.get(&m.machine_code).is_some_and(|op| {
                            matches!(op.action.as_str(), "power_on" | "reboot" | "force_reboot")
                        });
                    if !is_booting || !matches_task_machine_scope(m, &d.project, &d.task) {
                        continue;
                    }
                    reserved_supply_codes.insert(m.machine_code.clone());
                    remaining -= 1;
                }
            }

            // 先检查是否已有“在线空闲但因历史解绑缺失项目关联”的同模板授权克隆机，直接自愈补绑即可秒级派发
            if !dry_run && remaining > 0 {
                for m in &cluster_machines {
                    if remaining <= 0 {
                        break;
                    }
                    if busy_machines.contains(&m.machine_code)
                        || reserved_supply_codes.contains(&m.machine_code)
                        || healed_online_codes.contains(&m.machine_code)
                        || active_op_by_machine.contains_key(&m.machine_code)
                        || failed_for_task.is_some_and(|set| set.contains(&m.machine_code))
                        || m.agent_status != "online"
                        || m.execution_status != "idle"
                        || m.hci_power_state != domain::HCI_POWER_RUNNING
                        || d.project.machine_codes.iter().any(|c| c == &m.machine_code)
                        || !machine_satisfies_task_screen(m, &d.task, now)
                    {
                        continue;
                    }
                    if let Some(tpl) = find_authorized_template(m, &d.task, &cluster_templates) {
                        match self
                            .ensure_machine_bound_to_project(&m.machine_code, &d.task.project_id)
                            .await
                        {
                            Ok(true) => {
                                healed_online_codes.insert(m.machine_code.clone());
                                reserved_supply_codes.insert(m.machine_code.clone());
                                healed_online_binding = true;
                                remaining -= 1;
                                warn!(
                                    task_id = %d.task.id,
                                    machine_code = %m.machine_code,
                                    template_id = %tpl.id,
                                    project_id = %d.task.project_id,
                                    "检测到在线空闲克隆机缺失模板授权项目关联，已自动补绑以承接任务"
                                );
                            }
                            Ok(false) => {}
                            Err(err) => {
                                warn!(
                                    task_id = %d.task.id,
                                    machine_code = %m.machine_code,
                                    project_id = %d.task.project_id,
                                    error = %err,
                                    "自动补绑在线空闲克隆机关联项目失败"
                                );
                            }
                        }
                    }
                }
            }

            // Pass 0：优先唤醒已在项目机器池内的关机机；
            // Pass 1（仍有缺口时）：唤醒所属动态克隆模板显式勾选了当前项目的存量关机克隆机，并自动补齐项目关联，
            // 打破“存量关机克隆机缺项目绑定既不拉起、又占满 max_cloned_vms 阻塞新克隆”的死锁。
            for heal_from_template in [false, true] {
                if remaining <= 0 {
                    break;
                }
                for m in &cluster_machines {
                    if remaining <= 0 {
                        break;
                    }
                    if planned_boot_codes.contains(&m.machine_code)
                        || reserved_supply_codes.contains(&m.machine_code)
                        || active_op_by_machine.contains_key(&m.machine_code)
                        || busy_machines.contains(&m.machine_code)
                        || failed_for_task.is_some_and(|set| set.contains(&m.machine_code))
                        || m.hci_power_state != domain::HCI_POWER_STOPPED
                    {
                        continue;
                    }
                    let policy = m.effective_hci_power_policy();
                    if policy != domain::HCI_POLICY_ELASTIC
                        && policy != domain::HCI_POLICY_ALWAYS_ON
                    {
                        continue;
                    }
                    if m.hci_backoff_until.is_some_and(|u| u > now) {
                        continue;
                    }
                    let healed_tpl = if !heal_from_template {
                        if !matches_task_machine_scope(m, &d.project, &d.task) {
                            continue;
                        }
                        None
                    } else {
                        if d.project.machine_codes.iter().any(|c| c == &m.machine_code) {
                            continue;
                        }
                        let Some(tpl) = find_authorized_template(m, &d.task, &cluster_templates)
                        else {
                            continue;
                        };
                        Some(tpl)
                    };

                    let need_vcpu = m.hci_vcpu.max(1);
                    let need_mem = m.hci_memory_mb.max(1024);

                    if booting_count >= cluster.max_concurrent_booting.max(1) {
                        preview.blocked_reasons.push(format!(
                            "已达单集群最大并发开机上限 ({})",
                            cluster.max_concurrent_booting
                        ));
                        break;
                    }
                    if cpu_overheated {
                        break;
                    }
                    let vm_cap_hit = cluster
                        .max_running_vms
                        .map(|cap| cap > 0 && (running_managed_count + booting_count) >= cap)
                        .unwrap_or(false);
                    let resource_short = eff_free_vcpu < need_vcpu || eff_free_mem_mb < need_mem;

                    if vm_cap_hit || resource_short {
                        if let Some(victim) = find_evictable_victim(
                            &cluster,
                            &cluster_machines,
                            &busy_machines,
                            &active_op_by_machine,
                            &planned_evict_codes,
                            &m.os_type,
                            &demanded_os,
                            now,
                        ) {
                            let reason = format!(
                                "为任务「{}」({}) 腾出算力，安全关闭空闲异构机 {}",
                                d.task.name,
                                m.os_type,
                                victim.display_name()
                            );
                            preview.planned_evictions.push(ReconcilePlanItem {
                                machine_code: victim.machine_code.clone(),
                                machine_name: victim.display_name().to_string(),
                                vm_id: victim.hci_vm_id.clone(),
                                os_type: victim.os_type.clone(),
                                vcpu: victim.hci_vcpu,
                                memory_mb: victim.hci_memory_mb,
                                action: "power_off".into(),
                                trigger_source: "auto_evict".into(),
                                trigger_task_id: d.task.id.clone(),
                                reason: reason.clone(),
                            });
                            planned_evict_codes.insert(victim.machine_code.clone());
                            if !dry_run {
                                let _ = self
                                    .dispatch_power_action_locked(
                                        victim.clone(),
                                        "power_off",
                                        "auto_evict",
                                        &d.task.id,
                                        &reason,
                                        "",
                                    )
                                    .await;
                            }
                        } else {
                            preview.blocked_reasons.push(format!(
                                "拉起 {} 需要 {} vCPU / {} MB，当前余量不足且无可安全置换的空闲机",
                                m.display_name(),
                                need_vcpu,
                                need_mem
                            ));
                        }
                        continue;
                    }

                    if let Some(tpl) = healed_tpl {
                        if !dry_run {
                            if let Err(err) = self
                                .ensure_machine_bound_to_project(
                                    &m.machine_code,
                                    &d.task.project_id,
                                )
                                .await
                            {
                                warn!(
                                    task_id = %d.task.id,
                                    machine_code = %m.machine_code,
                                    template_id = %tpl.id,
                                    project_id = %d.task.project_id,
                                    error = %err,
                                    "唤醒存量克隆机前自动补绑关联项目失败，跳过本台机器"
                                );
                                continue;
                            }
                        }
                    }

                    let reason = if let Some(tpl) = healed_tpl {
                        format!(
                            "响应任务「{}」算力需求，自动补齐模板「{}」关联项目并唤醒存量克隆机",
                            d.task.name, tpl.name
                        )
                    } else {
                        format!("响应任务「{}」算力需求按需唤醒虚拟机", d.task.name)
                    };
                    preview.planned_boots.push(ReconcilePlanItem {
                        machine_code: m.machine_code.clone(),
                        machine_name: m.display_name().to_string(),
                        vm_id: m.hci_vm_id.clone(),
                        os_type: m.os_type.clone(),
                        vcpu: need_vcpu,
                        memory_mb: need_mem,
                        action: "power_on".into(),
                        trigger_source: "auto_demand".into(),
                        trigger_task_id: d.task.id.clone(),
                        reason: reason.clone(),
                    });
                    planned_boot_codes.insert(m.machine_code.clone());
                    reserved_supply_codes.insert(m.machine_code.clone());
                    booting_count += 1;
                    phys_free_vcpu = (phys_free_vcpu - need_vcpu).max(0);
                    phys_free_mem_mb = (phys_free_mem_mb - need_mem).max(0);
                    budget_free_vcpu = (budget_free_vcpu - need_vcpu).max(0);
                    budget_free_mem_mb = (budget_free_mem_mb - need_mem).max(0);
                    eff_free_vcpu = phys_free_vcpu.min(budget_free_vcpu);
                    eff_free_mem_mb = phys_free_mem_mb.min(budget_free_mem_mb);
                    eff_free_slots = (eff_free_slots - 1).max(0);
                    remaining -= 1;

                    if !dry_run {
                        let _ = self
                            .dispatch_power_action_locked(
                                m.clone(),
                                "power_on",
                                "auto_demand",
                                &d.task.id,
                                &reason,
                                "",
                            )
                            .await;
                    }
                }
            }
            if remaining > 0 {
                unfulfilled_demands.push((d.task.clone(), remaining));
                unfulfilled_demand_indices.push(demand_idx);
            }
        }
        if healed_online_binding {
            self.notify_dispatcher();
        }

        // 3. 存量关机机唤醒后仍有缺口 → 按启用自动扩容的模板规划动态克隆
        if !unfulfilled_demands.is_empty() {
            let clone_cap = crate::hci::AutoCloneCapacity {
                phys_free_vcpu,
                phys_free_mem: phys_free_mem_mb,
                budget_free_vcpu,
                budget_free_mem: budget_free_mem_mb,
                budget_free_slots: eff_free_slots,
                running_vm_ids: synced_running_vm_ids,
                has_live_running_vm_ids: !dry_run,
            };
            if let Ok((clones, clone_blocks, new_vcpu, new_mem, _new_slots)) = self
                .clone_service
                .plan_auto_clones(
                    &cluster,
                    &unfulfilled_demands,
                    &cluster_machines,
                    clone_cap,
                    cpu_overheated,
                    dry_run,
                )
                .await
            {
                preview.planned_clones = clones;
                preview.blocked_reasons.extend(clone_blocks);
                eff_free_vcpu = new_vcpu;
                eff_free_mem_mb = new_mem;
            }
        }
        let _ = (eff_free_vcpu, eff_free_mem_mb);

        // 4. 空闲冷却自动关机回收（受活跃排队任务需求保护的机器不得关机，防止 auto_idle 与 auto_demand 交替反复重启）
        let mut demand_protected_codes: HashSet<String> = reserved_supply_codes;
        for idx in &unfulfilled_demand_indices {
            let d = &demands[*idx];
            let failed_for_task = failed_workers_by_task.get(&d.task.id);
            for m in &cluster_machines {
                if failed_for_task.is_some_and(|set| set.contains(&m.machine_code)) {
                    continue;
                }
                if matches_task_machine_scope(m, &d.project, &d.task)
                    || find_authorized_template(m, &d.task, &cluster_templates).is_some()
                {
                    demand_protected_codes.insert(m.machine_code.clone());
                }
            }
        }
        if cluster.idle_shutdown_minutes > 0 {
            let idle_threshold = ChronoDuration::minutes(cluster.idle_shutdown_minutes as i64);
            let mut idle_candidates: Vec<&domain::Machine> = Vec::new();
            let mut running_elastic_online = 0i32;
            for m in &cluster_machines {
                if m.hci_power_state == domain::HCI_POWER_RUNNING
                    && m.effective_hci_power_policy() == domain::HCI_POLICY_ELASTIC
                {
                    running_elastic_online += 1;
                }
                if planned_evict_codes.contains(&m.machine_code)
                    || active_op_by_machine.contains_key(&m.machine_code)
                    || demand_protected_codes.contains(&m.machine_code)
                    || is_auto_shutdown_protected(&cluster, m, &busy_machines, now)
                {
                    continue;
                }
                let Some(idle_since) = m.hci_idle_since else {
                    continue;
                };
                if now - idle_since < idle_threshold {
                    continue;
                }
                idle_candidates.push(m);
            }
            idle_candidates.sort_by_key(|m| m.hci_idle_since);
            let mut remain_online = running_elastic_online - planned_evict_codes.len() as i32;
            for m in idle_candidates {
                if remain_online <= cluster.warm_standby_count.max(0) {
                    break;
                }
                let reason = format!(
                    "空闲超过 {} 分钟，优雅关机回收集群算力",
                    cluster.idle_shutdown_minutes
                );
                preview.planned_idle_shutdowns.push(ReconcilePlanItem {
                    machine_code: m.machine_code.clone(),
                    machine_name: m.display_name().to_string(),
                    vm_id: m.hci_vm_id.clone(),
                    os_type: m.os_type.clone(),
                    vcpu: m.hci_vcpu,
                    memory_mb: m.hci_memory_mb,
                    action: "power_off".into(),
                    trigger_source: "auto_idle".into(),
                    trigger_task_id: String::new(),
                    reason: reason.clone(),
                });
                remain_online -= 1;
                if !dry_run {
                    let _ = self
                        .dispatch_power_action_locked(
                            m.clone(),
                            "power_off",
                            "auto_idle",
                            "",
                            &reason,
                            "",
                        )
                        .await;
                }
            }
        }

        // 5. 第二阶段克隆机自动销毁回收（仅针对配置 delete_after_idle 的模板）
        let active_power_codes: HashSet<String> = active_op_by_machine.keys().cloned().collect();
        if let Ok(reclaims) = self
            .clone_service
            .plan_cloned_machine_reclaims(
                &cluster,
                &cluster_machines,
                &busy_machines,
                &active_power_codes,
                dry_run,
            )
            .await
        {
            preview.planned_reclaims = reclaims;
        }

        Ok(preview)
    }

    async fn ensure_machine_bound_to_project(
        &self,
        machine_code: &str,
        project_id: &str,
    ) -> Result<bool> {
        let pid = project_id.trim();
        if pid.is_empty() {
            return Ok(false);
        }
        let proj_map = self
            .repo
            .list_machine_project_map()
            .await
            .unwrap_or_default();
        if proj_map
            .get(machine_code)
            .is_some_and(|list| list.iter().any(|p| p == pid))
        {
            return Ok(false);
        }
        self.repo
            .add_machine_projects(machine_code, &[pid.to_string()])
            .await?;
        Ok(true)
    }

    async fn collect_task_demands(
        &self,
        active_count_by_task: &HashMap<String, i32>,
    ) -> Vec<TaskDemand> {
        let Ok(tasks) = self.repo.list_active_tasks().await else {
            return Vec::new();
        };
        let mut demands = Vec::new();
        for t in tasks {
            if domain::is_terminal_task_status(&t.status) {
                continue;
            }
            let Ok(proj) = self.repo.get_project(&t.project_id).await else {
                continue;
            };
            if t.status == "aggregating" {
                // 仅 command 聚合模式需要调度执行机，Allure Server 模式由平台内核直推，不唤醒 VM
                let needs_machine = match self.repo.get_framework(&t.framework_name).await {
                    Ok(fw) => matches!(
                        fw.execution_spec
                            .merge_with(&proj.execution_spec_override)
                            .effective_aggregate_mode(),
                        domain::EffectiveAggregateMode::Command
                    ),
                    Err(_) => false,
                };
                if needs_machine {
                    let allocs = self
                        .repo
                        .list_allocations_by_task(&t.id)
                        .await
                        .unwrap_or_default();
                    if !allocs.iter().any(|a| a.role == "aggregator") {
                        demands.push(TaskDemand {
                            task: t,
                            project: proj,
                            shortfall: 1,
                        });
                    }
                }
                continue;
            }
            let mut desired = t.parallelism.max(1);
            let active_now = *active_count_by_task.get(&t.id).unwrap_or(&0);
            if t.queue_state == "ready" {
                if let Ok(summary) = self.repo.summarize_task_cases(&t.id).await {
                    let pending = summary.unclaimed_pending;
                    if pending == 0 {
                        continue;
                    }
                    let needed_total = active_now + pending;
                    if needed_total < desired {
                        desired = needed_total;
                    }
                }
            }
            let shortfall = desired - active_now;
            if shortfall > 0 {
                demands.push(TaskDemand {
                    task: t,
                    project: proj,
                    shortfall,
                });
            }
        }
        demands.sort_by(|a, b| {
            b.task
                .priority
                .cmp(&a.task.priority)
                .then_with(|| a.task.created_at.cmp(&b.task.created_at))
        });
        demands
    }

    async fn progress_active_power_ops_locked(&self, cluster: &domain::HCICluster) {
        let Ok(ops) = self.repo.list_active_hci_power_operations().await else {
            return;
        };
        let now = Utc::now();
        let boot_timeout = ChronoDuration::seconds(cluster.boot_timeout_seconds.max(30) as i64);
        let graceful_timeout =
            ChronoDuration::seconds(cluster.graceful_shutdown_timeout_seconds.max(15) as i64);

        for mut op in ops {
            if op.cluster_id != cluster.id {
                continue;
            }
            let Ok(mut m) = self.repo.get_machine(&op.machine_code).await else {
                op.status = "cancelled".into();
                op.error_message = "目标机器已不存在".into();
                op.completed_at = Some(now);
                let _ = self.repo.update_hci_power_operation(op).await;
                continue;
            };
            let ref_time = op.started_at.unwrap_or(op.created_at);

            match op.action.as_str() {
                "power_on" => {
                    if m.agent_status == "online" {
                        op.status = "succeeded".into();
                        op.completed_at = Some(now);
                        let _ = self.repo.update_hci_power_operation(op).await;
                        m.hci_power_state = domain::HCI_POWER_RUNNING.into();
                        m.hci_boot_failures = 0;
                        m.hci_backoff_until = None;
                        m.hci_last_error.clear();
                        let _ = self.upsert_machine_preserving_agent(m.clone(), false).await;
                        self.resolve_alert(&format!("hci:boot_timeout:{}", m.machine_code))
                            .await;
                        self.notify_dispatcher();
                    } else if now - ref_time > boot_timeout {
                        op.status = "failed".into();
                        op.error_message = format!(
                            "开机超过 {} 秒仍未收到 PZAgent 心跳就绪",
                            cluster.boot_timeout_seconds
                        );
                        op.completed_at = Some(now);
                        let err_msg = op.error_message.clone();
                        let _ = self.repo.update_hci_power_operation(op).await;

                        m.hci_boot_failures += 1;
                        let backoff_min =
                            (5.0 * 2f64.powi(m.hci_boot_failures - 1)).min(30.0) as i64;
                        m.hci_backoff_until = Some(now + ChronoDuration::minutes(backoff_min));
                        m.hci_last_error = err_msg;
                        let disp = m.display_name().to_string();
                        let _ = self.upsert_machine_preserving_agent(m.clone(), false).await;

                        let mut payload = BTreeMap::new();
                        payload.insert("cluster_id".into(), json!(cluster.id));
                        payload.insert("machine_code".into(), json!(m.machine_code));
                        payload.insert("vm_id".into(), json!(m.hci_vm_id));
                        payload.insert("failures".into(), json!(m.hci_boot_failures));
                        payload.insert("backoff_minutes".into(), json!(backoff_min));
                        self.raise_alert(
                            domain::ALERT_LEVEL_ERROR,
                            &format!("hci:boot_timeout:{}", m.machine_code),
                            &format!("虚拟机开机超时进入退避（{disp}）"),
                            &format!(
                                "虚拟机 {} ({}) 开机等待 Agent 超时（连续失败 {} 次），已进入 {} 分钟退避冷却。",
                                disp, m.machine_code, m.hci_boot_failures, backoff_min
                            ),
                            payload,
                        )
                        .await;
                    }
                }
                "power_off" => {
                    if m.hci_power_state == domain::HCI_POWER_STOPPED {
                        op.status = "succeeded".into();
                        op.completed_at = Some(now);
                        let _ = self.repo.update_hci_power_operation(op).await;
                    } else if now - ref_time > graceful_timeout {
                        op.status = "cancelled".into();
                        op.error_message = format!(
                            "ACPI 优雅关机超过 {} 秒未停机，自动升级强制断电",
                            cluster.graceful_shutdown_timeout_seconds
                        );
                        op.completed_at = Some(now);
                        let reason = op.error_message.clone();
                        let trigger_src = op.trigger_source.clone();
                        let trigger_task = op.trigger_task_id.clone();
                        let req_user = op.requested_by_user_id.clone();
                        let _ = self.repo.update_hci_power_operation(op).await;
                        let _ = self
                            .dispatch_power_action_locked(
                                m,
                                "force_power_off",
                                &trigger_src,
                                &trigger_task,
                                &reason,
                                &req_user,
                            )
                            .await;
                    }
                }
                "force_power_off" => {
                    if m.hci_power_state == domain::HCI_POWER_STOPPED {
                        op.status = "succeeded".into();
                        op.completed_at = Some(now);
                        let _ = self.repo.update_hci_power_operation(op).await;
                    } else if now - ref_time > ChronoDuration::seconds(120) {
                        op.status = "failed".into();
                        op.error_message = "强制断电超时未收敛至 stopped".into();
                        op.completed_at = Some(now);
                        let _ = self.repo.update_hci_power_operation(op).await;
                    }
                }
                "reboot" | "force_reboot" => {
                    if m.hci_power_state == domain::HCI_POWER_RUNNING
                        && m.agent_status == "online"
                        && now - ref_time > ChronoDuration::seconds(5)
                    {
                        op.status = "succeeded".into();
                        op.completed_at = Some(now);
                        let _ = self.repo.update_hci_power_operation(op).await;
                    } else if now - ref_time > boot_timeout {
                        op.status = "failed".into();
                        op.error_message = "重启超时未恢复在线".into();
                        op.completed_at = Some(now);
                        let _ = self.repo.update_hci_power_operation(op).await;
                    }
                }
                _ => {}
            }
        }
    }

    pub async fn dispatch_manual_power(
        &self,
        machine_code: &str,
        action: &str,
        reason: &str,
        user_id: &str,
    ) -> Result<domain::HCIPowerOperation> {
        let _guard = self.reconcile_mu.lock().await;
        let mut m = self.repo.get_machine(machine_code).await?;
        if !m.is_hci_managed() {
            return Err(anyhow!("该机器尚未绑定超融合集群与虚拟机"));
        }

        if matches!(
            action,
            "power_off" | "force_power_off" | "reboot" | "force_reboot"
        ) {
            if let Ok(active_allocs) = self.repo.list_active_allocations().await {
                if active_allocs.iter().any(|a| a.machine_code == machine_code) {
                    return Err(anyhow!("该机器正在执行自动化测试任务，严禁关机或重启"));
                }
            }
            if matches!(action, "reboot" | "force_reboot")
                && m.hci_power_state == domain::HCI_POWER_STOPPED
            {
                return Err(anyhow!("虚拟机当前处于已关机状态，请直接执行开机"));
            }
        }

        if action == "power_on" {
            m.hci_boot_failures = 0;
            m.hci_backoff_until = None;
            m.hci_last_error.clear();
            let _ = self.upsert_machine_preserving_agent(m.clone(), false).await;
        }

        self.dispatch_power_action_locked(m, action, "manual", "", reason, user_id)
            .await
    }

    async fn dispatch_power_action_locked(
        &self,
        mut m: domain::Machine,
        action: &str,
        trigger_source: &str,
        trigger_task_id: &str,
        reason: &str,
        user_id: &str,
    ) -> Result<domain::HCIPowerOperation> {
        let cluster = self.repo.get_hci_cluster(&m.hci_cluster_id).await?;
        let prov = self.build_provider(&cluster)?;

        let now = Utc::now();
        let mut op = domain::HCIPowerOperation {
            id: Uuid::new_v4().to_string(),
            cluster_id: cluster.id.clone(),
            machine_code: m.machine_code.clone(),
            vm_id: m.hci_vm_id.clone(),
            action: action.into(),
            status: "pending".into(),
            trigger_source: trigger_source.into(),
            trigger_task_id: trigger_task_id.into(),
            reason: reason.trim().into(),
            requested_by_user_id: user_id.into(),
            started_at: Some(now),
            ..Default::default()
        };
        op = match self.repo.create_hci_power_operation(op).await {
            Ok(created) => created,
            Err(StoreError::Conflict) => {
                return Err(anyhow!("该机器已有进行中的电源操作，请稍候重试"));
            }
            Err(e) => return Err(e.into()),
        };

        let call_res = match action {
            "power_on" => prov
                .power_on(&m.hci_vm_id, &op.id)
                .await
                .map_err(|e| anyhow!("{e}")),
            "power_off" => prov
                .shutdown(&m.hci_vm_id, &op.id, &op.reason)
                .await
                .map_err(|e| anyhow!("{e}")),
            "force_power_off" => prov
                .power_off(&m.hci_vm_id, &op.id, &op.reason)
                .await
                .map_err(|e| anyhow!("{e}")),
            "reboot" => prov
                .reboot(&m.hci_vm_id, &op.id, false)
                .await
                .map_err(|e| anyhow!("{e}")),
            "force_reboot" => prov
                .reboot(&m.hci_vm_id, &op.id, true)
                .await
                .map_err(|e| anyhow!("{e}")),
            other => Err(anyhow!("不支持的电源动作: {other}")),
        };

        let res = match call_res {
            Ok(r) => r,
            Err(err) => {
                let fail_at = Utc::now();
                op.status = "failed".into();
                op.error_message = err.to_string();
                op.completed_at = Some(fail_at);
                let _ = self.repo.update_hci_power_operation(op).await;
                m.hci_last_error = err.to_string();
                let _ = self.upsert_machine_preserving_agent(m, false).await;
                return Err(err);
            }
        };

        op.provider_task_id = res.provider_task_id;
        let done_at = Utc::now();
        match action {
            "power_on" => {
                m.hci_last_boot_at = Some(done_at);
                m.hci_stopped_since = None;
                m.hci_last_error.clear();
                if res.already_in_state && m.agent_status == "online" {
                    op.status = "succeeded".into();
                    op.completed_at = Some(done_at);
                    m.hci_power_state = domain::HCI_POWER_RUNNING.into();
                } else {
                    op.status = "waiting_ready".into();
                    m.hci_power_state = if res.power_state == domain::HCI_POWER_RUNNING {
                        domain::HCI_POWER_RUNNING.into()
                    } else {
                        domain::HCI_POWER_STARTING.into()
                    };
                }
            }
            "power_off" => {
                m.hci_idle_since = None;
                if res.already_in_state || res.power_state == domain::HCI_POWER_STOPPED {
                    op.status = "succeeded".into();
                    op.completed_at = Some(done_at);
                    m.hci_power_state = domain::HCI_POWER_STOPPED.into();
                    m.hci_stopped_since = Some(done_at);
                    if m.agent_status != "offline" {
                        m.agent_status = "offline".into();
                    }
                    if !matches!(m.execution_status.as_str(), "maintenance" | "deleting") {
                        m.execution_status = "unknown".into();
                    }
                } else {
                    op.status = "graceful_stopping".into();
                    m.hci_power_state = domain::HCI_POWER_STOPPING.into();
                }
            }
            "force_power_off" => {
                m.hci_idle_since = None;
                if res.already_in_state || res.power_state == domain::HCI_POWER_STOPPED {
                    op.status = "succeeded".into();
                    op.completed_at = Some(done_at);
                    m.hci_power_state = domain::HCI_POWER_STOPPED.into();
                    m.hci_stopped_since = Some(done_at);
                    if m.agent_status != "offline" {
                        m.agent_status = "offline".into();
                    }
                    if !matches!(m.execution_status.as_str(), "maintenance" | "deleting") {
                        m.execution_status = "unknown".into();
                    }
                } else {
                    op.status = "dispatched".into();
                    m.hci_power_state = domain::HCI_POWER_STOPPING.into();
                }
            }
            "reboot" | "force_reboot" => {
                m.hci_last_boot_at = Some(done_at);
                m.hci_idle_since = None;
                op.status = "waiting_ready".into();
                m.hci_power_state = domain::HCI_POWER_STARTING.into();
            }
            _ => {}
        }
        m.hci_power_updated_at = Some(done_at);
        let force_offline = matches!(action, "power_off" | "force_power_off")
            && m.hci_power_state == domain::HCI_POWER_STOPPED;
        let _ = self.upsert_machine_preserving_agent(m, force_offline).await;
        let _ = self.repo.update_hci_power_operation(op.clone()).await;
        Ok(op)
    }
}

fn should_preserve_starting_state(
    m: &domain::Machine,
    remote_state: &str,
    boot_timeout_seconds: i32,
    now: DateTime<Utc>,
) -> bool {
    if m.hci_power_state != domain::HCI_POWER_STARTING {
        return false;
    }
    if remote_state != domain::HCI_POWER_RUNNING {
        return false;
    }
    if m.agent_status == "online" {
        return false;
    }
    if m.hci_backoff_until.map(|u| u > now).unwrap_or(false) {
        return false;
    }
    let Some(last_boot) = m.hci_last_boot_at else {
        return false;
    };
    now - last_boot < ChronoDuration::seconds(boot_timeout_seconds.max(60) as i64)
}

fn is_auto_shutdown_protected(
    cluster: &domain::HCICluster,
    m: &domain::Machine,
    busy: &HashSet<String>,
    now: DateTime<Utc>,
) -> bool {
    if m.hci_power_state != domain::HCI_POWER_RUNNING {
        return true;
    }
    if m.effective_hci_power_policy() != domain::HCI_POLICY_ELASTIC {
        return true;
    }
    if busy.contains(&m.machine_code)
        || !m.current_task_id.is_empty()
        || !m.current_execution_id.is_empty()
    {
        return true;
    }
    if matches!(m.execution_status.as_str(), "maintenance" | "deleting") {
        return true;
    }
    if m.agent_status == "online" && m.execution_status != "idle" {
        return true;
    }
    if m.hci_console_active_until.is_some_and(|u| u > now) {
        return true;
    }
    if cluster.min_boot_hold_minutes > 0 {
        if let Some(boot_at) = m.hci_last_boot_at {
            if now - boot_at < ChronoDuration::minutes(cluster.min_boot_hold_minutes as i64) {
                return true;
            }
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn find_evictable_victim<'a>(
    cluster: &domain::HCICluster,
    cluster_machines: &'a [domain::Machine],
    busy: &HashSet<String>,
    active_ops: &HashMap<String, domain::HCIPowerOperation>,
    already_planned: &HashSet<String>,
    want_os: &str,
    demanded_os: &HashSet<String>,
    now: DateTime<Utc>,
) -> Option<&'a domain::Machine> {
    let mut candidates: Vec<&domain::Machine> = cluster_machines
        .iter()
        .filter(|m| !already_planned.contains(&m.machine_code))
        .filter(|m| !active_ops.contains_key(&m.machine_code))
        .filter(|m| !is_auto_shutdown_protected(cluster, m, busy, now))
        .filter(|m| !m.os_type.trim().eq_ignore_ascii_case(want_os.trim()))
        .filter(|m| !demanded_os.contains(&m.os_type.trim().to_ascii_lowercase()))
        .collect();
    if candidates.is_empty() {
        return None;
    }
    candidates.sort_by(|a, b| match (a.hci_idle_since, b.hci_idle_since) {
        (Some(ta), Some(tb)) => ta.cmp(&tb),
        _ => b.hci_vcpu.cmp(&a.hci_vcpu),
    });
    candidates.first().copied()
}

fn find_authorized_template<'a>(
    m: &domain::Machine,
    task: &domain::Task,
    templates: &'a HashMap<String, domain::HCIVmTemplate>,
) -> Option<&'a domain::HCIVmTemplate> {
    if !m.hci_is_cloned || m.hci_template_id.trim().is_empty() {
        return None;
    }
    let pid = task.project_id.trim();
    if pid.is_empty() {
        return None;
    }
    let tpl = templates.get(m.hci_template_id.trim())?;
    // 严格项目授权：克隆模板未勾选任何项目则不绑定任何项目，不参与自动唤醒复用与自动克隆
    if !tpl.enabled || tpl.project_ids.is_empty() {
        return None;
    }
    if !tpl.project_ids.iter().any(|p| p.trim() == pid) {
        return None;
    }
    let pref = task.preferred_machine_code.trim();
    if !pref.is_empty()
        && task.parallelism.max(1) == 1
        && !m.machine_code.eq_ignore_ascii_case(pref)
    {
        return None;
    }
    if !task.target_os_types.is_empty() {
        let effective_os =
            if !m.os_type.trim().is_empty() && !m.os_type.trim().eq_ignore_ascii_case("unknown") {
                m.os_type.trim()
            } else {
                tpl.os_type.trim()
            };
        if !task
            .target_os_types
            .iter()
            .any(|os| os.trim().eq_ignore_ascii_case(effective_os))
        {
            return None;
        }
    }
    Some(tpl)
}

fn task_requires_screen(task: &domain::Task) -> bool {
    task.params
        .get("require_screen")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn machine_satisfies_task_screen(
    m: &domain::Machine,
    task: &domain::Task,
    now: DateTime<Utc>,
) -> bool {
    if !task_requires_screen(task) || m.screen_available {
        return true;
    }
    // 刚开机的超融合虚拟机在桌面会话自动登录完成前给予 60 秒预热宽限，避免短暂无桌面即重复扩容
    m.is_hci_managed()
        && m.hci_last_boot_at
            .is_some_and(|boot_at| now - boot_at < ChronoDuration::seconds(60))
}

fn matches_task_machine_scope(
    m: &domain::Machine,
    proj: &domain::Project,
    task: &domain::Task,
) -> bool {
    let pref = task.preferred_machine_code.trim();
    if !pref.is_empty()
        && task.parallelism.max(1) == 1
        && !m.machine_code.eq_ignore_ascii_case(pref)
    {
        return false;
    }
    if !proj.machine_codes.iter().any(|c| c == &m.machine_code) {
        return false;
    }
    if !task.target_os_types.is_empty()
        && !task
            .target_os_types
            .iter()
            .any(|os| os.trim().eq_ignore_ascii_case(m.os_type.trim()))
    {
        return false;
    }
    true
}

fn filter_unbound_vms(list: &[VMInfo], bound: &HashMap<String, String>) -> Vec<VMInfo> {
    list.iter()
        .filter(|vm| !bound.contains_key(&vm.vm_id))
        .cloned()
        .collect()
}
