use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, RwLock};
use tokio::sync::broadcast;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::domain;
use crate::hci::CloneService;
use crate::service::open_run_service::derive_case_id;
use crate::service::{
    aggregate_shards_to_allure_server, resolve_project_branch_commit, AllureServerOutcome,
    CredentialService, Dispatcher, NotifierService, ServiceError, ServiceResult, TokenService,
};
use crate::store::Store;

type WakeFn = Arc<dyn Fn() + Send + Sync>;

/// 目标机 PZAgent 上报的内置 RFB 控制台运行时元数据（仅存内存，严禁暴露给前端或落明文库）。
#[derive(Debug, Clone, Default)]
pub struct AgentConsoleMeta {
    pub rfb_available: bool,
    pub console_token: String,
}

/// BridgeService 负责项目/任务基础操作、机器注册心跳与 PZAgent 生命周期接收（含平台原生 xrun 租约回收）。
pub struct BridgeService {
    repo: Arc<dyn Store>,
    tokens: Arc<TokenService>,
    credentials: RwLock<Option<Arc<CredentialService>>>,
    dispatcher: RwLock<Option<Arc<Dispatcher>>>,
    notifier: RwLock<Option<Arc<NotifierService>>>,
    hci_wake: RwLock<Option<WakeFn>>,
    hci_clone: RwLock<Option<Arc<CloneService>>>,
    log_streams: RwLock<HashMap<String, broadcast::Sender<domain::LogBatch>>>,
    agent_console_meta: RwLock<HashMap<String, AgentConsoleMeta>>,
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
pub struct BatchDeleteResultItem {
    pub machine_code: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub advertise_host: String,
    pub ok: bool,
    #[serde(default)]
    pub hci_deleted: bool,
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
    pub git_commit: String,
    #[serde(default)]
    pub params: BTreeMap<String, Value>,
    #[serde(default)]
    pub extra_cli_args: String,
    #[serde(default)]
    pub template_pre_clone_script: String,
    #[serde(default)]
    pub template_pre_clone_shell: String,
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
    pub git_commit: String,
}

impl BridgeService {
    pub fn new(repo: Arc<dyn Store>, tokens: Arc<TokenService>) -> Self {
        Self {
            repo,
            tokens,
            credentials: RwLock::new(None),
            dispatcher: RwLock::new(None),
            notifier: RwLock::new(None),
            hci_wake: RwLock::new(None),
            hci_clone: RwLock::new(None),
            log_streams: RwLock::new(HashMap::new()),
            agent_console_meta: RwLock::new(HashMap::new()),
        }
    }

    /// 记录 PZAgent 通过注册/心跳同步的内置 RFB 可用性与鉴权票据（仅存于服务端内存）。
    pub fn update_agent_console_meta(
        &self,
        machine_code: &str,
        rfb_available: bool,
        console_token: &str,
    ) {
        let code = machine_code.trim();
        if code.is_empty() {
            return;
        }
        let mut map = self.agent_console_meta.write().unwrap();
        if !rfb_available {
            map.insert(
                code.to_string(),
                AgentConsoleMeta {
                    rfb_available: false,
                    console_token: String::new(),
                },
            );
            return;
        }
        let token = console_token.trim();
        let entry = map.entry(code.to_string()).or_default();
        entry.rfb_available = true;
        if !token.is_empty() {
            entry.console_token = token.to_string();
        }
    }

    pub fn get_agent_console_meta(&self, machine_code: &str) -> Option<AgentConsoleMeta> {
        self.agent_console_meta
            .read()
            .unwrap()
            .get(machine_code.trim())
            .cloned()
    }

    /// 订阅指定任务的实时日志广播通道（用于 SSE 毫秒级直推）。
    pub fn subscribe_task_logs(&self, task_id: &str) -> broadcast::Receiver<domain::LogBatch> {
        if let Some(tx) = self.log_streams.read().unwrap().get(task_id) {
            return tx.subscribe();
        }
        let mut map = self.log_streams.write().unwrap();
        let tx = map
            .entry(task_id.to_string())
            .or_insert_with(|| broadcast::channel(256).0);
        tx.subscribe()
    }

    fn publish_task_log(&self, batch: domain::LogBatch) {
        let task_id = batch.task_id.clone();
        let should_prune = {
            let map = self.log_streams.read().unwrap();
            match map.get(&task_id) {
                Some(tx) => {
                    if tx.receiver_count() == 0 {
                        true
                    } else {
                        let _ = tx.send(batch);
                        false
                    }
                }
                None => false,
            }
        };
        if should_prune {
            let mut map = self.log_streams.write().unwrap();
            if map.get(&task_id).is_some_and(|tx| tx.receiver_count() == 0) {
                map.remove(&task_id);
            }
        }
    }

    pub fn set_dispatcher(&self, d: Arc<Dispatcher>) {
        *self.dispatcher.write().unwrap() = Some(d);
    }

