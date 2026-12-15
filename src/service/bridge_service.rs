use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, RwLock};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::domain;
use crate::hci::CloneService;
use crate::service::open_run_service::derive_case_id;
use crate::service::{Dispatcher, NotifierService, ServiceError, ServiceResult, TokenService};
use crate::store::Store;

type WakeFn = Arc<dyn Fn() + Send + Sync>;

/// BridgeService 负责项目/任务基础操作、机器注册心跳与 PZAgent 生命周期接收（含平台原生 xrun 租约回收）。
pub struct BridgeService {
    repo: Arc<dyn Store>,
    tokens: Arc<TokenService>,
    dispatcher: RwLock<Option<Arc<Dispatcher>>>,
    notifier: RwLock<Option<Arc<NotifierService>>>,
    hci_wake: RwLock<Option<WakeFn>>,
    hci_clone: RwLock<Option<Arc<CloneService>>>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateMachineInput {
    pub name: Option<String>,
    pub description: Option<String>,
    pub hci_name_locked: Option<bool>,
    pub project_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct BatchEditMachinesInput {
    pub machine_codes: Vec<String>,
    pub project_mode: String, // keep / append / remove / replace
    pub project_ids: Vec<String>,
    pub hci_power_policy: String,
    pub description: Option<String>,
    pub hci_name_locked: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct BatchEditResultItem {
    pub machine_code: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub advertise_host: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct CreateTaskInput {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub template_id: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub parallelism: i32,
    #[serde(default)]
    pub preferred_machine_code: String,
    #[serde(default)]
    pub target_os_types: Vec<String>,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub params: BTreeMap<String, Value>,
    #[serde(default)]
    pub extra_cli_args: String,
    #[serde(default)]
    pub setup_script: String,
    #[serde(default)]
    pub setup_shell: String,
    #[serde(default)]
    pub setup_env: BTreeMap<String, String>,
    #[serde(default)]
    pub teardown_script: String,
    #[serde(default)]
    pub teardown_shell: String,
    #[serde(default)]
    pub teardown_env: BTreeMap<String, String>,
    #[serde(default)]
    pub timeout_seconds: i32,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub retry_targets: Vec<domain::RetryTarget>,
}

#[derive(Debug, Clone, Default)]
pub struct LifecycleInput {
    pub execution_id: String,
    pub task_id: String,
    pub machine_code: String,
    pub phase: String,
    pub stage: String,
    pub exit_code: Option<i32>,
    pub batches_completed: i32,
    pub cancelled: bool,
    pub timed_out: bool,
    pub error_message: String,
}

impl BridgeService {
    pub fn new(repo: Arc<dyn Store>, tokens: Arc<TokenService>) -> Self {
        Self {
            repo,
            tokens,
            dispatcher: RwLock::new(None),
            notifier: RwLock::new(None),
            hci_wake: RwLock::new(None),
            hci_clone: RwLock::new(None),
        }
    }

    pub fn set_dispatcher(&self, d: Arc<Dispatcher>) {
        *self.dispatcher.write().unwrap() = Some(d);
    }

    pub fn set_notifier(&self, n: Arc<NotifierService>) {
        *self.notifier.write().unwrap() = Some(n);
    }

    pub fn set_hci_wake<F>(&self, f: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        *self.hci_wake.write().unwrap() = Some(Arc::new(f));
    }

    pub fn set_hci_clone(&self, cs: Arc<CloneService>) {
        *self.hci_clone.write().unwrap() = Some(cs);
    }

    async fn try_claim_hci_clone(&self, machine_code: &str) -> bool {
        let cs = self.hci_clone.read().unwrap().clone();
        if let Some(svc) = cs {
            return svc.claim_cloned_machine(machine_code).await.unwrap_or(false);
        }
        false
    }

    async fn detect_hci_clone_conflict(
        &self,
        existing: &domain::Machine,
        incoming_macs: &[String],
    ) -> Option<String> {
        let cs = self.hci_clone.read().unwrap().clone();
        if let Some(svc) = cs {
            return svc
                .detect_cloned_machine_code_conflict(existing, incoming_macs)
                .await;
        }
        None
    }

    async fn validate_incoming_machine_identity(
        &self,
        existing: &domain::Machine,
        incoming: &domain::Machine,
        now: DateTime<Utc>,
    ) -> ServiceResult<()> {
        if incoming.mac_addresses.is_empty() {
            return Ok(());
        }
        let (_, existing_macs) =
            domain::normalize_mac_list(&existing.mac_address, &existing.mac_addresses);
        let mac_diverged = !existing_macs.is_empty()
            && !domain::has_mac_intersection(&existing_macs, &incoming.mac_addresses);

        if existing.is_hci_managed()
            && (mac_diverged
                || existing_macs.is_empty()
                || existing.hci_power_state == domain::HCI_POWER_STOPPED)
        {
            if let Some(reason) = self
                .detect_hci_clone_conflict(existing, &incoming.mac_addresses)
                .await
            {
                return Err(ServiceError::Conflict(reason));
            }
        }

        if mac_diverged
            && existing.agent_status == "online"
            && !existing.agent_instance_id.is_empty()
            && !incoming.agent_instance_id.is_empty()
            && existing.agent_instance_id != incoming.agent_instance_id
            && (now - existing.last_heartbeat_at).num_seconds() < 60
        {
            return Err(ServiceError::Conflict(format!(
                "检测到重复 machine_code 冲突：在线机器 {} ({}) 当前 MAC {:?} 与新实例 {} 上报 MAC {:?} 完全不匹配，已拒绝覆盖；请检查是否为克隆机沿用了旧 data/machine_code",
                existing.display_name(),
                existing.machine_code,
                existing_macs,
                incoming.agent_instance_id,
                incoming.mac_addresses,
            )));
        }

        Ok(())
    }

    fn notify_hci(&self) {
        if let Some(fn_wake) = self.hci_wake.read().unwrap().as_ref() {
            fn_wake();
        }
    }

    async fn notify_terminal(&self, task: domain::Task) {
        let notifier = self.notifier.read().unwrap().clone();
        if let Some(n) = notifier {
            n.notify_task_terminal(task).await;
        }
    }

    fn notify_dispatcher(&self) {
        if let Some(d) = self.dispatcher.read().unwrap().as_ref() {
            d.notify();
        }
    }

    // --- Projects ---

    pub async fn create_project(&self, mut proj: domain::Project) -> ServiceResult<domain::Project> {
        let fw = self
            .repo
            .get_framework(&proj.framework_name)
            .await
            .map_err(|_| ServiceError::InvalidInput("所选测试框架不存在".to_string()))?;
        if proj.support_distributed && !fw.capabilities.supports_distributed() {
            return Err(ServiceError::InvalidInput(
                "所选测试框架未声明分布式能力（case_queue_distributed 或 custom_coordinator），不能开启分布式运行"
                    .to_string(),
            ));
        }
        proj.id = Uuid::new_v4().to_string();
        proj.framework_name = fw.name;
        Ok(self.repo.create_project(proj).await?)
    }

    pub async fn get_project(&self, id: &str) -> ServiceResult<domain::Project> {
        Ok(self.repo.get_project(id).await?)
    }

    pub async fn update_project(&self, mut proj: domain::Project) -> ServiceResult<domain::Project> {
        let fw = self
            .repo
            .get_framework(&proj.framework_name)
            .await
            .map_err(|_| ServiceError::InvalidInput("所选测试框架不存在".to_string()))?;
        if proj.support_distributed && !fw.capabilities.supports_distributed() {
            return Err(ServiceError::InvalidInput(
                "所选测试框架未声明分布式能力，不能开启分布式运行".to_string(),
            ));
        }
        proj.framework_name = fw.name;
        Ok(self.repo.update_project(proj).await?)
    }

    pub async fn delete_project(&self, id: &str) -> ServiceResult<()> {
        Ok(self.repo.delete_project(id).await?)
    }

    pub async fn list_projects(&self) -> ServiceResult<Vec<domain::Project>> {
        Ok(self.repo.list_projects().await?)
    }

    // --- Machines ---

    pub async fn get_machine(&self, machine_code: &str) -> ServiceResult<domain::Machine> {
        Ok(self.repo.get_machine(machine_code).await?)
    }

    pub async fn update_machine_status(
        &self,
        machine_code: &str,
        execution_status: &str,
    ) -> ServiceResult<()> {
        let mut m = self.repo.get_machine(machine_code).await?;
        let now = Utc::now();
        m.execution_status = execution_status.to_string();
        if execution_status == "idle" {
            if m.hci_idle_since.is_none() {
                m.hci_idle_since = Some(now);
            }
        } else {
            m.hci_idle_since = None;
        }
        let _ = self.repo.upsert_machine(m).await?;
        if execution_status == "idle" {
            self.notify_dispatcher();
            self.notify_hci();
        }
        Ok(())
    }

    pub async fn update_machine(
        &self,
        machine_code: &str,
        input: UpdateMachineInput,
    ) -> ServiceResult<domain::Machine> {
        let mut m = self.repo.get_machine(machine_code).await?;
        if let Some(name) = input.name {
            m.name = name.trim().to_string();
            if !m.name.is_empty() && input.hci_name_locked.is_none() {
                m.hci_name_locked = true;
            }
        }
        if let Some(desc) = input.description {
            m.description = desc.trim().to_string();
        }
        if let Some(locked) = input.hci_name_locked {
            m.hci_name_locked = locked;
        }
        let saved = self.repo.upsert_machine(m).await?;
        if let Some(pids) = input.project_ids {
            self.repo.set_machine_projects(machine_code, &pids).await?;
        }
        Ok(self.enrich_machine("", saved).await.unwrap_or_default())
    }

    pub async fn delete_machine(&self, machine_code: &str) -> ServiceResult<()> {
        let _ = self.repo.get_machine(machine_code).await?;
        if let Ok(active_allocs) = self.repo.list_active_allocations().await {
            if active_allocs.iter().any(|a| a.machine_code == machine_code) {
                return Err(ServiceError::InvalidInput(
                    "该机器当前持有活跃任务租约，请先取消任务后再删除".to_string(),
                ));
            }
        }
        Ok(self.repo.delete_machine(machine_code).await?)
    }

    pub async fn batch_edit_machines(
        &self,
        input: BatchEditMachinesInput,
    ) -> Vec<BatchEditResultItem> {
        let mode = {
            let s = input.project_mode.trim().to_ascii_lowercase();
            if s.is_empty() {
                "keep".to_string()
            } else {
                s
            }
        };
        let policy = input.hci_power_policy.trim().to_ascii_lowercase();
        let proj_map = self.repo.list_machine_project_map().await.unwrap_or_default();
        let mut results = Vec::with_capacity(input.machine_codes.len());

        for raw in &input.machine_codes {
            let code = raw.trim();
            if code.is_empty() {
                continue;
            }
            let Ok(mut m) = self.repo.get_machine(code).await else {
                results.push(BatchEditResultItem {
                    machine_code: code.to_string(),
                    name: String::new(),
                    advertise_host: String::new(),
                    ok: false,
                    error: "机器不存在".to_string(),
                });
                continue;
            };
            let display_name = m.display_name().to_string();
            let host = m.advertise_host.clone();
            let mut machine_dirty = false;

            if !policy.is_empty() {
                if !domain::valid_hci_power_policy(&policy) {
                    results.push(BatchEditResultItem {
                        machine_code: code.to_string(),
                        name: display_name,
                        advertise_host: host,
                        ok: false,
                        error: "无效电源策略".to_string(),
                    });
                    continue;
                }
                if policy != domain::HCI_POLICY_UNMANAGED && !m.is_hci_managed() {
                    results.push(BatchEditResultItem {
                        machine_code: code.to_string(),
                        name: display_name,
                        advertise_host: host,
                        ok: false,
                        error: "未绑定超融合 VM，仅允许设为 unmanaged".to_string(),
                    });
                    continue;
                }
                m.hci_power_policy = policy.clone();
                machine_dirty = true;
            }
            if let Some(ref desc) = input.description {
                m.description = desc.trim().to_string();
                machine_dirty = true;
            }
            if let Some(locked) = input.hci_name_locked {
                m.hci_name_locked = locked;
                machine_dirty = true;
            }
            if machine_dirty {
                if let Err(err) = self.repo.upsert_machine(m).await {
                    results.push(BatchEditResultItem {
                        machine_code: code.to_string(),
                        name: display_name,
                        advertise_host: host,
                        ok: false,
                        error: err.to_string(),
                    });
                    continue;
                }
            }
            if mode != "keep" {
                let mut cur_set: HashSet<String> = proj_map
                    .get(code)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                match mode.as_str() {
                    "replace" => {
                        cur_set.clear();
                        for pid in &input.project_ids {
                            let id = pid.trim();
                            if !id.is_empty() {
                                cur_set.insert(id.to_string());
                            }
                        }
                    }
                    "append" => {
                        for pid in &input.project_ids {
                            let id = pid.trim();
                            if !id.is_empty() {
                                cur_set.insert(id.to_string());
                            }
                        }
                    }
                    "remove" => {
                        for pid in &input.project_ids {
                            cur_set.remove(pid.trim());
                        }
                    }
                    _ => {}
                }
                let next_ids: Vec<String> = cur_set.into_iter().collect();
                if let Err(err) = self.repo.set_machine_projects(code, &next_ids).await {
                    results.push(BatchEditResultItem {
                        machine_code: code.to_string(),
                        name: display_name,
                        advertise_host: host,
                        ok: false,
                        error: err.to_string(),
                    });
                    continue;
                }
            }
            results.push(BatchEditResultItem {
                machine_code: code.to_string(),
                name: display_name,
                advertise_host: host,
                ok: true,
                error: String::new(),
            });
        }
        results
    }

    pub async fn list_tasks_by_machine(
        &self,
        machine_code: &str,
        limit: usize,
    ) -> ServiceResult<Vec<domain::Task>> {
        Ok(self.repo.list_tasks_by_machine(machine_code, limit).await?)
    }

    pub async fn list_favorite_machine_codes(&self, user_id: &str) -> ServiceResult<Vec<String>> {
        if user_id.trim().is_empty() {
            return Ok(Vec::new());
        }
        Ok(self.repo.list_favorite_machine_codes(user_id).await?)
    }

    pub async fn add_favorite_machine(
        &self,
        user_id: &str,
        machine_code: &str,
    ) -> ServiceResult<()> {
        if user_id.trim().is_empty() {
            return Err(ServiceError::InvalidInput("未识别当前登录用户".to_string()));
        }
        Ok(self
            .repo
            .add_favorite_machine(user_id, machine_code)
            .await?)
    }

    pub async fn remove_favorite_machine(
        &self,
        user_id: &str,
        machine_code: &str,
    ) -> ServiceResult<()> {
        if user_id.trim().is_empty() {
            return Err(ServiceError::InvalidInput("未识别当前登录用户".to_string()));
        }
        Ok(self
            .repo
            .remove_favorite_machine(user_id, machine_code)
            .await?)
    }

    pub async fn enrich_machine(
        &self,
        user_id: &str,
        m: domain::Machine,
    ) -> ServiceResult<domain::Machine> {
        let mut list = self.enrich_machines(user_id, vec![m]).await?;
        Ok(list.pop().unwrap_or_default())
    }

    pub async fn enrich_machines(
        &self,
        user_id: &str,
        list: Vec<domain::Machine>,
    ) -> ServiceResult<Vec<domain::Machine>> {
        if list.is_empty() {
            return Ok(list);
        }
        let proj_map = self.repo.list_machine_project_map().await.unwrap_or_default();
        let cluster_names: HashMap<String, String> = self
            .repo
            .list_hci_clusters()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|c| (c.id, c.name))
            .collect();
        let fav_set: HashSet<String> = if user_id.trim().is_empty() {
            HashSet::new()
        } else {
            self.repo
                .list_favorite_machine_codes(user_id)
                .await
                .unwrap_or_default()
                .into_iter()
                .collect()
        };

        let active_release = self
            .repo
            .get_active_agent_release()
            .await
            .ok()
            .flatten();

        let out = list
            .into_iter()
            .map(|mut m| {
                m.project_ids = proj_map.get(&m.machine_code).cloned().unwrap_or_default();
                if !m.hci_cluster_id.is_empty() {
                    m.hci_cluster_name = cluster_names
                        .get(&m.hci_cluster_id)
                        .cloned()
                        .unwrap_or_default();
                }
                m.is_favorite = fav_set.contains(&m.machine_code);
                let upd = crate::service::evaluate_machine_update(&m, active_release.as_ref());
                m.agent_os_family = upd.normalized_os;
                m.agent_arch_norm = upd.normalized_arch;
                m.agent_update_status = upd.update_state;
                m.latest_agent_version = upd.target_version;
                m
            })
            .collect();
        Ok(out)
    }

    pub async fn register_machine(&self, mut m: domain::Machine) -> ServiceResult<domain::Machine> {
        let now = Utc::now();
        let (mac, macs) = domain::normalize_mac_list(&m.mac_address, &m.mac_addresses);
        m.mac_address = mac;
        m.mac_addresses = macs;

        if let Ok(existing) = self.repo.get_machine(&m.machine_code).await {
            self.validate_incoming_machine_identity(&existing, &m, now)
                .await?;
            merge_existing_machine_fields(&mut m, &existing, false);
        }
        if m.name.trim().is_empty() {
            m.name = m.hostname.trim().to_string();
        }
        m.agent_status = "online".to_string();
        if m.execution_status.is_empty() {
            m.execution_status = "idle".to_string();
        }
        m.last_heartbeat_at = now;
        if m.is_hci_managed() {
            m.hci_power_state = domain::HCI_POWER_RUNNING.to_string();
            m.hci_power_updated_at = Some(now);
            m.hci_stopped_since = None;
            m.hci_boot_failures = 0;
            m.hci_backoff_until = None;
            if m.execution_status == "idle" && m.hci_idle_since.is_none() {
                m.hci_idle_since = Some(now);
            }
        }
        let mut saved = self.repo.upsert_machine(m).await?;
        if !saved.is_hci_managed() && self.try_claim_hci_clone(&saved.machine_code).await {
            if let Ok(reloaded) = self.repo.get_machine(&saved.machine_code).await {
                saved = reloaded;
            }
        }

        // 若 Agent 刚重启以 idle 状态注册，立即回收该机在数据库里遗留的旧活跃租约，避免排他索引长期卡死。
        if saved.execution_status == "idle" {
            if let Ok(active_allocs) = self.repo.list_active_allocations().await {
                for mut alloc in active_allocs {
                    if alloc.machine_code != saved.machine_code {
                        continue;
                    }
                    alloc.status = "failed".to_string();
                    alloc.failure_reason = "Agent 重启重新注册，回收旧租约".to_string();
                    alloc.released_at = Some(now);
                    let alloc_id = alloc.id.clone();
                    let task_id = alloc.task_id.clone();
                    let role = alloc.role.clone();
                    let _ = self.repo.update_allocation(alloc).await;
                    let _ = self
                        .tokens
                        .revoke_allocation(&alloc_id, "agent_restarted")
                        .await;
                    if role == "worker" {
                        let _ = self
                            .repo
                            .release_allocation_batches(&task_id, &alloc_id)
                            .await;
                    }
                }
            }
        }
        self.notify_dispatcher();
        self.notify_hci();
        Ok(saved)
    }

    pub async fn machine_heartbeat(
        &self,
        mut m: domain::Machine,
    ) -> ServiceResult<(domain::Machine, Vec<String>)> {
        let now = Utc::now();
        let (mac, macs) = domain::normalize_mac_list(&m.mac_address, &m.mac_addresses);
        m.mac_address = mac;
        m.mac_addresses = macs;

        if let Ok(existing) = self.repo.get_machine(&m.machine_code).await {
            self.validate_incoming_machine_identity(&existing, &m, now)
                .await?;
            merge_existing_machine_fields(&mut m, &existing, true);
        }
        if m.name.trim().is_empty() {
            m.name = m.hostname.trim().to_string();
        }
        m.agent_status = "online".to_string();
        m.last_heartbeat_at = now;
        m.resource_history = append_resource_history(&m.resource_history, &m.resources, now);
        if m.is_hci_managed() {
            if m.hci_power_state != domain::HCI_POWER_STOPPING {
                m.hci_power_state = domain::HCI_POWER_RUNNING.to_string();
                m.hci_power_updated_at = Some(now);
                m.hci_stopped_since = None;
            }
            m.hci_boot_failures = 0;
            m.hci_backoff_until = None;
            if m.execution_status == "idle" {
                if m.hci_idle_since.is_none() {
                    m.hci_idle_since = Some(now);
                }
            } else {
                m.hci_idle_since = None;
            }
        }
        let mut updated = self.repo.upsert_machine(m).await?;
        if !updated.is_hci_managed() && self.try_claim_hci_clone(&updated.machine_code).await {
            if let Ok(reloaded) = self.repo.get_machine(&updated.machine_code).await {
                updated = reloaded;
            }
        }
        if updated.execution_status == "idle" {
            self.notify_dispatcher();
        }
        Ok((updated, Vec::new()))
    }

    pub async fn list_machines(&self) -> ServiceResult<Vec<domain::Machine>> {
        Ok(self.repo.list_machines().await?)
    }

    // --- Tasks ---

    pub async fn create_task(&self, input: CreateTaskInput) -> ServiceResult<domain::Task> {
        let proj = self.repo.get_project(&input.project_id).await?;
        let fw = self.repo.get_framework(&proj.framework_name).await?;

        let parallelism = input.parallelism.max(1);
        if parallelism > 1
            && (!proj.support_distributed || !fw.capabilities.supports_distributed())
        {
            return Err(ServiceError::InvalidInput(
                "当前项目或框架不支持分布式执行，并行数必须为 1".to_string(),
            ));
        }

        let mode = if parallelism > 1 {
            "distributed"
        } else {
            "standalone"
        };
        let timeout = if input.timeout_seconds < 0 {
            3600
        } else {
            input.timeout_seconds
        };
        let priority = if input.priority < 1 {
            1
        } else {
            input.priority.min(10)
        };

        let queue_state = if fw.capabilities.case_queue_distributed {
            if !input.retry_targets.is_empty() {
                "ready"
            } else {
                "collecting"
            }
        } else {
            "none"
        };

        let task = domain::Task {
            id: Uuid::new_v4().to_string(),
            name: input.name.trim().to_string(),
            description: input.description.trim().to_string(),
            template_id: input.template_id.trim().to_string(),
            project_id: proj.id,
            framework_name: fw.name.clone(),
            framework_snapshot: domain::FrameworkSnapshot {
                name: fw.name,
                display_name: fw.display_name,
                capabilities: fw.capabilities,
            },
            status: "queued".to_string(),
            queue_state: queue_state.to_string(),
            execution_mode: mode.to_string(),
            parallelism,
            preferred_machine_code: input.preferred_machine_code.trim().to_string(),
            target_os_types: input.target_os_types,
            branch: input.branch.trim().to_string(),
            params: input.params,
            extra_cli_args: input.extra_cli_args.trim().to_string(),
            setup_script: input.setup_script.trim().to_string(),
            setup_shell: domain::normalize_shell(&input.setup_shell).to_string(),
            setup_env: clone_clean_string_map(&input.setup_env),
            teardown_script: input.teardown_script.trim().to_string(),
            teardown_shell: domain::normalize_shell(&input.teardown_shell).to_string(),
            teardown_env: clone_clean_string_map(&input.teardown_env),
            retry_targets: input.retry_targets.clone(),
            timeout_seconds: timeout,
            priority,
            ..Default::default()
        };

        let mut created = self.repo.create_task(task).await?;

        // 重跑任务预灌用例队列，直接跳过 collect 阶段
        if queue_state == "ready" && !input.retry_targets.is_empty() {
            let seed: Vec<domain::CaseResult> = input
                .retry_targets
                .iter()
                .map(|t| {
                    let cid = if t.case_id.trim().is_empty() {
                        derive_case_id(&t.case_key)
                    } else {
                        t.case_id.trim().to_string()
                    };
                    domain::CaseResult {
                        case_id: cid,
                        case_key: t.case_key.clone(),
                        status: "pending".to_string(),
                        ..Default::default()
                    }
                })
                .collect();
            let _ = self.repo.register_cases(&created.id, &seed, true).await;
            if let Ok(refreshed) = self.repo.get_task(&created.id).await {
                created = refreshed;
            }
        }

        self.notify_dispatcher();
        self.notify_hci();
        Ok(created)
    }

    pub async fn list_cases_by_task(&self, task_id: &str) -> ServiceResult<Vec<domain::CaseResult>> {
        Ok(self.repo.list_cases_by_task(task_id).await?)
    }

    pub async fn list_allocations_by_task(
        &self,
        task_id: &str,
    ) -> ServiceResult<Vec<domain::Allocation>> {
        Ok(self.repo.list_allocations_by_task(task_id).await?)
    }

    pub async fn list_logs_by_task(&self, task_id: &str) -> ServiceResult<Vec<domain::LogBatch>> {
        Ok(self.repo.list_logs_by_task(task_id).await?)
    }

    pub async fn list_shards_by_task(
        &self,
        task_id: &str,
        kind: &str,
    ) -> ServiceResult<Vec<domain::ShardMeta>> {
        Ok(self.repo.list_shards(task_id, kind.trim()).await?)
    }

    pub async fn get_shard_by_task(
        &self,
        task_id: &str,
        shard_id: &str,
    ) -> ServiceResult<(domain::ShardMeta, Vec<u8>)> {
        Ok(self.repo.get_shard(task_id, shard_id).await?)
    }

    pub async fn get_task(&self, id: &str) -> ServiceResult<domain::Task> {
        Ok(self.repo.get_task(id).await?)
    }

    pub async fn list_tasks(&self) -> ServiceResult<Vec<domain::Task>> {
        Ok(self.repo.list_tasks().await?)
    }

    pub async fn delete_task(&self, task_id: &str) -> ServiceResult<()> {
        let task = self.repo.get_task(task_id).await?;
        if !domain::is_terminal_task_status(&task.status) {
            return Err(ServiceError::InvalidInput(
                "进行中的任务请先取消后再删除".to_string(),
            ));
        }
        Ok(self.repo.delete_task(task_id).await?)
    }

    pub async fn cancel_task(&self, task_id: &str, reason: &str) -> ServiceResult<domain::Task> {
        let mut task = self.repo.get_task(task_id).await?;
        if !domain::is_terminal_task_status(&task.status) {
            task.status = "cancelled".to_string();
            task.error_message = reason.trim().to_string();
            task.completed_at = Some(Utc::now());
            self.repo.update_task(task.clone()).await?;
            self.notify_terminal(task.clone()).await;
        }
        let _ = self.tokens.revoke_task(&task.id, "task_cancelled").await;
        let disp = self.dispatcher.read().unwrap().clone();
        if let Some(d) = disp {
            d.cancel_task_agents(&task.id, reason).await;
        }
        Ok(task)
    }

    pub async fn retry_cases(
        &self,
        source_task_id: &str,
        case_keys: &[String],
    ) -> ServiceResult<domain::Task> {
        let src = self.repo.get_task(source_task_id).await?;
        if !src.framework_snapshot.capabilities.case_retry {
            return Err(ServiceError::CapabilityDisabled);
        }
        let fw = self.repo.get_framework(&src.framework_name).await?;

        let mut targets = Vec::new();
        if case_keys.is_empty() {
            let cases = self.repo.list_cases_by_task(&src.id).await?;
            for c in cases {
                if c.status == "failed" || c.status == "error" {
                    targets.push(domain::RetryTarget {
                        case_id: c.case_id,
                        case_key: c.case_key,
                    });
                }
            }
        } else {
            for key in case_keys {
                let trimmed = key.trim();
                if !trimmed.is_empty() {
                    targets.push(domain::RetryTarget {
                        case_id: String::new(),
                        case_key: trimmed.to_string(),
                    });
                }
            }
        }
        if targets.is_empty() {
            return Err(ServiceError::InvalidInput("没有可重跑的目标用例".to_string()));
        }

        let mut next_params = src.params.clone();
        for clear_key in &fw.retry_config.clear_params {
            next_params.remove(clear_key);
        }
        for p in &fw.params {
            if p.clear_on_retry {
                next_params.remove(&p.key);
            }
        }
        for (k, v) in &fw.retry_config.override_params {
            next_params.insert(k.clone(), v.clone());
        }
        let tp = fw.retry_config.target_param.trim();
        if !tp.is_empty() {
            let keys: Vec<Value> = targets
                .iter()
                .map(|t| Value::String(t.case_key.clone()))
                .collect();
            next_params.insert(tp.to_string(), Value::Array(keys));
        }

        self.create_task(CreateTaskInput {
            name: format!("{} (重跑)", src.name),
            description: src.description,
            template_id: src.template_id,
            project_id: src.project_id,
            parallelism: src.parallelism,
            preferred_machine_code: src.preferred_machine_code,
            target_os_types: src.target_os_types,
            branch: src.branch,
            params: next_params,
            extra_cli_args: src.extra_cli_args,
            setup_script: src.setup_script,
            setup_shell: src.setup_shell,
            setup_env: src.setup_env,
            teardown_script: src.teardown_script,
            teardown_shell: src.teardown_shell,
            teardown_env: src.teardown_env,
            timeout_seconds: src.timeout_seconds,
            priority: src.priority,
            retry_targets: targets,
        })
        .await
    }

    /// 处理 PZAgent 上报的进程生命周期（含 worker 故障即时重排未完成用例 + 退出码兜底收敛）。
    pub async fn handle_execution_lifecycle(&self, input: LifecycleInput) -> ServiceResult<()> {
        let mut task = self.repo.get_task(&input.task_id).await?;
        let alloc_res = self.repo.get_allocation(&input.execution_id).await;
        let now = Utc::now();

        match input.phase.as_str() {
            "preparing" => {
                if task.status == "queued" {
                    task.status = "preparing".to_string();
                    let _ = self.repo.update_task(task).await;
                }
                if let Ok(mut alloc) = alloc_res {
                    if alloc.status == "allocated" {
                        alloc.status = "preparing".to_string();
                        let _ = self.repo.update_allocation(alloc).await;
                    }
                }
            }
            "running" => {
                if input.stage == "collect"
                    && (task.status == "queued" || task.status == "preparing")
                {
                    task.status = "collecting".to_string();
                    if task.started_at.is_none() {
                        task.started_at = Some(now);
                    }
                    let _ = self.repo.update_task(task).await;
                } else if matches!(task.status.as_str(), "queued" | "preparing" | "collecting") {
                    task.status = "running".to_string();
                    if task.started_at.is_none() {
                        task.started_at = Some(now);
                    }
                    let _ = self.repo.update_task(task).await;
                }
                if let Ok(mut alloc) = alloc_res {
                    if alloc.status == "allocated" || alloc.status == "preparing" {
                        alloc.status = "running".to_string();
                        alloc.joined_at = Some(now);
                        let _ = self.repo.update_allocation(alloc).await;
                    }
                }
            }
            "exited" => {
                let mut alloc_opt = alloc_res.ok();
                if let Some(ref mut alloc) = alloc_opt {
                    if input.batches_completed > 0 {
                        alloc.batches_completed = input.batches_completed;
                    }
                }

                // 分布式 worker 退出：归还该机尚未终态的租约用例给其他在线节点
                if let Some(mut alloc) = alloc_opt.clone().filter(|a| a.role == "worker") {
                    let _ = self
                        .repo
                        .release_allocation_batches(&task.id, &alloc.id)
                        .await;
                    if input.exit_code == Some(0) && !input.cancelled && !input.timed_out {
                        alloc.status = "released".to_string();
                    } else {
                        alloc.status = "failed".to_string();
                        let msg = input.error_message.trim();
                        alloc.failure_reason = if msg.is_empty() {
                            let stage = if input.stage.trim().is_empty() {
                                "run"
                            } else {
                                input.stage.trim()
                            };
                            if input.timed_out {
                                format!("阶段 {stage} 执行超时")
                            } else if input.cancelled {
                                "执行被取消".to_string()
                            } else {
                                format!("阶段 {stage} 执行失败 (exit_code={:?})", input.exit_code)
                            }
                        } else {
                            msg.to_string()
                        };
                    }
                    alloc.released_at = Some(now);
                    let alloc_id = alloc.id.clone();
                    let _ = self.repo.update_allocation(alloc).await;
                    let _ = self
                        .tokens
                        .revoke_allocation(&alloc_id, "worker_exited")
                        .await;
                    if let Ok(mut m) = self.repo.get_machine(&input.machine_code).await {
                        m.execution_status = "idle".to_string();
                        m.current_execution_id.clear();
                        m.current_task_id.clear();
                        m.hci_idle_since = Some(now);
                        let _ = self.repo.upsert_machine(m).await;
                    }
                    self.notify_dispatcher();
                    self.notify_hci();
                    return Ok(());
                }

                // standalone / master / aggregator 退出：按退出码兜底收敛
                if !task.framework_finalized && !domain::is_terminal_task_status(&task.status) {
                    let (status, result, msg) = domain::settle_from_process_exit(
                        &task,
                        &input.stage,
                        input.exit_code,
                        input.cancelled,
                        input.timed_out,
                        &input.error_message,
                    );
                    task.status = status.clone();
                    task.result = result;
                    if !msg.is_empty() {
                        task.error_message = msg;
                    }
                    task.completed_at = Some(now);
                    if status == "completed" && task.progress < 100 {
                        task.progress = 100;
                    }
                    let _ = self.repo.update_task(task.clone()).await;
                    self.notify_terminal(task.clone()).await;
                }
                if let Some(mut alloc) = alloc_opt {
                    alloc.status = "released".to_string();
                    alloc.released_at = Some(now);
                    let _ = self.repo.update_allocation(alloc).await;
                }
                if let Ok(mut m) = self.repo.get_machine(&input.machine_code).await {
                    m.execution_status = "idle".to_string();
                    m.current_execution_id.clear();
                    m.current_task_id.clear();
                    m.hci_idle_since = Some(now);
                    let _ = self.repo.upsert_machine(m).await;
                }
                let _ = self.tokens.revoke_task(&task.id, "owner_exited").await;
                self.notify_dispatcher();
                self.notify_hci();
            }
            _ => {}
        }
        Ok(())
    }

    pub async fn append_log_batch(&self, batch: domain::LogBatch) -> ServiceResult<i64> {
        Ok(self.repo.append_log_batch(batch).await?)
    }
}

fn append_resource_history(
    history: &[domain::ResourceSample],
    res: &domain::MachineResources,
    now: DateTime<Utc>,
) -> Vec<domain::ResourceSample> {
    if res.cpu_percent.is_none() && res.memory_percent.is_none() && res.disk_percent.is_none() {
        return history.to_vec();
    }
    let mut next = history.to_vec();
    next.push(domain::ResourceSample {
        cpu_percent: res.cpu_percent,
        memory_percent: res.memory_percent,
        disk_percent: res.disk_percent,
        disk_path: res.disk_path.clone(),
        sampled_at: now,
    });
    const MAX_SAMPLES: usize = 10;
    if next.len() > MAX_SAMPLES {
        next.drain(0..next.len() - MAX_SAMPLES);
    }
    next
}

fn merge_existing_machine_fields(
    target: &mut domain::Machine,
    existing: &domain::Machine,
    is_heartbeat: bool,
) {
    target.description = existing.description.clone();
    target.resource_history = existing.resource_history.clone();
    target.hci_cluster_id = existing.hci_cluster_id.clone();
    target.hci_vm_id = existing.hci_vm_id.clone();
    target.hci_vm_name = existing.hci_vm_name.clone();
    target.hci_power_policy = existing.effective_hci_power_policy().to_string();
    target.hci_power_state = existing.hci_power_state.clone();
    target.hci_vcpu = existing.hci_vcpu;
    target.hci_memory_mb = existing.hci_memory_mb;
    target.hci_power_updated_at = existing.hci_power_updated_at;
    target.hci_last_boot_at = existing.hci_last_boot_at;
    target.hci_idle_since = existing.hci_idle_since;
    target.hci_stopped_since = existing.hci_stopped_since;
    target.hci_boot_failures = existing.hci_boot_failures;
    target.hci_backoff_until = existing.hci_backoff_until;
    target.hci_last_error = existing.hci_last_error.clone();
    target.hci_console_active_until = existing.hci_console_active_until;
    target.hci_template_id = existing.hci_template_id.clone();
    target.hci_is_cloned = existing.hci_is_cloned;
    target.hci_name_locked = existing.hci_name_locked;

    if existing.hci_name_locked || !existing.name.trim().is_empty() {
        target.name = existing.name.clone();
    }
    if is_heartbeat {
        target.os_type = existing.os_type.clone();
        target.os_raw = existing.os_raw.clone();
        target.arch = existing.arch.clone();
        target.agent_version = existing.agent_version.clone();
    }
    if target.mac_address.is_empty() && target.mac_addresses.is_empty() {
        target.mac_address = existing.mac_address.clone();
        target.mac_addresses = existing.mac_addresses.clone();
    }
}

pub(crate) fn clone_clean_string_map(m: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (k, v) in m {
        let k = k.trim();
        if !k.is_empty() {
            out.insert(k.to_string(), v.clone());
        }
    }
    out
}
