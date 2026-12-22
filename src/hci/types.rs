use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Once, OnceLock, RwLock};
use std::time::Duration;
use utoipa::ToSchema;

use crate::domain;
use crate::serde_helpers::{deserialize_null_default, is_false, is_zero_i32};

static INIT_RUSTLS: Once = Once::new();

#[allow(deprecated)]
pub fn ensure_rustls_provider() {
    INIT_RUSTLS.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// 标识超融合南向调用错误级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Auth,
    Transient,
    Permanent,
    NotFound,
}

impl ErrorKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auth => "auth",
            Self::Transient => "transient",
            Self::Permanent => "permanent",
            Self::NotFound => "not_found",
        }
    }
}

/// 超融合南向接口调用异常。
#[derive(Debug, Clone)]
pub struct ProviderError {
    pub kind: ErrorKind,
    pub status_code: u16,
    pub code: String,
    pub message: String,
}

impl ProviderError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            status_code: 0,
            code: String::new(),
            message: message.into(),
        }
    }

    pub fn with_status(kind: ErrorKind, status_code: u16, message: impl Into<String>) -> Self {
        Self {
            kind,
            status_code,
            code: String::new(),
            message: message.into(),
        }
    }

    pub fn with_code(
        kind: ErrorKind,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            status_code: 0,
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn is_not_found(&self) -> bool {
        self.kind == ErrorKind::NotFound || is_vm_not_found_error(self)
    }

    pub fn is_transient(&self) -> bool {
        self.kind == ErrorKind::Transient
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.message.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}", self.kind.as_str())
        }
    }
}

impl std::error::Error for ProviderError {}

pub type ProviderResult<T> = Result<T, ProviderError>;

const VM_NOT_FOUND_KEYWORDS: &[&str] = &[
    "not found",
    "does not exist",
    "no such server",
    "no such vm",
    "vm not exist",
    "server not exist",
    "不存在",
    "已删除",
    "找不到云主机",
    "找不到该云主机",
    "虚拟机不存在",
    "找不到",
];

const HCI_BUSY_RETRYABLE_KEYWORDS: &[&str] = &[
    "正在克隆",
    "正在关机",
    "正在开机",
    "正在重启",
    "请稍后重试",
    "稍后再试",
    "稍后重试",
    "正在快照",
    "正在迁移",
    "正在备份",
    "正在调整",
    "正在编辑",
    "正在操作",
    "正在执行",
    "任务冲突",
    "操作冲突",
    "资源被锁定",
    "已被锁定",
    "繁忙",
    "is cloning",
    "being cloned",
    "try again",
    "retry later",
    "another task is running",
    "task is running",
    "task in progress",
    "operation in progress",
    "resource is busy",
    "server is busy",
    "vm is busy",
    "resource is locked",
    "vm is locked",
    "server is locked",
    "busy",
    "locked",
];

pub fn is_vm_not_found_message(message: &str) -> bool {
    let text = message.trim().to_ascii_lowercase();
    if text.is_empty() {
        return false;
    }
    VM_NOT_FOUND_KEYWORDS.iter().any(|kw| text.contains(kw))
}

pub fn is_vm_not_found_error(err: &ProviderError) -> bool {
    if matches!(err.kind, ErrorKind::Auth | ErrorKind::Transient) {
        return false;
    }
    if err.kind == ErrorKind::NotFound || err.status_code == 404 {
        return true;
    }
    is_vm_not_found_message(&err.message)
}

pub fn is_hci_busy_retryable_message(message: &str) -> bool {
    let text = message.trim().to_ascii_lowercase();
    if text.is_empty() {
        return false;
    }
    HCI_BUSY_RETRYABLE_KEYWORDS.iter().any(|kw| text.contains(kw))
}

pub fn is_hci_busy_retryable_error(err: &ProviderError) -> bool {
    if err.kind == ErrorKind::Auth {
        return false;
    }
    if err.status_code == 423 {
        return true;
    }
    is_hci_busy_retryable_message(&err.message)
}

pub fn is_deleted_vm_status(raw_status: &str) -> bool {
    matches!(
        raw_status.trim().to_ascii_lowercase().as_str(),
        "deleted" | "soft_deleted" | "recycled" | "in_recycle" | "recycle"
    )
}

/// 解密后的集群运行配置，仅在内存传递给南向驱动，严禁打印或序列化到接口响应。
#[derive(Debug, Clone)]
pub struct ClusterConfig {
    pub cluster: domain::HCICluster,
    pub plain_auth_secret: String,
    pub extra_headers: BTreeMap<String, String>,
}

