use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use utoipa::ToSchema;

use crate::serde_helpers::{deserialize_null_default, is_false, is_zero_i32};

/// 心跳采集的宿主机资源占用。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct MachineResources {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_percent: Option<f64>,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "String::is_empty"
    )]
    pub disk_path: String,
}

/// 单次心跳的资源采样，用于前端展示最近 10 次迷你趋势图。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ResourceSample {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_percent: Option<f64>,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "String::is_empty"
    )]
    pub disk_path: String,
    #[serde(default)]
    pub sampled_at: DateTime<Utc>,
}

/// 统一资源池中的一台 PZAgent 机器（含三维度状态：Agent 控制域、执行域、超融合电源域）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Machine {
    #[serde(default)]
    pub machine_code: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub protocol_version: i32,
    #[serde(default)]
    pub agent_instance_id: String,
    #[serde(default)]
    pub agent_version: String,
    #[serde(default)]
    pub hostname: String,
    #[serde(default)]
    pub os_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub os_raw: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub advertise_host: String,
    #[serde(default)]
    pub api_port: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mac_address: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub mac_addresses: Vec<String>,
    #[serde(default)]
    pub agent_sync_version: i64,
    #[serde(default)]
    pub agent_status: String,
    #[serde(default)]
    pub execution_status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub current_execution_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub current_task_id: String,
    #[serde(default)]
    pub screen_available: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub screen_reason: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub resources: MachineResources,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub resource_history: Vec<ResourceSample>,
    #[serde(default)]
    pub last_heartbeat_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,

    // 超融合基础架构电源状态域
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hci_cluster_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hci_vm_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hci_vm_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hci_power_policy: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hci_power_state: String,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub hci_vcpu: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub hci_memory_mb: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hci_power_updated_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hci_last_boot_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hci_idle_since: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hci_stopped_since: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub hci_boot_failures: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hci_backoff_until: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hci_last_error: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hci_console_active_until: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hci_template_id: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hci_is_cloned: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hci_name_locked: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hci_clone_purpose: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hci_auto_destroy_at: Option<DateTime<Utc>>,
    /// 当前正在占用该机进行排障的 AI 会话 ID（非空表示被占用中；释放占用后清空并从释放时刻起开始回收倒计时）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ai_diag_session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_diag_acquired_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_diag_released_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub ai_diag_idle_ttl_minutes: i32,

    // 聚合展示字段（由服务/API层按上下文填充）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hci_cluster_name: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub project_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_favorite: bool,

    // PZAgent 版本托管与更新检测聚合字段（按当前推荐版动态计算）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub agent_os_family: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub agent_arch_norm: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub agent_update_status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub latest_agent_version: String,
    /// 目标机 PZAgent 是否已上报启用内置 RFB 远程桌面（聚合展示字段，不落库）
    #[serde(default, skip_serializing_if = "is_false")]
    pub agent_rfb_available: bool,
}

impl Machine {
    pub fn display_name(&self) -> &str {
        for candidate in [
            self.name.as_str(),
            self.hostname.as_str(),
            self.hci_vm_name.as_str(),
            self.machine_code.as_str(),
        ] {
            let s = candidate.trim();
            if !s.is_empty() {
                return s;
            }
        }
        &self.machine_code
    }

    pub fn is_hci_managed(&self) -> bool {
        !self.hci_cluster_id.trim().is_empty() && !self.hci_vm_id.trim().is_empty()
    }

    pub fn is_managed_stopped(&self) -> bool {
        self.is_hci_managed()
            && self.hci_power_state.eq_ignore_ascii_case("stopped")
            && self.agent_status != "online"
    }

    pub fn effective_hci_power_policy(&self) -> &'static str {
        match self.hci_power_policy.trim().to_ascii_lowercase().as_str() {
            "elastic" => "elastic",
            "always_on" => "always_on",
            "manual" => "manual",
            _ => "unmanaged",
        }
    }
}

/// 将常见 MAC 格式归一化为小写冒号分隔（`aa:bb:cc:dd:ee:ff`），非法/全零/广播返回空串。
pub fn normalize_mac_address(raw: &str) -> String {
    let hex: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect();
    if hex.len() != 12 {
        return String::new();
    }
    let normalized = format!(
        "{}:{}:{}:{}:{}:{}",
        &hex[0..2],
        &hex[2..4],
        &hex[4..6],
        &hex[6..8],
        &hex[8..10],
        &hex[10..12]
    );
    if normalized == "00:00:00:00:00:00" || normalized == "ff:ff:ff:ff:ff:ff" {
        return String::new();
    }
    normalized
}

/// 生成存量未升级旧版 PZAgent 可能使用的 4 种原始 MAC 格式 MD5（兼容 Windows 大写短横线与 Linux 小写冒号）。
pub fn mac_md5_candidates(raw: &str) -> HashSet<String> {
    use md5::{Digest, Md5};

    let norm = normalize_mac_address(raw);
    if norm.is_empty() {
        return HashSet::new();
    }
    let upper = norm.to_ascii_uppercase();
    let dash = norm.replace(':', "-");
    let upper_dash = upper.replace(':', "-");
    let mut out = HashSet::with_capacity(4);
    for v in [norm, upper, dash, upper_dash] {
        let digest = Md5::digest(v.as_bytes());
        out.insert(hex::encode(digest));
    }
    out
}

/// 生成 `pzagent-ng` 基于归一化 MAC 派生的机器码（`ng-` + SHA-256 前 16 位小写十六进制）。
pub fn derive_ng_machine_code(raw: &str) -> String {
    use sha2::{Digest, Sha256};

    let norm = normalize_mac_address(raw);
    if norm.is_empty() {
        return String::new();
    }
    let digest = Sha256::digest(norm.as_bytes());
    let encoded = hex::encode(digest);
    format!("ng-{}", &encoded[..16])
}

/// 生成单张 MAC 对应的全部机器码候选集（兼容旧版 Python Agent 4 种 MD5 格式与 `pzagent-ng` 的 `ng-<sha256[:16]>`）。
pub fn mac_machine_code_candidates(raw: &str) -> HashSet<String> {
    let mut out = mac_md5_candidates(raw);
    let ng = derive_ng_machine_code(raw);
    if !ng.is_empty() {
        out.insert(ng);
    }
    out
}

/// 判断两组 MAC 列表经归一化后是否存在非空交集。
pub fn has_mac_intersection(a: &[String], b: &[String]) -> bool {
    let set: HashSet<String> = a
        .iter()
        .map(|s| normalize_mac_address(s))
        .filter(|s| !s.is_empty())
        .collect();
    b.iter()
        .map(|s| normalize_mac_address(s))
        .filter(|s| !s.is_empty())
        .any(|n| set.contains(&n))
}

/// 对主 MAC 与多网卡 MAC 列表做归一化并保序去重。
pub fn normalize_mac_list(primary: &str, all: &[String]) -> (String, Vec<String>) {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(all.len() + 1);
    let mut add = |raw: &str| {
        let norm = normalize_mac_address(raw);
        if norm.is_empty() || !seen.insert(norm.clone()) {
            return;
        }
        out.push(norm);
    };
    add(primary);
    for item in all {
        add(item);
    }
    if out.is_empty() {
        return (String::new(), Vec::new());
    }
    let first = out[0].clone();
    (first, out)
}

/// 任务对一台资源池机器的排他租约。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Allocation {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub machine_code: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub agent_url: String,
    #[serde(default)]
    pub batches_completed: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub failure_reason: String,
    #[serde(default)]
    pub allocated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joined_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released_at: Option<DateTime<Utc>>,
}
