use regex::{Captures, Regex};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, OnceLock};

use crate::domain;
use crate::service::{is_safe_http_url, ServiceError, ServiceResult};
use crate::store::Store;

fn template_placeholder_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{\{\s*([a-zA-Z0-9_.-]+)\s*\}\}").unwrap())
}

/// FrameworkService 管理框架中心注册、能力校验以及跨 OS 命令配方合并与渲染。
pub struct FrameworkService {
    pub(crate) repo: Arc<dyn Store>,
}

impl FrameworkService {
    pub fn new(repo: Arc<dyn Store>) -> Self {
        Self { repo }
    }

    pub async fn register(&self, mut fw: domain::Framework) -> ServiceResult<domain::Framework> {
        fw.params = normalize_framework_params(&fw.params);
        normalize_aggregate_config(&mut fw.execution_spec.aggregate_config);
        validate_framework(&fw)?;
        Ok(self.repo.create_framework(fw).await?)
    }

    pub async fn update(&self, mut fw: domain::Framework) -> ServiceResult<domain::Framework> {
        fw.params = normalize_framework_params(&fw.params);
        normalize_aggregate_config(&mut fw.execution_spec.aggregate_config);
        validate_framework(&fw)?;
        Ok(self.repo.update_framework(fw).await?)
    }

    pub async fn add_param(
        &self,
        framework_name: &str,
        mut param: domain::ParamSpec,
    ) -> ServiceResult<domain::Framework> {
        param.key = param.key.trim().to_string();
        param.label = param.label.trim().to_string();
        domain::validate_param_spec(&param)
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
        let mut fw = self.repo.get_framework(framework_name).await?;
        if fw.params.iter().any(|existing| existing.key == param.key) {
            return Err(ServiceError::Conflict(format!(
                "参数键已存在: {}",
                param.key
            )));
        }
        fw.params.push(param);
        fw.params = normalize_framework_params(&fw.params);
        Ok(self.repo.update_framework(fw).await?)
    }

    pub async fn update_param(
        &self,
        framework_name: &str,
        key: &str,
        mut param: domain::ParamSpec,
    ) -> ServiceResult<domain::Framework> {
        param.key = key.trim().to_string();
        param.label = param.label.trim().to_string();
        domain::validate_param_spec(&param)
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
        let mut fw = self.repo.get_framework(framework_name).await?;
        let Some(slot) = fw.params.iter_mut().find(|p| p.key == param.key) else {
            return Err(ServiceError::NotFound(format!("参数不存在: {}", param.key)));
        };
        *slot = param;
        fw.params = normalize_framework_params(&fw.params);
        Ok(self.repo.update_framework(fw).await?)
    }

    pub async fn delete_param(
        &self,
        framework_name: &str,
        key: &str,
    ) -> ServiceResult<domain::Framework> {
        let key = key.trim();
        let mut fw = self.repo.get_framework(framework_name).await?;
        let prev_len = fw.params.len();
        fw.params.retain(|p| p.key != key);
        if fw.params.len() == prev_len {
            return Err(ServiceError::NotFound(format!("参数不存在: {key}")));
        }
        fw.params = normalize_framework_params(&fw.params);
        Ok(self.repo.update_framework(fw).await?)
    }

    pub async fn get(&self, name: &str) -> ServiceResult<domain::Framework> {
        Ok(self.repo.get_framework(name).await?)
    }

    pub async fn list(&self) -> ServiceResult<Vec<domain::Framework>> {
        Ok(self.repo.list_frameworks().await?)
    }

    pub async fn delete(&self, name: &str) -> ServiceResult<()> {
        Ok(self.repo.delete_framework(name).await?)
    }
}

pub fn normalize_framework_params(params: &[domain::ParamSpec]) -> Vec<domain::ParamSpec> {
    if params.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<domain::ParamSpec> = params
        .iter()
        .cloned()
        .map(|mut p| {
            p.key = p.key.trim().to_string();
            p.label = p.label.trim().to_string();
            p.description = p.description.trim().to_string();
            let stage = p.apply_stage.trim().to_ascii_lowercase();
            p.apply_stage = if stage.is_empty() {
                "run".to_string()
            } else {
                stage
            };
            p
        })
        .collect();
    out.sort_by(|a, b| {
        a.sort_order
            .cmp(&b.sort_order)
            .then_with(|| a.key.cmp(&b.key))
    });
    out
}

fn normalize_aggregate_config(cfg: &mut domain::ReportAggregationConfig) {
    let raw_mode = cfg.mode.trim();
    if !raw_mode.is_empty() {
        let norm = cfg.normalized_mode();
        if !norm.is_empty() {
            cfg.mode = norm.to_string();
        }
    } else {
        cfg.mode.clear();
    }
    cfg.allure_server_url = cfg
        .allure_server_url
        .trim()
        .trim_end_matches('/')
        .to_string();
    cfg.allure_server_version = cfg.allure_server_version.trim().to_string();
}