/// 超融合集群探活响应。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ClusterHealth {
    #[serde(default)]
    pub status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cluster_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider_version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub raw: BTreeMap<String, Value>,
}

/// 超融合云主机资源分组。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ServerGroup {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub parent_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub az_id: String,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub vm_count: i32,
}

/// 标准化后的超融合虚拟机信息。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct VMInfo {
    #[serde(default)]
    pub vm_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub power_state: String,
    #[serde(default)]
    pub vcpu: i32,
    #[serde(default)]
    pub memory_mb: i32,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub ip_addresses: Vec<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub mac_addresses: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hostname: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub os_family: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group_name: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub tags: BTreeMap<String, String>,
}

/// 一次幂等电源控制指令的受理结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct PowerActionResult {
    #[serde(default)]
    pub accepted: bool,
    #[serde(default)]
    pub already_in_state: bool,
    #[serde(default)]
    pub power_state: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider_task_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
}

/// 超融合异步任务状态。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ProviderTaskStatus {
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<i32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub object_id: String,
}

/// 超融合虚拟机快照元数据。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct VMSnapshotInfo {
    #[serde(default)]
    pub snapshot_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub created_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub snapshot_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_latest: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_protected: bool,
}

/// 虚拟机动态克隆入参。
#[derive(Debug, Clone, Default)]
pub struct CloneVMRequest {
    pub source_vm_id: String,
    pub name: String,
    pub count: i32,
    pub clone_type: String,
    pub snapshot_id: Option<String>,
    pub group_id: Option<String>,
    pub power_on: bool,
    pub connect_network: bool,
    pub description: String,
    pub request_id: String,
}

/// 虚拟机克隆发起结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct CloneVMResult {
    #[serde(default)]
    pub accepted: bool,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub vm_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider_task_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
}

/// 虚拟机规格与网卡连接调整入参。
#[derive(Debug, Clone, Default)]
pub struct ResizeVMRequest {
    pub vcpu: Option<i32>,
    pub memory_mb: Option<i32>,
    pub sockets: Option<i32>,
    pub name: Option<String>,
    pub group_id: Option<String>,
    pub ensure_network_connected: bool,
    pub request_id: String,
}

/// 虚拟机规格调整结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ResizeVMResult {
    #[serde(default)]
    pub accepted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vcpu: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mb: Option<i32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider_task_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
}

/// 虚拟机删除结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct DeleteVMResult {
    #[serde(default)]
    pub accepted: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub already_deleted: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider_task_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
}

/// 上游超融合返回的一次性远程控制台会话凭据。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ConsoleSession {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub console_type: String,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub expires_in: i32,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub headers: BTreeMap<String, String>,
}

/// 超融合集群核心南向驱动接口。
#[async_trait]
pub trait Provider: Send + Sync {
    async fn health(&self) -> ProviderResult<ClusterHealth>;
    async fn get_capacity(&self) -> ProviderResult<domain::HCICapacitySnapshot>;
    async fn list_groups(&self) -> ProviderResult<Vec<ServerGroup>>;
    async fn list_vms(&self) -> ProviderResult<Vec<VMInfo>>;
    async fn get_vm(&self, vm_id: &str) -> ProviderResult<VMInfo>;
    async fn power_on(&self, vm_id: &str, request_id: &str) -> ProviderResult<PowerActionResult>;
    async fn shutdown(
        &self,
        vm_id: &str,
        request_id: &str,
        reason: &str,
    ) -> ProviderResult<PowerActionResult>;
    async fn power_off(
        &self,
        vm_id: &str,
        request_id: &str,
        reason: &str,
    ) -> ProviderResult<PowerActionResult>;
    async fn reboot(
        &self,
        vm_id: &str,
        request_id: &str,
        force: bool,
    ) -> ProviderResult<PowerActionResult>;
    async fn get_task(&self, provider_task_id: &str) -> ProviderResult<Option<ProviderTaskStatus>>;
    async fn get_console(&self, vm_id: &str) -> ProviderResult<ConsoleSession>;

    async fn batch_get_vms(&self, vm_ids: &[String]) -> ProviderResult<HashMap<String, VMInfo>> {
        let wanted: HashSet<String> = vm_ids
            .iter()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .collect();
        if wanted.is_empty() {
            return Ok(HashMap::new());
        }
        let vms = self.list_vms().await?;
        Ok(vms
            .into_iter()
            .filter(|vm| wanted.contains(&vm.vm_id))
            .map(|vm| (vm.vm_id.clone(), vm))
            .collect())
    }

