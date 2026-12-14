use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::crypto::Cipher;
use crate::domain;
use crate::hci::{
    self, build_provider, reset_sangfor_scp_caches, ClusterConfig, ClusterHealth,
    ConsoleProxyManager, Orchestrator, ReconcilePreviewResult, ServerGroup, SyncResult, VMInfo,
};
use crate::serde_helpers::is_false;
use crate::service::{AlertService, ServiceError, ServiceResult};
use crate::store::Store;

/// HCIService 负责超融合集群配置加密管理、连通性测试、VM 绑定、电源控制与远程控制台会话编排。
pub struct HCIService {
    repo: Arc<dyn Store>,
    cipher: Arc<Cipher>,
    orchestrator: Arc<Orchestrator>,
    console_proxy: Arc<ConsoleProxyManager>,
}

/// 超融合集群创建/更新入参（更新时密钥留空默认保留原值）。
#[derive(Debug, Clone, Default)]
pub struct HCIClusterUpsertInput {
    pub name: String,
    pub provider_type: String,
    pub base_url: String,
    pub auth_type: String,
    pub auth_username: String,
    pub auth_secret: Option<String>,
    pub clear_auth_secret: bool,
    pub auth_header_name: String,
    pub extra_headers: BTreeMap<String, String>,
    pub clear_extra_headers: bool,
    pub provider_options: Option<BTreeMap<String, Value>>,
    pub verify_ssl: Option<bool>,
    pub timeout_seconds: Option<i32>,
    pub enabled: Option<bool>,
    pub auto_schedule_enabled: Option<bool>,
    pub description: String,
    pub max_vcpu_budget: Option<i32>,
    pub max_memory_mb_budget: Option<i32>,
    pub max_running_vms: Option<i32>,
    pub min_free_vcpu_reserve: Option<i32>,
    pub min_free_memory_mb_reserve: Option<i32>,
    pub max_cpu_usage_percent: Option<f64>,
    pub max_concurrent_booting: Option<i32>,
    pub idle_shutdown_minutes: Option<i32>,
    pub min_boot_hold_minutes: Option<i32>,
    pub boot_timeout_seconds: Option<i32>,
    pub graceful_shutdown_timeout_seconds: Option<i32>,
    pub warm_standby_count: Option<i32>,
}

/// 在超融合 VM 信息上附加平台内已绑定的机器标识。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ClusterVMItem {
    #[serde(flatten)]
    pub vm: VMInfo,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bound_machine_code: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bound_machine_name: String,
}

#[derive(Debug, Clone, Default)]
pub struct MachineHCIBindingInput {
    pub cluster_id: String,
    pub vm_id: String,
    pub vm_name: String,
    pub power_policy: String,
    pub vcpu: i32,
    pub memory_mb: i32,
}

/// 返回打开同源远程控制台的完整状态（若关机且 auto_wake=true 则先返回 waking 状态）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct CreateConsoleResult {
    pub status: String, // ready / waking
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub proxy_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub protocol: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub console_type: String,
    pub read_only: bool,
    pub auto_read_only: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_mock: bool,
    pub machine_code: String,
    pub machine_name: String,
    pub power_state: String,
    pub execution_status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub power_operation_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
}

impl HCIService {
    pub fn new(
        repo: Arc<dyn Store>,
        secret_key: &str,
        alerts: Option<Arc<AlertService>>,
        interval: Duration,
    ) -> Self {
        let cipher = Arc::new(Cipher::new(secret_key));
        let console_proxy = Arc::new(ConsoleProxyManager::new(Arc::clone(&repo)));
        let cipher_for_orch = Arc::clone(&cipher);
        let decrypt_fn: hci::ConfigLoader =
            Arc::new(move |cluster: &domain::HCICluster| decrypt_with_cipher(&cipher_for_orch, cluster));
        let alert_raiser = alerts.map(|a| a as Arc<dyn hci::AlertRaiser>);
        let orchestrator = Arc::new(Orchestrator::new(
            Arc::clone(&repo),
            decrypt_fn,
            alert_raiser,
            interval,
        ));
        Self {
            repo,
            cipher,
            orchestrator,
            console_proxy,
        }
    }

