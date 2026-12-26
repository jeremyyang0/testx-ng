use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use utoipa::ToSchema;

use crate::serde_helpers::{deserialize_null_default, is_false};

pub const SUPPORTED_AGENT_OS: &[&str] = &["windows", "linux"];
pub const ENABLED_AGENT_ARCHS: &[&str] = &["amd64"];
pub const RESERVED_AGENT_ARCHS: &[&str] = &["arm64"];

pub const UPDATE_STATE_UP_TO_DATE: &str = "up_to_date";
pub const UPDATE_STATE_AVAILABLE: &str = "update_available";
pub const UPDATE_STATE_NO_PACKAGE: &str = "no_package";
pub const UPDATE_STATE_UNSUPPORTED: &str = "unsupported";

/// 平台托管的单个 PZAgent 发行版本（按 SemVer 聚合多个 OS × Arch 二进制产物）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct AgentRelease {
    #[serde(default)]
    pub version: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub notes: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_active: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub published_by: String,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub artifacts: Vec<AgentReleaseArtifact>,
}

/// 单个 OS × Arch 二进制产物元数据。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct AgentReleaseArtifact {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub filename: String,
    #[serde(skip)]
    pub storage_rel_path: String,
    #[serde(default)]
    pub size_bytes: i64,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub download_count: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub uploaded_by: String,
    #[serde(default)]
    pub uploaded_at: DateTime<Utc>,
}

/// 单台测试机的 Agent 版本更新检测结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct MachineUpdateCheck {
    pub machine_code: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub machine_name: String,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub current_version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub normalized_os: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub normalized_arch: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target_version: String,
    /// `up_to_date` | `update_available` | `no_package` | `unsupported`
    pub update_state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<AgentReleaseArtifact>,
}

/// 归一化 SemVer 版本号（去除可选前导 `v`，要求 `MAJOR.MINOR.PATCH`，支持可选 `-prerelease`）。
pub fn normalize_agent_version(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("版本号不能为空且长度不得超过 64 字符".to_string());
    }
    let (core, pre) = match trimmed.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (trimmed, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()))
    {
        return Err("版本号须符合 SemVer 格式，例如 1.0.0 或 1.0.1-rc.1".to_string());
    }
    let maj: u64 = parts[0]
        .parse()
        .map_err(|_| "主版本号超出范围".to_string())?;
    let min: u64 = parts[1]
        .parse()
        .map_err(|_| "次版本号超出范围".to_string())?;
    let pat: u64 = parts[2].parse().map_err(|_| "修订号超出范围".to_string())?;

    if let Some(p) = pre {
        if p.is_empty()
            || !p
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            return Err("预发布标签仅允许字母、数字、点、横杠或下划线".to_string());
        }
        Ok(format!("{maj}.{min}.{pat}-{p}"))
    } else {
        Ok(format!("{maj}.{min}.{pat}"))
    }
}

/// 比较两个 SemVer 版本号大小（合法版本按主/次/修订与正式版>预发布排序）。
pub fn compare_semver(a: &str, b: &str) -> Ordering {
    let parse = |s: &str| -> (u64, u64, u64, bool, String) {
        let trimmed = s.trim().trim_start_matches(['v', 'V']);
        let (core, pre) = match trimmed.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (trimmed, None),
        };
        let mut it = core.split('.');
        let maj = it.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let min = it.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let pat = it.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        // 正式版（is_release=true）大于同号预发布版（is_release=false）
        match pre {
            Some(p) => (maj, min, pat, false, p.to_ascii_lowercase()),
            None => (maj, min, pat, true, String::new()),
        }
    };
    parse(a).cmp(&parse(b))
}

/// 校验并归一化上传/下载指定的目标操作系统（仅支持 `windows` / `linux`）。
pub fn normalize_release_os(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "windows" | "win" | "win32" | "win64" => Ok("windows"),
        "linux" => Ok("linux"),
        other => Err(format!(
            "不支持的操作系统「{other}」，当前仅支持 windows 与 linux"
        )),
    }
}

/// 校验并归一化上传/下载指定的 CPU 架构（当前开放 `amd64`，预留 `arm64`）。
pub fn normalize_release_arch(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "amd64" | "x86_64" | "x64" => Ok("amd64"),
        "arm64" | "aarch64" => {
            Err("当前暂仅开放 amd64 架构，arm64 架构已预留将在后续版本开放".to_string())
        }
        other => Err(format!(
            "不支持的 CPU 架构「{other}」，当前仅支持 amd64（预留 arm64）"
        )),
    }
}