    /// 三态远端 VM 删除确认：
    /// - `Some(true)`: 明确不存在 / 已软删 / 在回收站
    /// - `Some(false)`: 远端确认依然存活（例如仅被移至其他分组）
    /// - `None`: 鉴权、网络超时或 5xx 异常无法确认，调用方不得删除平台记录
    async fn check_vm_deleted(&self, vm_id: &str) -> Option<bool> {
        match self.get_vm(vm_id).await {
            Ok(vm) => {
                let raw_status = vm.tags.get("raw_status").map(String::as_str).unwrap_or("");
                let is_deleted = vm
                    .tags
                    .get("is_deleted")
                    .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true"))
                    .unwrap_or(false);
                let in_recycle = vm
                    .tags
                    .get("in_recycle")
                    .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true"))
                    .unwrap_or(false);
                if is_deleted_vm_status(raw_status) || is_deleted || in_recycle {
                    Some(true)
                } else {
                    Some(false)
                }
            }
            Err(err) if is_vm_not_found_error(&err) => Some(true),
            Err(_) => None,
        }
    }

    async fn list_snapshots(&self, _vm_id: &str) -> ProviderResult<Vec<VMSnapshotInfo>> {
        Ok(Vec::new())
    }

    async fn clone_vm(&self, _req: CloneVMRequest) -> ProviderResult<CloneVMResult> {
        Err(ProviderError::new(
            ErrorKind::Permanent,
            "当前超融合驱动暂不支持虚拟机动态克隆接口",
        ))
    }

    async fn resize_vm(
        &self,
        _vm_id: &str,
        _req: ResizeVMRequest,
    ) -> ProviderResult<ResizeVMResult> {
        Err(ProviderError::new(
            ErrorKind::Permanent,
            "当前超融合驱动暂不支持虚拟机规格调整接口",
        ))
    }

    async fn delete_vm(
        &self,
        _vm_id: &str,
        _force: bool,
        _request_id: &str,
    ) -> ProviderResult<DeleteVMResult> {
        Err(ProviderError::new(
            ErrorKind::Permanent,
            "当前超融合驱动暂不支持虚拟机删除接口",
        ))
    }

