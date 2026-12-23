use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use utoipa::ToSchema;

use crate::serde_helpers::{deserialize_null_default, is_zero_i32};

fn param_key_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(-{1,2})?[A-Za-z0-9_][A-Za-z0-9_.-]*$").unwrap())
}

/// 定义测试框架在平台注册时声明的可选增强能力。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FrameworkCapabilities {
    #[serde(default)]
    pub case_results: bool,
    #[serde(default)]
    pub case_retry: bool,
    #[serde(default)]
    pub report_link: bool,
    #[serde(default)]
    pub case_queue_distributed: bool,
    #[serde(default)]
    pub shard_artifacts: bool,
    #[serde(default)]
    pub custom_coordinator: bool,
}

impl FrameworkCapabilities {
    pub fn supports_distributed(&self) -> bool {
        self.case_queue_distributed || self.custom_coordinator
    }

    pub fn validate(&self) -> Result<()> {
        if self.case_retry && !self.case_results {
            return Err(anyhow!("开启 case_retry 能力前必须开启 case_results"));
        }
        if self.case_queue_distributed && !self.case_results {
            return Err(anyhow!(
                "开启 case_queue_distributed 能力前必须开启 case_results"
            ));
        }
        Ok(())
    }
}

/// 规范化命令行模式（仅允许 auto/cmd/powershell/bash/sh，否则返回空串）。
pub fn normalize_shell(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "cmd" => "cmd",
        "powershell" | "pwsh" => "powershell",
        "bash" => "bash",
        "sh" => "sh",
        "auto" => "auto",
        _ => "",
    }
}

/// 按操作系统分支配置命令（default / windows / linux）、各自命令行模式与该阶段专属环境变量。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct OSCommandSet {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub default: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub windows: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub linux: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub default_shell: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub windows_shell: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub linux_shell: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub env: BTreeMap<String, String>,
}

impl OSCommandSet {
    pub fn resolve(&self, os_type: &str) -> String {
        self.resolve_with_shell(os_type, "auto").0
    }

    pub fn resolve_with_shell(&self, os_type: &str, fallback_shell: &str) -> (String, String) {
        let mut fb = normalize_shell(fallback_shell);
        if fb.is_empty() {
            fb = "auto";
        }
        let lower = os_type.trim().to_ascii_lowercase();
        if lower.starts_with("win") {
            let cmd = self.windows.trim();
            if !cmd.is_empty() {
                let sh = normalize_shell(&self.windows_shell);
                if !sh.is_empty() {
                    return (cmd.to_string(), sh.to_string());
                }
                if fb != "auto" {
                    return (cmd.to_string(), fb.to_string());
                }
                return (cmd.to_string(), "cmd".to_string());
            }
            let sh = normalize_shell(&self.default_shell);
            if !sh.is_empty() {
                return (self.default.trim().to_string(), sh.to_string());
            }
            return (self.default.trim().to_string(), fb.to_string());
        }
        let cmd = self.linux.trim();
        if !cmd.is_empty() {
            let sh = normalize_shell(&self.linux_shell);
            if !sh.is_empty() {
                return (cmd.to_string(), sh.to_string());
            }
            if fb != "auto" {
                return (cmd.to_string(), fb.to_string());
            }
            return (cmd.to_string(), "bash".to_string());
        }
        let sh = normalize_shell(&self.default_shell);
        if !sh.is_empty() {
            return (self.default.trim().to_string(), sh.to_string());
        }
        (self.default.trim().to_string(), fb.to_string())
    }

    pub fn merge_with(&self, override_set: &OSCommandSet) -> OSCommandSet {
        let mut out = self.clone();
        if !override_set.default.trim().is_empty() {
            out.default = override_set.default.clone();
        }
        if !override_set.windows.trim().is_empty() {
            out.windows = override_set.windows.clone();
        }
        if !override_set.linux.trim().is_empty() {
            out.linux = override_set.linux.clone();
        }
        let sh = normalize_shell(&override_set.default_shell);
        if !sh.is_empty() {
            out.default_shell = sh.to_string();
        }
        let sh = normalize_shell(&override_set.windows_shell);
        if !sh.is_empty() {
            out.windows_shell = sh.to_string();
        }
        let sh = normalize_shell(&override_set.linux_shell);
        if !sh.is_empty() {
            out.linux_shell = sh.to_string();
        }
        if !self.env.is_empty() || !override_set.env.is_empty() {
            let mut merged = self.env.clone();
            for (k, v) in &override_set.env {
                merged.insert(k.clone(), v.clone());
            }
            out.env = merged;
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.default.trim().is_empty()
            && self.windows.trim().is_empty()
            && self.linux.trim().is_empty()
    }
}

/// 平台原生 xrun 模式下 PZAgent 通用认领循环与三层看门狗的默认参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct BatchWorkerConfig {
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub max_batch_size: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub lease_seconds: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub heartbeat_interval_seconds: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub active_case_stall_seconds: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub between_cases_stall_seconds: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub batch_timeout_seconds: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continue_on_batch_failure: Option<bool>,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub fatal_exit_codes: Vec<i32>,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub max_collect_wait_seconds: i32,
}