    pub fn set_credentials(&self, c: Arc<CredentialService>) {
        *self.credentials.write().unwrap() = Some(c);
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

    async fn trigger_hci_task_stopped(&self, task: &domain::Task) {
        let clone_svc = self.hci_clone.read().unwrap().clone();
        if let Some(svc) = clone_svc {
            let destroy_claimed = domain::is_aborted_task_status(&task.status);
            let reason = if !task.error_message.trim().is_empty() {
                task.error_message.trim().to_string()
            } else {
                format!("任务状态变更为 {}", task.status)
            };
            svc.on_task_stopped(&task.id, destroy_claimed, &reason).await;
        }
    }

    async fn notify_terminal(&self, task: domain::Task) {
        self.trigger_hci_task_stopped(&task).await;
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
        let saved = self.repo.update_project(proj).await?;
        self.notify_dispatcher();
        self.notify_hci();
        Ok(saved)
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
        if m.execution_status == "deleting" && execution_status != "deleting" {
            return Err(ServiceError::InvalidInput(
                "该机器正在删除中，无法修改状态".to_string(),
            ));
        }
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

    /// 为指定 AI 会话占用排障测试机：
    /// - 若已被另一 AI 会话占用则返回 Conflict；
    /// - 置入维护模式并记录 `ai_diag_session_id` 与 `ai_diag_idle_ttl_minutes`；
    /// - **清除待销毁倒计时 `hci_auto_destroy_at`**（倒计时仅在释放占用后重新开始计算）。
    pub async fn acquire_ai_diagnostic_lease(
        &self,
        machine_code: &str,
        session_id: &str,
        idle_ttl_minutes: i32,
    ) -> ServiceResult<domain::Machine> {
        let mut m = self.repo.get_machine(machine_code).await?;
        if m.execution_status == "deleting" {
            return Err(ServiceError::InvalidInput(
                "该机器正在删除中，无法占用".to_string(),
            ));
        }
        let sid = session_id.trim();
        let owner = if sid.is_empty() { "ai-session" } else { sid };
        if !m.ai_diag_session_id.trim().is_empty() && m.ai_diag_session_id != owner {
            return Err(ServiceError::Conflict(format!(
                "机器 {} 正被另一 AI 会话（{}）占用中",
                m.machine_code, m.ai_diag_session_id
            )));
        }
        let now = Utc::now();
        let ttl = idle_ttl_minutes.clamp(
            crate::hci::AI_DIAGNOSTIC_MIN_TTL_MINUTES,
            crate::hci::AI_DIAGNOSTIC_MAX_TTL_MINUTES,
        );
        m.execution_status = "maintenance".to_string();
        m.hci_idle_since = None;
        m.ai_diag_session_id = owner.to_string();
        m.ai_diag_acquired_at = Some(now);
        m.ai_diag_released_at = None;
        m.ai_diag_idle_ttl_minutes = ttl;
        // 已被 AI 会话占用时取消/暂停销毁倒计时，销毁计时仅从 AI 释放占用后开始
        m.hci_auto_destroy_at = None;
        let saved = self.repo.upsert_machine(m).await?;
        Ok(saved)
    }

    /// 回滚因开机失败等原因中断的 AI 排障预占用，恢复机器原先的租期与执行状态。
    pub async fn rollback_ai_diagnostic_lease(
        &self,
        machine_code: &str,
        expected_session_id: &str,
        prev_execution_status: &str,
        prev_session_id: &str,
        prev_acquired_at: Option<DateTime<Utc>>,
        prev_released_at: Option<DateTime<Utc>>,
        prev_auto_destroy_at: Option<DateTime<Utc>>,
    ) -> ServiceResult<()> {
        let mut m = self.repo.get_machine(machine_code).await?;
        if !expected_session_id.trim().is_empty()
            && !m.ai_diag_session_id.trim().is_empty()
            && m.ai_diag_session_id != expected_session_id.trim()
        {
            return Ok(());
        }
        m.execution_status = if !prev_execution_status.trim().is_empty() {
            prev_execution_status.to_string()
        } else if m.agent_status == "online" {
            "idle".to_string()
        } else {
            "unknown".to_string()
        };
        m.ai_diag_session_id = prev_session_id.to_string();
        m.ai_diag_acquired_at = prev_acquired_at;
        m.ai_diag_released_at = prev_released_at;
        m.hci_auto_destroy_at = prev_auto_destroy_at;
        let _ = self.repo.upsert_machine(m).await?;
        Ok(())
    }

    /// 释放 AI 会话对排障测试机的占用（不主动销毁虚拟机）：
    /// - 若指定了 `session_id` 且当前由另一 AI 会话占用，则拒绝越权释放；
    /// - **克隆机**：保留维护态供其他 AI 会话温热复用，并从此刻（释放占用时刻）起设置 `hci_auto_destroy_at = now + idle_ttl`，到期前无新 AI 会话占用则自动销毁；
    /// - **常驻机**：退出维护模式恢复为 `idle` 重新参与常规调度。
    pub async fn release_ai_diagnostic_lease(
        &self,
        machine_code: &str,
        session_id: &str,
        idle_ttl_override: Option<i32>,
    ) -> ServiceResult<domain::Machine> {
        let mut m = self.repo.get_machine(machine_code).await?;
        if m.execution_status == "deleting" {
            return Err(ServiceError::InvalidInput(
                "该机器正在删除中，无需释放".to_string(),
            ));
        }
        let sid = session_id.trim();
        if !sid.is_empty()
            && !m.ai_diag_session_id.trim().is_empty()
            && m.ai_diag_session_id != sid
        {
            return Err(ServiceError::Conflict(format!(
                "机器 {} 当前由另一 AI 会话（{}）占用，不可越权释放",
                m.machine_code, m.ai_diag_session_id
            )));
        }

        let now = Utc::now();
        m.ai_diag_session_id.clear();
        m.ai_diag_acquired_at = None;
        m.ai_diag_released_at = Some(now);

        let notify_pool = if m.hci_is_cloned {
            let base_ttl = idle_ttl_override
                .filter(|&v| v > 0)
                .or_else(|| (m.ai_diag_idle_ttl_minutes > 0).then_some(m.ai_diag_idle_ttl_minutes))
                .unwrap_or(crate::hci::AI_DIAGNOSTIC_DEFAULT_TTL_MINUTES)
                .clamp(
                    crate::hci::AI_DIAGNOSTIC_MIN_TTL_MINUTES,
                    crate::hci::AI_DIAGNOSTIC_MAX_TTL_MINUTES,
                );
            m.ai_diag_idle_ttl_minutes = base_ttl;
            m.execution_status = "maintenance".to_string();
            m.hci_idle_since = None;
            m.hci_auto_destroy_at = Some(now + chrono::Duration::minutes(base_ttl as i64));
            false
        } else {
            m.hci_auto_destroy_at = None;
            if m.agent_status == "online" {
                m.execution_status = "idle".to_string();
                if m.hci_idle_since.is_none() {
                    m.hci_idle_since = Some(now);
                }
                true
            } else {
                m.execution_status = "unknown".to_string();
                false
            }
        };

        let saved = self.repo.upsert_machine(m).await?;
        if notify_pool {
            self.notify_dispatcher();
            self.notify_hci();
        }
        Ok(saved)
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
            self.notify_dispatcher();
            self.notify_hci();
        }
        Ok(self.enrich_machine("", saved).await.unwrap_or_default())
    }

    pub async fn delete_machine(&self, machine_code: &str) -> ServiceResult<()> {
        let _ = self.delete_machine_with_actor(machine_code, "").await?;
        Ok(())
    }

    /// 删除测试机记录；若该机器由超融合动态克隆生成，则同步先断电并彻底删除超融合虚拟机（`force=true`，不进入回收站）。
    /// 返回 `Ok(true)` 表示同时彻底删除了超融合克隆虚拟机，`Ok(false)` 表示仅删除平台测试机记录。
    pub async fn delete_machine_with_actor(
        &self,
        machine_code: &str,
        user_id: &str,
    ) -> ServiceResult<bool> {
        let machine = self.repo.get_machine(machine_code).await?;
        if let Ok(active_allocs) = self.repo.list_active_allocations().await {
            if active_allocs.iter().any(|a| a.machine_code == machine_code) {
                return Err(ServiceError::InvalidInput(
                    "该机器当前持有活跃任务租约，请先取消任务后再删除".to_string(),
                ));
            }
        }
        if machine.hci_is_cloned && machine.is_hci_managed() {
            let clone_svc = self.hci_clone.read().unwrap().clone();
            if let Some(svc) = clone_svc {
                match self.repo.get_hci_cluster(&machine.hci_cluster_id).await {
                    Ok(_) => {
                        svc.destroy_cloned_machine_now(
                            machine_code,
                            true,
                            "删除测试机时一并彻底删除超融合克隆虚拟机",
                            user_id,
                            "machine_delete",
                        )
                        .await
                        .map_err(|e| {
                            ServiceError::InvalidInput(format!(
                                "删除超融合克隆虚拟机失败: {e}"
                            ))
                        })?;
                        return Ok(true);
                    }
                    Err(crate::store::StoreError::NotFound) => {
                        tracing::warn!(
                            machine_code = %machine_code,
                            cluster_id = %machine.hci_cluster_id,
                            vm_id = %machine.hci_vm_id,
                            "关联超融合集群已不存在，仅清理平台测试机记录"
                        );
                    }
                    Err(err) => return Err(err.into()),
                }
            }
        }
        self.repo.delete_machine(machine_code).await?;
        Ok(false)
    }

    /// 批量删除测试机：
    /// - 对超融合动态克隆机，按集群分组执行「先原生批量断电关机 → 再并发彻底删除（不进回收站）」并清理平台记录；
    /// - 对非克隆测试机，直接清理平台记录；
    /// - 持有活跃任务租约的机器会被单独安全跳过并返回错误原因，不阻塞其余机器。
    pub async fn batch_delete_machines_with_actor(
        &self,
        machine_codes: &[String],
        user_id: &str,
    ) -> Vec<BatchDeleteResultItem> {
        let active_allocs = self
            .repo
            .list_active_allocations()
            .await
            .unwrap_or_default();
        let active_codes: HashSet<String> = active_allocs
            .into_iter()
            .map(|a| a.machine_code)
            .collect();

        let mut ordered_codes: Vec<String> = Vec::with_capacity(machine_codes.len());
        let mut seen: HashSet<String> = HashSet::new();
        for raw in machine_codes {
            let code = raw.trim();
            if !code.is_empty() && seen.insert(code.to_string()) {
                ordered_codes.push(code.to_string());
            }
        }

        let clone_svc = self.hci_clone.read().unwrap().clone();
        let mut by_code: HashMap<String, BatchDeleteResultItem> = HashMap::new();
        let mut cloned_codes: Vec<String> = Vec::new();
        let mut cloned_meta: HashMap<String, (String, String)> = HashMap::new();

        for code in &ordered_codes {
            let Ok(m) = self.repo.get_machine(code).await else {
                by_code.insert(
                    code.clone(),
                    BatchDeleteResultItem {
                        machine_code: code.clone(),
                        ok: false,
                        error: "机器不存在".into(),
                        ..Default::default()
                    },
                );
                continue;
            };
            let display_name = m.display_name().to_string();
            let host = m.advertise_host.clone();
            if active_codes.contains(&m.machine_code) {
                by_code.insert(
                    code.clone(),
                    BatchDeleteResultItem {
                        machine_code: code.clone(),
                        name: display_name,
                        advertise_host: host,
                        ok: false,
                        hci_deleted: false,
                        error: "该机器当前持有活跃任务租约，请先取消任务后再删除".into(),
                    },
                );
                continue;
            }
            if m.hci_is_cloned && m.is_hci_managed() {
                if clone_svc.is_some() {
                    match self.repo.get_hci_cluster(&m.hci_cluster_id).await {
                        Ok(_) => {
                            cloned_codes.push(code.clone());
                            cloned_meta.insert(code.clone(), (display_name, host));
                            continue;
                        }
                        Err(crate::store::StoreError::NotFound) => {
                            tracing::warn!(
                                machine_code = %code,
                                cluster_id = %m.hci_cluster_id,
                                vm_id = %m.hci_vm_id,
                                "关联超融合集群已不存在，仅清理平台测试机记录"
                            );
                        }
                        Err(err) => {
                            by_code.insert(
                                code.clone(),
                                BatchDeleteResultItem {
                                    machine_code: code.clone(),
                                    name: display_name,
                                    advertise_host: host,
                                    ok: false,
                                    hci_deleted: false,
                                    error: format!("读取关联超融合集群失败: {err}"),
                                },
                            );
                            continue;
                        }
                    }
                }
            }
            match self.repo.delete_machine(code).await {
                Ok(()) => {
                    by_code.insert(
                        code.clone(),
                        BatchDeleteResultItem {
                            machine_code: code.clone(),
                            name: display_name,
                            advertise_host: host,
                            ok: true,
                            hci_deleted: false,
                            error: String::new(),
                        },
                    );
                }
                Err(err) => {
                    by_code.insert(
                        code.clone(),
                        BatchDeleteResultItem {
                            machine_code: code.clone(),
                            name: display_name,
                            advertise_host: host,
                            ok: false,
                            hci_deleted: false,
                            error: format!("删除测试机失败: {err}"),
                        },
                    );
                }
            }
        }

        if !cloned_codes.is_empty() {
            if let Some(svc) = clone_svc {
                let outcomes = svc
                    .destroy_cloned_machines_batch(
                        &cloned_codes,
                        true,
                        "批量删除测试机时一并彻底删除超融合克隆虚拟机",
                        user_id,
                        "machine_batch_delete",
                    )
                    .await;
                for out in outcomes {
                    let (name, host) = cloned_meta
                        .get(&out.machine_code)
                        .cloned()
                        .unwrap_or_default();
                    by_code.insert(
                        out.machine_code.clone(),
                        BatchDeleteResultItem {
                            machine_code: out.machine_code,
                            name,
                            advertise_host: host,
                            ok: out.ok,
                            hci_deleted: out.ok,
                            error: out.error,
                        },
                    );
                }
            }
        }

        ordered_codes
            .into_iter()
            .filter_map(|c| by_code.remove(&c))
            .collect()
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
        if mode != "keep" && results.iter().any(|r| r.ok) {
            self.notify_dispatcher();
            self.notify_hci();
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
        let console_meta = self.agent_console_meta.read().unwrap().clone();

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
                m.agent_rfb_available = m.agent_status == "online"
                    && !m.advertise_host.trim().is_empty()
                    && m.api_port > 0
                    && console_meta
                        .get(&m.machine_code)
                        .is_some_and(|meta| meta.rfb_available);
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

        let mut same_running_instance = false;
        let mut preserve_deleting = false;
        let mut preserve_ai_diag = false;
        let mut needs_agent_maint_sync = false;
        if let Ok(existing) = self.repo.get_machine(&m.machine_code).await {
            self.validate_incoming_machine_identity(&existing, &m, now)
                .await?;
            preserve_deleting = existing.execution_status == "deleting";
            preserve_ai_diag = !existing.ai_diag_session_id.trim().is_empty();
            same_running_instance = !existing.agent_instance_id.is_empty()
                && existing.agent_instance_id == m.agent_instance_id;
            merge_existing_machine_fields(&mut m, &existing, false);
            if preserve_deleting {
                m.execution_status = "deleting".to_string();
                m.current_execution_id.clear();
                m.current_task_id.clear();
                m.hci_idle_since = None;
            } else if preserve_ai_diag {
                // AI 排障预占用/唤醒开机上线时，保持维护模式避免被调度器抢占分派常规任务
                if m.execution_status != "maintenance" {
                    needs_agent_maint_sync = true;
                }
                m.execution_status = "maintenance".to_string();
                m.hci_idle_since = None;
            } else if same_running_instance && m.execution_status.is_empty() {
                // 同一存活 Agent 实例因 DHCP IP 或主机名变更自愈重注册，保留当前执行状态与租约
                m.execution_status = existing.execution_status.clone();
                m.current_execution_id = existing.current_execution_id.clone();
                m.current_task_id = existing.current_task_id.clone();
            }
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
            } else if preserve_deleting || preserve_ai_diag {
                m.hci_idle_since = None;
            }
        }
        let mut saved = self.repo.upsert_machine(m).await?;
        if needs_agent_maint_sync
            && !saved.advertise_host.trim().is_empty()
            && saved.api_port > 0
        {
            let host = saved.advertise_host.trim().to_string();
            let port = saved.api_port;
            let mc = saved.machine_code.clone();
            let sid = saved.ai_diag_session_id.clone();
            tokio::spawn(async move {
                let base = if host.contains(':') && !host.starts_with('[') {
                    format!("http://[{host}]:{port}")
                } else {
                    format!("http://{host}:{port}")
                };
                let url = format!("{base}/api/v1/agent/maintenance");
                let client = reqwest::Client::builder()
                    .no_proxy()
                    .timeout(std::time::Duration::from_secs(10))
                    .build()
                    .unwrap_or_else(|_| reqwest::Client::new());
                let _ = client
                    .post(&url)
                    .json(&serde_json::json!({
                        "enabled": true,
                        "reason": format!("AI 会话 {sid} 排障唤醒测试机，自动保持维护模式"),
                    }))
                    .send()
                    .await;
                tracing::debug!(machine_code = %mc, session_id = %sid, "已同步维护模式至刚唤醒的 AI 排障机");
            });
        }
        if !saved.hci_is_cloned
            && !preserve_deleting
            && self.try_claim_hci_clone(&saved.machine_code).await
        {
            if let Ok(reloaded) = self.repo.get_machine(&saved.machine_code).await {
                saved = reloaded;
            }
        }

        // 仅当 Agent 进程确实重启（agent_instance_id 变化）且以 idle 状态注册时，回收旧活跃租约
        if !same_running_instance && saved.execution_status == "idle" {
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

        let mut preserve_deleting = false;
        let mut was_online_idle = false;
        if let Ok(existing) = self.repo.get_machine(&m.machine_code).await {
            self.validate_incoming_machine_identity(&existing, &m, now)
                .await?;
            was_online_idle =
                existing.agent_status == "online" && existing.execution_status == "idle";
            preserve_deleting = existing.execution_status == "deleting";
            let preserve_ai_diag = !existing.ai_diag_session_id.trim().is_empty();
            merge_existing_machine_fields(&mut m, &existing, true);
            if preserve_deleting {
                m.execution_status = "deleting".to_string();
                m.current_execution_id.clear();
                m.current_task_id.clear();
                m.hci_idle_since = None;
            } else if preserve_ai_diag {
                m.execution_status = "maintenance".to_string();
                m.hci_idle_since = None;
            }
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
        let mut claimed_clone = false;
        if !updated.is_hci_managed()
            && !preserve_deleting
            && self.try_claim_hci_clone(&updated.machine_code).await
        {
            claimed_clone = true;
            if let Ok(reloaded) = self.repo.get_machine(&updated.machine_code).await {
                updated = reloaded;
            }
        }
        // 仅在机器新上线、状态转为 idle 或刚完成克隆认领时主动唤醒调度器，避免数百台空闲机周期心跳引发高频空转
        if updated.execution_status == "idle" && (!was_online_idle || claimed_clone) {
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

        let pref_code = input.preferred_machine_code.trim();
        if !pref_code.is_empty() {
            if let Ok(pm) = self.repo.get_machine(pref_code).await {
                if pm.execution_status == "deleting" {
                    return Err(ServiceError::InvalidInput(format!(
                        "指定执行机器「{}」正在删除中，无法接受新任务",
                        pm.display_name()
                    )));
                }
            }
        }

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

        let branch_trimmed = input.branch.trim().to_string();
        let mut resolved_git_commit = domain::normalize_git_commit(&input.git_commit);
        if resolved_git_commit.is_empty() && !proj.repository.trim().is_empty() {
            let creds = self.credentials.read().unwrap().clone();
            match resolve_project_branch_commit(&proj, creds.as_deref(), &branch_trimmed).await {
                Ok(sha) if !sha.is_empty() => {
                    resolved_git_commit = sha;
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(
                        project_id = %proj.id,
                        branch = %branch_trimmed,
                        error = %err,
                        "创建任务时解析远端 Git Commit 失败，将等待 PZAgent 同步代码后回报实际 HEAD"
                    );
                }
            }
        }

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
            branch: branch_trimmed,
            git_commit: resolved_git_commit,
            params: input.params,
            extra_cli_args: input.extra_cli_args.trim().to_string(),
            template_pre_clone_script: input.template_pre_clone_script.trim().to_string(),
            template_pre_clone_shell: domain::normalize_shell(&input.template_pre_clone_shell)
                .to_string(),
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

    pub async fn list_cases_by_task_page(
        &self,
        task_id: &str,
        query: &domain::CasePageQuery,
    ) -> ServiceResult<domain::CasePageResult> {
        Ok(self.repo.list_cases_by_task_page(task_id, query).await?)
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

    pub async fn query_logs_by_task(
        &self,
        task_id: &str,
        query: &domain::LogQuery,
    ) -> ServiceResult<domain::LogPageResult> {
        Ok(self.repo.query_logs_by_task(task_id, query).await?)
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

    pub async fn list_tasks_page(
        &self,
        query: &domain::TaskPageQuery,
    ) -> ServiceResult<domain::TaskPageResult> {
        Ok(self.repo.list_tasks_page(query).await?)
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
        // 第一时间触发克隆取消令牌，立即中断在途模板机执行/克隆等待
        let hci_clone = self.hci_clone.read().unwrap().clone();
        if let Some(svc) = hci_clone {
            svc.cancel_task_token(&task.id);
        }
        let transitioned = !domain::is_terminal_task_status(&task.status);
        if transitioned {
            task.status = "cancelled".to_string();
            task.error_message = reason.trim().to_string();
            task.completed_at = Some(Utc::now());
            self.repo.update_task(task.clone()).await?;
        }
        let _ = self.tokens.revoke_task(&task.id, "task_cancelled").await;
        let disp = self.dispatcher.read().unwrap().clone();
        if let Some(d) = disp {
            d.cancel_task_agents(&task.id, reason).await;
        }
        if transitioned {
            self.notify_terminal(task.clone()).await;
        } else if domain::is_aborted_task_status(&task.status) {
            self.trigger_hci_task_stopped(&task).await;
        }
        Ok(task)
    }

    pub async fn retry_cases(
        &self,
        source_task_id: &str,
        case_keys: &[String],
    ) -> ServiceResult<domain::Task> {
        let mode = if case_keys.is_empty() {
            "failed"
        } else {
            "selected"
        };
        self.retry_task(source_task_id, case_keys, mode).await
    }

    pub async fn retry_task(
        &self,
        source_task_id: &str,
        case_keys: &[String],
        mode: &str,
    ) -> ServiceResult<domain::Task> {
        let src = self.repo.get_task(source_task_id).await?;
        let raw_mode = mode.trim().to_ascii_lowercase();
        let cleaned_keys: Vec<String> = case_keys
            .iter()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
            .collect();
        let effective_mode = if raw_mode.is_empty() {
            if cleaned_keys.is_empty() {
                "full"
            } else {
                "selected"
            }
        } else {
            raw_mode.as_str()
        };

        let (next_params, targets) = match effective_mode {
            "full" => (src.params.clone(), src.retry_targets.clone()),
            "failed" | "selected" => {
                if !src.framework_snapshot.capabilities.case_retry {
                    return Err(ServiceError::CapabilityDisabled);
                }
                let fw = self.repo.get_framework(&src.framework_name).await?;
                let mut targets = Vec::new();
                if effective_mode == "failed" {
                    let cases = self.repo.list_cases_by_task(&src.id).await?;
                    for c in cases {
                        if c.status == "failed" || c.status == "error" {
                            targets.push(domain::RetryTarget {
                                case_id: c.case_id,
                                case_key: c.case_key,
                            });
                        }
                    }
                    if targets.is_empty() {
                        return Err(ServiceError::InvalidInput(
                            "没有可重跑的失败或错误用例".to_string(),
                        ));
                    }
                } else {
                    for key in cleaned_keys {
                        targets.push(domain::RetryTarget {
                            case_id: String::new(),
                            case_key: key,
                        });
                    }
                    if targets.is_empty() {
                        return Err(ServiceError::InvalidInput(
                            "请选择至少一个要重跑的用例".to_string(),
                        ));
                    }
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
                (next_params, targets)
            }
            other => {
                return Err(ServiceError::InvalidInput(format!(
                    "不支持的重跑模式: {other}"
                )));
            }
        };

        let base_name = src.name.trim_end();
        let next_name = if base_name.ends_with("(重跑)") {
            base_name.to_string()
        } else {
            format!("{base_name} (重跑)")
        };

        self.create_task(CreateTaskInput {
            name: next_name,
            description: src.description,
            template_id: src.template_id,
            project_id: src.project_id,
            parallelism: src.parallelism,
            preferred_machine_code: src.preferred_machine_code,
            target_os_types: src.target_os_types,
            branch: src.branch,
            git_commit: String::new(),
            params: next_params,
            extra_cli_args: src.extra_cli_args,
            template_pre_clone_script: src.template_pre_clone_script,
            template_pre_clone_shell: src.template_pre_clone_shell,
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

    /// 处理 PZAgent 上报的进程生命周期（含 worker 故障即时重排未完成用例 + 退出码兜底收敛 + Git Commit 回填）。
    pub async fn handle_execution_lifecycle(&self, input: LifecycleInput) -> ServiceResult<()> {
        let reported_commit = domain::normalize_git_commit(&input.git_commit);
        if !reported_commit.is_empty() {
            let _ = self
                .repo
                .update_task_git_commit(&input.task_id, &reported_commit)
                .await;
        }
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

                // 分布式 worker 退出：归还该机尚未终态的租约用例给其他在线节点；
                // 若在用例收集阶段 (stage=collect) 执行失败/超时，严禁继续执行，立即中止整次任务并取消全部执行机。
                if let Some(mut alloc) = alloc_opt.clone().filter(|a| a.role == "worker") {
                    let _ = self
                        .repo
                        .release_allocation_batches(&task.id, &alloc.id)
                        .await;
                    let collect_failed = input.stage.eq_ignore_ascii_case("collect")
                        && !input.cancelled
                        && (input.exit_code != Some(0) || input.timed_out);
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
                    let fail_reason_snapshot = alloc.failure_reason.clone();
                    let _ = self.repo.update_allocation(alloc).await;
                    let _ = self
                        .tokens
                        .revoke_allocation(&alloc_id, "worker_exited")
                        .await;
                    if let Ok(mut m) = self.repo.get_machine(&input.machine_code).await {
                        if m.execution_status != "deleting" {
                            m.execution_status = "idle".to_string();
                            m.hci_idle_since = Some(now);
                        } else {
                            m.hci_idle_since = None;
                        }
                        m.current_execution_id.clear();
                        m.current_task_id.clear();
                        let _ = self.repo.upsert_machine(m).await;
                    }

                    if collect_failed {
                        let hci_clone = self.hci_clone.read().unwrap().clone();
                        if let Some(svc) = hci_clone {
                            svc.cancel_task_token(&task.id);
                        }
                        let abort_reason = if fail_reason_snapshot.contains("收集") {
                            format!(
                                "{}（执行机 {}），已中止整次任务",
                                fail_reason_snapshot, input.machine_code
                            )
                        } else {
                            format!(
                                "用例收集失败（执行机 {}）：{}，已中止整次任务",
                                input.machine_code, fail_reason_snapshot
                            )
                        };
                        let transitioned = !domain::is_terminal_task_status(&task.status);
                        if transitioned {
                            task.status = "error".to_string();
                            task.result = "error".to_string();
                            task.error_message = abort_reason.clone();
                            task.completed_at = Some(now);
                            let _ = self.repo.update_task(task.clone()).await;
                        }
                        let _ = self.tokens.revoke_task(&task.id, "collect_failed").await;
                        let disp = self.dispatcher.read().unwrap().clone();
                        if let Some(d) = disp {
                            d.cancel_task_agents(&task.id, &abort_reason).await;
                        }
                        if transitioned {
                            self.notify_terminal(task.clone()).await;
                        } else {
                            self.trigger_hci_task_stopped(&task).await;
                        }
                    }

                    self.notify_dispatcher();
                    self.notify_hci();
                    return Ok(());
                }

                // standalone / master / aggregator 退出：按退出码兜底收敛
                let is_aggregator = alloc_opt
                    .as_ref()
                    .is_some_and(|a| a.role == "aggregator")
                    || task.status == "aggregating"
                    || input.stage.eq_ignore_ascii_case("aggregate");

                let agg_ok = input.exit_code == Some(0) && !input.cancelled && !input.timed_out;
                let agg_fail_reason = if is_aggregator && !agg_ok && !input.cancelled {
                    let msg = input.error_message.trim();
                    if !msg.is_empty() {
                        msg.to_string()
                    } else if input.timed_out {
                        "聚合命令执行超时".to_string()
                    } else {
                        format!("聚合命令执行失败 (exit_code={:?})", input.exit_code)
                    }
                } else {
                    String::new()
                };

                let mut spawned_standalone_allure_agg = false;
                if !task.framework_finalized && !domain::is_terminal_task_status(&task.status) {
                    if is_aggregator {
                        if input.cancelled {
                            task.status = "cancelled".to_string();
                            task.result = "failed".to_string();
                            if !input.error_message.trim().is_empty() {
                                task.error_message = input.error_message.trim().to_string();
                            }
                            task.completed_at = Some(now);
                        } else {
                            // 报告合并失败不算任务失败：始终按用例统计收敛为 completed + passed/failed
                            let (total, passed, failed, errored, skipped) =
                                match self.repo.summarize_task_cases(&task.id).await {
                                    Ok(s) if s.total > 0 => {
                                        (s.total, s.passed, s.failed, s.errored, s.skipped)
                                    }
                                    _ => (
                                        task.total_cases,
                                        task.passed_cases,
                                        task.failed_cases,
                                        task.error_cases,
                                        task.skipped_cases,
                                    ),
                                };
                            task.total_cases = total;
                            task.passed_cases = passed;
                            task.failed_cases = failed;
                            task.error_cases = errored;
                            task.skipped_cases = skipped;
                            task.status = "completed".to_string();
                            task.result = if failed > 0 || errored > 0 {
                                "failed".to_string()
                            } else {
                                "passed".to_string()
                            };
                            task.progress = 100;
                            task.completed_at = Some(now);
                            let base_summary = format!(
                                "共 {total} 条用例：通过 {passed}，失败 {failed}，错误 {errored}，跳过 {skipped}"
                            );
                            task.summary = if !agg_fail_reason.is_empty() {
                                format!(
                                    "{base_summary}；报告合并失败（不影响任务结果）：{agg_fail_reason}"
                                )
                            } else {
                                base_summary
                            };
                        }
                        let _ = self.repo.update_task(task.clone()).await;
                        self.notify_terminal(task.clone()).await;
                    } else {
                        let (status, result, msg) = domain::settle_from_process_exit(
                            &task,
                            &input.stage,
                            input.exit_code,
                            input.cancelled,
                            input.timed_out,
                            &input.error_message,
                        );

                        // 单机模式启用了 shard_artifacts 且配置为 Allure Server 时，异步由平台推送报告且不阻断执行机释放
                        let allure_srv_cfg = if !input.cancelled
                            && !matches!(
                                input.stage.trim().to_ascii_lowercase().as_str(),
                                "git" | "setup" | "collect"
                            )
                            && task.framework_snapshot.capabilities.shard_artifacts
                            && task.result_url.is_empty()
                        {
                            if let Ok(fw) = self.repo.get_framework(&task.framework_name).await {
                                let mut spec = fw.execution_spec;
                                if let Ok(proj) = self.repo.get_project(&task.project_id).await {
                                    spec = spec.merge_with(&proj.execution_spec_override);
                                }
                                match spec.effective_aggregate_mode() {
                                    domain::EffectiveAggregateMode::AllureServer { url, version } => {
                                        Some((url, version))
                                    }
                                    _ => None,
                                }
                            } else {
                                None
                            }
                        } else {
                            None
                        };

                        if let Some((server_url, version)) = allure_srv_cfg {
                            spawned_standalone_allure_agg = true;
                            task.status = "aggregating".to_string();
                            if task.progress < 99 {
                                task.progress = 99;
                            }
                            let _ = self.repo.update_task(task.clone()).await;

                            let repo = Arc::clone(&self.repo);
                            let notifier = self.notifier.read().unwrap().clone();
                            let hci_clone = self.hci_clone.read().unwrap().clone();
                            let tid = task.id.clone();
                            tokio::spawn(async move {
                                let outcome = aggregate_shards_to_allure_server(
                                    &repo,
                                    &tid,
                                    &server_url,
                                    &version,
                                )
                                .await;
                                let Ok(mut t) = repo.get_task(&tid).await else {
                                    return;
                                };
                                if domain::is_terminal_task_status(&t.status) {
                                    return;
                                }
                                t.status = status.clone();
                                t.result = result;
                                if !msg.is_empty() {
                                    t.error_message = msg;
                                }
                                t.completed_at = Some(Utc::now());
                                if status == "completed" && t.progress < 100 {
                                    t.progress = 100;
                                }
                                match outcome {
                                    Ok(AllureServerOutcome::Published {
                                        url,
                                        synthetic_count,
                                        ..
                                    }) => {
                                        if t.framework_snapshot.capabilities.report_link {
                                            t.result_url = url;
                                        }
                                        if synthetic_count > 0 {
                                            let note = format!(
                                                "自动补写 {synthetic_count} 条缺失用例结果"
                                            );
                                            t.summary = if t.summary.trim().is_empty() {
                                                note
                                            } else {
                                                format!("{}（{note}）", t.summary.trim())
                                            };
                                        }
                                    }
                                    Ok(AllureServerOutcome::NoShards) => {}
                                    Err(err) => {
                                        let note = format!(
                                            "报告合并失败（不影响任务结果）：{err}"
                                        );
                                        t.summary = if t.summary.trim().is_empty() {
                                            note
                                        } else {
                                            format!("{}；{note}", t.summary.trim())
                                        };
                                    }
                                }
                                let _ = repo.update_task(t.clone()).await;
                                if let Some(cs) = hci_clone {
                                    let destroy_claimed = domain::is_aborted_task_status(&t.status);
                                    let reason = if !t.error_message.trim().is_empty() {
                                        t.error_message.trim().to_string()
                                    } else {
                                        format!("任务状态变更为 {}", t.status)
                                    };
                                    cs.on_task_stopped(&t.id, destroy_claimed, &reason).await;
                                }
                                if let Some(n) = notifier {
                                    n.notify_task_terminal(t).await;
                                }
                            });
                        } else {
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
                    }
                }
                if let Some(mut alloc) = alloc_opt {
                    if is_aggregator && !agg_ok {
                        alloc.status = if input.cancelled {
                            "cancelled".to_string()
                        } else {
                            "failed".to_string()
                        };
                        if !agg_fail_reason.is_empty() {
                            alloc.failure_reason = agg_fail_reason;
                        }
                    } else {
                        alloc.status = "released".to_string();
                    }
                    alloc.released_at = Some(now);
                    let _ = self.repo.update_allocation(alloc).await;
                }
                if let Ok(mut m) = self.repo.get_machine(&input.machine_code).await {
                    if m.execution_status != "deleting" {
                        m.execution_status = "idle".to_string();
                        m.hci_idle_since = Some(now);
                    } else {
                        m.hci_idle_since = None;
                    }
                    m.current_execution_id.clear();
                    m.current_task_id.clear();
                    let _ = self.repo.upsert_machine(m).await;
                }
                if !spawned_standalone_allure_agg {
                    let _ = self.tokens.revoke_task(&task.id, "owner_exited").await;
                } else {
                    let _ = self.tokens.revoke_task(&task.id, "standalone_exited").await;
                }
                self.notify_dispatcher();
                self.notify_hci();
            }
            _ => {}
        }
        Ok(())
    }

    pub async fn append_log_batch(&self, batch: domain::LogBatch) -> ServiceResult<i64> {
        let (ack, saved) = self.repo.append_log_batch_returning(batch).await?;
        if let Some(b) = saved {
            self.publish_task_log(b);
        }
        Ok(ack)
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
    target.hci_clone_purpose = existing.hci_clone_purpose.clone();
    target.hci_auto_destroy_at = existing.hci_auto_destroy_at;
    target.ai_diag_session_id = existing.ai_diag_session_id.clone();
    target.ai_diag_acquired_at = existing.ai_diag_acquired_at;
    target.ai_diag_released_at = existing.ai_diag_released_at;
    target.ai_diag_idle_ttl_minutes = existing.ai_diag_idle_ttl_minutes;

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