fn validate_framework(fw: &domain::Framework) -> ServiceResult<()> {
    if fw.name.trim().is_empty() {
        return Err(ServiceError::InvalidInput(
            "框架标识 name 不能为空".to_string(),
        ));
    }
    if fw.display_name.trim().is_empty() {
        return Err(ServiceError::InvalidInput(
            "框架展示名称 display_name 不能为空".to_string(),
        ));
    }
    fw.capabilities
        .validate()
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    if fw.execution_spec.commands.run.is_empty() && !fw.capabilities.custom_coordinator {
        return Err(ServiceError::InvalidInput(
            "必须配置 commands.run 核心执行命令".to_string(),
        ));
    }
    if fw.capabilities.case_queue_distributed && fw.execution_spec.commands.collect.is_empty() {
        return Err(ServiceError::InvalidInput(
            "开启 case_queue_distributed 能力必须配置 commands.collect 用例收集命令".to_string(),
        ));
    }
    if fw.capabilities.custom_coordinator
        && (fw.execution_spec.commands.master.is_empty()
            || fw.execution_spec.commands.worker.is_empty())
    {
        return Err(ServiceError::InvalidInput(
            "开启 custom_coordinator 能力必须同时配置 commands.master 与 commands.worker 命令"
                .to_string(),
        ));
    }
    let agg_cfg = &fw.execution_spec.aggregate_config;
    if !agg_cfg.mode.trim().is_empty() && agg_cfg.normalized_mode().is_empty() {
        return Err(ServiceError::InvalidInput(format!(
            "不支持的报告聚合方式: {}（仅支持 allure_server / command）",
            agg_cfg.mode
        )));
    }
    if !agg_cfg.allure_server_url.trim().is_empty() && !is_safe_http_url(&agg_cfg.allure_server_url)
    {
        return Err(ServiceError::InvalidInput(
            "Allure 报告服务器地址必须以 http:// 或 https:// 开头".to_string(),
        ));
    }
    let mut seen = HashSet::with_capacity(fw.params.len());
    for p in &fw.params {
        domain::validate_param_spec(p).map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
        if !seen.insert(p.key.as_str()) {
            return Err(ServiceError::InvalidInput(format!(
                "框架参数键重复: {}",
                p.key
            )));
        }
    }
    Ok(())
}

/// 按项目覆写与目标机器 OS 合并渲染后的最终执行命令及各阶段环境变量。
#[derive(Debug, Clone, Default)]
pub struct ResolvedCommands {
    pub shell: String,
    pub setup_shell: String,
    pub collect_shell: String,
    pub run_shell: String,
    pub teardown_shell: String,
    pub workdir: String,
    pub env: BTreeMap<String, String>,
    pub setup_env: BTreeMap<String, String>,
    pub collect_env: BTreeMap<String, String>,
    pub run_env: BTreeMap<String, String>,
    pub teardown_env: BTreeMap<String, String>,
    pub graceful_cancel_timeout: i32,
    pub batch_mode: String,
    pub shard_artifact_kind: String,
    pub batch_config: domain::BatchWorkerConfig,
    pub setup_command: String,
    pub collect_command: String,
    pub run_command: String,
    pub teardown_command: String,
    pub collect_cli_args: String,
    pub run_cli_args: String,
}

