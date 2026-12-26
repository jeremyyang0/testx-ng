mod capacity;
mod claim;
mod clone_exec;
mod destroy;
mod helpers;
mod planner;
mod pre_clone;
mod recovery;
mod resize;
mod types;

pub use recovery::RecoveryReport;
pub use types::*;

use anyhow::{anyhow, Result};
use chrono::Utc;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, RwLock as StdRwLock};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio_util::sync::CancellationToken;

use crate::domain;
use crate::hci::{build_provider, AlertRaiser, ConfigLoader, Provider};
use crate::store::{Store, StoreError};

/// RAII 守卫：在克隆/删除/改配后台任务存活期间登记 `op_id`，任务结束或 panic 时自动释放。
pub(super) struct ActiveOpGuard {
    active_op_ids: Arc<StdRwLock<HashSet<String>>>,
    op_ids: Vec<String>,
}

impl Drop for ActiveOpGuard {
    fn drop(&mut self) {
        let mut set = self.active_op_ids.write().unwrap();
        for id in &self.op_ids {
            set.remove(id);
        }
    }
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
    active_op_ids: Arc<StdRwLock<HashSet<String>>>,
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
            active_op_ids: Arc::new(StdRwLock::new(HashSet::new())),
            claim_mu: AsyncMutex::new(()),
        }
    }

    pub(super) fn try_register_active_ops(&self, op_ids: &[String]) -> Option<ActiveOpGuard> {
        let mut set = self.active_op_ids.write().unwrap();
        let mut acquired = Vec::new();
        for id in op_ids {
            if !id.is_empty() && set.insert(id.clone()) {
                acquired.push(id.clone());
            }
        }
        if acquired.is_empty() && !op_ids.is_empty() {
            return None;
        }
        Some(ActiveOpGuard {
            active_op_ids: Arc::clone(&self.active_op_ids),
            op_ids: acquired,
        })
    }

    pub(super) fn is_op_active(&self, op_id: &str) -> bool {
        self.active_op_ids.read().unwrap().contains(op_id)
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
        if let Some(lock) = self
            .task_pre_clone_locks
            .read()
            .unwrap()
            .get(task_id)
            .cloned()
        {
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
        map.entry(task_id.to_string()).or_default().clone()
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
            if let Some((ts, snap)) = self
                .capacity_cache
                .read()
                .unwrap()
                .get(&cluster.id)
                .cloned()
            {
                if ts.elapsed() <= max_age {
                    return Ok(snap);
                }
            }
        }
        let lock = self.capacity_refresh_lock(&cluster.id);
        let _guard = lock.lock().await;
        if !max_age.is_zero() {
            if let Some((ts, snap)) = self
                .capacity_cache
                .read()
                .unwrap()
                .get(&cluster.id)
                .cloned()
            {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hci::{ClusterConfig, ConfigLoader, VMInfo};
    use crate::store::memory::MemoryStore;
    use chrono::Duration as ChronoDuration;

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