    pub fn orchestrator(&self) -> Arc<Orchestrator> {
        Arc::clone(&self.orchestrator)
    }

    pub fn console_proxy(&self) -> Arc<ConsoleProxyManager> {
        Arc::clone(&self.console_proxy)
    }

    fn decrypt_cluster_config(&self, cluster: &domain::HCICluster) -> ServiceResult<ClusterConfig> {
        decrypt_with_cipher(&self.cipher, cluster).map_err(|e| ServiceError::Internal(e.to_string()))
    }

    fn encrypt_extra_headers(
        &self,
        hdrs: &BTreeMap<String, String>,
    ) -> ServiceResult<(String, String, Vec<String>)> {
        let mut clean = BTreeMap::new();
        for (k, v) in hdrs {
            let k = k.trim();
            if !k.is_empty() {
                clean.insert(k.to_string(), v.clone());
            }
        }
        if clean.is_empty() {
            return Ok((String::new(), String::new(), Vec::new()));
        }
        let keys: Vec<String> = clean.keys().cloned().collect();
        let raw = serde_json::to_string(&clean)
            .map_err(|e| ServiceError::Internal(format!("序列化附加请求头失败: {e}")))?;
        let (ct, nonce) = self
            .cipher
            .encrypt(&raw)
            .map_err(|e| ServiceError::Internal(format!("加密附加请求头失败: {e}")))?;
        Ok((ct, nonce, keys))
    }

    fn apply_cluster_input(
        &self,
        c: &mut domain::HCICluster,
        input: HCIClusterUpsertInput,
    ) -> ServiceResult<()> {
        let name = input.name.trim();
        if !name.is_empty() {
            c.name = name.to_string();
        }
        if c.name.trim().is_empty() {
            return Err(ServiceError::InvalidInput("集群名称不能为空".to_string()));
        }
        let pt = input.provider_type.trim().to_ascii_lowercase();
        if !pt.is_empty() {
            c.provider_type = pt;
        }
        match c.provider_type.as_str() {
            domain::HCI_PROVIDER_SANGFOR_SCP
            | domain::HCI_PROVIDER_GENERIC_HTTP
            | domain::HCI_PROVIDER_MOCK => {}
            other => {
                return Err(ServiceError::InvalidInput(format!(
                    "不支持的驱动类型: {other}"
                )));
            }
        }
        if !input.base_url.is_empty() || c.provider_type == domain::HCI_PROVIDER_MOCK {
            c.base_url = input.base_url.trim().trim_end_matches('/').to_string();
        }
        if c.provider_type == domain::HCI_PROVIDER_MOCK && c.base_url.is_empty() {
            c.base_url = format!("mock://{}", c.id);
        }
        if c.provider_type != domain::HCI_PROVIDER_MOCK && c.base_url.is_empty() {
            return Err(ServiceError::InvalidInput(
                "集群接口地址（base_url）不能为空".to_string(),
            ));
        }
        let at = input.auth_type.trim().to_ascii_lowercase();
        if !at.is_empty() {
            c.auth_type = at;
        }
        if c.provider_type == domain::HCI_PROVIDER_MOCK {
            c.auth_type = "none".to_string();
        }
        if !input.auth_username.is_empty() {
            c.auth_username = input.auth_username.trim().to_string();
        }
        if !input.auth_header_name.is_empty() {
            c.auth_header_name = input.auth_header_name.trim().to_string();
        }
        if input.clear_auth_secret {
            c.auth_secret_ciphertext.clear();
            c.auth_secret_nonce.clear();
        } else if let Some(ref raw) = input.auth_secret {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                let (ct, nonce) = self
                    .cipher
                    .encrypt(trimmed)
                    .map_err(|e| ServiceError::Internal(format!("加密超融合密钥失败: {e}")))?;
                c.auth_secret_ciphertext = ct;
                c.auth_secret_nonce = nonce;
            }
        }
        c.has_auth_secret = !c.auth_secret_ciphertext.is_empty();