pub fn resolve_execution_commands(
    fw: &domain::Framework,
    project: &domain::Project,
    stage: &str,
    target_os_type: &str,
    params: &BTreeMap<String, Value>,
    retry_targets: &[domain::RetryTarget],
    branch: &str,
) -> ServiceResult<ResolvedCommands> {
    resolve_execution_commands_with_extra(
        fw,
        project,
        stage,
        target_os_type,
        params,
        retry_targets,
        branch,
        "",
    )
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_execution_commands_with_extra(
    fw: &domain::Framework,
    project: &domain::Project,
    stage: &str,
    target_os_type: &str,
    params: &BTreeMap<String, Value>,
    retry_targets: &[domain::RetryTarget],
    branch: &str,
    extra_cli_args: &str,
) -> ServiceResult<ResolvedCommands> {
    let spec = fw
        .execution_spec
        .merge_with(&project.execution_spec_override);

    let primary_set = match stage {
        "standalone" | "run" | "execute" => &spec.commands.run,
        "collect" => &spec.commands.collect,
        "aggregate" => &spec.commands.aggregate,
        "master" => &spec.commands.master,
        "worker" => {
            if fw.capabilities.custom_coordinator && !spec.commands.worker.is_empty() {
                &spec.commands.worker
            } else {
                &spec.commands.run
            }
        }
        _ => {
            return Err(ServiceError::InvalidInput(format!(
                "未知执行阶段或角色: {stage}"
            )));
        }
    };

    let mut base_shell = domain::normalize_shell(&spec.shell);
    if base_shell.is_empty() {
        base_shell = "auto";
    }

    let (raw_run, run_shell) = primary_set.resolve_with_shell(target_os_type, base_shell);
    if raw_run.is_empty() {
        return Err(ServiceError::InvalidInput(format!(
            "框架 {} 未配置阶段 {} 在系统 {} 下的命令",
            fw.name, stage, target_os_type
        )));
    }

    let (raw_setup, setup_shell) = spec.setup.resolve_with_shell(target_os_type, base_shell);
    let (raw_teardown, teardown_shell) =
        spec.teardown.resolve_with_shell(target_os_type, base_shell);
    let (raw_collect, collect_shell) = spec
        .commands
        .collect
        .resolve_with_shell(target_os_type, base_shell);

    let collect_cli_args = build_stage_cli_args(&fw.params, params, "collect", target_os_type, "");
    let run_cli_args =
        build_stage_cli_args(&fw.params, params, stage, target_os_type, extra_cli_args);

    let global_env = render_env_map(&spec.env, params, retry_targets, branch);
    let setup_env = render_env_map(&spec.setup.env, params, retry_targets, branch);
    let mut collect_env = render_env_map(&spec.commands.collect.env, params, retry_targets, branch);
    let mut run_env = render_env_map(&primary_set.env, params, retry_targets, branch);
    let teardown_env = render_env_map(&spec.teardown.env, params, retry_targets, branch);

    if !collect_cli_args.is_empty() {
        collect_env.insert("TESTX_CLI_ARGS".to_string(), collect_cli_args.clone());
    }
    if !run_cli_args.is_empty() {
        run_env.insert("TESTX_CLI_ARGS".to_string(), run_cli_args.clone());
    }

    let workdir = if spec.workdir.trim().is_empty() {
        ".".to_string()
    } else {
        spec.workdir.trim().to_string()
    };
    let grace = if spec.graceful_cancel_timeout <= 0 {
        15
    } else {
        spec.graceful_cancel_timeout
    };
    let batch_mode = if !spec.batch_mode.trim().is_empty() {
        spec.batch_mode.trim().to_string()
    } else if fw.capabilities.case_queue_distributed {
        "agent_loop".to_string()
    } else {
        "oneshot".to_string()
    };
    let shard_artifact_kind =
        if matches!(stage, "aggregate" | "collect") || !fw.capabilities.shard_artifacts {
            String::new()
        } else if !spec.shard_artifact_kind.trim().is_empty() {
            spec.shard_artifact_kind.trim().to_string()
        } else if matches!(
            spec.effective_aggregate_mode(),
            domain::EffectiveAggregateMode::AllureServer { .. }
        ) || matches!(
            fw.name.trim().to_ascii_lowercase().as_str(),
            "markrunner" | "pytest"
        ) {
            "allure_results".to_string()
        } else {
            String::new()
        };

    Ok(ResolvedCommands {
        shell: base_shell.to_string(),
        setup_shell,
        collect_shell,
        run_shell,
        teardown_shell,
        workdir,
        env: global_env,
        setup_env,
        collect_env,
        run_env,
        teardown_env,
        graceful_cancel_timeout: grace,
        batch_mode,
        shard_artifact_kind,
        batch_config: spec.batch_config,
        setup_command: render_command_template(&raw_setup, params, retry_targets, branch),
        collect_command: render_stage_command_template(
            &raw_collect,
            &collect_cli_args,
            params,
            retry_targets,
            branch,
        ),
        run_command: render_stage_command_template(
            &raw_run,
            &run_cli_args,
            params,
            retry_targets,
            branch,
        ),
        teardown_command: render_command_template(&raw_teardown, params, retry_targets, branch),
        collect_cli_args,
        run_cli_args,
    })
}

/// 按框架参数定义（适用阶段与排序）及任务 params 拼装目标 OS 安全的命令行参数串。
pub fn build_stage_cli_args(
    fw_params: &[domain::ParamSpec],
    values: &BTreeMap<String, Value>,
    stage: &str,
    target_os_type: &str,
    extra_cli_args: &str,
) -> String {
    if stage == "aggregate" {
        return String::new();
    }
    let is_collect = stage == "collect";
    let sorted = normalize_framework_params(fw_params);
    let mut parts = Vec::with_capacity(sorted.len() + 1);

    for p in &sorted {
        if is_collect {
            if p.apply_stage != "collect" && p.apply_stage != "both" {
                continue;
            }
        } else if !p.apply_stage.is_empty() && p.apply_stage != "run" && p.apply_stage != "both" {
            continue;
        }
        let Some(raw_val) = values.get(&p.key) else {
            continue;
        };
        if raw_val.is_null() {
            continue;
        }
        match p.field_type.as_str() {
            "boolean" => {
                if to_bool_value(raw_val) {
                    parts.push(p.key.clone());
                }
            }
            "multi_select" => {
                for item in to_string_vec(raw_val) {
                    if !item.is_empty() {
                        parts.push(format!(
                            "{} {}",
                            p.key,
                            quote_shell_arg(&item, target_os_type)
                        ));
                    }
                }
            }
            _ => {
                if let Value::Array(_) = raw_val {
                    for item in to_string_vec(raw_val) {
                        parts.push(format!(
                            "{} {}",
                            p.key,
                            quote_shell_arg(&item, target_os_type)
                        ));
                    }
                    continue;
                }
                let str_val = value_to_display_string(raw_val);
                let trimmed = str_val.trim();
                if trimmed.is_empty() {
                    continue;
                }
                parts.push(format!(
                    "{} {}",
                    p.key,
                    quote_shell_arg(trimmed, target_os_type)
                ));
            }
        }
    }

    if !is_collect {
        let extra = extra_cli_args.trim();
        if !extra.is_empty() {
            parts.push(extra.to_string());
        }
    }
    parts.join(" ")
}

fn value_to_display_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn to_bool_value(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::String(s) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "yes" | "on"
        ),
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        _ => false,
    }
}

