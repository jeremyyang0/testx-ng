use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;
use tracing::warn;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::crypto::Cipher;
use crate::domain;
use crate::hci::{
    self, build_provider, reset_sangfor_scp_caches, AiDiagnosticCloneInput, CloneLimits,
    CloneService, ClusterConfig, ClusterHealth, ConsoleProxyManager, ManualCloneInput,
    Orchestrator, ReconcilePreviewResult, ServerGroup, SyncResult, TemplateWithStats, VMInfo,
    VMSnapshotInfo,
};
use crate::serde_helpers::is_false;
use crate::service::{AlertService, ServiceError, ServiceResult};
use crate::store::{MachineHciStatePatch, Store, StoreError};

/// HCIService 负责超融合集群配置加密管理、连通性测试、VM 绑定、动态克隆、规格改配、电源控制与远程控制台会话编排。
pub struct HCIService {
    repo: Arc<dyn Store>,
    cipher: Arc<Cipher>,
    orchestrator: Arc<Orchestrator>,
    console_proxy: Arc<ConsoleProxyManager>,
}

/// 将底层 Orchestrator / CloneService / ConsoleProxy 返回的 `anyhow::Error` 区分映射为 `ServiceError`：
/// 若错误链包含 `StoreError::Other`（数据库故障），保留为 500 `Internal` 而非误报 400 `InvalidInput`。
fn map_hci_anyhow_error(err: anyhow::Error) -> ServiceError {
    for cause in err.chain() {
        if let Some(se) = cause.downcast_ref::<StoreError>() {
            return match se {
                StoreError::NotFound => ServiceError::NotFound(err.to_string()),
                StoreError::Conflict => ServiceError::Conflict(err.to_string()),
                StoreError::Other(_) => ServiceError::Internal(err.to_string()),
            };
        }
    }
    ServiceError::InvalidInput(err.to_string())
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

/// 动态克隆模板创建/更新入参。
#[derive(Debug, Clone, Default)]
pub struct HCIVmTemplateUpsertInput {
    pub name: String,
    pub source_vm_id: String,
    pub source_vm_name: String,
    pub source_snapshot_id: Option<String>,
    pub source_snapshot_name: Option<String>,
    pub os_type: String,
    pub clone_type: String,
    pub name_prefix: String,
    pub project_ids: Option<Vec<String>>,
    pub target_group_id: Option<String>,
    pub default_power_policy: String,
    pub default_vcpu: Option<i32>,
    pub min_vcpu: Option<i32>,
    pub max_vcpu: Option<i32>,
    pub default_memory_mb: Option<i32>,
    pub min_memory_mb: Option<i32>,
    pub max_memory_mb: Option<i32>,
    pub max_cloned_vms: Option<i32>,
    pub max_concurrent_cloning: Option<i32>,
    pub enabled: Option<bool>,
    pub auto_scale_enabled: Option<bool>,
    pub reclaim_mode: String,
    pub reclaim_idle_hours: Option<i32>,
    pub reclaim_force_delete: Option<bool>,
    pub description: Option<String>,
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
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bound_os_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bound_power_policy: String,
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
    /// 当前会话使用的控制台通道：`hci`（超融合）或 `agent`（PZAgent 内置 RFB）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub channel: String,
    /// 该机器当前支持的全部控制台通道列表（如 `["hci", "agent"]` 或 `["agent"]`）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_channels: Vec<String>,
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
        let decrypt_fn: hci::ConfigLoader = Arc::new(move |cluster: &domain::HCICluster| {
            decrypt_with_cipher(&cipher_for_orch, cluster)
        });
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

    pub fn clone_service(&self) -> Arc<CloneService> {
        self.orchestrator.clone_service()
    }

    pub fn console_proxy(&self) -> Arc<ConsoleProxyManager> {
        Arc::clone(&self.console_proxy)
    }

    fn decrypt_cluster_config(&self, cluster: &domain::HCICluster) -> ServiceResult<ClusterConfig> {
        decrypt_with_cipher(&self.cipher, cluster)
            .map_err(|e| ServiceError::Internal(e.to_string()))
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

    async fn attach_managed_summaries(
        &self,
        mut clusters: Vec<domain::HCICluster>,
    ) -> Vec<domain::HCICluster> {
        if clusters.is_empty() {
            return clusters;
        }
        let machines = self.repo.list_machines().await.unwrap_or_default();
        let mut by_cluster: HashMap<String, domain::HCIClusterManagedSummary> = HashMap::new();
        for m in machines {
            if m.hci_cluster_id.is_empty() || m.hci_vm_id.is_empty() {
                continue;
            }
            let entry = by_cluster.entry(m.hci_cluster_id.clone()).or_default();
            entry.total += 1;
            if m.hci_is_cloned {
                entry.cloned += 1;
            }
            match m.hci_power_state.as_str() {
                domain::HCI_POWER_RUNNING => {
                    entry.running += 1;
                    entry.managed_used_vcpu += m.hci_vcpu.max(1);
                    entry.managed_used_memory_mb += m.hci_memory_mb.max(512);
                }
                domain::HCI_POWER_STARTING => {
                    entry.starting += 1;
                    entry.managed_used_vcpu += m.hci_vcpu.max(1);
                    entry.managed_used_memory_mb += m.hci_memory_mb.max(512);
                }
                domain::HCI_POWER_STOPPED => {
                    entry.stopped += 1;
                }
                _ => {}
            }
        }
        for c in &mut clusters {
            c.managed_summary = Some(by_cluster.remove(&c.id).unwrap_or_default());
        }
        clusters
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
        } else if c.provider_type == domain::HCI_PROVIDER_SANGFOR_SCP {
            if c.auth_type.is_empty() {
                c.auth_type = "sangfor_ec2".to_string();
            }
            if !matches!(c.auth_type.as_str(), "sangfor_ec2" | "sangfor_token") {
                return Err(ServiceError::InvalidInput(
                    "深信服 SCP 驱动仅支持 sangfor_ec2 或 sangfor_token 鉴权方式".to_string(),
                ));
            }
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
            let secret_to_store = if c.auth_type == "sangfor_token" {
                raw.as_str()
            } else {
                raw.trim()
            };
            if !secret_to_store.is_empty() {
                let (ct, nonce) = self
                    .cipher
                    .encrypt(secret_to_store)
                    .map_err(|e| ServiceError::Internal(format!("加密超融合密钥失败: {e}")))?;
                c.auth_secret_ciphertext = ct;
                c.auth_secret_nonce = nonce;
            }
        }
        c.has_auth_secret = !c.auth_secret_ciphertext.is_empty();

        if c.provider_type == domain::HCI_PROVIDER_SANGFOR_SCP {
            let cred_label = if c.auth_type == "sangfor_ec2" {
                "EC2 Access Key / Secret Key"
            } else {
                "登录账号 / 密码"
            };
            if c.auth_username.trim().is_empty() || !c.has_auth_secret {
                return Err(ServiceError::InvalidInput(format!(
                    "深信服 SCP 集群必须配置完整的 {cred_label}"
                )));
            }
        }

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
            if v < 0 {
                return Err(ServiceError::InvalidInput(
                    "安全预留 vCPU 不能小于 0".into(),
                ));
            }
            c.min_free_vcpu_reserve = v;
        }
        if let Some(v) = input.min_free_memory_mb_reserve {
            if v < 0 {
                return Err(ServiceError::InvalidInput("安全预留内存不能小于 0".into()));
            }
            c.min_free_memory_mb_reserve = v;
        }
        if let Some(v) = input.max_cpu_usage_percent {
            if !(0.0..=100.0).contains(&v) {
                return Err(ServiceError::InvalidInput(
                    "物理 CPU 熔断阈值需在 0~100 之间（0 表示关闭熔断）".into(),
                ));
            }
            c.max_cpu_usage_percent = v;
        }
        if let Some(v) = input.max_concurrent_booting {
            if v < 1 {
                return Err(ServiceError::InvalidInput(
                    "最大并发开机数不能小于 1".into(),
                ));
            }
            c.max_concurrent_booting = v;
        }
        if let Some(v) = input.idle_shutdown_minutes {
            if v < 0 {
                return Err(ServiceError::InvalidInput(
                    "空闲回收分钟数不能小于 0".into(),
                ));
            }
            c.idle_shutdown_minutes = v;
        }
        if let Some(v) = input.min_boot_hold_minutes {
            if v < 0 {
                return Err(ServiceError::InvalidInput(
                    "最短开机驻留分钟数不能小于 0".into(),
                ));
            }
            c.min_boot_hold_minutes = v;
        }
        if let Some(v) = input.boot_timeout_seconds {
            if v < 30 {
                return Err(ServiceError::InvalidInput(
                    "开机就绪超时不能小于 30 秒".into(),
                ));
            }
            c.boot_timeout_seconds = v;
        }
        if let Some(v) = input.graceful_shutdown_timeout_seconds {
            if v < 15 {
                return Err(ServiceError::InvalidInput(
                    "优雅关机超时不能小于 15 秒".into(),
                ));
            }
            c.graceful_shutdown_timeout_seconds = v;
        }
        if let Some(v) = input.warm_standby_count {
            if v < 0 {
                return Err(ServiceError::InvalidInput(
                    "温备常驻开机数不能小于 0".into(),
                ));
            }
            c.warm_standby_count = v;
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
        let saved = self.repo.create_hci_cluster(c).await?;
        let mut list = self.attach_managed_summaries(vec![saved]).await;
        Ok(list.pop().unwrap_or_default())
    }

    pub async fn update_cluster(
        &self,
        id: &str,
        input: HCIClusterUpsertInput,
    ) -> ServiceResult<domain::HCICluster> {
        let mut c = self.repo.get_hci_cluster(id).await?;
        self.apply_cluster_input(&mut c, input)?;
        reset_sangfor_scp_caches();
        self.clone_service().invalidate_capacity_cache(id);
        let saved = self.repo.update_hci_cluster(c).await?;
        let mut list = self.attach_managed_summaries(vec![saved]).await;
        Ok(list.pop().unwrap_or_default())
    }

    pub async fn get_cluster(&self, id: &str) -> ServiceResult<domain::HCICluster> {
        let c = self.repo.get_hci_cluster(id).await?;
        let mut list = self.attach_managed_summaries(vec![c]).await;
        Ok(list.pop().unwrap_or_default())
    }

    pub async fn list_clusters(&self) -> ServiceResult<Vec<domain::HCICluster>> {
        let clusters = self.repo.list_hci_clusters().await?;
        Ok(self.attach_managed_summaries(clusters).await)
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
        for m in machines {
            if m.hci_cluster_id == id {
                let _ = self
                    .repo
                    .update_machine_hci_state(
                        &m.machine_code,
                        MachineHciStatePatch {
                            hci_cluster_id: Some(String::new()),
                            hci_vm_id: Some(String::new()),
                            hci_vm_name: Some(String::new()),
                            hci_template_id: Some(String::new()),
                            hci_is_cloned: Some(false),
                            hci_power_policy: Some(domain::HCI_POLICY_UNMANAGED.to_string()),
                            hci_power_state: Some(domain::HCI_POWER_UNKNOWN.to_string()),
                            ..Default::default()
                        },
                    )
                    .await;
            }
        }
        reset_sangfor_scp_caches();
        self.clone_service().invalidate_capacity_cache(id);
        Ok(self.repo.delete_hci_cluster(id).await?)
    }

    pub async fn test_cluster(
        &self,
        id: &str,
    ) -> ServiceResult<(ClusterHealth, Option<domain::HCICapacitySnapshot>)> {
        let cluster = self.repo.get_hci_cluster(id).await?;
        let cfg = self.decrypt_cluster_config(&cluster)?;
        let prov = build_provider(cfg)?;
        let health = match prov.health().await {
            Ok(h) => h,
            Err(err) => {
                let _ = self
                    .repo
                    .update_hci_cluster_sync_state(id, None, false, None, err.to_string())
                    .await;
                return Err(err.into());
            }
        };
        let cap_opt = prov.get_capacity().await.ok();
        let _ = self
            .repo
            .update_hci_cluster_sync_state(
                id,
                cap_opt.clone(),
                cap_opt.is_some(),
                Some(Utc::now()),
                String::new(),
            )
            .await;
        Ok((health, cap_opt))
    }

    pub async fn get_cluster_capacity(
        &self,
        id: &str,
        refresh: bool,
    ) -> ServiceResult<domain::HCICapacitySnapshot> {
        let cluster = self.repo.get_hci_cluster(id).await?;
        if !refresh {
            if let Some(snap) = cluster.last_capacity_snapshot {
                return Ok(snap);
            }
        }
        let cfg = self.decrypt_cluster_config(&cluster)?;
        let prov = build_provider(cfg)?;
        let snap = prov.get_capacity().await?;
        let _ = self
            .repo
            .update_hci_cluster_sync_state(
                id,
                Some(snap.clone()),
                true,
                Some(Utc::now()),
                String::new(),
            )
            .await;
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
                let (code, name, os_type, policy) = match bound_by_vm.get(&vm.vm_id) {
                    Some(m) => (
                        m.machine_code.clone(),
                        m.display_name().to_string(),
                        m.os_type.clone(),
                        m.effective_hci_power_policy().to_string(),
                    ),
                    None => (String::new(), String::new(), String::new(), String::new()),
                };
                ClusterVMItem {
                    vm,
                    bound_machine_code: code,
                    bound_machine_name: name,
                    bound_os_type: os_type,
                    bound_power_policy: policy,
                }
            })
            .collect();
        Ok(out)
    }

    pub async fn sync_cluster(
        &self,
        id: &str,
        auto_bind: bool,
        default_policy: Option<&str>,
    ) -> ServiceResult<SyncResult> {
        self.orchestrator
            .sync_cluster(id, auto_bind, default_policy)
            .await
            .map_err(map_hci_anyhow_error)
    }

    pub async fn preview_reconcile(&self, id: &str) -> ServiceResult<ReconcilePreviewResult> {
        self.orchestrator
            .reconcile_cluster(id, true)
            .await
            .map_err(map_hci_anyhow_error)
    }

    pub async fn reconcile_cluster(&self, id: &str) -> ServiceResult<ReconcilePreviewResult> {
        self.orchestrator
            .reconcile_cluster(id, false)
            .await
            .map_err(map_hci_anyhow_error)
    }

    pub async fn get_power_operation(&self, id: &str) -> ServiceResult<domain::HCIPowerOperation> {
        Ok(self.repo.get_hci_power_operation(id).await?)
    }

    pub async fn list_power_operations(
        &self,
        cluster_id: &str,
        limit: usize,
    ) -> ServiceResult<Vec<domain::HCIPowerOperation>> {
        Ok(self
            .repo
            .list_hci_power_operations(cluster_id, limit)
            .await?)
    }

    // --- 动态克隆模板、快照、改配与回收 ---

    pub async fn get_clone_limits(
        &self,
        cluster_id: &str,
        refresh: bool,
    ) -> ServiceResult<CloneLimits> {
        let cluster = self.repo.get_hci_cluster(cluster_id).await?;
        self.clone_service()
            .compute_cluster_clone_limits(&cluster, None, refresh)
            .await
            .map_err(map_hci_anyhow_error)
    }

    pub async fn list_vm_snapshots(
        &self,
        cluster_id: &str,
        vm_id: &str,
    ) -> ServiceResult<Vec<VMSnapshotInfo>> {
        let cluster = self.repo.get_hci_cluster(cluster_id).await?;
        let cfg = self.decrypt_cluster_config(&cluster)?;
        let prov = build_provider(cfg)?;
        Ok(prov.list_snapshots(vm_id).await?)
    }

    pub async fn list_templates(&self, cluster_id: &str) -> ServiceResult<Vec<TemplateWithStats>> {
        let _ = self.repo.get_hci_cluster(cluster_id).await?;
        self.clone_service()
            .list_cluster_templates_with_stats(cluster_id)
            .await
            .map_err(|e| ServiceError::Internal(e.to_string()))
    }

    pub async fn list_all_vm_templates(&self) -> ServiceResult<Vec<domain::HCIVmTemplate>> {
        Ok(self.repo.list_hci_vm_templates("").await?)
    }

    pub async fn list_clone_operations_by_task(
        &self,
        task_id: &str,
    ) -> ServiceResult<Vec<domain::HCICloneOperation>> {
        Ok(self.repo.list_hci_clone_operations_by_task(task_id).await?)
    }

    fn apply_template_input(
        &self,
        tpl: &mut domain::HCIVmTemplate,
        input: HCIVmTemplateUpsertInput,
    ) -> ServiceResult<()> {
        if !input.name.trim().is_empty() {
            tpl.name = input.name.trim().to_string();
        }
        if tpl.name.is_empty() {
            return Err(ServiceError::InvalidInput("模板名称不能为空".to_string()));
        }
        if !input.source_vm_id.trim().is_empty() {
            tpl.source_vm_id = input.source_vm_id.trim().to_string();
        }
        if tpl.source_vm_id.is_empty() {
            return Err(ServiceError::InvalidInput("请选择源模板虚拟机".to_string()));
        }
        if !input.source_vm_name.trim().is_empty() {
            tpl.source_vm_name = input.source_vm_name.trim().to_string();
        }
        if let Some(sid) = input.source_snapshot_id {
            tpl.source_snapshot_id = sid.trim().to_string();
        }
        if let Some(sname) = input.source_snapshot_name {
            tpl.source_snapshot_name = sname.trim().to_string();
        }
        if !input.os_type.trim().is_empty() {
            tpl.os_type = input.os_type.trim().to_string();
        }
        if tpl.os_type.is_empty() {
            return Err(ServiceError::InvalidInput(
                "目标系统标识（os_type）不能为空".to_string(),
            ));
        }
        let ct = input.clone_type.trim().to_ascii_lowercase();
        if !ct.is_empty() {
            if !domain::valid_hci_clone_type(&ct) {
                return Err(ServiceError::InvalidInput(format!(
                    "不支持的克隆方式: {ct}"
                )));
            }
            tpl.clone_type = ct;
        }
        if tpl.clone_type.is_empty() {
            tpl.clone_type = domain::HCI_CLONE_TYPE_LINK.into();
        }
        if !input.name_prefix.trim().is_empty() {
            tpl.name_prefix = input.name_prefix.trim().to_string();
        }
        if tpl.name_prefix.is_empty() {
            tpl.name_prefix = tpl.os_type.clone();
        }
        if let Some(pids) = input.project_ids {
            tpl.project_ids = pids
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
        if let Some(gid) = input.target_group_id {
            tpl.target_group_id = gid.trim().to_string();
        }
        let pol = input.default_power_policy.trim().to_ascii_lowercase();
        if !pol.is_empty() {
            if !matches!(
                pol.as_str(),
                domain::HCI_POLICY_ELASTIC
                    | domain::HCI_POLICY_ALWAYS_ON
                    | domain::HCI_POLICY_MANUAL
            ) {
                return Err(ServiceError::InvalidInput(
                    "默认电源策略仅支持 elastic、always_on 或 manual".to_string(),
                ));
            }
            tpl.default_power_policy = pol;
        }
        if tpl.default_power_policy.is_empty() {
            tpl.default_power_policy = domain::HCI_POLICY_ELASTIC.into();
        }
        if let Some(v) = input.default_vcpu {
            tpl.default_vcpu = v.max(1);
        }
        if let Some(v) = input.min_vcpu {
            tpl.min_vcpu = v.max(1);
        }
        if let Some(v) = input.max_vcpu {
            tpl.max_vcpu = v.max(1);
        }
        tpl.min_vcpu = tpl.min_vcpu.min(tpl.default_vcpu).max(1);
        tpl.max_vcpu = tpl.max_vcpu.max(tpl.default_vcpu);

        if let Some(v) = input.default_memory_mb {
            tpl.default_memory_mb = v.max(512);
        }
        if let Some(v) = input.min_memory_mb {
            tpl.min_memory_mb = v.max(512);
        }
        if let Some(v) = input.max_memory_mb {
            tpl.max_memory_mb = v.max(512);
        }
        tpl.min_memory_mb = tpl.min_memory_mb.min(tpl.default_memory_mb).max(512);
        tpl.max_memory_mb = tpl.max_memory_mb.max(tpl.default_memory_mb);

        if let Some(v) = input.max_cloned_vms {
            tpl.max_cloned_vms = v.clamp(1, 1000);
        }
        if let Some(v) = input.max_concurrent_cloning {
            tpl.max_concurrent_cloning = v.clamp(1, 20);
        }
        if let Some(v) = input.enabled {
            tpl.enabled = v;
        }
        if let Some(v) = input.auto_scale_enabled {
            tpl.auto_scale_enabled = v;
        }
        let rm = input.reclaim_mode.trim().to_ascii_lowercase();
        if !rm.is_empty() {
            if !domain::valid_hci_reclaim_mode(&rm) {
                return Err(ServiceError::InvalidInput(format!(
                    "不支持的回收策略: {rm}"
                )));
            }
            tpl.reclaim_mode = rm;
        }
        if tpl.reclaim_mode.is_empty() {
            tpl.reclaim_mode = domain::HCI_RECLAIM_KEEP_STOPPED.into();
        }
        if let Some(v) = input.reclaim_idle_hours {
            tpl.reclaim_idle_hours = v.max(1);
        }
        if let Some(v) = input.reclaim_force_delete {
            tpl.reclaim_force_delete = v;
        }
        if let Some(desc) = input.description {
            tpl.description = desc.trim().to_string();
        }
        Ok(())
    }

    pub async fn create_template(
        &self,
        cluster_id: &str,
        input: HCIVmTemplateUpsertInput,
    ) -> ServiceResult<domain::HCIVmTemplate> {
        let cluster = self.repo.get_hci_cluster(cluster_id).await?;
        let mut tpl = domain::HCIVmTemplate {
            id: Uuid::new_v4().to_string(),
            cluster_id: cluster.id.clone(),
            clone_type: domain::HCI_CLONE_TYPE_LINK.into(),
            default_power_policy: domain::HCI_POLICY_ELASTIC.into(),
            default_vcpu: 4,
            min_vcpu: 2,
            max_vcpu: 16,
            default_memory_mb: 8192,
            min_memory_mb: 4096,
            max_memory_mb: 32768,
            max_cloned_vms: 10,
            max_concurrent_cloning: 2,
            enabled: true,
            auto_scale_enabled: false,
            reclaim_mode: domain::HCI_RECLAIM_KEEP_STOPPED.into(),
            reclaim_idle_hours: 24,
            reclaim_force_delete: false,
            ..Default::default()
        };
        self.apply_template_input(&mut tpl, input)?;

        // 自动探测源 VM 的真实名称和规格，补全默认值
        if let Ok(cfg) = self.decrypt_cluster_config(&cluster) {
            if let Ok(prov) = build_provider(cfg) {
                if let Ok(vm) = prov.get_vm(&tpl.source_vm_id).await {
                    if tpl.source_vm_name.is_empty() && !vm.name.is_empty() {
                        tpl.source_vm_name = vm.name;
                    }
                    if vm.vcpu > 0 {
                        tpl.default_vcpu = vm.vcpu;
                        tpl.min_vcpu = tpl.min_vcpu.min(vm.vcpu).max(1);
                        tpl.max_vcpu = tpl.max_vcpu.max(vm.vcpu);
                    }
                    if vm.memory_mb > 0 {
                        tpl.default_memory_mb = vm.memory_mb;
                        tpl.min_memory_mb = tpl.min_memory_mb.min(vm.memory_mb).max(512);
                        tpl.max_memory_mb = tpl.max_memory_mb.max(vm.memory_mb);
                    }
                }
            }
        }
        Ok(self.repo.create_hci_vm_template(tpl).await?)
    }

    pub async fn update_template(
        &self,
        cluster_id: &str,
        template_id: &str,
        input: HCIVmTemplateUpsertInput,
    ) -> ServiceResult<domain::HCIVmTemplate> {
        let mut tpl = self.repo.get_hci_vm_template(template_id).await?;
        if tpl.cluster_id != cluster_id {
            return Err(ServiceError::NotFound("克隆模板不存在".to_string()));
        }
        self.apply_template_input(&mut tpl, input)?;
        let saved = self.repo.update_hci_vm_template(tpl).await?;
        self.sync_template_projects_to_cloned_machines(&saved).await;
        Ok(saved)
    }

    /// 模板勾选了关联项目并保存后，将勾选项目增量补齐到该模板已克隆的存量机器，
    /// 避免“模板已勾选项目但旧克隆机未绑该项目，导致既不唤醒又占满 max_cloned_vms 阻塞新克隆”。
    async fn sync_template_projects_to_cloned_machines(&self, tpl: &domain::HCIVmTemplate) {
        let checked_projects: Vec<String> = tpl
            .project_ids
            .iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect();
        if checked_projects.is_empty() {
            return;
        }
        let Ok(machines) = self.repo.list_machines().await else {
            return;
        };
        let proj_map = self
            .repo
            .list_machine_project_map()
            .await
            .unwrap_or_default();
        let mut updated_any = false;
        for m in machines {
            if !m.hci_is_cloned
                || m.hci_cluster_id != tpl.cluster_id
                || m.hci_template_id != tpl.id
                || m.execution_status == "deleting"
            {
                continue;
            }
            let existing = proj_map.get(&m.machine_code);
            let missing: Vec<String> = checked_projects
                .iter()
                .filter(|pid| !existing.is_some_and(|list| list.iter().any(|cur| cur == *pid)))
                .cloned()
                .collect();
            if missing.is_empty() {
                continue;
            }
            match self
                .repo
                .add_machine_projects(&m.machine_code, &missing)
                .await
            {
                Ok(()) => {
                    updated_any = true;
                }
                Err(err) => {
                    warn!(
                        machine_code = %m.machine_code,
                        template_id = %tpl.id,
                        error = %err,
                        "更新动态克隆模板后同步存量克隆机关联项目失败"
                    );
                }
            }
        }
        if updated_any {
            self.orchestrator.notify_dispatcher();
            self.orchestrator.notify();
        }
    }

    pub async fn delete_template(&self, cluster_id: &str, template_id: &str) -> ServiceResult<()> {
        let tpl = self.repo.get_hci_vm_template(template_id).await?;
        if tpl.cluster_id != cluster_id {
            return Err(ServiceError::NotFound("克隆模板不存在".to_string()));
        }
        let active_ops = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default();
        if active_ops.iter().any(|op| op.template_id == template_id) {
            return Err(ServiceError::InvalidInput(
                "该模板仍有进行中的克隆或回收操作，请等待完成后再删除".to_string(),
            ));
        }
        Ok(self.repo.delete_hci_vm_template(template_id).await?)
    }

    pub async fn manual_clone_from_template(
        &self,
        cluster_id: &str,
        template_id: &str,
        input: ManualCloneInput,
    ) -> ServiceResult<Vec<domain::HCICloneOperation>> {
        self.clone_service()
            .request_manual_clone_from_template(cluster_id, template_id, input)
            .await
            .map_err(map_hci_anyhow_error)
    }

    pub async fn request_ai_diagnostic_clone(
        &self,
        template_id: &str,
        input: AiDiagnosticCloneInput,
    ) -> ServiceResult<domain::HCICloneOperation> {
        self.clone_service()
            .request_ai_diagnostic_clone(template_id, input)
            .await
            .map_err(map_hci_anyhow_error)
    }

    pub async fn get_clone_operation(&self, id: &str) -> ServiceResult<domain::HCICloneOperation> {
        Ok(self.repo.get_hci_clone_operation(id).await?)
    }

    pub async fn list_clone_operations(
        &self,
        cluster_id: &str,
        limit: usize,
    ) -> ServiceResult<Vec<domain::HCICloneOperation>> {
        Ok(self
            .repo
            .list_hci_clone_operations(cluster_id, limit)
            .await?)
    }

    pub async fn resize_machine_spec(
        &self,
        machine_code: &str,
        vcpu: i32,
        memory_mb: i32,
        reason: &str,
        user_id: &str,
    ) -> ServiceResult<(domain::Machine, domain::HCICloneOperation)> {
        self.clone_service()
            .request_machine_resize(machine_code, vcpu, memory_mb, reason, user_id)
            .await
            .map_err(map_hci_anyhow_error)
    }

    pub async fn destroy_cloned_machine(
        &self,
        machine_code: &str,
        force_delete: bool,
        reason: &str,
        user_id: &str,
    ) -> ServiceResult<domain::HCICloneOperation> {
        self.clone_service()
            .request_destroy_cloned_machine(machine_code, force_delete, reason, user_id, "manual")
            .await
            .map_err(map_hci_anyhow_error)
    }

    pub async fn update_machine_hci_binding(
        &self,
        machine_code: &str,
        input: MachineHCIBindingInput,
    ) -> ServiceResult<domain::Machine> {
        let m = self.repo.get_machine(machine_code).await?;
        let cluster_id = input.cluster_id.trim();
        let vm_id = input.vm_id.trim();
        if cluster_id.is_empty() || vm_id.is_empty() {
            return Ok(self
                .repo
                .update_machine_hci_state(
                    machine_code,
                    MachineHciStatePatch {
                        hci_cluster_id: Some(String::new()),
                        hci_vm_id: Some(String::new()),
                        hci_vm_name: Some(String::new()),
                        hci_power_policy: Some(domain::HCI_POLICY_UNMANAGED.to_string()),
                        hci_power_state: Some(domain::HCI_POWER_UNKNOWN.to_string()),
                        hci_last_error: Some(String::new()),
                        hci_boot_failures: Some(0),
                        hci_backoff_until: Some(None),
                        ..Default::default()
                    },
                )
                .await?);
        }

        let cluster = self
            .repo
            .get_hci_cluster(cluster_id)
            .await
            .map_err(|e| match e {
                StoreError::NotFound => {
                    ServiceError::InvalidInput("所选超融合集群不存在".to_string())
                }
                other => ServiceError::from(other),
            })?;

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

        let mut vm_name = input.vm_name.trim().to_string();
        let mut vcpu = if input.vcpu > 0 {
            Some(input.vcpu)
        } else {
            None
        };
        let mut memory_mb = if input.memory_mb > 0 {
            Some(input.memory_mb)
        } else {
            None
        };
        let mut power_state = m.hci_power_state.clone();
        let mut power_updated_at = None;

        if let Ok(cfg) = self.decrypt_cluster_config(&cluster) {
            if let Ok(prov) = build_provider(cfg) {
                if let Ok(vm) = prov.get_vm(vm_id).await {
                    vm_name = vm.name;
                    if vm.vcpu > 0 {
                        vcpu = Some(vm.vcpu);
                    }
                    if vm.memory_mb > 0 {
                        memory_mb = Some(vm.memory_mb);
                    }
                    power_state = vm.power_state;
                    power_updated_at = Some(Some(Utc::now()));
                }
            }
        }
        if (power_state.is_empty() || power_state == domain::HCI_POWER_UNKNOWN)
            && m.agent_status == "online"
        {
            power_state = domain::HCI_POWER_RUNNING.to_string();
        }
        let mut saved = self
            .repo
            .update_machine_hci_state(
                machine_code,
                MachineHciStatePatch {
                    hci_cluster_id: Some(cluster.id.clone()),
                    hci_vm_id: Some(vm_id.to_string()),
                    hci_vm_name: Some(vm_name),
                    hci_power_policy: Some(policy),
                    hci_power_state: Some(power_state),
                    hci_vcpu: vcpu,
                    hci_memory_mb: memory_mb,
                    hci_power_updated_at: power_updated_at,
                    ..Default::default()
                },
            )
            .await?;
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
            .map_err(map_hci_anyhow_error)
    }

    pub async fn power_off_machine(
        &self,
        machine_code: &str,
        force: bool,
        reason: &str,
        user_id: &str,
    ) -> ServiceResult<domain::HCIPowerOperation> {
        let action = if force {
            "force_power_off"
        } else {
            "power_off"
        };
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
            .map_err(map_hci_anyhow_error)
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
            .map_err(map_hci_anyhow_error)
    }

    pub async fn open_machine_console(
        &self,
        machine_code: &str,
        user_id: &str,
        auto_wake: bool,
        read_only: Option<bool>,
        preferred_channel: Option<&str>,
        agent_console: Option<crate::service::AgentConsoleMeta>,
    ) -> ServiceResult<CreateConsoleResult> {
        let m = self.repo.get_machine(machine_code).await?;

        let hci_available = m.is_hci_managed();
        let agent_online =
            m.agent_status == "online" && !m.advertise_host.trim().is_empty() && m.api_port > 0;
        let agent_rfb_ok = agent_online
            && agent_console
                .as_ref()
                .is_some_and(|meta| meta.rfb_available);

        let mut available_channels = Vec::new();
        if hci_available {
            available_channels.push("hci".to_string());
        }
        if agent_rfb_ok {
            available_channels.push("agent".to_string());
        }

        let pref = preferred_channel
            .unwrap_or("auto")
            .trim()
            .to_ascii_lowercase();
        let use_agent = match pref.as_str() {
            "agent" => {
                if !agent_online {
                    return Err(ServiceError::InvalidInput(
                        "PZAgent 当前离线，无法建立内置 RFB 远程桌面连接".to_string(),
                    ));
                }
                if !agent_rfb_ok {
                    return Err(ServiceError::InvalidInput(
                        "目标机 PZAgent 暂未启用内置 RFB 远程桌面（请升级 PZAgent 或开启 rfb_enabled）"
                            .to_string(),
                    ));
                }
                true
            }
            "hci" => {
                if !hci_available {
                    return Err(ServiceError::InvalidInput(
                        "该机器尚未绑定超融合虚拟机，无法打开超融合控制台".to_string(),
                    ));
                }
                false
            }
            "" | "auto" => {
                if hci_available {
                    false
                } else if agent_rfb_ok {
                    true
                } else if agent_online {
                    return Err(ServiceError::InvalidInput(
                        "该机器未绑定超融合虚拟机，且目标机 PZAgent 暂不支持内置远程桌面（请升级 PZAgent）"
                            .to_string(),
                    ));
                } else {
                    return Err(ServiceError::InvalidInput(
                        "该机器未绑定超融合虚拟机且 PZAgent 当前离线，无法打开远程控制台"
                            .to_string(),
                    ));
                }
            }
            other => {
                return Err(ServiceError::InvalidInput(format!(
                    "不支持的控制台通道: {other}（可选 auto / hci / agent）"
                )));
            }
        };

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

        if use_agent {
            let token = agent_console
                .as_ref()
                .map(|meta| meta.console_token.as_str())
                .unwrap_or_default();
            let sess = self
                .console_proxy
                .create_agent_session(&m, token, user_id, effective_ro)
                .await
                .map_err(map_hci_anyhow_error)?;

            let power_state = if m.hci_power_state.trim().is_empty() {
                domain::HCI_POWER_RUNNING.to_string()
            } else {
                m.hci_power_state.clone()
            };

            return Ok(CreateConsoleResult {
                status: "ready".to_string(),
                session_id: sess.session_id.clone(),
                proxy_url: sess.ws_proxy_url(),
                protocol: sess.protocol,
                console_type: sess.console_type,
                channel: "agent".to_string(),
                available_channels,
                read_only: sess.read_only,
                auto_read_only: has_task_running,
                is_mock: false,
                machine_code: m.machine_code.clone(),
                machine_name: m.display_name().to_string(),
                power_state,
                execution_status: m.execution_status,
                ..Default::default()
            });
        }

        let cluster = self
            .repo
            .get_hci_cluster(&m.hci_cluster_id)
            .await
            .map_err(|e| match e {
                StoreError::NotFound => {
                    ServiceError::InvalidInput("关联的超融合集群不存在".to_string())
                }
                other => ServiceError::from(other),
            })?;

        let cfg = self.decrypt_cluster_config(&cluster)?;
        let prov = build_provider(cfg)?;

        let mut power_state = m.hci_power_state.clone();
        if let Ok(vm) = prov.get_vm(&m.hci_vm_id).await {
            power_state = vm.power_state.clone();
            let _ = self
                .repo
                .update_machine_hci_state(
                    &m.machine_code,
                    MachineHciStatePatch {
                        hci_power_state: Some(vm.power_state),
                        hci_power_updated_at: Some(Some(Utc::now())),
                        ..Default::default()
                    },
                )
                .await;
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
                channel: "hci".to_string(),
                available_channels,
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
                channel: "hci".to_string(),
                available_channels,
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
            .map_err(map_hci_anyhow_error)?;

        Ok(CreateConsoleResult {
            status: "ready".to_string(),
            session_id: sess.session_id.clone(),
            proxy_url: sess.entry_proxy_url(),
            protocol: sess.protocol,
            console_type: sess.console_type,
            channel: "hci".to_string(),
            available_channels,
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

fn decrypt_with_cipher(
    cipher: &Cipher,
    cluster: &domain::HCICluster,
) -> anyhow::Result<ClusterConfig> {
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

#[cfg(test)]
mod error_mapping_tests {
    use super::*;

    #[test]
    fn hci_anyhow_error_preserves_store_internal_and_not_found() {
        let db_err = anyhow::Error::new(StoreError::Other("connection reset".into()))
            .context("读取超融合集群失败");
        assert!(matches!(
            map_hci_anyhow_error(db_err),
            ServiceError::Internal(_)
        ));

        let nf_err = anyhow::Error::new(StoreError::NotFound).context("集群不存在");
        assert!(matches!(
            map_hci_anyhow_error(nf_err),
            ServiceError::NotFound(_)
        ));

        let biz_err = anyhow::anyhow!("vCPU 超出上限");
        assert!(matches!(
            map_hci_anyhow_error(biz_err),
            ServiceError::InvalidInput(_)
        ));
    }
}