/// 将测试机心跳上报的 `os_type` / `os_raw` 归类为标准发行平台（`windows` / `linux`）。
pub fn normalize_machine_os(os_type: &str, os_raw: &str) -> Option<&'static str> {
    let combined = format!("{os_type} {os_raw}").to_ascii_lowercase();
    if combined.contains("win") {
        return Some("windows");
    }
    if combined.contains("linux")
        || combined.contains("ubuntu")
        || combined.contains("debian")
        || combined.contains("centos")
        || combined.contains("rocky")
        || combined.contains("alma")
        || combined.contains("fedora")
        || combined.contains("openeuler")
        || combined.contains("kylin")
        || combined.contains("uos")
        || combined.contains("uniontech")
        || combined.contains("麒麟")
        || combined.contains("统信")
    {
        return Some("linux");
    }
    None
}

/// 将测试机心跳上报的 `arch` 归类为标准发行架构（`amd64` / `arm64`）。
pub fn normalize_machine_arch(arch: &str) -> Option<&'static str> {
    match arch.trim().to_ascii_lowercase().as_str() {
        "amd64" | "x86_64" | "x64" => Some("amd64"),
        "arm64" | "aarch64" => Some("arm64"),
        _ => None,
    }
}

/// 校验上传的二进制魔数是否匹配目标操作系统（Windows PE `MZ` / Linux ELF `\x7fELF`）。
pub fn verify_binary_magic(os: &str, data: &[u8]) -> Result<(), String> {
    if data.is_empty() {
        return Err("上传文件为空".to_string());
    }
    match os {
        "windows" => {
            if data.len() < 2 || &data[..2] != b"MZ" {
                return Err(
                    "文件内容不是合法的 Windows PE 可执行文件（缺少 MZ 文件头）".to_string()
                );
            }
        }
        "linux" => {
            if data.len() < 4 || &data[..4] != b"\x7fELF" {
                return Err(
                    "文件内容不是合法的 Linux ELF 可执行文件（缺少 ELF 文件头）".to_string()
                );
            }
        }
        _ => return Err(format!("不支持的操作系统: {os}")),
    }
    Ok(())
}

/// 生成规范的下载文件名。
pub fn canonical_artifact_filename(version: &str, os: &str, arch: &str) -> String {
    if os == "windows" {
        format!("pzagent-{version}-{os}-{arch}.exe")
    } else {
        format!("pzagent-{version}-{os}-{arch}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_compares_semver() {
        assert_eq!(normalize_agent_version("v1.0.2").unwrap(), "1.0.2");
        assert_eq!(normalize_agent_version("1.2.3-rc.1").unwrap(), "1.2.3-rc.1");
        assert!(normalize_agent_version("1.0").is_err());
        assert_eq!(compare_semver("1.0.10", "1.0.2"), Ordering::Greater);
        assert_eq!(compare_semver("1.0.0", "1.0.0-rc.1"), Ordering::Greater);
        assert_eq!(compare_semver("v1.0.0", "1.0.0"), Ordering::Equal);
    }

    #[test]
    fn normalizes_os_and_arch() {
        assert_eq!(
            normalize_machine_os("Win7", "Windows 7 (7601)"),
            Some("windows")
        );
        assert_eq!(
            normalize_machine_os("麒麟(x86)", "Kylin V10"),
            Some("linux")
        );
        assert_eq!(normalize_machine_os("统信UOS(x86)", ""), Some("linux"));
        assert_eq!(normalize_machine_arch("x86_64"), Some("amd64"));
        assert_eq!(normalize_machine_arch("aarch64"), Some("arm64"));
        assert_eq!(normalize_release_arch("x86_64").unwrap(), "amd64");
        assert!(normalize_release_arch("arm64").is_err());
    }

    #[test]
    fn verifies_binary_magic() {
        assert!(verify_binary_magic("windows", b"MZ\x90\x00").is_ok());
        assert!(verify_binary_magic("windows", b"\x7fELF").is_err());
        assert!(verify_binary_magic("linux", b"\x7fELF\x02\x01").is_ok());
        assert!(verify_binary_magic("linux", b"MZ\x90\x00").is_err());
    }
}
