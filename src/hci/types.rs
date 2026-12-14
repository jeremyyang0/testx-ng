use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Once};
use std::time::Duration;
use utoipa::ToSchema;

use crate::domain;
use crate::serde_helpers::{deserialize_null_default, is_zero_i32};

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
        self.kind == ErrorKind::NotFound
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
}

/// 将各厂商常见的虚拟机电源状态别名归一化为标准 5 态。
pub fn normalize_power_state(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "running" | "on" | "active" | "powered_on" | "poweredon" | "started" | "power_on" => {
            domain::HCI_POWER_RUNNING.to_string()
        }
        "stopped" | "off" | "shutoff" | "shutdown" | "powered_off" | "poweredoff" | "halted"
        | "power_off" => domain::HCI_POWER_STOPPED.to_string(),
        "starting" | "booting" | "powering_on" | "starting_up" | "building" => {
            domain::HCI_POWER_STARTING.to_string()
        }
        "stopping" | "shutting_down" | "powering_off" | "suspending" => {
            domain::HCI_POWER_STOPPING.to_string()
        }
        _ => domain::HCI_POWER_UNKNOWN.to_string(),
    }
}

/// 禁用环境代理并支持自签证书开关的 `reqwest::Client`。
pub fn build_http_client(verify_ssl: bool, timeout: Duration, follow_redirects: bool) -> reqwest::Client {
    ensure_rustls_provider();
    let timeout = if timeout.is_zero() {
        Duration::from_secs(30)
    } else {
        timeout
    };
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .danger_accept_invalid_certs(!verify_ssl)
        .timeout(timeout);
    if !follow_redirects {
        builder = builder.redirect(reqwest::redirect::Policy::none());
    }
    builder.build().unwrap_or_else(|_| reqwest::Client::new())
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