    /// 批量强断电关机（支持原生批量接口的驱动可覆写为单次批量请求；默认并发单机降级）。
    async fn batch_power_off(
        &self,
        vm_ids: &[String],
        request_id: &str,
        reason: &str,
    ) -> ProviderResult<()> {
        let mut first_err: Option<ProviderError> = None;
        for chunk in vm_ids.chunks(8) {
            let futs = chunk.iter().enumerate().map(|(i, vm_id)| {
                let req = format!("{request_id}:off:{i}");
                async move {
                    match self.power_off(vm_id, &req, reason).await {
                        Ok(_) => Ok(()),
                        Err(err) if err.is_not_found() => Ok(()),
                        Err(err) => Err(err),
                    }
                }
            });
            for res in futures_util::future::join_all(futs).await {
                if let Err(e) = res {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
            }
        }
        if let Some(err) = first_err {
            Err(err)
        } else {
            Ok(())
        }
    }

    /// 批量软删除云主机（移入回收站；支持原生批量接口的驱动可覆写；默认并发单机降级）。
    async fn batch_soft_delete_vms(
        &self,
        vm_ids: &[String],
        request_id: &str,
    ) -> ProviderResult<()> {
        let mut first_err: Option<ProviderError> = None;
        for chunk in vm_ids.chunks(8) {
            let futs = chunk.iter().enumerate().map(|(i, vm_id)| {
                let req = format!("{request_id}:softdel:{i}");
                async move {
                    match self.delete_vm(vm_id, false, &req).await {
                        Ok(_) => Ok(()),
                        Err(err) if err.is_not_found() => Ok(()),
                        Err(err) => Err(err),
                    }
                }
            });
            for res in futures_util::future::join_all(futs).await {
                if let Err(e) = res {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
            }
        }
        if let Some(err) = first_err {
            Err(err)
        } else {
            Ok(())
        }
    }

    async fn ensure_vm_group(
        &self,
        _vm_id: &str,
        _group_id: Option<&str>,
        _request_id: &str,
    ) -> bool {
        false
    }
}

/// 将各厂商常见的虚拟机电源状态别名归一化为标准状态（含深信服 SCP 的 `stoping` 与 `suspend`）。
pub fn normalize_power_state(raw: &str) -> String {
    let cleaned = raw
        .trim()
        .to_ascii_lowercase()
        .replace(['-', ' '], "_");
    match cleaned.as_str() {
        "running" | "on" | "active" | "powered_on" | "poweredon" | "started" | "power_on" => {
            domain::HCI_POWER_RUNNING.to_string()
        }
        "stopped" | "off" | "shutoff" | "shutdown" | "powered_off" | "poweredoff" | "halted"
        | "power_off" | "poweroff" | "closed" => domain::HCI_POWER_STOPPED.to_string(),
        "starting" | "booting" | "powering_on" | "starting_up" | "building" => {
            domain::HCI_POWER_STARTING.to_string()
        }
        "stopping" | "stoping" | "shutting_down" | "powering_off" | "suspending" => {
            domain::HCI_POWER_STOPPING.to_string()
        }
        "suspended" | "suspend" | "paused" | "hibernated" => {
            domain::HCI_POWER_SUSPENDED.to_string()
        }
        _ => domain::HCI_POWER_UNKNOWN.to_string(),
    }
}

fn pooled_hci_http_clients() -> &'static RwLock<HashMap<(bool, u64, bool), reqwest::Client>> {
    static CLIENTS: OnceLock<RwLock<HashMap<(bool, u64, bool), reqwest::Client>>> = OnceLock::new();
    CLIENTS.get_or_init(|| RwLock::new(HashMap::new()))
}

/// 禁用环境代理、支持自签证书开关，并强制 HTTP/1.1 Title-Case 请求头以完全兼容深信服 SCP 网关。
/// 按 `(verify_ssl, timeout_secs, follow_redirects)` 复用全局长连接池，避免每次请求重建 TLS/TCP 握手。
pub fn build_http_client(
    verify_ssl: bool,
    timeout: Duration,
    follow_redirects: bool,
) -> reqwest::Client {
    ensure_rustls_provider();
    let timeout = if timeout.is_zero() {
        Duration::from_secs(30)
    } else {
        timeout
    };
    let key = (verify_ssl, timeout.as_secs().max(1), follow_redirects);
    if let Some(existing) = pooled_hci_http_clients().read().unwrap().get(&key).cloned() {
        return existing;
    }

    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .http1_only()
        .http1_title_case_headers()
        .danger_accept_invalid_certs(!verify_ssl)
        .connect_timeout(Duration::from_secs(8))
        .pool_max_idle_per_host(16)
        .pool_idle_timeout(Duration::from_secs(90))
        .tcp_keepalive(Duration::from_secs(30))
        .timeout(timeout);
    if !follow_redirects {
        builder = builder.redirect(reqwest::redirect::Policy::none());
    }
    let client = builder.build().unwrap_or_else(|_| reqwest::Client::new());
    let mut map = pooled_hci_http_clients().write().unwrap();
    map.entry(key).or_insert_with(|| client.clone()).clone()
}

#[derive(Debug)]
struct NoCertificateVerification;

impl rustls::client::danger::ServerCertVerifier for NoCertificateVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    #[allow(deprecated)]
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// 构建用于 `tokio-tungstenite` 的跳过证书校验 rustls 配置（用于 `verify_ssl=false` 自签证书）。
#[allow(deprecated)]
pub fn build_insecure_ws_rustls_config() -> Arc<rustls::ClientConfig> {
    ensure_rustls_provider();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("rustls default protocol versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoCertificateVerification))
        .with_no_client_auth();
    Arc::new(cfg)
}

pub fn option_string(opts: &BTreeMap<String, Value>, key: &str) -> String {
    match opts.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(other) => other.to_string().trim().to_string(),
    }
}

pub fn option_bool(opts: &BTreeMap<String, Value>, key: &str, fallback: bool) -> bool {
    match opts.get(key) {
        None | Some(Value::Null) => fallback,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(fallback),
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => true,
            "false" | "0" | "no" | "off" => false,
            _ => fallback,
        },
        _ => fallback,
    }
}

pub fn truncate_text(s: &str, max_bytes: usize) -> String {
    let trimmed = s.trim();
    if trimmed.len() <= max_bytes {
        return trimmed.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &trimmed[..end])
}

pub fn first_non_empty<'a>(vals: &[&'a str]) -> String {
    for v in vals {
        let s = v.trim();
        if !s.is_empty() {
            return s.to_string();
        }
    }
    String::new()
}