        if input.clear_extra_headers {
            c.extra_headers_ciphertext.clear();
            c.extra_headers_nonce.clear();
            c.extra_header_keys.clear();
        } else if !input.extra_headers.is_empty() {
            let (ct, nonce, keys) = self.encrypt_extra_headers(&input.extra_headers)?;
            c.extra_headers_ciphertext = ct;
            c.extra_headers_nonce = nonce;
            c.extra_header_keys = keys;
        }

        if let Some(opts) = input.provider_options {
            c.provider_options = opts;
        }
        if let Some(v) = input.verify_ssl {
            c.verify_ssl = v;
        }
        if let Some(v) = input.timeout_seconds {
            if v > 0 {
                c.timeout_seconds = v;
            }
        }
        if let Some(v) = input.enabled {
            c.enabled = v;
        }
        if let Some(v) = input.auto_schedule_enabled {
            c.auto_schedule_enabled = v;
        }
        c.description = input.description.trim().to_string();

        c.max_vcpu_budget = positive_opt(input.max_vcpu_budget);
        c.max_memory_mb_budget = positive_opt(input.max_memory_mb_budget);
        c.max_running_vms = positive_opt(input.max_running_vms);
        if let Some(v) = input.min_free_vcpu_reserve {
            if v >= 0 {
                c.min_free_vcpu_reserve = v;
            }
        }
        if let Some(v) = input.min_free_memory_mb_reserve {
            if v >= 0 {
                c.min_free_memory_mb_reserve = v;
            }
        }
        if let Some(v) = input.max_cpu_usage_percent {
            if v > 0.0 {
                c.max_cpu_usage_percent = v;
            }
        }
        if let Some(v) = input.max_concurrent_booting {
            if v >= 1 {
                c.max_concurrent_booting = v;
            }
        }
        if let Some(v) = input.idle_shutdown_minutes {
            if v >= 0 {
                c.idle_shutdown_minutes = v;
            }
        }
        if let Some(v) = input.min_boot_hold_minutes {
            if v >= 0 {
                c.min_boot_hold_minutes = v;
            }
        }
        if let Some(v) = input.boot_timeout_seconds {
            if v >= 30 {
                c.boot_timeout_seconds = v;
            }
        }
        if let Some(v) = input.graceful_shutdown_timeout_seconds {
            if v >= 15 {
                c.graceful_shutdown_timeout_seconds = v;
            }
        }
        if let Some(v) = input.warm_standby_count {
            if v >= 0 {
                c.warm_standby_count = v;
            }
        }
        Ok(())
    }

    pub async fn create_cluster(
        &self,
        input: HCIClusterUpsertInput,
    ) -> ServiceResult<domain::HCICluster> {
        let mut c = default_cluster_template();
        c.id = Uuid::new_v4().to_string();
        self.apply_cluster_input(&mut c, input)?;
        Ok(self.repo.create_hci_cluster(c).await?)
    }

    pub async fn update_cluster(
        &self,
        id: &str,
        input: HCIClusterUpsertInput,
    ) -> ServiceResult<domain::HCICluster> {
        let mut c = self.repo.get_hci_cluster(id).await?;
        self.apply_cluster_input(&mut c, input)?;
        reset_sangfor_scp_caches();
        Ok(self.repo.update_hci_cluster(c).await?)
    }

    pub async fn get_cluster(&self, id: &str) -> ServiceResult<domain::HCICluster> {
        Ok(self.repo.get_hci_cluster(id).await?)
    }

    pub async fn list_clusters(&self) -> ServiceResult<Vec<domain::HCICluster>> {
        Ok(self.repo.list_hci_clusters().await?)
    }

    pub async fn delete_cluster(&self, id: &str, force: bool) -> ServiceResult<()> {
        let _ = self.repo.get_hci_cluster(id).await?;
        let machines = self.repo.list_machines().await.unwrap_or_default();
        let bound_count = machines.iter().filter(|m| m.hci_cluster_id == id).count();
        if bound_count > 0 && !force {
            return Err(ServiceError::InvalidInput(format!(
                "该集群仍绑定 {bound_count} 台测试机，请先解绑或勾选强制删除"
            )));
        }
        for mut m in machines {
            if m.hci_cluster_id == id {
                m.hci_cluster_id.clear();
                m.hci_vm_id.clear();
                m.hci_vm_name.clear();
                m.hci_power_policy = domain::HCI_POLICY_UNMANAGED.to_string();
                m.hci_power_state = domain::HCI_POWER_UNKNOWN.to_string();
                let _ = self.repo.upsert_machine(m).await;
            }
        }
        Ok(self.repo.delete_hci_cluster(id).await?)
    }

    pub async fn test_cluster(
        &self,
        id: &str,
    ) -> ServiceResult<(ClusterHealth, Option<domain::HCICapacitySnapshot>)> {
        let mut cluster = self.repo.get_hci_cluster(id).await?;
        let cfg = self.decrypt_cluster_config(&cluster)?;
        let prov = build_provider(cfg)?;
        let health = match prov.health().await {
            Ok(h) => h,
            Err(err) => {
                cluster.last_error = err.to_string();
                let _ = self.repo.update_hci_cluster(cluster).await;
                return Err(err.into());
            }
        };
        let cap_opt = prov.get_capacity().await.ok();
        if let Some(ref snap) = cap_opt {
            cluster.last_capacity_snapshot = Some(snap.clone());
        }
        cluster.last_synced_at = Some(Utc::now());
        cluster.last_error.clear();
        let _ = self.repo.update_hci_cluster(cluster).await;
        Ok((health, cap_opt))
    }

    pub async fn get_cluster_capacity(
        &self,
        id: &str,
        refresh: bool,
    ) -> ServiceResult<domain::HCICapacitySnapshot> {
        let mut cluster = self.repo.get_hci_cluster(id).await?;
        if !refresh {
            if let Some(snap) = cluster.last_capacity_snapshot {
                return Ok(snap);
            }
        }
        let cfg = self.decrypt_cluster_config(&cluster)?;
        let prov = build_provider(cfg)?;
        let snap = prov.get_capacity().await?;
        cluster.last_capacity_snapshot = Some(snap.clone());
        cluster.last_synced_at = Some(Utc::now());
        cluster.last_error.clear();
        let _ = self.repo.update_hci_cluster(cluster).await;
        Ok(snap)
    }

    pub async fn list_cluster_groups(&self, id: &str) -> ServiceResult<Vec<ServerGroup>> {
        let cluster = self.repo.get_hci_cluster(id).await?;
        let cfg = self.decrypt_cluster_config(&cluster)?;
        let prov = build_provider(cfg)?;
        Ok(prov.list_groups().await?)
    }

    pub async fn list_cluster_vms(&self, id: &str) -> ServiceResult<Vec<ClusterVMItem>> {
        let cluster = self.repo.get_hci_cluster(id).await?;
        let cfg = self.decrypt_cluster_config(&cluster)?;
        let prov = build_provider(cfg)?;
        let vms = prov.list_vms().await?;
        let machines = self.repo.list_machines().await.unwrap_or_default();
        let mut bound_by_vm: HashMap<String, domain::Machine> = HashMap::new();
        for m in machines {
            if m.hci_cluster_id == id && !m.hci_vm_id.is_empty() {
                bound_by_vm.insert(m.hci_vm_id.clone(), m);
            }
        }
        let out = vms
            .into_iter()
            .map(|vm| {
                let (code, name) = match bound_by_vm.get(&vm.vm_id) {
                    Some(m) => (m.machine_code.clone(), m.display_name().to_string()),
                    None => (String::new(), String::new()),
                };
                ClusterVMItem {
                    vm,
                    bound_machine_code: code,
                    bound_machine_name: name,
                }
            })
            .collect();
        Ok(out)
    }

    pub async fn sync_cluster(&self, id: &str, auto_bind: bool) -> ServiceResult<SyncResult> {
        self.orchestrator
            .sync_cluster(id, auto_bind)
            .await
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))
    }

    pub async fn preview_reconcile(&self, id: &str) -> ServiceResult<ReconcilePreviewResult> {
        self.orchestrator
            .reconcile_cluster(id, true)
            .await
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))
    }

    pub async fn reconcile_cluster(&self, id: &str) -> ServiceResult<ReconcilePreviewResult> {
        self.orchestrator
            .reconcile_cluster(id, false)
            .await
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))
    }

    pub async fn list_power_operations(
        &self,
        cluster_id: &str,
        limit: usize,
    ) -> ServiceResult<Vec<domain::HCIPowerOperation>> {
        Ok(self.repo.list_hci_power_operations(cluster_id, limit).await?)
    }

    pub async fn update_machine_hci_binding(
        &self,
        machine_code: &str,
        input: MachineHCIBindingInput,
    ) -> ServiceResult<domain::Machine> {
        let mut m = self.repo.get_machine(machine_code).await?;
        let cluster_id = input.cluster_id.trim();
        let vm_id = input.vm_id.trim();
        if cluster_id.is_empty() || vm_id.is_empty() {
            m.hci_cluster_id.clear();
            m.hci_vm_id.clear();
            m.hci_vm_name.clear();
            m.hci_power_policy = domain::HCI_POLICY_UNMANAGED.to_string();
            m.hci_power_state = domain::HCI_POWER_UNKNOWN.to_string();
            m.hci_last_error.clear();
            m.hci_boot_failures = 0;
            m.hci_backoff_until = None;
            return Ok(self.repo.upsert_machine(m).await?);
        }

        let cluster = self
            .repo
            .get_hci_cluster(cluster_id)
            .await
            .map_err(|_| ServiceError::InvalidInput("所选超融合集群不存在".to_string()))?;

        if let Ok(all) = self.repo.list_machines().await {
            for other in all {
                if other.machine_code != machine_code
                    && other.hci_cluster_id == cluster_id
                    && other.hci_vm_id == vm_id
                {
                    return Err(ServiceError::InvalidInput(format!(
                        "虚拟机 {} 已被机器 {} 绑定",
                        vm_id,
                        other.display_name()
                    )));
                }
            }
        }

        let mut policy = input.power_policy.trim().to_ascii_lowercase();
        if policy.is_empty() {
            policy = domain::HCI_POLICY_ELASTIC.to_string();
        }
        if !domain::valid_hci_power_policy(&policy) {
            return Err(ServiceError::InvalidInput(format!(
                "不支持的电源策略: {policy}"
            )));
        }

        m.hci_cluster_id = cluster.id.clone();
        m.hci_vm_id = vm_id.to_string();
        m.hci_vm_name = input.vm_name.trim().to_string();
        m.hci_power_policy = policy;
        if input.vcpu > 0 {
            m.hci_vcpu = input.vcpu;
        }
        if input.memory_mb > 0 {
            m.hci_memory_mb = input.memory_mb;
        }

        if let Ok(cfg) = self.decrypt_cluster_config(&cluster) {
            if let Ok(prov) = build_provider(cfg) {
                if let Ok(vm) = prov.get_vm(vm_id).await {
                    m.hci_vm_name = vm.name;
                    if vm.vcpu > 0 {
                        m.hci_vcpu = vm.vcpu;
                    }
                    if vm.memory_mb > 0 {
                        m.hci_memory_mb = vm.memory_mb;
                    }
                    m.hci_power_state = vm.power_state;
                    m.hci_power_updated_at = Some(Utc::now());
                }
            }
        }
        if (m.hci_power_state.is_empty() || m.hci_power_state == domain::HCI_POWER_UNKNOWN)
            && m.agent_status == "online"
        {
            m.hci_power_state = domain::HCI_POWER_RUNNING.to_string();
        }
        let mut saved = self.repo.upsert_machine(m).await?;
        saved.hci_cluster_name = cluster.name;
        Ok(saved)
    }

    pub async fn power_on_machine(
        &self,
        machine_code: &str,
        reason: &str,
        user_id: &str,
    ) -> ServiceResult<domain::HCIPowerOperation> {
        let reason = if reason.trim().is_empty() {
            "管理员手动开机"
        } else {
            reason
        };
        self.orchestrator
            .dispatch_manual_power(machine_code, "power_on", reason, user_id)
            .await
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))
    }

    pub async fn power_off_machine(
        &self,
        machine_code: &str,
        force: bool,
        reason: &str,
        user_id: &str,
    ) -> ServiceResult<domain::HCIPowerOperation> {
        let action = if force { "force_power_off" } else { "power_off" };
        let reason = if reason.trim().is_empty() {
            if force {
                "管理员手动强制断电"
            } else {
                "管理员手动优雅关机"
            }
        } else {
            reason
        };
        self.orchestrator
            .dispatch_manual_power(machine_code, action, reason, user_id)
            .await
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))
    }

    pub async fn reboot_machine(
        &self,
        machine_code: &str,
        force: bool,
        reason: &str,
        user_id: &str,
    ) -> ServiceResult<domain::HCIPowerOperation> {
        let action = if force { "force_reboot" } else { "reboot" };
        let reason = if reason.trim().is_empty() {
            if force {
                "管理员手动强制重启"
            } else {
                "管理员手动优雅重启"
            }
        } else {
            reason
        };
        self.orchestrator
            .dispatch_manual_power(machine_code, action, reason, user_id)
            .await
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))
    }

    pub async fn open_machine_console(
        &self,
        machine_code: &str,
        user_id: &str,
        auto_wake: bool,
        read_only: Option<bool>,
    ) -> ServiceResult<CreateConsoleResult> {
        let mut m = self.repo.get_machine(machine_code).await?;
        if !m.is_hci_managed() {
            return Err(ServiceError::InvalidInput(
                "该机器尚未绑定超融合虚拟机，无法打开远程控制台".to_string(),
            ));
        }
        let cluster = self
            .repo
            .get_hci_cluster(&m.hci_cluster_id)
            .await
            .map_err(|_| ServiceError::InvalidInput("关联的超融合集群不存在".to_string()))?;

        let mut has_task_running = m.execution_status == "running"
            || m.execution_status == "preparing"
            || !m.current_task_id.is_empty();
        if !has_task_running {
            if let Ok(allocs) = self.repo.list_active_allocations().await {
                if allocs.iter().any(|a| a.machine_code == machine_code) {
                    has_task_running = true;
                }
            }
        }
        let effective_ro = read_only.unwrap_or(has_task_running);

        let cfg = self.decrypt_cluster_config(&cluster)?;
        let prov = build_provider(cfg)?;

        let mut power_state = m.hci_power_state.clone();
        if let Ok(vm) = prov.get_vm(&m.hci_vm_id).await {
            power_state = vm.power_state.clone();
            m.hci_power_state = vm.power_state;
            m.hci_power_updated_at = Some(Utc::now());
            let _ = self.repo.upsert_machine(m.clone()).await;
        }

        if power_state == domain::HCI_POWER_STOPPED || power_state == domain::HCI_POWER_STOPPING {
            if !auto_wake {
                return Err(ServiceError::InvalidInput(
                    "虚拟机处于关机状态，请先开机或开启自动唤醒".to_string(),
                ));
            }
            let op_id = match self
                .power_on_machine(machine_code, "打开远程控制台自动唤醒虚拟机", user_id)
                .await
            {
                Ok(op) => op.id,
                Err(err) if err.to_string().contains("已有进行中") => String::new(),
                Err(err) => return Err(err),
            };
            return Ok(CreateConsoleResult {
                status: "waking".to_string(),
                read_only: effective_ro,
                auto_read_only: has_task_running,
                machine_code: m.machine_code.clone(),
                machine_name: m.display_name().to_string(),
                power_state: domain::HCI_POWER_STARTING.to_string(),
                execution_status: m.execution_status.clone(),
                power_operation_id: op_id,
                message: "虚拟机已关机，正在自动拉起开机...".to_string(),
                ..Default::default()
            });
        }
        if power_state == domain::HCI_POWER_STARTING {
            return Ok(CreateConsoleResult {
                status: "waking".to_string(),
                read_only: effective_ro,
                auto_read_only: has_task_running,
                machine_code: m.machine_code.clone(),
                machine_name: m.display_name().to_string(),
                power_state: domain::HCI_POWER_STARTING.to_string(),
                execution_status: m.execution_status.clone(),
                message: "虚拟机正在开机中，请稍候...".to_string(),
                ..Default::default()
            });
        }

        let cs = prov.get_console(&m.hci_vm_id).await?;
        let sess = self
            .console_proxy
            .create_session(&m, &cluster, &cs, user_id, effective_ro)
            .await
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;

        Ok(CreateConsoleResult {
            status: "ready".to_string(),
            session_id: sess.session_id.clone(),
            proxy_url: sess.entry_proxy_url(),
            protocol: sess.protocol,
            console_type: sess.console_type,
            read_only: sess.read_only,
            auto_read_only: has_task_running,
            is_mock: sess.is_mock,
            machine_code: m.machine_code.clone(),
            machine_name: m.display_name().to_string(),
            power_state,
            execution_status: m.execution_status,
            ..Default::default()
        })
    }
}