fn to_string_vec(v: &Value) -> Vec<String> {
    match v {
        Value::Array(arr) => arr
            .iter()
            .filter(|item| !item.is_null())
            .map(value_to_display_string)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![trimmed.to_string()]
            }
        }
        _ => Vec::new(),
    }
}

fn quote_shell_arg(val: &str, target_os_type: &str) -> String {
    let needs_quote = val
        .chars()
        .any(|r| r <= ' ' || "\"'\\`&|<>;$()*?%!^=,".contains(r));
    if !needs_quote {
        return val.to_string();
    }
    if target_os_type
        .trim()
        .to_ascii_lowercase()
        .starts_with("win")
    {
        let escaped = val.replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        let escaped = val.replace('\'', "'\\''");
        format!("'{escaped}'")
    }
}

fn render_stage_command_template(
    tpl: &str,
    cli_args: &str,
    params: &BTreeMap<String, Value>,
    retry_targets: &[domain::RetryTarget],
    branch: &str,
) -> String {
    let trimmed_raw = tpl.trim();
    if trimmed_raw.is_empty() {
        return String::new();
    }
    let mut has_explicit_cli = false;
    let mut has_explicit_param = false;

    let rendered = template_placeholder_re().replace_all(trimmed_raw, |caps: &Captures<'_>| {
        let key = &caps[1];
        if key == "cli_args" {
            has_explicit_cli = true;
            cli_args.to_string()
        } else if key == "project_branch" {
            branch.trim().to_string()
        } else if key == "retry_targets" {
            retry_targets
                .iter()
                .map(|t| t.case_key.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        } else if let Some(param_key) = key.strip_prefix("params.") {
            has_explicit_param = true;
            params
                .get(param_key)
                .filter(|v| !v.is_null())
                .map(value_to_display_string)
                .unwrap_or_default()
        } else {
            String::new()
        }
    });

    let final_cmd = rendered
        .split('\n')
        .map(|line| line.trim_end_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();

    let is_multiline = final_cmd.contains('\n');
    if !cli_args.is_empty() && !has_explicit_cli && !has_explicit_param && !is_multiline {
        format!("{final_cmd} {cli_args}")
    } else {
        final_cmd
    }
}

pub(crate) fn render_env_map(
    src: &BTreeMap<String, String>,
    params: &BTreeMap<String, Value>,
    retry_targets: &[domain::RetryTarget],
    branch: &str,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (k, v) in src {
        let k = k.trim();
        if k.is_empty() {
            continue;
        }
        out.insert(
            k.to_string(),
            render_command_template(v, params, retry_targets, branch),
        );
    }
    out
}

pub(crate) fn render_command_template(
    tpl: &str,
    params: &BTreeMap<String, Value>,
    retry_targets: &[domain::RetryTarget],
    branch: &str,
) -> String {
    if tpl.trim().is_empty() {
        return String::new();
    }
    let rendered = template_placeholder_re().replace_all(tpl, |caps: &Captures<'_>| {
        let key = &caps[1];
        if key == "project_branch" {
            branch.trim().to_string()
        } else if key == "retry_targets" {
            retry_targets
                .iter()
                .map(|t| t.case_key.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        } else if let Some(param_key) = key.strip_prefix("params.") {
            params
                .get(param_key)
                .filter(|v| !v.is_null())
                .map(value_to_display_string)
                .unwrap_or_default()
        } else {
            String::new()
        }
    });
    rendered.trim().to_string()
}