impl BatchWorkerConfig {
    pub fn is_default_empty(&self) -> bool {
        self.max_batch_size == 0
            && self.lease_seconds == 0
            && self.heartbeat_interval_seconds == 0
            && self.active_case_stall_seconds == 0
            && self.between_cases_stall_seconds == 0
            && self.batch_timeout_seconds == 0
            && self.continue_on_batch_failure.is_none()
            && self.fatal_exit_codes.is_empty()
            && self.max_collect_wait_seconds == 0
    }

    pub fn merge_with(&self, override_cfg: &BatchWorkerConfig) -> BatchWorkerConfig {
        let mut out = self.clone();
        if override_cfg.max_batch_size > 0 {
            out.max_batch_size = override_cfg.max_batch_size;
        }
        if override_cfg.lease_seconds > 0 {
            out.lease_seconds = override_cfg.lease_seconds;
        }
        if override_cfg.heartbeat_interval_seconds > 0 {
            out.heartbeat_interval_seconds = override_cfg.heartbeat_interval_seconds;
        }
        if override_cfg.active_case_stall_seconds > 0 {
            out.active_case_stall_seconds = override_cfg.active_case_stall_seconds;
        }
        if override_cfg.between_cases_stall_seconds > 0 {
            out.between_cases_stall_seconds = override_cfg.between_cases_stall_seconds;
        }
        if override_cfg.batch_timeout_seconds > 0 {
            out.batch_timeout_seconds = override_cfg.batch_timeout_seconds;
        }
        if override_cfg.continue_on_batch_failure.is_some() {
            out.continue_on_batch_failure = override_cfg.continue_on_batch_failure;
        }
        if !override_cfg.fatal_exit_codes.is_empty() {
            out.fatal_exit_codes = override_cfg.fatal_exit_codes.clone();
        }
        if override_cfg.max_collect_wait_seconds > 0 {
            out.max_collect_wait_seconds = override_cfg.max_collect_wait_seconds;
        }
        out
    }
}

/// 后置报告聚合配置。
/// - `allure_server`：平台内核直接合并 `allure_results` 分片并推送外部 Allure 报告服务器生成链接（无需占用执行机）
/// - `command`：派发 1 台空闲执行机以 `role=aggregator` 运行 `commands.aggregate` 自定义合并命令
/// - 为空：兼容历史框架配置（若配置了 `allure_server_url` 走 `allure_server`，若配置了 `commands.aggregate` 走 `command`）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReportAggregationConfig {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mode: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub allure_server_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub allure_server_version: String,
}

impl ReportAggregationConfig {
    pub fn normalized_mode(&self) -> &'static str {
        match self.mode.trim().to_ascii_lowercase().as_str() {
            "allure_server" | "allure-server" | "server" => "allure_server",
            "command" | "cmd" => "command",
            _ => "",
        }
    }

    pub fn is_empty(&self) -> bool {
        self.mode.trim().is_empty()
            && self.allure_server_url.trim().is_empty()
            && self.allure_server_version.trim().is_empty()
    }

    pub fn merge_with(&self, override_cfg: &ReportAggregationConfig) -> ReportAggregationConfig {
        let mut out = self.clone();
        let mode = override_cfg.normalized_mode();
        if !mode.is_empty() {
            out.mode = mode.to_string();
        }
        if !override_cfg.allure_server_url.trim().is_empty() {
            out.allure_server_url = override_cfg.allure_server_url.trim().to_string();
        }
        if !override_cfg.allure_server_version.trim().is_empty() {
            out.allure_server_version = override_cfg.allure_server_version.trim().to_string();
        }
        out
    }
}

/// 解析后的有效报告聚合方式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EffectiveAggregateMode {
    None,
    AllureServer { url: String, version: String },
    Command,
}

/// 按流水线阶段声明跨 OS 启动命令。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct StageCommands {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub collect: OSCommandSet,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub run: OSCommandSet,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub aggregate: OSCommandSet,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub master: OSCommandSet,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub worker: OSCommandSet,
}

/// 去语言化的框架执行配方（平台配置、PZAgent 通用执行）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ExecutionSpec {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shell: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workdir: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub graceful_cancel_timeout: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub batch_mode: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shard_artifact_kind: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub batch_config: BatchWorkerConfig,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub setup: OSCommandSet,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub teardown: OSCommandSet,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "ReportAggregationConfig::is_empty"
    )]
    pub aggregate_config: ReportAggregationConfig,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub commands: StageCommands,
}