fn decrypt_with_cipher(cipher: &Cipher, cluster: &domain::HCICluster) -> anyhow::Result<ClusterConfig> {
    let mut cfg = ClusterConfig {
        cluster: cluster.clone(),
        plain_auth_secret: String::new(),
        extra_headers: BTreeMap::new(),
    };
    if !cluster.auth_secret_ciphertext.is_empty() && !cluster.auth_secret_nonce.is_empty() {
        cfg.plain_auth_secret = cipher
            .decrypt(&cluster.auth_secret_ciphertext, &cluster.auth_secret_nonce)
            .map_err(|e| anyhow::anyhow!("解密超融合凭据失败: {e}"))?;
    }
    if !cluster.extra_headers_ciphertext.is_empty() && !cluster.extra_headers_nonce.is_empty() {
        let plain_json = cipher
            .decrypt(
                &cluster.extra_headers_ciphertext,
                &cluster.extra_headers_nonce,
            )
            .map_err(|e| anyhow::anyhow!("解密超融合扩展请求头失败: {e}"))?;
        if let Ok(hdrs) = serde_json::from_str::<BTreeMap<String, String>>(&plain_json) {
            cfg.extra_headers = hdrs;
        }
    }
    Ok(cfg)
}

fn default_cluster_template() -> domain::HCICluster {
    domain::HCICluster {
        provider_type: domain::HCI_PROVIDER_SANGFOR_SCP.to_string(),
        auth_type: "sangfor_ec2".to_string(),
        auth_header_name: "X-API-Key".to_string(),
        provider_options: BTreeMap::new(),
        verify_ssl: false,
        timeout_seconds: 30,
        enabled: true,
        auto_schedule_enabled: true,
        min_free_vcpu_reserve: 4,
        min_free_memory_mb_reserve: 4096,
        max_cpu_usage_percent: 85.0,
        max_concurrent_booting: 3,
        idle_shutdown_minutes: 10,
        min_boot_hold_minutes: 5,
        boot_timeout_seconds: 240,
        graceful_shutdown_timeout_seconds: 90,
        warm_standby_count: 0,
        ..Default::default()
    }
}

fn positive_opt(v: Option<i32>) -> Option<i32> {
    v.filter(|&n| n > 0)
}