impl ExecutionSpec {
    pub fn effective_aggregate_mode(&self) -> EffectiveAggregateMode {
        let resolved_version = || {
            let v = self.aggregate_config.allure_server_version.trim();
            if v.is_empty() {
                "3".to_string()
            } else {
                v.to_string()
            }
        };
        match self.aggregate_config.normalized_mode() {
            "allure_server" => {
                let url = self.aggregate_config.allure_server_url.trim().to_string();
                if url.is_empty() {
                    EffectiveAggregateMode::None
                } else {
                    EffectiveAggregateMode::AllureServer {
                        url,
                        version: resolved_version(),
                    }
                }
            }
            "command" => {
                if self.commands.aggregate.is_empty() {
                    EffectiveAggregateMode::None
                } else {
                    EffectiveAggregateMode::Command
                }
            }
            _ => {
                let url = self.aggregate_config.allure_server_url.trim().to_string();
                if !url.is_empty() {
                    EffectiveAggregateMode::AllureServer {
                        url,
                        version: resolved_version(),
                    }
                } else if !self.commands.aggregate.is_empty() {
                    EffectiveAggregateMode::Command
                } else {
                    EffectiveAggregateMode::None
                }
            }
        }
    }

    pub fn merge_with(&self, override_spec: &ExecutionSpec) -> ExecutionSpec {
        let mut out = self.clone();
        if !override_spec.shell.trim().is_empty() {
            out.shell = override_spec.shell.clone();
        }
        if !override_spec.workdir.trim().is_empty() {
            out.workdir = override_spec.workdir.clone();
        }
        if override_spec.graceful_cancel_timeout > 0 {
            out.graceful_cancel_timeout = override_spec.graceful_cancel_timeout;
        }
        if !override_spec.batch_mode.trim().is_empty() {
            out.batch_mode = override_spec.batch_mode.clone();
        }
        if !override_spec.shard_artifact_kind.trim().is_empty() {
            out.shard_artifact_kind = override_spec.shard_artifact_kind.trim().to_string();
        }
        out.batch_config = self.batch_config.merge_with(&override_spec.batch_config);
        if !override_spec.env.is_empty() {
            let mut merged = self.env.clone();
            for (k, v) in &override_spec.env {
                merged.insert(k.clone(), v.clone());
            }
            out.env = merged;
        }
        out.setup = self.setup.merge_with(&override_spec.setup);
        out.teardown = self.teardown.merge_with(&override_spec.teardown);
        out.aggregate_config = self
            .aggregate_config
            .merge_with(&override_spec.aggregate_config);
        out.commands.collect = self
            .commands
            .collect
            .merge_with(&override_spec.commands.collect);
        out.commands.run = self.commands.run.merge_with(&override_spec.commands.run);
        out.commands.aggregate = self
            .commands
            .aggregate
            .merge_with(&override_spec.commands.aggregate);
        out.commands.master = self
            .commands
            .master
            .merge_with(&override_spec.commands.master);
        out.commands.worker = self
            .commands
            .worker
            .merge_with(&override_spec.commands.worker);
        out
    }
}

/// 选中用例重跑时的通用参数调整规则。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct RetryConfig {
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub clear_params: Vec<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub override_params: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target_param: String,
}

/// 框架动态表单参数元数据（支持直接映射为真实 CLI 标志，如 `-p`、`--job-start`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ParamSpec {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub field_type: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub apply_stage: String,
    #[serde(default)]
    pub clear_on_retry: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<Value>,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub options: Vec<Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub sort_order: i32,
}

pub fn validate_param_spec(p: &ParamSpec) -> Result<()> {
    let key = p.key.trim();
    if !param_key_regex().is_match(key) {
        return Err(anyhow!(
            "参数键 {:?} 格式不合法（支持如 -p、--job-start 或常规标识符）",
            p.key
        ));
    }
    if p.label.trim().is_empty() {
        return Err(anyhow!("参数 {:?} 缺少参数名 label", key));
    }
    match p.field_type.as_str() {
        "string" | "int" | "float" | "boolean" | "select" | "multi_select" => {}
        _ => {
            return Err(anyhow!(
                "参数 {:?} 的字段类型 {:?} 不受支持",
                key,
                p.field_type
            ))
        }
    }
    match p.apply_stage.trim() {
        "" | "collect" | "run" | "both" => {}
        _ => {
            return Err(anyhow!(
                "参数 {:?} 的适用阶段 {:?} 不受支持（仅支持 collect / run / both）",
                key,
                p.apply_stage
            ))
        }
    }
    if (p.field_type == "select" || p.field_type == "multi_select") && p.options.is_empty() {
        return Err(anyhow!("下拉/多选参数 {:?} 必须配置 options 候选项", key));
    }
    Ok(())
}

/// 平台中心化管理的测试框架实体。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Framework {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub capabilities: FrameworkCapabilities,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub execution_spec: ExecutionSpec,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub retry_config: RetryConfig,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub params: Vec<ParamSpec>,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}

/// 冻结任务创建时刻的框架能力快照，避免历史任务展示漂移。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FrameworkSnapshot {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub capabilities: FrameworkCapabilities,
}
