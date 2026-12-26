use async_trait::async_trait;
use base64::Engine as _;
use regex::RegexBuilder;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use crate::command::ops_assets::{get_pzagent, map_pzagent_terminal_http_error};
use crate::command::{
    bool_val, clamp_int, clip_text, int_val, map_service_error, parse_number, require_fields,
    str_val, CmdResult, Command, CommandContext, CommandError, CommandResult, Deps, JsonMap, Meta,
    Permission, MODE_READ,
};
use crate::domain;
use crate::service::framework_service::{
    render_command_template, resolve_execution_commands_with_extra,
};
use crate::service::SemanticQueryRequest;

const READ_MAX_PAGE_SIZE: i32 = 50;
const READ_DEFAULT_PAGE_SIZE: i32 = 20;
const READ_MAX_LOG_CHARS: i32 = 6000;
const READ_HARD_MAX_LOG_CHARS: i32 = 16000;
const READ_MAX_ERR_RUNES: usize = 300;
const READ_FILE_LIST_DEFAULT_LIMIT: i32 = 100;
const READ_FILE_LIST_MAX_LIMIT: i32 = 200;
const READ_FILE_DEFAULT_LIMIT_LINES: i64 = 150;
const READ_FILE_MAX_LIMIT_LINES: i64 = 500;
const READ_FILE_DEFAULT_MAX_BYTES: i64 = 16384;
const READ_FILE_MAX_BYTES: i64 = 65536;
const READ_LOG_GREP_REGEX_SIZE_LIMIT: usize = 2 * 1024 * 1024;
const READ_LOG_GREP_LINE_CLIP: usize = 500;
const READ_LOG_GREP_CTX_CLIP: usize = 300;

#[allow(clippy::too_many_arguments)]
fn read_meta(
    id: &str,
    dom: &str,
    label: &str,
    summary: &str,
    path: &str,
    kw: &[&str],
    props: Value,
    req: &[&str],
) -> Meta {
    let mut schema = json!({
        "type": "object",
        "properties": props,
    });
    if !req.is_empty() {
        schema["required"] = json!(req);
    }
    Meta {
        id: id.to_string(),
        domain: dom.to_string(),
        label: label.to_string(),
        summary: summary.to_string(),
        keywords: kw.iter().map(|s| (*s).to_string()).collect(),
        mode: MODE_READ.to_string(),
        batchable: true,
        permission: Permission::new("GET", path),
        read_schema: Some(schema),
        ..Default::default()
    }
}

fn ok_data(v: Value) -> CommandResult {
    CommandResult {
        data: Some(v),
        message: "OK".to_string(),
        summary: JsonMap::new(),
    }
}

fn insert_non_empty(obj: &mut Map<String, Value>, key: &str, val: &str) {
    let trimmed = val.trim();
    if !trimmed.is_empty() {
        obj.insert(key.to_string(), json!(trimmed));
    }
}

fn insert_clipped(obj: &mut Map<String, Value>, key: &str, val: &str, max_chars: usize) {
    let trimmed = val.trim();
    if !trimmed.is_empty() {
        obj.insert(key.to_string(), json!(clip_text(trimmed, max_chars)));
    }
}

fn paginate_bounds(total: usize, page: usize, limit: usize) -> (usize, usize, bool) {
    let start = ((page - 1) * limit).min(total);
    let end = (start + limit).min(total);
    (start, end, end < total)
}

fn project_task_list_item(t: &domain::Task) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(t.id));
    obj.insert("name".into(), json!(t.name));
    obj.insert("project_id".into(), json!(t.project_id));
    obj.insert("framework_name".into(), json!(t.framework_name));
    obj.insert("status".into(), json!(t.status));
    insert_non_empty(&mut obj, "result", &t.result);
    obj.insert("progress".into(), json!(t.progress));
    obj.insert("total_cases".into(), json!(t.total_cases));
    obj.insert("passed_cases".into(), json!(t.passed_cases));
    obj.insert("failed_cases".into(), json!(t.failed_cases));
    obj.insert("error_cases".into(), json!(t.error_cases));
    if t.skipped_cases > 0 {
        obj.insert("skipped_cases".into(), json!(t.skipped_cases));
    }
    insert_non_empty(&mut obj, "branch", &t.branch);
    insert_non_empty(&mut obj, "git_commit", &t.git_commit);
    insert_non_empty(&mut obj, "result_url", &t.result_url);
    obj.insert("created_at".into(), json!(t.created_at));
    if let Some(ca) = t.completed_at {
        obj.insert("completed_at".into(), json!(ca));
    }
    Value::Object(obj)
}

fn project_task_detail(
    t: &domain::Task,
    include_scripts: bool,
    include_retry_targets: bool,
) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(t.id));
    obj.insert("name".into(), json!(t.name));
    insert_clipped(&mut obj, "description", &t.description, 500);
    insert_non_empty(&mut obj, "template_id", &t.template_id);
    obj.insert("project_id".into(), json!(t.project_id));
    obj.insert("framework_name".into(), json!(t.framework_name));
    obj.insert("framework_snapshot".into(), json!(t.framework_snapshot));
    obj.insert("status".into(), json!(t.status));
    insert_non_empty(&mut obj, "queue_state", &t.queue_state);
    insert_non_empty(&mut obj, "result", &t.result);
    obj.insert("progress".into(), json!(t.progress));
    insert_clipped(&mut obj, "summary", &t.summary, 1000);
    insert_clipped(&mut obj, "error_message", &t.error_message, 1000);
    insert_non_empty(&mut obj, "result_url", &t.result_url);
    obj.insert("execution_mode".into(), json!(t.execution_mode));
    obj.insert("parallelism".into(), json!(t.parallelism));
    insert_non_empty(
        &mut obj,
        "preferred_machine_code",
        &t.preferred_machine_code,
    );
    if !t.target_os_types.is_empty() {
        obj.insert("target_os_types".into(), json!(t.target_os_types));
    }
    insert_non_empty(&mut obj, "branch", &t.branch);
    insert_non_empty(&mut obj, "git_commit", &t.git_commit);
    if !t.params.is_empty() {
        obj.insert("params".into(), json!(t.params));
    }
    insert_clipped(&mut obj, "extra_cli_args", &t.extra_cli_args, 500);
    obj.insert("timeout_seconds".into(), json!(t.timeout_seconds));
    obj.insert("priority".into(), json!(t.priority));
    obj.insert("total_cases".into(), json!(t.total_cases));
    obj.insert("passed_cases".into(), json!(t.passed_cases));
    obj.insert("failed_cases".into(), json!(t.failed_cases));
    obj.insert("error_cases".into(), json!(t.error_cases));
    obj.insert("skipped_cases".into(), json!(t.skipped_cases));
    if let Some(sa) = t.started_at {
        obj.insert("started_at".into(), json!(sa));
    }
    if let Some(ca) = t.completed_at {
        obj.insert("completed_at".into(), json!(ca));
    }
    obj.insert("created_at".into(), json!(t.created_at));
    obj.insert("updated_at".into(), json!(t.updated_at));

    if !t.retry_targets.is_empty() {
        obj.insert("retry_targets_count".into(), json!(t.retry_targets.len()));
        if include_retry_targets {
            let cap = 100usize;
            let list: Vec<&str> = t
                .retry_targets
                .iter()
                .take(cap)
                .map(|rt| rt.case_key.as_str())
                .collect();
            obj.insert("retry_targets".into(), json!(list));
            if t.retry_targets.len() > cap {
                obj.insert("retry_targets_truncated".into(), json!(true));
            }
        } else {
            let sample: Vec<&str> = t
                .retry_targets
                .iter()
                .take(10)
                .map(|rt| rt.case_key.as_str())
                .collect();
            obj.insert("retry_targets_sample".into(), json!(sample));
        }
    }

    if include_scripts {
        insert_non_empty(&mut obj, "setup_shell", &t.setup_shell);
        insert_clipped(&mut obj, "setup_script", &t.setup_script, 4000);
        insert_non_empty(&mut obj, "teardown_shell", &t.teardown_shell);
        insert_clipped(&mut obj, "teardown_script", &t.teardown_script, 4000);
        insert_non_empty(
            &mut obj,
            "template_pre_clone_shell",
            &t.template_pre_clone_shell,
        );
        insert_clipped(
            &mut obj,
            "template_pre_clone_script",
            &t.template_pre_clone_script,
            4000,
        );
        insert_non_empty(
            &mut obj,
            "template_pre_clone_status",
            &t.template_pre_clone_status,
        );
        insert_clipped(
            &mut obj,
            "template_pre_clone_output",
            &t.template_pre_clone_output,
            4000,
        );
    } else {
        if !t.setup_script.trim().is_empty() {
            obj.insert("has_setup_script".into(), json!(true));
        }
        if !t.teardown_script.trim().is_empty() {
            obj.insert("has_teardown_script".into(), json!(true));
        }
        if !t.template_pre_clone_script.trim().is_empty() {
            obj.insert("has_template_pre_clone_script".into(), json!(true));
        }
        insert_non_empty(
            &mut obj,
            "template_pre_clone_status",
            &t.template_pre_clone_status,
        );
        insert_clipped(
            &mut obj,
            "template_pre_clone_output",
            &t.template_pre_clone_output,
            500,
        );
    }

    Value::Object(obj)
}

fn project_machine_list_item(m: &domain::Machine) -> Value {
    let mut obj = Map::new();
    obj.insert("machine_code".into(), json!(m.machine_code));
    if !m.name.trim().is_empty() && m.name.trim() != m.hostname.trim() {
        obj.insert("name".into(), json!(m.name.trim()));
    }
    insert_non_empty(&mut obj, "hostname", &m.hostname);
    obj.insert("os_type".into(), json!(m.os_type));
    insert_non_empty(&mut obj, "arch", &m.arch);
    insert_non_empty(&mut obj, "advertise_host", &m.advertise_host);
    if m.api_port > 0 {
        obj.insert("api_port".into(), json!(m.api_port));
    }
    obj.insert("agent_status".into(), json!(m.agent_status));
    obj.insert("execution_status".into(), json!(m.execution_status));
    insert_non_empty(&mut obj, "current_task_id", &m.current_task_id);
    insert_non_empty(&mut obj, "agent_version", &m.agent_version);
    if m.screen_available {
        obj.insert("screen_available".into(), json!(true));
    }
    insert_non_empty(&mut obj, "hci_power_state", &m.hci_power_state);
    insert_non_empty(&mut obj, "hci_power_policy", &m.hci_power_policy);
    insert_non_empty(&mut obj, "hci_cluster_name", &m.hci_cluster_name);
    if m.hci_is_cloned {
        obj.insert("hci_is_cloned".into(), json!(true));
    }
    if m.resources.cpu_percent.is_some()
        || m.resources.memory_percent.is_some()
        || m.resources.disk_percent.is_some()
    {
        let mut res = Map::new();
        if let Some(v) = m.resources.cpu_percent {
            res.insert("cpu".into(), json!(v));
        }
        if let Some(v) = m.resources.memory_percent {
            res.insert("mem".into(), json!(v));
        }
        if let Some(v) = m.resources.disk_percent {
            res.insert("disk".into(), json!(v));
        }
        obj.insert("resources".into(), Value::Object(res));
    }
    if !m.project_ids.is_empty() {
        obj.insert("project_count".into(), json!(m.project_ids.len()));
        if m.project_ids.len() <= 5 {
            obj.insert("project_ids".into(), json!(m.project_ids));
        }
    }
    obj.insert("last_heartbeat_at".into(), json!(m.last_heartbeat_at));
    Value::Object(obj)
}

fn project_project_list_item(p: &domain::Project) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(p.id));
    obj.insert("name".into(), json!(p.name));
    insert_clipped(&mut obj, "description", &p.description, 200);
    insert_non_empty(&mut obj, "repository", &p.repository);
    if !p.project_types.is_empty() {
        obj.insert("project_types".into(), json!(p.project_types));
    }
    obj.insert("framework_name".into(), json!(p.framework_name));
    obj.insert("support_distributed".into(), json!(p.support_distributed));
    obj.insert(
        "require_failure_handling".into(),
        json!(p.require_failure_handling),
    );
    obj.insert("automation_coverage".into(), json!(p.automation_coverage));
    obj.insert("machine_count".into(), json!(p.machine_codes.len()));
    if !p.machine_codes.is_empty() && p.machine_codes.len() <= 5 {
        obj.insert("machine_codes".into(), json!(p.machine_codes));
    }
    Value::Object(obj)
}

fn project_framework_list_item(fw: &domain::Framework, include_params: bool) -> Value {
    let mut obj = Map::new();
    obj.insert("name".into(), json!(fw.name));
    obj.insert("display_name".into(), json!(fw.display_name));
    insert_clipped(&mut obj, "description", &fw.description, 200);
    obj.insert("is_active".into(), json!(fw.is_active));
    obj.insert("capabilities".into(), json!(fw.capabilities));
    obj.insert("param_count".into(), json!(fw.params.len()));
    if include_params && !fw.params.is_empty() {
        let params: Vec<Value> = fw
            .params
            .iter()
            .map(|p| {
                let mut po = Map::new();
                po.insert("key".into(), json!(p.key));
                po.insert("label".into(), json!(p.label));
                po.insert("field_type".into(), json!(p.field_type));
                if p.required {
                    po.insert("required".into(), json!(true));
                }
                insert_non_empty(&mut po, "apply_stage", &p.apply_stage);
                if let Some(ref dv) = p.default_value {
                    if !dv.is_null() {
                        po.insert("default_value".into(), dv.clone());
                    }
                }
                if !p.options.is_empty() {
                    po.insert("options_count".into(), json!(p.options.len()));
                    let sample: Vec<&Value> = p.options.iter().take(10).collect();
                    po.insert("options_sample".into(), json!(sample));
                }
                Value::Object(po)
            })
            .collect();
        obj.insert("params".into(), json!(params));
    }
    Value::Object(obj)
}

fn project_template_list_item(tpl: &domain::TaskTemplate) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(tpl.id));
    obj.insert("name".into(), json!(tpl.name));
    insert_clipped(&mut obj, "description", &tpl.description, 200);
    obj.insert("project_id".into(), json!(tpl.project_id));
    insert_non_empty(&mut obj, "branch", &tpl.branch);
    obj.insert("parallelism".into(), json!(tpl.parallelism));
    insert_non_empty(
        &mut obj,
        "preferred_machine_code",
        &tpl.preferred_machine_code,
    );
    if !tpl.target_os_types.is_empty() {
        obj.insert("target_os_types".into(), json!(tpl.target_os_types));
    }
    obj.insert("schedule_type".into(), json!(tpl.schedule_type));
    insert_non_empty(&mut obj, "cron_expr", &tpl.cron_expr);
    if tpl.interval_minutes > 0 {
        obj.insert("interval_minutes".into(), json!(tpl.interval_minutes));
    }
    obj.insert("cron_enabled".into(), json!(tpl.cron_enabled));
    if let Some(nr) = tpl.next_run_at {
        obj.insert("next_run_at".into(), json!(nr));
    }
    if let Some(lt) = tpl.last_triggered_at {
        obj.insert("last_triggered_at".into(), json!(lt));
    }
    Value::Object(obj)
}

fn project_failure_triage_item(item: &domain::FailureTriageItem) -> Value {
    let t = &item.task;
    let mut obj = Map::new();
    obj.insert("task_id".into(), json!(t.id));
    obj.insert("task_name".into(), json!(t.name));
    obj.insert("project_id".into(), json!(t.project_id));
    obj.insert("framework_name".into(), json!(t.framework_name));
    obj.insert("task_status".into(), json!(t.status));
    insert_non_empty(&mut obj, "task_result", &t.result);
    obj.insert("total_cases".into(), json!(t.total_cases));
    obj.insert("passed_cases".into(), json!(t.passed_cases));
    obj.insert("failed_cases".into(), json!(t.failed_cases));
    obj.insert("error_cases".into(), json!(t.error_cases));
    obj.insert("created_at".into(), json!(t.created_at));
    if let Some(ca) = t.completed_at {
        obj.insert("completed_at".into(), json!(ca));
    }
    if let Some(ref fa) = item.analysis {
        obj.insert("triage_status".into(), json!(fa.status));
        insert_non_empty(&mut obj, "category", &fa.category);
        insert_non_empty(&mut obj, "owner", &fa.owner);
        insert_clipped(&mut obj, "root_cause", &fa.root_cause, READ_MAX_ERR_RUNES);
        insert_non_empty(&mut obj, "issue_url", &fa.issue_url);
    } else {
        obj.insert("triage_status".into(), json!("pending"));
    }
    Value::Object(obj)
}

struct ExecutionListCmd(Deps);
#[async_trait]
impl Command for ExecutionListCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "execution.list",
            "execution",
            "查询测试任务列表",
            "按项目、状态或关键词分页检索最近的测试执行任务摘要",
            "/api/v1/tasks",
            &["任务列表", "最近任务", "测试记录", "tasks"],
            json!({
                "project_id": { "type": "string" },
                "status": { "type": "string" },
                "keyword": { "type": "string" },
                "page": { "type": "integer", "minimum": 1, "default": 1 },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
            }),
            &[],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let bridge = self.0.bridge.as_ref().unwrap();
        let pf = str_val(p, "project_id");
        let sf = str_val(p, "status").to_ascii_lowercase();
        let kw = str_val(p, "keyword");
        let page = clamp_int(int_val(p, "page", 1), 1, 10000, 1) as usize;
        let limit = clamp_int(
            int_val(p, "limit", READ_DEFAULT_PAGE_SIZE),
            1,
            READ_MAX_PAGE_SIZE,
            READ_DEFAULT_PAGE_SIZE,
        ) as usize;

        let res = bridge
            .list_tasks_page(&domain::TaskPageQuery {
                page,
                page_size: limit,
                project_id: pf.clone(),
                status: sf.clone(),
                keyword: kw.clone(),
                compact: true,
                ..Default::default()
            })
            .await
            .map_err(|e| CommandError::new(500, format!("查询任务列表失败: {e}")))?;

        let mut total = res.total;
        let mut items: Vec<Value> = res.items.iter().map(project_task_list_item).collect();

        // 若按精确 task_id 搜索且名称关键词未命中，回退按主键查一次避免全表扫
        if items.is_empty() && page == 1 && !kw.is_empty() {
            if let Ok(t) = bridge.get_task(&kw).await {
                let proj_ok = pf.is_empty() || t.project_id == pf;
                let status_ok = sf.is_empty() || t.status.eq_ignore_ascii_case(&sf);
                if proj_ok && status_ok {
                    total = 1;
                    items.push(project_task_list_item(&t));
                }
            }
        }

        let has_more = (page * limit) < total;
        Ok(ok_data(json!({
            "total": total,
            "page": page,
            "limit": limit,
            "has_more": has_more,
            "items": items,
        })))
    }
}

fn sanitize_project_workspace_subdir(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '.' || c == ' ');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "default-project".to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_absolute_workdir_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || path.starts_with('\\')
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/'))
}

fn compute_effective_cwd_relative(workspace_subdir: &str, workdir: &str) -> String {
    let sub = workspace_subdir.trim().trim_matches(['/', '\\']);
    let wd = workdir.trim();
    if wd.is_empty() || wd == "." || wd == "./" || wd == ".\\" {
        return if sub.is_empty() {
            ".".to_string()
        } else {
            sub.to_string()
        };
    }
    if is_absolute_workdir_path(wd) {
        return wd.to_string();
    }
    let normalized_wd = wd
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_matches('/')
        .to_string();
    if normalized_wd.is_empty() || normalized_wd == "." {
        if sub.is_empty() {
            ".".to_string()
        } else {
            sub.to_string()
        }
    } else if sub.is_empty() {
        normalized_wd
    } else {
        format!("{sub}/{normalized_wd}")
    }
}

fn merge_and_render_env_map(
    base: &BTreeMap<String, String>,
    task_env: &BTreeMap<String, String>,
    task: &domain::Task,
) -> BTreeMap<String, String> {
    let mut merged = base.clone();
    for (k, v) in task_env {
        let rendered = render_command_template(v, &task.params, &task.retry_targets, &task.branch);
        merged.insert(k.clone(), rendered);
    }
    sanitize_env_map(&merged)
}

fn project_framework_params(params: &[domain::ParamSpec]) -> Vec<Value> {
    params
        .iter()
        .map(|p| {
            let mut po = Map::new();
            po.insert("key".into(), json!(p.key));
            po.insert("label".into(), json!(p.label));
            po.insert("field_type".into(), json!(p.field_type));
            if p.required {
                po.insert("required".into(), json!(true));
            }
            insert_non_empty(&mut po, "apply_stage", &p.apply_stage);
            if p.clear_on_retry {
                po.insert("clear_on_retry".into(), json!(true));
            }
            if let Some(ref dv) = p.default_value {
                if !dv.is_null() {
                    po.insert("default_value".into(), dv.clone());
                }
            }
            insert_clipped(&mut po, "description", &p.description, 200);
            if !p.options.is_empty() {
                if p.options.len() <= 12 {
                    po.insert("options".into(), json!(p.options));
                } else {
                    let sample: Vec<&Value> = p.options.iter().take(12).collect();
                    po.insert("options_total".into(), json!(p.options.len()));
                    po.insert("options_sample".into(), json!(sample));
                }
            }
            Value::Object(po)
        })
        .collect()
}

fn is_sensitive_env_key(key: &str) -> bool {
    let up = key.to_ascii_uppercase();
    up.contains("SECRET")
        || up.contains("TOKEN")
        || up.contains("PASSWORD")
        || up.contains("PASSWD")
        || up.contains("API_KEY")
        || up.contains("PRIVATE_KEY")
        || up.contains("CREDENTIAL")
}

fn sanitize_env_map(env: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    env.iter()
        .map(|(k, v)| {
            let safe_v = if is_sensitive_env_key(k) && !v.is_empty() {
                "***".to_string()
            } else {
                v.clone()
            };
            (k.clone(), safe_v)
        })
        .collect()
}

fn project_os_command_set(set: &domain::OSCommandSet) -> Option<Value> {
    if set.is_empty() && set.env.is_empty() {
        return None;
    }
    let mut obj = Map::new();
    insert_clipped(&mut obj, "default", &set.default, 2000);
    insert_clipped(&mut obj, "windows", &set.windows, 2000);
    insert_clipped(&mut obj, "linux", &set.linux, 2000);
    insert_non_empty(&mut obj, "default_shell", &set.default_shell);
    insert_non_empty(&mut obj, "windows_shell", &set.windows_shell);
    insert_non_empty(&mut obj, "linux_shell", &set.linux_shell);
    if !set.env.is_empty() {
        obj.insert("env".into(), json!(sanitize_env_map(&set.env)));
    }
    Some(Value::Object(obj))
}

fn project_execution_spec(spec: &domain::ExecutionSpec) -> Value {
    let mut obj = Map::new();
    insert_non_empty(&mut obj, "shell", &spec.shell);
    insert_non_empty(&mut obj, "workdir", &spec.workdir);
    insert_non_empty(&mut obj, "batch_mode", &spec.batch_mode);
    insert_non_empty(&mut obj, "shard_artifact_kind", &spec.shard_artifact_kind);
    if !spec.env.is_empty() {
        obj.insert("env".into(), json!(sanitize_env_map(&spec.env)));
    }
    if let Some(v) = project_os_command_set(&spec.setup) {
        obj.insert("setup".into(), v);
    }
    if let Some(v) = project_os_command_set(&spec.teardown) {
        obj.insert("teardown".into(), v);
    }
    let mut cmds = Map::new();
    if let Some(v) = project_os_command_set(&spec.commands.collect) {
        cmds.insert("collect".into(), v);
    }
    if let Some(v) = project_os_command_set(&spec.commands.run) {
        cmds.insert("run".into(), v);
    }
    if let Some(v) = project_os_command_set(&spec.commands.aggregate) {
        cmds.insert("aggregate".into(), v);
    }
    if let Some(v) = project_os_command_set(&spec.commands.master) {
        cmds.insert("master".into(), v);
    }
    if let Some(v) = project_os_command_set(&spec.commands.worker) {
        cmds.insert("worker".into(), v);
    }
    if !cmds.is_empty() {
        obj.insert("commands".into(), Value::Object(cmds));
    }
    Value::Object(obj)
}

fn template_os_matches(template_os: &str, target_os: &str) -> bool {
    let a = template_os.trim().to_ascii_lowercase();
    let b = target_os.trim().to_ascii_lowercase();
    if a.is_empty() || b.is_empty() {
        return true;
    }
    if a == b || a.contains(&b) || b.contains(&a) {
        return true;
    }
    if b == "windows" && a.starts_with("win") {
        return true;
    }
    if b == "linux" && !a.starts_with("win") {
        return true;
    }
    false
}

fn project_machine_brief(m: &domain::Machine) -> Value {
    let mut obj = Map::new();
    obj.insert("machine_code".into(), json!(m.machine_code));
    let display = m.display_name();
    if !display.is_empty() && display != m.machine_code {
        obj.insert("name".into(), json!(display));
    }
    insert_non_empty(&mut obj, "os_type", &m.os_type);
    obj.insert("agent_status".into(), json!(m.agent_status));
    obj.insert("execution_status".into(), json!(m.execution_status));
    insert_non_empty(&mut obj, "hci_power_state", &m.hci_power_state);
    if m.hci_is_cloned {
        obj.insert("hci_is_cloned".into(), json!(true));
    }
    insert_non_empty(&mut obj, "hci_template_id", &m.hci_template_id);
    insert_non_empty(&mut obj, "hci_clone_purpose", &m.hci_clone_purpose);
    insert_non_empty(&mut obj, "ai_diag_session_id", &m.ai_diag_session_id);
    if !m.ai_diag_session_id.trim().is_empty() {
        obj.insert("ai_diag_occupied".into(), json!(true));
    }
    if m.ai_diag_idle_ttl_minutes > 0 {
        obj.insert(
            "ai_diag_idle_ttl_minutes".into(),
            json!(m.ai_diag_idle_ttl_minutes),
        );
    }
    if let Some(exp) = m.hci_auto_destroy_at {
        obj.insert("hci_auto_destroy_at".into(), json!(exp));
    }
    Value::Object(obj)
}

struct BuiltFrameworkExecution {
    framework_execution: Value,
    effective_workdir: String,
    effective_cwd_relative: String,
    primary_setup_source: String,
    primary_setup_shell: String,
    primary_setup_command: String,
    primary_setup_env: BTreeMap<String, String>,
    primary_teardown_source: String,
    primary_teardown_shell: String,
    primary_teardown_command: String,
    primary_teardown_env: BTreeMap<String, String>,
    command_by_os: Vec<Value>,
    projected_params: Vec<Value>,
}

fn build_framework_execution_context(
    fw: &domain::Framework,
    proj: Option<&domain::Project>,
    task: &domain::Task,
    candidate_os_types: &[String],
    workspace_subdir: &str,
) -> BuiltFrameworkExecution {
    let fallback_proj = domain::Project {
        id: task.project_id.clone(),
        framework_name: task.framework_name.clone(),
        ..Default::default()
    };
    let effective_proj = proj.unwrap_or(&fallback_proj);
    let merged_spec = fw
        .execution_spec
        .merge_with(&effective_proj.execution_spec_override);

    let mut os_list: Vec<String> = Vec::new();
    let mut seen_os = HashSet::new();
    for raw in candidate_os_types {
        let norm = raw.trim().to_ascii_lowercase();
        if !norm.is_empty() && seen_os.insert(norm.clone()) {
            os_list.push(norm);
        }
    }
    if os_list.is_empty() {
        if !merged_spec.commands.run.windows.trim().is_empty()
            || !merged_spec.commands.run.default.trim().is_empty()
        {
            os_list.push("windows".to_string());
        }
        if !merged_spec.commands.run.linux.trim().is_empty()
            || (os_list.is_empty() && !merged_spec.commands.run.default.trim().is_empty())
        {
            os_list.push("linux".to_string());
        }
    }

    let rendered_task_setup = render_command_template(
        &task.setup_script,
        &task.params,
        &task.retry_targets,
        &task.branch,
    );
    let rendered_task_teardown = render_command_template(
        &task.teardown_script,
        &task.params,
        &task.retry_targets,
        &task.branch,
    );
    let task_setup_shell_norm = domain::normalize_shell(&task.setup_shell);
    let task_teardown_shell_norm = domain::normalize_shell(&task.teardown_shell);

    let mut resolved_commands = Vec::new();
    let mut command_by_os = Vec::new();
    let mut primary_setup_source = String::new();
    let mut primary_setup_shell = String::new();
    let mut primary_setup_command = String::new();
    let mut primary_setup_env: BTreeMap<String, String> = BTreeMap::new();
    let mut primary_teardown_source = String::new();
    let mut primary_teardown_shell = String::new();
    let mut primary_teardown_command = String::new();
    let mut primary_teardown_env: BTreeMap<String, String> = BTreeMap::new();

    for os in &os_list {
        if let Ok(rc) = resolve_execution_commands_with_extra(
            fw,
            effective_proj,
            "run",
            os,
            &task.params,
            &task.retry_targets,
            &task.branch,
            &task.extra_cli_args,
        ) {
            let eff_cwd = compute_effective_cwd_relative(workspace_subdir, &rc.workdir);
            let has_task_setup = !rendered_task_setup.trim().is_empty();
            let eff_setup = if has_task_setup {
                rendered_task_setup.as_str()
            } else {
                rc.setup_command.as_str()
            };
            let eff_setup_shell = if !task_setup_shell_norm.is_empty() {
                task_setup_shell_norm
            } else {
                rc.setup_shell.as_str()
            };
            let eff_setup_env = merge_and_render_env_map(&rc.setup_env, &task.setup_env, task);

            let has_task_td = !rendered_task_teardown.trim().is_empty();
            let eff_teardown = if has_task_td {
                rendered_task_teardown.as_str()
            } else {
                rc.teardown_command.as_str()
            };
            let eff_teardown_shell = if !task_teardown_shell_norm.is_empty() {
                task_teardown_shell_norm
            } else {
                rc.teardown_shell.as_str()
            };
            let eff_teardown_env =
                merge_and_render_env_map(&rc.teardown_env, &task.teardown_env, task);

            if primary_setup_command.is_empty()
                && (!eff_setup.trim().is_empty() || !eff_setup_env.is_empty())
            {
                primary_setup_source = if has_task_setup {
                    "task".to_string()
                } else {
                    "framework".to_string()
                };
                primary_setup_shell = eff_setup_shell.to_string();
                primary_setup_command = eff_setup.to_string();
                primary_setup_env = eff_setup_env.clone();
            }
            if primary_teardown_command.is_empty()
                && (!eff_teardown.trim().is_empty() || !eff_teardown_env.is_empty())
            {
                primary_teardown_source = if has_task_td {
                    "task".to_string()
                } else {
                    "framework".to_string()
                };
                primary_teardown_shell = eff_teardown_shell.to_string();
                primary_teardown_command = eff_teardown.to_string();
                primary_teardown_env = eff_teardown_env.clone();
            }

            let mut item = Map::new();
            item.insert("os_type".into(), json!(os));
            item.insert("workdir".into(), json!(rc.workdir));
            item.insert("effective_cwd_relative".into(), json!(eff_cwd));
            item.insert("shell".into(), json!(rc.shell));
            insert_non_empty(&mut item, "run_shell", &rc.run_shell);
            insert_clipped(&mut item, "run_command", &rc.run_command, 2000);
            insert_clipped(&mut item, "run_cli_args", &rc.run_cli_args, 1000);
            insert_non_empty(&mut item, "collect_shell", &rc.collect_shell);
            insert_clipped(&mut item, "collect_command", &rc.collect_command, 1500);
            if !eff_setup.trim().is_empty() {
                insert_non_empty(&mut item, "setup_shell", eff_setup_shell);
                insert_clipped(&mut item, "setup_command", eff_setup, 6000);
            }
            if !eff_setup_env.is_empty() {
                item.insert("setup_env".into(), json!(eff_setup_env));
            }
            if !eff_teardown.trim().is_empty() {
                insert_non_empty(&mut item, "teardown_shell", eff_teardown_shell);
                insert_clipped(&mut item, "teardown_command", eff_teardown, 4000);
            }
            if !eff_teardown_env.is_empty() {
                item.insert("teardown_env".into(), json!(eff_teardown_env));
            }
            if !rc.env.is_empty() {
                item.insert("env".into(), json!(sanitize_env_map(&rc.env)));
            }
            if !rc.run_env.is_empty() {
                item.insert("run_env".into(), json!(sanitize_env_map(&rc.run_env)));
            }
            resolved_commands.push(Value::Object(item));

            let mut brief = Map::new();
            brief.insert("os_type".into(), json!(os));
            brief.insert("effective_cwd_relative".into(), json!(eff_cwd));
            insert_non_empty(&mut brief, "run_shell", &rc.run_shell);
            insert_clipped(&mut brief, "run_command", &rc.run_command, 2000);
            insert_clipped(&mut brief, "run_cli_args", &rc.run_cli_args, 1000);
            if !rc.env.is_empty() {
                brief.insert("env".into(), json!(sanitize_env_map(&rc.env)));
            }
            if !rc.run_env.is_empty() {
                brief.insert("run_env".into(), json!(sanitize_env_map(&rc.run_env)));
            }
            command_by_os.push(Value::Object(brief));
        }
    }

    let workdir = if merged_spec.workdir.trim().is_empty() {
        "."
    } else {
        merged_spec.workdir.trim()
    };
    let effective_cwd_relative = compute_effective_cwd_relative(workspace_subdir, workdir);
    let projected_params = project_framework_params(&fw.params);

    let mut out = Map::new();
    out.insert("framework_name".into(), json!(fw.name));
    insert_non_empty(&mut out, "display_name", &fw.display_name);
    out.insert("workdir".into(), json!(workdir));
    out.insert(
        "effective_cwd_relative".into(),
        json!(effective_cwd_relative),
    );
    insert_non_empty(&mut out, "shell", &merged_spec.shell);
    insert_non_empty(&mut out, "batch_mode", &merged_spec.batch_mode);
    out.insert("capabilities".into(), json!(fw.capabilities));

    if !fw.retry_config.target_param.trim().is_empty()
        || !fw.retry_config.clear_params.is_empty()
        || !fw.retry_config.override_params.is_empty()
    {
        out.insert("retry_config".into(), json!(fw.retry_config));
    }
    if !projected_params.is_empty() {
        out.insert("params".into(), json!(projected_params));
    }

    let spec_view = project_execution_spec(&merged_spec);
    if let Some(cmds) = spec_view.get("commands") {
        out.insert("command_templates".into(), cmds.clone());
    }
    if !resolved_commands.is_empty() {
        out.insert("resolved_commands".into(), json!(resolved_commands));
    }

    let target_param_hint = if !fw.retry_config.target_param.trim().is_empty() {
        format!(
            "单用例/指定用例复现优先使用框架参数 `{}`（及 `params` 中定义的框架筛选参数）",
            fw.retry_config.target_param.trim()
        )
    } else if !projected_params.is_empty() {
        "单用例复现请结合 `params` 中声明的框架筛选参数（如 `-p`/`-k`/`-m` 等）与 `resolved_commands[].run_command` 执行"
            .to_string()
    } else {
        "单用例复现请基于 `resolved_commands[].run_command` 结合框架自身的用例筛选参数执行"
            .to_string()
    };
    let non_pytest_guard = if !fw.name.eq_ignore_ascii_case("pytest") {
        format!(
            "严禁绕过驱动框架私自改用裸 `pytest` / `python -m pytest` / `unittest` 替代本任务驱动框架 `{}`（注：若 `{}` 提供可导入的原生 SDK/编程运行接口，导入该框架自身 SDK 运行单用例并打断点属于合规使用驱动框架）。",
            fw.name, fw.name
        )
    } else {
        String::new()
    };
    out.insert(
        "reproduce_hint".into(),
        json!(format!(
            "请务必先切换到任务项目工作目录（PZAgent workspace 下相对路径 `{effective_cwd_relative}`），并先完整理解 `execution_pipeline.setup`（及 `template_pre_clone`）做了哪些环境准备动作（如依赖/虚拟环境/配置文件/环境变量/前置服务或工具等），先检查排障机现场是否已具备对应环境：缺什么就按 setup 补齐执行，已具备则直接复用或激活（避免漏做前置步骤或盲目重跑耗时安装）；随后严格使用 `resolved_commands[].run_command`（配合对应 `run_shell`、`env`/`run_env` 与任务参数）复现，{target_param_hint}。{non_pytest_guard}"
        )),
    );

    BuiltFrameworkExecution {
        framework_execution: Value::Object(out),
        effective_workdir: workdir.to_string(),
        effective_cwd_relative,
        primary_setup_source,
        primary_setup_shell,
        primary_setup_command,
        primary_setup_env,
        primary_teardown_source,
        primary_teardown_shell,
        primary_teardown_command,
        primary_teardown_env,
        command_by_os,
        projected_params,
    }
}

fn build_execution_pipeline_context(
    task: &domain::Task,
    proj: Option<&domain::Project>,
    fw: Option<&domain::Framework>,
    built_fw: Option<&BuiltFrameworkExecution>,
    workspace_subdir: &str,
) -> Value {
    let driver_name = fw
        .map(|f| f.name.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(task.framework_name.as_str());
    let driver_display = fw
        .map(|f| f.display_name.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(task.framework_snapshot.display_name.as_str());
    let workdir = built_fw
        .map(|b| b.effective_workdir.as_str())
        .unwrap_or(".");
    let effective_cwd_relative = built_fw
        .map(|b| b.effective_cwd_relative.clone())
        .unwrap_or_else(|| compute_effective_cwd_relative(workspace_subdir, workdir));

    let mut pipe = Map::new();
    insert_non_empty(&mut pipe, "driver_framework", driver_name);
    insert_non_empty(&mut pipe, "driver_display_name", driver_display);
    if let Some(p) = proj {
        insert_non_empty(&mut pipe, "project_name", &p.name);
        insert_non_empty(&mut pipe, "repository", &p.repository);
    }
    insert_non_empty(&mut pipe, "branch", &task.branch);
    insert_non_empty(&mut pipe, "git_commit", &task.git_commit);
    insert_non_empty(&mut pipe, "workspace_subdir", workspace_subdir);
    pipe.insert("framework_workdir".into(), json!(workdir));
    pipe.insert(
        "effective_cwd_relative".into(),
        json!(effective_cwd_relative),
    );

    if !task.template_pre_clone_script.trim().is_empty() {
        let mut pre = Map::new();
        insert_non_empty(&mut pre, "shell", &task.template_pre_clone_shell);
        insert_clipped(&mut pre, "script", &task.template_pre_clone_script, 4000);
        insert_non_empty(&mut pre, "status", &task.template_pre_clone_status);
        pipe.insert("template_pre_clone".into(), Value::Object(pre));
    }

    // 合并后的实际前置脚本（始终随 execution.get 返回，不再依赖 include_scripts=true）
    let (setup_src, setup_shell, setup_cmd, setup_env) = if let Some(b) = built_fw {
        (
            b.primary_setup_source.clone(),
            b.primary_setup_shell.clone(),
            b.primary_setup_command.clone(),
            b.primary_setup_env.clone(),
        )
    } else {
        let rendered = render_command_template(
            &task.setup_script,
            &task.params,
            &task.retry_targets,
            &task.branch,
        );
        let env = merge_and_render_env_map(&BTreeMap::new(), &task.setup_env, task);
        (
            if rendered.trim().is_empty() && env.is_empty() {
                String::new()
            } else {
                "task".to_string()
            },
            domain::normalize_shell(&task.setup_shell).to_string(),
            rendered,
            env,
        )
    };
    if !setup_cmd.trim().is_empty() || !setup_env.is_empty() {
        let mut setup_obj = Map::new();
        insert_non_empty(&mut setup_obj, "source", &setup_src);
        insert_non_empty(&mut setup_obj, "shell", &setup_shell);
        insert_clipped(&mut setup_obj, "command", &setup_cmd, 6000);
        if !setup_env.is_empty() {
            setup_obj.insert("env".into(), json!(setup_env));
        }
        pipe.insert("setup".into(), Value::Object(setup_obj));
    }

    let mut run_obj = Map::new();
    insert_non_empty(&mut run_obj, "framework_name", driver_name);
    run_obj.insert("workdir".into(), json!(workdir));
    run_obj.insert(
        "effective_cwd_relative".into(),
        json!(effective_cwd_relative),
    );
    if let Some(b) = built_fw {
        if !b.command_by_os.is_empty() {
            run_obj.insert("command_by_os".into(), json!(b.command_by_os));
        }
        if !b.projected_params.is_empty() {
            run_obj.insert("framework_params".into(), json!(b.projected_params));
        }
    }
    if !task.params.is_empty() {
        run_obj.insert("task_params".into(), json!(task.params));
    }
    insert_non_empty(&mut run_obj, "extra_cli_args", &task.extra_cli_args);
    if let Some(f) = fw {
        if !f.retry_config.target_param.trim().is_empty()
            || !f.retry_config.clear_params.is_empty()
            || !f.retry_config.override_params.is_empty()
        {
            run_obj.insert("retry_config".into(), json!(f.retry_config));
        }
    }
    pipe.insert("run".into(), Value::Object(run_obj));

    let (td_src, td_shell, td_cmd, td_env) = if let Some(b) = built_fw {
        (
            b.primary_teardown_source.clone(),
            b.primary_teardown_shell.clone(),
            b.primary_teardown_command.clone(),
            b.primary_teardown_env.clone(),
        )
    } else {
        let rendered = render_command_template(
            &task.teardown_script,
            &task.params,
            &task.retry_targets,
            &task.branch,
        );
        let env = merge_and_render_env_map(&BTreeMap::new(), &task.teardown_env, task);
        (
            if rendered.trim().is_empty() && env.is_empty() {
                String::new()
            } else {
                "task".to_string()
            },
            domain::normalize_shell(&task.teardown_shell).to_string(),
            rendered,
            env,
        )
    };
    if !td_cmd.trim().is_empty() || !td_env.is_empty() {
        let mut td_obj = Map::new();
        insert_non_empty(&mut td_obj, "source", &td_src);
        insert_non_empty(&mut td_obj, "shell", &td_shell);
        insert_clipped(&mut td_obj, "command", &td_cmd, 4000);
        if !td_env.is_empty() {
            td_obj.insert("env".into(), json!(td_env));
        }
        pipe.insert("teardown".into(), Value::Object(td_obj));
    }

    let repo_desc = proj
        .map(|p| p.repository.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("<项目仓库>");
    let branch_desc = if task.branch.trim().is_empty() {
        "<默认分支>"
    } else {
        task.branch.trim()
    };
    let git_commit_trimmed = task.git_commit.trim();
    let code_sync_stage = if !git_commit_trimmed.is_empty() {
        format!(
            "1) 代码同步与 Commit 对齐：任务执行时锁定的 Git Commit 为 `{git_commit_trimmed}`（分支 `{branch_desc}`，仓库 `{repo_desc}`，目录 `{workspace_subdir}`）。排查前无论复用原机、温热克隆机还是新克隆排障机，**必须先检查项目仓库 `git rev-parse HEAD` 是否等于 `{git_commit_trimmed}`**；若尚无仓库先 `git clone` 到 `{workspace_subdir}`，若 HEAD 不一致务必执行 `git fetch --all --prune && git checkout --force {git_commit_trimmed}` 使机器代码与任务执行时的精确 Commit 完全一致！"
        )
    } else {
        format!(
            "1) 代码同步：PZAgent 在 workspace 下 `{workspace_subdir}` 目录同步仓库 `{repo_desc}`（分支 `{branch_desc}`）；若使用新克隆的排障机且尚无该目录，需先 git clone 到 `{workspace_subdir}` 并切换到对应分支。"
        )
    };
    let setup_stage_hint = if !setup_cmd.trim().is_empty() {
        format!(
            "3) 理解并核查前置环境 setup（shell={}）：先通读 setup（以及 template_pre_clone，如有）明确任务前置做了哪些环境准备动作（如虚拟环境/工具链、依赖安装、配置生成、环境变量、本地服务或测试数据等），然后先检查目标排障机现场是否已就绪——缺失的项按 setup 补做，已就绪且仅需会话生效的项（如虚拟环境/环境变量）在持久化交互终端内激活/加载，确认驱动命令 `{}` 及运行环境就绪。",
            if setup_shell.is_empty() { "默认 Shell" } else { setup_shell.as_str() },
            if driver_name.is_empty() { "测试框架" } else { driver_name }
        )
    } else {
        format!(
            "3) 环境就绪检查：在项目目录内先检查运行环境（如依赖、虚拟环境、配置与环境变量等）是否已就绪，确认驱动命令 `{}` 可用后再执行复现。",
            if driver_name.is_empty() { "测试框架" } else { driver_name }
        )
    };
    pipe.insert(
        "stages".into(),
        json!([
            code_sync_stage,
            format!(
                "2) 进入项目工作目录：所有环境准备与复现命令都必须在相对目录 `{effective_cwd_relative}`（PZAgent workspace 下）内执行；打开终端时请直接传 `machine.terminal_open(cwd=\"{effective_cwd_relative}\")`（若目录尚未创建则先在根目录建好后 cd 进入）。"
            ),
            setup_stage_hint,
            format!(
                "4) 使用驱动框架复现与排障：在已满足前置环境条件的 `{effective_cwd_relative}` 目录内，严格基于 `run.command_by_os` 中的 `{}` 命令（或探测并使用该驱动框架自身提供的可导入 SDK/编程运行接口以便进程内打断点）与 `run.framework_params`/`run.retry_config` 筛选单条用例执行（单机复现可去除仅用于平台分布式聚合的标志，如 `--testx-allure-shard`）。",
                if driver_name.is_empty() { "任务绑定框架" } else { driver_name }
            )
        ]),
    );

    let mut strict_rules = vec![
        format!(
            "工作目录硬性要求：环境核查、前置准备与用例复现必须在任务对应的项目目录 `{effective_cwd_relative}`（位于 PZAgent workspace 下）中执行，不要停留在 workspace 根目录或临时目录。"
        ),
        "前置环境 setup 先理解、先检查、再动手：必须先完整阅读 `execution_pipeline.setup`（及 `template_pre_clone`）理解任务运行前做了哪些环境初始化动作（不限于虚拟环境，还包括依赖、配置文件、环境变量、工具链、前置服务等）；动手前先检查排障机现场是否已有对应环境与产物——缺什么按 setup 补齐，已存在则复用并在当前终端会话中激活/加载，切勿跳过缺失的前置准备，也不要未检查就盲目破坏或重复执行。".to_string(),
    ];
    if !git_commit_trimmed.is_empty() {
        strict_rules.insert(
            0,
            format!(
                "Git Commit 一致性红线：本任务执行时记录的 Git Commit 为 `{git_commit_trimmed}`。在排障机上阅读源码、复现或断点排查前，**必须先检查 `git rev-parse HEAD` 并确保测试机仓库处于 `{git_commit_trimmed}`**；若当前 HEAD 与 `{git_commit_trimmed}` 不一致（如机器后续跑过其他任务或新克隆拉取了最新分支），必须先执行 `git fetch --all --prune && git checkout --force {git_commit_trimmed}` 对齐代码版本，严禁在不同 Commit 上误判报错行号或根因！"
            ),
        );
    }
    if !driver_name.is_empty() && !driver_name.eq_ignore_ascii_case("pytest") {
        strict_rules.push(format!(
            "驱动框架红线：本任务绑定驱动框架为 `{driver_name}`，严禁私自改用 `pytest` / `python -m pytest` / `unittest` 替代 `{driver_name}` 跑用例！即使测试脚本是 `.py` 或全局 PATH 暂时找不到 `{driver_name}`，也必须先核查 `setup` 准备的环境/虚拟环境/PATH 与工作目录 `{effective_cwd_relative}`，或用 `{driver_name} --help` 核对参数，绝不得回退为 `pytest`；若 `{driver_name}` 提供可导入的原生 SDK/编程运行接口，导入 `{driver_name}` 自身 SDK 进程内运行并打断点完全合规且推荐用于排障。"
        ));
    } else if !driver_name.is_empty() {
        strict_rules.push(format!(
            "驱动框架要求：请严格按 `run.command_by_os` 中的 `{driver_name}` 命令与任务参数（`run.task_params`、`run.extra_cli_args`）执行单用例复现。"
        ));
    }
    pipe.insert("strict_rules".into(), json!(strict_rules));

    Value::Object(pipe)
}

async fn enrich_task_detail_context(deps: &Deps, task: &domain::Task, detail: &mut Value) {
    let Some(obj) = detail.as_object_mut() else {
        return;
    };
    let Some(bridge) = deps.bridge.as_ref() else {
        return;
    };

    let proj_opt = if !task.project_id.trim().is_empty() {
        bridge.get_project(&task.project_id).await.ok()
    } else {
        None
    };

    let workspace_subdir = proj_opt
        .as_ref()
        .map(|p| sanitize_project_workspace_subdir(&p.name))
        .unwrap_or_default();

    if let Some(ref p) = proj_opt {
        let mut po = Map::new();
        po.insert("id".into(), json!(p.id));
        po.insert("name".into(), json!(p.name));
        insert_non_empty(&mut po, "repository", &p.repository);
        insert_non_empty(&mut po, "framework_name", &p.framework_name);
        po.insert("support_distributed".into(), json!(p.support_distributed));
        po.insert("workspace_subdir".into(), json!(workspace_subdir));
        po.insert("machine_count".into(), json!(p.machine_codes.len()));
        if !p.machine_codes.is_empty() {
            let sample: Vec<&str> = p
                .machine_codes
                .iter()
                .take(20)
                .map(String::as_str)
                .collect();
            po.insert("machine_codes".into(), json!(sample));
            if p.machine_codes.len() > 20 {
                po.insert("machine_codes_truncated".into(), json!(true));
            }
        }
        obj.insert("project".into(), Value::Object(po));
    }

    let allocations = bridge
        .list_allocations_by_task(&task.id)
        .await
        .unwrap_or_default();
    let all_machines = bridge.list_machines().await.unwrap_or_default();
    let machine_by_code: HashMap<&str, &domain::Machine> = all_machines
        .iter()
        .map(|m| (m.machine_code.as_str(), m))
        .collect();

    let mut candidate_os_types: Vec<String> = Vec::new();
    let mut used_template_ids: HashSet<String> = HashSet::new();
    let mut powerable_machine_codes: Vec<String> = Vec::new();

    if !allocations.is_empty() {
        let mut alloc_items = Vec::with_capacity(allocations.len().min(30));
        for a in allocations.iter().take(30) {
            let mut ao = Map::new();
            ao.insert("allocation_id".into(), json!(a.id));
            ao.insert("machine_code".into(), json!(a.machine_code));
            ao.insert("role".into(), json!(a.role));
            ao.insert("status".into(), json!(a.status));
            if a.batches_completed > 0 {
                ao.insert("batches_completed".into(), json!(a.batches_completed));
            }
            insert_clipped(&mut ao, "failure_reason", &a.failure_reason, 300);
            if let Some(m) = machine_by_code.get(a.machine_code.as_str()) {
                ao.insert("exists_in_pool".into(), json!(true));
                let display = m.display_name();
                if !display.is_empty() && display != m.machine_code {
                    ao.insert("machine_name".into(), json!(display));
                }
                insert_non_empty(&mut ao, "os_type", &m.os_type);
                ao.insert("agent_status".into(), json!(m.agent_status));
                ao.insert("execution_status".into(), json!(m.execution_status));
                insert_non_empty(&mut ao, "hci_power_state", &m.hci_power_state);
                if m.is_hci_managed() {
                    ao.insert("hci_managed".into(), json!(true));
                    if m.agent_status != "online" && m.execution_status != "deleting" {
                        ao.insert("can_power_on".into(), json!(true));
                        if !powerable_machine_codes.contains(&m.machine_code) {
                            powerable_machine_codes.push(m.machine_code.clone());
                        }
                    }
                }
                if m.hci_is_cloned {
                    ao.insert("hci_is_cloned".into(), json!(true));
                }
                if !m.hci_template_id.trim().is_empty() {
                    ao.insert("hci_template_id".into(), json!(m.hci_template_id));
                    used_template_ids.insert(m.hci_template_id.clone());
                }
                if !m.os_type.trim().is_empty() {
                    candidate_os_types.push(m.os_type.clone());
                }
            } else {
                ao.insert("exists_in_pool".into(), json!(false));
            }
            alloc_items.push(Value::Object(ao));
        }
        obj.insert("allocations".into(), json!(alloc_items));
        if allocations.len() > 30 {
            obj.insert("allocations_total".into(), json!(allocations.len()));
        }
        if !powerable_machine_codes.is_empty() {
            obj.insert(
                "diagnostic_machine_hint".into(),
                json!(format!(
                    "原任务测试机 [{}] 当前仅处于关机/离线状态（仍在机器池中，尚未销毁），应优先开启该测试机进入维护模式排查，严禁另行克隆新机：调用 machine.diagnostic_acquire(task_id=\"{}\") 会自动预占用并开机唤醒（也可显式调用 machine.power_on）。",
                    powerable_machine_codes.join(", "),
                    task.id
                )),
            );
        }
    }

    // 匹配该任务对应的超融合机器模板（涵盖本次任务动态克隆模板 + 绑定到该项目/目标系统的机器模板）
    if let Some(ref hci) = deps.hci {
        if let Ok(clone_ops) = hci.list_clone_operations_by_task(&task.id).await {
            for op in clone_ops {
                if !op.template_id.trim().is_empty() {
                    used_template_ids.insert(op.template_id);
                }
            }
        }
        if let Ok(all_templates) = hci.list_all_vm_templates().await {
            let cluster_names: HashMap<String, String> = hci
                .list_clusters()
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|c| (c.id, c.name))
                .collect();

            let mut matched_templates = Vec::new();
            for tpl in &all_templates {
                let explicitly_used = used_template_ids.contains(&tpl.id);
                let project_match = tpl.project_ids.is_empty()
                    || (!task.project_id.is_empty()
                        && tpl.project_ids.iter().any(|pid| pid == &task.project_id));
                let os_match = task.target_os_types.is_empty()
                    || task
                        .target_os_types
                        .iter()
                        .any(|tos| template_os_matches(&tpl.os_type, tos));

                if !explicitly_used && !(tpl.enabled && project_match && os_match) {
                    continue;
                }

                if !tpl.os_type.trim().is_empty() {
                    candidate_os_types.push(tpl.os_type.clone());
                }

                let mut to = Map::new();
                to.insert("id".into(), json!(tpl.id));
                to.insert("name".into(), json!(tpl.name));
                to.insert("cluster_id".into(), json!(tpl.cluster_id));
                if let Some(cname) = cluster_names.get(&tpl.cluster_id) {
                    insert_non_empty(&mut to, "cluster_name", cname);
                }
                insert_non_empty(&mut to, "os_type", &tpl.os_type);
                to.insert("enabled".into(), json!(tpl.enabled));
                to.insert("auto_scale_enabled".into(), json!(tpl.auto_scale_enabled));
                insert_non_empty(&mut to, "clone_type", &tpl.clone_type);
                insert_non_empty(&mut to, "reclaim_mode", &tpl.reclaim_mode);
                insert_non_empty(&mut to, "source_vm_id", &tpl.source_vm_id);
                insert_non_empty(&mut to, "source_vm_name", &tpl.source_vm_name);
                insert_non_empty(&mut to, "source_snapshot_name", &tpl.source_snapshot_name);
                insert_clipped(&mut to, "description", &tpl.description, 200);
                if explicitly_used {
                    to.insert("used_by_task".into(), json!(true));
                }

                if let Some(src_m) = all_machines.iter().find(|m| {
                    !tpl.source_vm_id.is_empty()
                        && m.hci_cluster_id == tpl.cluster_id
                        && m.hci_vm_id == tpl.source_vm_id
                }) {
                    to.insert("source_machine".into(), project_machine_brief(src_m));
                }

                let mut cloned: Vec<&domain::Machine> = all_machines
                    .iter()
                    .filter(|m| m.hci_is_cloned && m.hci_template_id == tpl.id)
                    .collect();
                cloned.sort_by_key(|m| {
                    let online_rank = if m.agent_status == "online" { 0 } else { 1 };
                    let idle_rank = if m.execution_status == "idle" { 0 } else { 1 };
                    (online_rank, idle_rank, m.machine_code.as_str())
                });
                if !cloned.is_empty() {
                    to.insert("cloned_machine_count".into(), json!(cloned.len()));
                    let sample: Vec<Value> = cloned
                        .iter()
                        .take(10)
                        .map(|m| project_machine_brief(m))
                        .collect();
                    to.insert("cloned_machines".into(), json!(sample));
                }
                matched_templates.push(Value::Object(to));
            }
            if !matched_templates.is_empty() {
                obj.insert("machine_templates".into(), json!(matched_templates));
            }
        }
    }

    for tos in &task.target_os_types {
        if !tos.trim().is_empty() {
            candidate_os_types.push(tos.clone());
        }
    }

    let mut fw_opt: Option<domain::Framework> = None;
    let mut built_fw_opt: Option<BuiltFrameworkExecution> = None;
    if let Some(ref fws) = deps.frameworks {
        if !task.framework_name.trim().is_empty() {
            if let Ok(fw) = fws.get(&task.framework_name).await {
                let built = build_framework_execution_context(
                    &fw,
                    proj_opt.as_ref(),
                    task,
                    &candidate_os_types,
                    &workspace_subdir,
                );
                obj.insert(
                    "framework_execution".into(),
                    built.framework_execution.clone(),
                );
                built_fw_opt = Some(built);
                fw_opt = Some(fw);
            }
        }
    }

    let pipeline = build_execution_pipeline_context(
        task,
        proj_opt.as_ref(),
        fw_opt.as_ref(),
        built_fw_opt.as_ref(),
        &workspace_subdir,
    );
    obj.insert("execution_pipeline".into(), pipeline);
}

struct ExecutionGetCmd(Deps);
#[async_trait]
impl Command for ExecutionGetCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "execution.get",
            "execution",
            "查看任务详情",
            "获取单个测试任务的状态、统计计数、关联项目与机器分配、对应超融合机器模板、完整执行流水线 execution_pipeline（含项目相对目录 effective_cwd_relative、合并后的任务前 setup 脚本/Shell/环境变量、驱动框架运行命令、CLI 参数清单与严禁回退规则）及复现指引",
            "/api/v1/tasks/{task_id}",
            &["任务详情", "查看任务", "机器模板", "框架运行命令", "前置脚本", "虚拟环境", "执行流水线", "复现", "task detail"],
            json!({
                "task_id": { "type": "string" },
                "include_scripts": { "type": "boolean", "default": false, "description": "是否额外在顶层返回原始脚本字段与模板预执行输出（注：execution_pipeline.setup 默认始终返回合并后的有效前置脚本）" },
                "include_retry_targets": { "type": "boolean", "default": false, "description": "是否返回重跑目标用例列表（最多 100 条）" }
            }),
            &["task_id"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少必填查询参数", &[("task_id", "请填写 task_id")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let t = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_task(&str_val(p, "task_id"))
            .await
            .map_err(|e| map_service_error(e, "任务不存在", ""))?;
        let include_scripts = bool_val(p, "include_scripts", false);
        let include_retry_targets = bool_val(p, "include_retry_targets", false);
        let mut detail = project_task_detail(&t, include_scripts, include_retry_targets);
        enrich_task_detail_context(&self.0, &t, &mut detail).await;
        Ok(ok_data(detail))
    }
}

struct ExecutionCasesCmd(Deps);
#[async_trait]
impl Command for ExecutionCasesCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "execution.cases",
            "execution",
            "查看任务用例明细",
            "分页列出某个任务的用例执行结果与失败报错，支持按状态、机器码与用例关键词过滤（大批量失败统计请优先用 analytics_query 查 task_cases 聚合）",
            "/api/v1/tasks/{task_id}/cases",
            &["用例", "失败用例", "报错", "失败原因", "nodeid", "case"],
            json!({
                "task_id": { "type": "string" },
                "status": { "type": "string", "description": "可选：pending / running / passed / failed / error / skipped" },
                "machine_code": { "type": "string", "description": "可选：按执行测试机过滤" },
                "case_key": { "type": "string", "description": "可选：按用例标识/名称关键词过滤" },
                "page": { "type": "integer", "minimum": 1, "default": 1 },
                "page_size": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
            }),
            &["task_id"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少必填查询参数", &[("task_id", "请填写 task_id")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let tid = str_val(p, "task_id");
        let bridge = self.0.bridge.as_ref().unwrap();
        let _ = bridge
            .get_task(&tid)
            .await
            .map_err(|e| map_service_error(e, "任务不存在", ""))?;

        let sf = str_val(p, "status").to_ascii_lowercase();
        let mc = str_val(p, "machine_code");
        let kf = {
            let ck = str_val(p, "case_key");
            if ck.is_empty() {
                let nid = str_val(p, "nodeid");
                if nid.is_empty() {
                    str_val(p, "keyword")
                } else {
                    nid
                }
            } else {
                ck
            }
        };
        let page = clamp_int(int_val(p, "page", 1), 1, 10000, 1) as usize;
        let ps = clamp_int(
            int_val(p, "page_size", READ_DEFAULT_PAGE_SIZE),
            1,
            READ_MAX_PAGE_SIZE,
            READ_DEFAULT_PAGE_SIZE,
        ) as usize;

        let res = bridge
            .list_cases_by_task_page(
                &tid,
                &domain::CasePageQuery {
                    page,
                    page_size: ps,
                    machine_code: mc,
                    status: sf,
                    keyword: kf,
                },
            )
            .await
            .map_err(|e| CommandError::new(500, format!("查询用例明细失败: {e}")))?;

        let items: Vec<Value> = res
            .items
            .into_iter()
            .map(|cs| {
                let mut obj = Map::new();
                obj.insert("case_id".into(), json!(cs.case_id));
                obj.insert("case_key".into(), json!(cs.case_key));
                if !cs.display_name.trim().is_empty()
                    && cs.display_name.trim() != cs.case_key.trim()
                {
                    obj.insert("display_name".into(), json!(cs.display_name.trim()));
                }
                obj.insert("status".into(), json!(cs.status));
                insert_non_empty(&mut obj, "machine_code", &cs.machine_code);
                if let Some(et) = cs.execution_time {
                    obj.insert("execution_time".into(), json!(et));
                }
                insert_non_empty(&mut obj, "error_type", &cs.error_type);
                insert_clipped(
                    &mut obj,
                    "error_message",
                    &cs.error_message,
                    READ_MAX_ERR_RUNES,
                );
                Value::Object(obj)
            })
            .collect();

        let has_more = (page * ps) < res.total;
        let machine_count = res.machine_codes.len();
        let machines_sample: Vec<String> = res.machine_codes.into_iter().take(20).collect();

        let mut payload = json!({
            "task_id": tid,
            "total": res.total,
            "page": page,
            "page_size": ps,
            "has_more": has_more,
            "items": items,
        });
        if machine_count > 0 {
            payload["machine_count"] = json!(machine_count);
            payload["machines"] = json!(machines_sample);
        }
        Ok(ok_data(payload))
    }
}

struct ExecutionLogsCmd(Deps);
#[async_trait]
impl Command for ExecutionLogsCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "execution.logs",
            "execution",
            "查看或检索任务机器日志",
            "读取任务最近输出日志，或传入 keyword/is_regex 直接在历史日志批次中检索报错行及前后上下文（避免拉取整段长日志）",
            "/api/v1/tasks/{task_id}/logs",
            &["日志", "输出", "log", "grep", "检索日志", "排查"],
            json!({
                "task_id": { "type": "string" },
                "machine_code": { "type": "string", "description": "可选：只查看或检索指定机器的日志" },
                "keyword": { "type": "string", "description": "可选：按关键词或正则检索日志命中行及上下文（默认字面量匹配，正则需设 is_regex=true）" },
                "is_regex": { "type": "boolean", "default": false, "description": "配合 keyword：是否按正则表达式解析" },
                "case_insensitive": { "type": "boolean", "default": true, "description": "配合 keyword：是否忽略大小写（默认 true）" },
                "context_lines": { "type": "integer", "minimum": 0, "maximum": 5, "default": 1, "description": "配合 keyword：每条命中前后附带的上下文行数" },
                "max_matches": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30, "description": "配合 keyword：最多返回命中条数" },
                "tail_batches": { "type": "integer", "minimum": 50, "maximum": 2000, "description": "可选：扫描最近多少个日志批次（无 keyword 默认 200，有 keyword 默认 1000）" },
                "max_chars": { "type": "integer", "minimum": 500, "maximum": 16000, "default": 6000, "description": "无 keyword 时的尾部日志字符上限" }
            }),
            &["task_id"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少必填查询参数", &[("task_id", "请填写 task_id")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let tid = str_val(p, "task_id");
        let bridge = self.0.bridge.as_ref().unwrap();
        let _ = bridge
            .get_task(&tid)
            .await
            .map_err(|e| map_service_error(e, "任务不存在", ""))?;

        let cf = str_val(p, "machine_code");
        let kw = str_val(p, "keyword");
        let has_kw = !kw.is_empty();
        let default_batches = if has_kw { 1000 } else { 200 };
        let tail_batches = clamp_int(
            int_val(p, "tail_batches", default_batches),
            50,
            2000,
            default_batches,
        ) as usize;

        let log_page = bridge
            .query_logs_by_task(
                &tid,
                &domain::LogQuery {
                    tail: Some(tail_batches),
                    machine_code: cf.clone(),
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| CommandError::new(500, format!("查询任务日志失败: {e}")))?;

        let machine_count = log_page.machine_codes.len();
        let machines: Vec<String> = log_page.machine_codes.into_iter().take(30).collect();

        if has_kw {
            let is_regex = bool_val(p, "is_regex", false);
            let case_insensitive = bool_val(p, "case_insensitive", true);
            let context_lines = clamp_int(int_val(p, "context_lines", 1), 0, 5, 1) as usize;
            let max_matches = clamp_int(int_val(p, "max_matches", 30), 1, 100, 30) as usize;

            let expr = if is_regex {
                kw.clone()
            } else {
                regex::escape(&kw)
            };
            let re = RegexBuilder::new(&expr)
                .size_limit(READ_LOG_GREP_REGEX_SIZE_LIMIT)
                .case_insensitive(case_insensitive)
                .build()
                .map_err(|e| CommandError::new(422, format!("日志检索正则表达式不合法: {e}")))?;

            let mut all_lines: Vec<(String, String)> = Vec::new();
            for b in log_page.items {
                let mc = b.machine_code;
                let mut batch_buf = String::new();
                for it in b.items {
                    batch_buf.push_str(&it.content);
                }
                for line in batch_buf.lines() {
                    all_lines.push((mc.clone(), line.to_string()));
                }
            }

            let total_lines_scanned = all_lines.len();
            let mut total_matches = 0usize;
            let mut matches = Vec::new();
            for idx in 0..total_lines_scanned {
                let (ref mc, ref line_text) = all_lines[idx];
                if !re.is_match(line_text) {
                    continue;
                }
                total_matches += 1;
                if matches.len() >= max_matches {
                    continue;
                }
                let mut obj = Map::new();
                obj.insert("line".into(), json!(idx + 1));
                if !mc.is_empty() {
                    obj.insert("machine_code".into(), json!(mc));
                }
                obj.insert(
                    "text".into(),
                    json!(clip_text(line_text, READ_LOG_GREP_LINE_CLIP)),
                );
                if context_lines > 0 {
                    let lo = idx.saturating_sub(context_lines);
                    let before: Vec<Value> = (lo..idx)
                        .map(|i| {
                            json!({
                                "line": i + 1,
                                "text": clip_text(&all_lines[i].1, READ_LOG_GREP_CTX_CLIP),
                            })
                        })
                        .collect();
                    let hi = (idx + 1 + context_lines).min(total_lines_scanned);
                    let after: Vec<Value> = ((idx + 1)..hi)
                        .map(|i| {
                            json!({
                                "line": i + 1,
                                "text": clip_text(&all_lines[i].1, READ_LOG_GREP_CTX_CLIP),
                            })
                        })
                        .collect();
                    if !before.is_empty() {
                        obj.insert("before".into(), Value::Array(before));
                    }
                    if !after.is_empty() {
                        obj.insert("after".into(), Value::Array(after));
                    }
                }
                matches.push(Value::Object(obj));
            }

            return Ok(ok_data(json!({
                "task_id": tid,
                "machine_code": cf,
                "keyword": kw,
                "is_regex": is_regex,
                "tail_batches": tail_batches,
                "has_more_before": log_page.has_more_before,
                "machine_count": machine_count,
                "machines": machines,
                "total_lines_scanned": total_lines_scanned,
                "total_matches": total_matches,
                "returned_matches": matches.len(),
                "truncated": total_matches > matches.len() || log_page.has_more_before,
                "matches": matches,
            })));
        }

        let max_chars = clamp_int(
            int_val(p, "max_chars", READ_MAX_LOG_CHARS),
            500,
            READ_HARD_MAX_LOG_CHARS,
            READ_MAX_LOG_CHARS,
        ) as usize;

        let mut buf = String::new();
        for b in log_page.items {
            for it in b.items {
                buf.push_str(&it.content);
            }
        }

        let chars: Vec<char> = buf.chars().collect();
        let (text, truncated) = if chars.len() > max_chars {
            let tail: String = chars[chars.len() - max_chars..].iter().collect();
            (format!("…（已省略前部日志）…\n{tail}"), true)
        } else if log_page.has_more_before {
            (format!("…（仅加载最近日志批次）…\n{buf}"), true)
        } else {
            (buf, false)
        };
        Ok(ok_data(json!({
            "task_id": tid,
            "machine_code": cf,
            "machine_count": machine_count,
            "machines": machines,
            "truncated": truncated,
            "content": text,
        })))
    }
}

struct ProjectListCmd(Deps);
#[async_trait]
impl Command for ProjectListCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "project.list",
            "project",
            "查询项目列表",
            "按关键词或测试框架分页列出自动化测试项目摘要（含绑定机器数量，查具体机器请用 machine.list 并传 project_id）",
            "/api/v1/projects",
            &["项目列表", "projects"],
            json!({
                "keyword": { "type": "string", "description": "按项目名、ID 或仓库地址关键词过滤" },
                "framework_name": { "type": "string", "description": "按绑定测试框架过滤" },
                "page": { "type": "integer", "minimum": 1, "default": 1 },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
            }),
            &[],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let items = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .list_projects()
            .await
            .map_err(|e| CommandError::new(500, format!("查询项目列表失败: {e}")))?;

        let kw = str_val(p, "keyword").to_ascii_lowercase();
        let fw = str_val(p, "framework_name").to_ascii_lowercase();
        let page = clamp_int(int_val(p, "page", 1), 1, 10000, 1) as usize;
        let limit = clamp_int(
            int_val(p, "limit", READ_DEFAULT_PAGE_SIZE),
            1,
            READ_MAX_PAGE_SIZE,
            READ_DEFAULT_PAGE_SIZE,
        ) as usize;

        let matched: Vec<domain::Project> = items
            .into_iter()
            .filter(|proj| {
                if !fw.is_empty() && !proj.framework_name.eq_ignore_ascii_case(&fw) {
                    return false;
                }
                if !kw.is_empty() {
                    let hay = format!("{} {} {}", proj.name, proj.id, proj.repository)
                        .to_ascii_lowercase();
                    if !hay.contains(&kw) {
                        return false;
                    }
                }
                true
            })
            .collect();

        let total = matched.len();
        let (start, end, has_more) = paginate_bounds(total, page, limit);
        let projected: Vec<Value> = matched[start..end]
            .iter()
            .map(project_project_list_item)
            .collect();

        Ok(ok_data(json!({
            "total": total,
            "page": page,
            "limit": limit,
            "has_more": has_more,
            "items": projected,
        })))
    }
}

struct MachineListCmd(Deps);
#[async_trait]
impl Command for MachineListCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "machine.list",
            "machine",
            "查询测试机池列表",
            "按状态、系统、项目或关键词分页列出测试机摘要及池级汇总计数（不附带历史采样；查单机完整详情请用 machine.get，查聚合分布请用 analytics_query）",
            "/api/v1/machines",
            &["机器列表", "测试机", "资源池", "machines"],
            json!({
                "keyword": { "type": "string", "description": "按机器码、展示名、主机名、IP 或虚拟机名过滤" },
                "agent_status": { "type": "string", "description": "在线状态：online / offline" },
                "execution_status": { "type": "string", "description": "执行状态：idle / busy / maintenance / deleting" },
                "os_type": { "type": "string", "description": "操作系统关键词（如 windows / linux / win10）" },
                "project_id": { "type": "string", "description": "仅查看绑定到指定项目的测试机" },
                "hci_power_state": { "type": "string", "description": "超融合电源状态：running / stopped" },
                "page": { "type": "integer", "minimum": 1, "default": 1 },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
            }),
            &[],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let bridge = self.0.bridge.as_ref().unwrap();
        let items = bridge
            .list_machines()
            .await
            .map_err(|e| CommandError::new(500, format!("查询测试机池列表失败: {e}")))?;

        let kw = str_val(p, "keyword").to_ascii_lowercase();
        let agent_st = str_val(p, "agent_status").to_ascii_lowercase();
        let exec_st = str_val(p, "execution_status").to_ascii_lowercase();
        let os_f = str_val(p, "os_type").to_ascii_lowercase();
        let hci_st = str_val(p, "hci_power_state").to_ascii_lowercase();
        let proj_f = str_val(p, "project_id");
        let page = clamp_int(int_val(p, "page", 1), 1, 10000, 1) as usize;
        let limit = clamp_int(
            int_val(p, "limit", READ_DEFAULT_PAGE_SIZE),
            1,
            READ_MAX_PAGE_SIZE,
            READ_DEFAULT_PAGE_SIZE,
        ) as usize;

        let allowed_codes: Option<HashSet<String>> = if !proj_f.is_empty() {
            match bridge.get_project(&proj_f).await {
                Ok(proj) => Some(proj.machine_codes.into_iter().collect()),
                Err(_) => Some(HashSet::new()),
            }
        } else {
            None
        };

        let mut matched: Vec<domain::Machine> = Vec::new();
        let mut online = 0usize;
        let mut offline = 0usize;
        let mut idle = 0usize;
        let mut busy = 0usize;
        let mut maintenance = 0usize;
        let mut hci_stopped = 0usize;

        for m in items {
            if let Some(ref set) = allowed_codes {
                if !set.contains(&m.machine_code) {
                    continue;
                }
            }
            if !agent_st.is_empty() && !m.agent_status.eq_ignore_ascii_case(&agent_st) {
                continue;
            }
            if !exec_st.is_empty() && !m.execution_status.eq_ignore_ascii_case(&exec_st) {
                continue;
            }
            if !os_f.is_empty() && !m.os_type.to_ascii_lowercase().contains(&os_f) {
                continue;
            }
            if !hci_st.is_empty() && !m.hci_power_state.eq_ignore_ascii_case(&hci_st) {
                continue;
            }
            if !kw.is_empty() {
                let hay = format!(
                    "{} {} {} {} {}",
                    m.machine_code, m.name, m.hostname, m.advertise_host, m.hci_vm_name
                )
                .to_ascii_lowercase();
                if !hay.contains(&kw) {
                    continue;
                }
            }

            if m.agent_status.eq_ignore_ascii_case("online") {
                online += 1;
            } else {
                offline += 1;
            }
            match m.execution_status.to_ascii_lowercase().as_str() {
                "idle" => idle += 1,
                "busy" => busy += 1,
                "maintenance" => maintenance += 1,
                _ => {}
            }
            if m.is_managed_stopped() {
                hci_stopped += 1;
            }
            matched.push(m);
        }

        let total = matched.len();
        let (start, end, has_more) = paginate_bounds(total, page, limit);
        let projected: Vec<Value> = matched[start..end]
            .iter()
            .map(project_machine_list_item)
            .collect();

        Ok(ok_data(json!({
            "total": total,
            "page": page,
            "limit": limit,
            "has_more": has_more,
            "summary": {
                "total": total,
                "online": online,
                "offline": offline,
                "idle": idle,
                "busy": busy,
                "maintenance": maintenance,
                "hci_stopped": hci_stopped,
            },
            "items": projected,
        })))
    }
}

struct MachineGetCmd(Deps);
#[async_trait]
impl Command for MachineGetCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "machine.get",
            "machine",
            "查看测试机详情",
            "查看单台测试机的三维度状态、MAC、所属项目及超融合绑定详情（默认仅保留最近 3 条资源采样）",
            "/api/v1/machines/{machine_code}",
            &["机器详情", "查看机器", "machine detail"],
            json!({
                "machine_code": { "type": "string" },
                "include_history": { "type": "boolean", "default": false, "description": "是否返回完整资源历史采样" }
            }),
            &["machine_code"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "缺少必填查询参数",
            &[("machine_code", "请填写 machine_code")],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let bridge = self.0.bridge.as_ref().unwrap();
        let m = bridge
            .get_machine(&str_val(p, "machine_code"))
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        let mut enriched = bridge.enrich_machine("", m.clone()).await.unwrap_or(m);
        if !bool_val(p, "include_history", false) && enriched.resource_history.len() > 3 {
            let keep_from = enriched.resource_history.len() - 3;
            enriched.resource_history = enriched.resource_history.split_off(keep_from);
        }
        Ok(ok_data(json!(enriched)))
    }
}

struct FrameworkListCmd(Deps);
#[async_trait]
impl Command for FrameworkListCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "framework.list",
            "framework",
            "查询测试框架列表",
            "分页列出平台已注册测试框架及其能力声明摘要（默认省略执行配方脚本）",
            "/api/v1/frameworks",
            &["框架列表", "frameworks"],
            json!({
                "keyword": { "type": "string" },
                "active_only": { "type": "boolean", "default": false },
                "include_params": { "type": "boolean", "default": false, "description": "是否附带动态参数定义摘要" },
                "page": { "type": "integer", "minimum": 1, "default": 1 },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
            }),
            &[],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let items = self
            .0
            .frameworks
            .as_ref()
            .unwrap()
            .list()
            .await
            .map_err(|e| CommandError::new(500, format!("查询测试框架列表失败: {e}")))?;

        let kw = str_val(p, "keyword").to_ascii_lowercase();
        let active_only = bool_val(p, "active_only", false);
        let include_params = bool_val(p, "include_params", false);
        let page = clamp_int(int_val(p, "page", 1), 1, 10000, 1) as usize;
        let limit = clamp_int(
            int_val(p, "limit", READ_DEFAULT_PAGE_SIZE),
            1,
            READ_MAX_PAGE_SIZE,
            READ_DEFAULT_PAGE_SIZE,
        ) as usize;

        let matched: Vec<domain::Framework> = items
            .into_iter()
            .filter(|fw| {
                if active_only && !fw.is_active {
                    return false;
                }
                if !kw.is_empty() {
                    let hay = format!("{} {} {}", fw.name, fw.display_name, fw.description)
                        .to_ascii_lowercase();
                    if !hay.contains(&kw) {
                        return false;
                    }
                }
                true
            })
            .collect();

        let total = matched.len();
        let (start, end, has_more) = paginate_bounds(total, page, limit);
        let projected: Vec<Value> = matched[start..end]
            .iter()
            .map(|fw| project_framework_list_item(fw, include_params))
            .collect();

        Ok(ok_data(json!({
            "total": total,
            "page": page,
            "limit": limit,
            "has_more": has_more,
            "items": projected,
        })))
    }
}

struct FrameworkGetCmd(Deps);
#[async_trait]
impl Command for FrameworkGetCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "framework.get",
            "framework",
            "查看测试框架执行配方",
            "获取指定测试框架的完整执行命令配方（run/collect/setup/teardown/workdir/shell/env）、重跑参数配置与参数列表；传 project_id 时自动合并该项目的执行配方覆写",
            "/api/v1/frameworks/{name}",
            &["框架详情", "框架命令", "运行命令", "framework detail", "execution_spec"],
            json!({
                "name": { "type": "string", "description": "测试框架名称（如 pytest / markrunner）" },
                "project_id": { "type": "string", "description": "可选：若提供项目 ID，将自动合并该项目对框架执行配方的覆写" }
            }),
            &["name"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少必填查询参数", &[("name", "请填写框架名称 name")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let fw_name = str_val(p, "name");
        let fw = self
            .0
            .frameworks
            .as_ref()
            .unwrap()
            .get(&fw_name)
            .await
            .map_err(|e| map_service_error(e, "测试框架不存在", ""))?;
        let project_id = str_val(p, "project_id");
        let proj_opt = if !project_id.is_empty() {
            if let Some(ref bridge) = self.0.bridge {
                bridge.get_project(&project_id).await.ok()
            } else {
                None
            }
        } else {
            None
        };
        let merged_spec = match proj_opt.as_ref() {
            Some(proj) => fw.execution_spec.merge_with(&proj.execution_spec_override),
            None => fw.execution_spec.clone(),
        };

        let mut obj = Map::new();
        obj.insert("name".into(), json!(fw.name));
        obj.insert("display_name".into(), json!(fw.display_name));
        insert_clipped(&mut obj, "description", &fw.description, 500);
        obj.insert("is_active".into(), json!(fw.is_active));
        obj.insert("capabilities".into(), json!(fw.capabilities));
        obj.insert(
            "execution_spec".into(),
            project_execution_spec(&merged_spec),
        );
        if !fw.retry_config.target_param.trim().is_empty()
            || !fw.retry_config.clear_params.is_empty()
            || !fw.retry_config.override_params.is_empty()
        {
            obj.insert("retry_config".into(), json!(fw.retry_config));
        }
        if let Some(ref proj) = proj_opt {
            let ws_sub = sanitize_project_workspace_subdir(&proj.name);
            let workdir = if merged_spec.workdir.trim().is_empty() {
                "."
            } else {
                merged_spec.workdir.trim()
            };
            obj.insert(
                "merged_project".into(),
                json!({
                    "id": proj.id,
                    "name": proj.name,
                    "repository": proj.repository,
                    "workspace_subdir": ws_sub,
                    "effective_cwd_relative": compute_effective_cwd_relative(&ws_sub, workdir),
                }),
            );
        }
        if !fw.params.is_empty() {
            obj.insert("params".into(), json!(project_framework_params(&fw.params)));
        }
        Ok(ok_data(Value::Object(obj)))
    }
}

struct TemplateListCmd(Deps);
#[async_trait]
impl Command for TemplateListCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "template.list",
            "template",
            "查询任务模板列表",
            "按项目、关键词或定时开关分页列出可复用任务模板摘要（查脚本和参数详情请用 template.get）",
            "/api/v1/templates",
            &["模板列表", "定时任务列表", "templates"],
            json!({
                "project_id": { "type": "string" },
                "keyword": { "type": "string" },
                "cron_enabled": { "type": "boolean", "description": "可选：仅看已启用或未启用定时调度的模板" },
                "page": { "type": "integer", "minimum": 1, "default": 1 },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
            }),
            &[],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let items = self
            .0
            .templates
            .as_ref()
            .unwrap()
            .list()
            .await
            .map_err(|e| CommandError::new(500, format!("查询任务模板列表失败: {e}")))?;

        let pf = str_val(p, "project_id");
        let kw = str_val(p, "keyword").to_ascii_lowercase();
        let cron_filter = p.get("cron_enabled").and_then(Value::as_bool);
        let page = clamp_int(int_val(p, "page", 1), 1, 10000, 1) as usize;
        let limit = clamp_int(
            int_val(p, "limit", READ_DEFAULT_PAGE_SIZE),
            1,
            READ_MAX_PAGE_SIZE,
            READ_DEFAULT_PAGE_SIZE,
        ) as usize;

        let matched: Vec<domain::TaskTemplate> = items
            .into_iter()
            .filter(|tpl| {
                if !pf.is_empty() && tpl.project_id != pf {
                    return false;
                }
                if let Some(ce) = cron_filter {
                    if tpl.cron_enabled != ce {
                        return false;
                    }
                }
                if !kw.is_empty() {
                    let hay =
                        format!("{} {} {}", tpl.name, tpl.id, tpl.description).to_ascii_lowercase();
                    if !hay.contains(&kw) {
                        return false;
                    }
                }
                true
            })
            .collect();

        let total = matched.len();
        let (start, end, has_more) = paginate_bounds(total, page, limit);
        let projected: Vec<Value> = matched[start..end]
            .iter()
            .map(project_template_list_item)
            .collect();

        Ok(ok_data(json!({
            "total": total,
            "page": page,
            "limit": limit,
            "has_more": has_more,
            "items": projected,
        })))
    }
}

struct TemplateGetCmd(Deps);
#[async_trait]
impl Command for TemplateGetCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "template.get",
            "template",
            "查看任务模板详情",
            "查询单个任务模板的完整参数、前后脚本与定时策略",
            "/api/v1/templates/{id}",
            &["模板详情", "查看模板", "template detail"],
            json!({ "template_id": { "type": "string" } }),
            &["template_id"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "缺少必填查询参数",
            &[("template_id", "请填写 template_id")],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let mut tpl = self
            .0
            .templates
            .as_ref()
            .unwrap()
            .get(&str_val(p, "template_id"))
            .await
            .map_err(|e| map_service_error(e, "模板不存在", ""))?;
        tpl.setup_script = clip_text(&tpl.setup_script, 6000);
        tpl.teardown_script = clip_text(&tpl.teardown_script, 6000);
        tpl.template_pre_clone_script = clip_text(&tpl.template_pre_clone_script, 6000);
        Ok(ok_data(json!(tpl)))
    }
}

struct AnalyticsOverviewCmd(Deps);
#[async_trait]
impl Command for AnalyticsOverviewCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "analytics.overview",
            "analytics",
            "查询质量度量概览",
            "统计近 N 天测试通过率趋势、待处理失败任务数、框架分布及不稳定用例榜单",
            "/api/v1/analytics/overview",
            &["统计", "趋势", "通过率", "不稳定用例", "flaky", "analytics"],
            json!({
                "days": { "type": "integer", "minimum": 1, "maximum": 90, "default": 14 },
                "project_id": { "type": "string" }
            }),
            &[],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let days = clamp_int(int_val(p, "days", 14), 1, 90, 14);
        let data = self
            .0
            .analytics
            .as_ref()
            .unwrap()
            .overview(days, &str_val(p, "project_id"))
            .await
            .map_err(|e| CommandError::new(500, format!("计算质量度量概览失败: {e}")))?;
        Ok(ok_data(json!(data)))
    }
}

struct FailureListCmd(Deps);
#[async_trait]
impl Command for FailureListCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "failure.list",
            "execution",
            "查询待处理失败任务清单",
            "按归因状态、项目或关键词分页列出失败任务及归因摘要（查完整任务详情请用 execution.get）",
            "/api/v1/failure-analyses",
            &["失败列表", "待处理失败", "failures", "triage"],
            json!({
                "status": { "type": "string", "description": "归因状态：pending / in_progress / resolved / ignored / all" },
                "project_id": { "type": "string" },
                "keyword": { "type": "string", "description": "按任务名、ID、根因或责任人过滤" },
                "page": { "type": "integer", "minimum": 1, "default": 1 },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
            }),
            &[],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let items = self
            .0
            .analytics
            .as_ref()
            .unwrap()
            .list_failure_triage_items(&str_val(p, "status"), &str_val(p, "project_id"))
            .await
            .map_err(|e| CommandError::new(500, format!("查询失败任务清单失败: {e}")))?;

        let kw = str_val(p, "keyword").to_ascii_lowercase();
        let page = clamp_int(int_val(p, "page", 1), 1, 10000, 1) as usize;
        let limit = clamp_int(
            int_val(p, "limit", READ_DEFAULT_PAGE_SIZE),
            1,
            READ_MAX_PAGE_SIZE,
            READ_DEFAULT_PAGE_SIZE,
        ) as usize;

        let matched: Vec<domain::FailureTriageItem> = if kw.is_empty() {
            items
        } else {
            items
                .into_iter()
                .filter(|it| {
                    let (owner, rc) = it
                        .analysis
                        .as_ref()
                        .map(|a| (a.owner.as_str(), a.root_cause.as_str()))
                        .unwrap_or(("", ""));
                    format!("{} {} {} {}", it.task.name, it.task.id, owner, rc)
                        .to_ascii_lowercase()
                        .contains(&kw)
                })
                .collect()
        };

        let total = matched.len();
        let (start, end, has_more) = paginate_bounds(total, page, limit);
        let projected: Vec<Value> = matched[start..end]
            .iter()
            .map(project_failure_triage_item)
            .collect();

        Ok(ok_data(json!({
            "total": total,
            "page": page,
            "limit": limit,
            "has_more": has_more,
            "items": projected,
        })))
    }
}

struct MachineFileListCmd(Deps);
#[async_trait]
impl Command for MachineFileListCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "machine.file_list",
            "machine",
            "浏览测试机目录文件",
            "列出目标测试机指定目录（默认 PZAgent 工作区）下的文件与子目录，支持关键词过滤与分段返回",
            "/api/v1/machines/{machine_code}/files/list",
            &["目录", "文件列表", "测试机文件", "ls", "dir", "file list"],
            json!({
                "machine_code": { "type": "string", "description": "目标测试机机器码" },
                "path": { "type": "string", "description": "目录路径（留空表示默认工作区）" },
                "keyword": { "type": "string", "description": "可选：按文件名关键词过滤" },
                "offset": { "type": "integer", "minimum": 0, "default": 0, "description": "可选：起始偏移量" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 100, "description": "最多返回条目数" }
            }),
            &["machine_code"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "缺少必填查询参数",
            &[("machine_code", "请填写 machine_code")],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let path = str_val(p, "path");
        let kw = str_val(p, "keyword").to_ascii_lowercase();
        let offset = clamp_int(int_val(p, "offset", 0), 0, 100_000, 0) as usize;
        let limit = clamp_int(
            int_val(p, "limit", READ_FILE_LIST_DEFAULT_LIMIT),
            1,
            READ_FILE_LIST_MAX_LIMIT,
            READ_FILE_LIST_DEFAULT_LIMIT,
        ) as usize;

        let mut query = Vec::new();
        if !path.is_empty() {
            query.push(("path", path));
        }
        let resp = get_pzagent(
            &self.0,
            &code,
            "/api/v1/agent/files/list",
            &query,
            Duration::from_secs(15),
        )
        .await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(CommandError::new(
                status.as_u16(),
                format!("浏览测试机目录失败: {}", text.trim()),
            ));
        }
        let mut parsed: Value = serde_json::from_str(&text)
            .map_err(|e| CommandError::new(502, format!("解析 PZAgent 返回失败: {e}")))?;

        if let Some(entries) = parsed.get("entries").and_then(Value::as_array).cloned() {
            let filtered: Vec<Value> = entries
                .into_iter()
                .filter(|entry| {
                    if kw.is_empty() {
                        return true;
                    }
                    entry["name"]
                        .as_str()
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                        .contains(&kw)
                })
                .collect();
            let total = filtered.len();
            let start = offset.min(total);
            let end = (start + limit).min(total);
            let truncated = end < total;
            let sliced: Vec<Value> = filtered[start..end].to_vec();
            if let Some(obj) = parsed.as_object_mut() {
                obj.insert("total".into(), json!(total));
                obj.insert("offset".into(), json!(start));
                obj.insert("limit".into(), json!(limit));
                obj.insert("truncated".into(), json!(truncated));
                obj.insert("entries".into(), Value::Array(sliced));
            }
        }
        Ok(ok_data(parsed))
    }
}

struct MachineFileReadCmd(Deps);
#[async_trait]
impl Command for MachineFileReadCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "machine.file_read",
            "machine",
            "读取测试机文本/日志文件",
            "分页或按尾部行读取测试机上的日志、脚本或配置文件，自动识别 UTF-8/GB18030 并拦截二进制文件",
            "/api/v1/machines/{machine_code}/files/read",
            &["读文件", "查看日志", "配置内容", "cat", "tail", "read file"],
            json!({
                "machine_code": { "type": "string", "description": "目标测试机机器码" },
                "path": { "type": "string", "description": "待读取的文件路径" },
                "offset_line": { "type": "integer", "minimum": 1, "description": "起始行号（1-based）" },
                "limit_lines": { "type": "integer", "minimum": 1, "maximum": 500, "default": 150, "description": "最多读取行数" },
                "tail_lines": { "type": "integer", "minimum": 1, "maximum": 500, "description": "仅读取末尾 N 行（与 offset_line 互斥）" },
                "max_bytes": { "type": "integer", "minimum": 1024, "maximum": 65536, "default": 16384, "description": "返回文本字节上限" }
            }),
            &["machine_code", "path"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "缺少必填查询参数",
            &[
                ("machine_code", "请填写 machine_code"),
                ("path", "请填写文件路径 path"),
            ],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let path = str_val(p, "path");
        let mut query = vec![("path", path)];
        if let Some(v) = p.get("offset_line").and_then(|v| v.as_i64()) {
            query.push(("offset_line", v.max(1).to_string()));
        }
        let tail_set = p.get("tail_lines").and_then(|v| v.as_i64());
        if let Some(v) = tail_set {
            query.push((
                "tail_lines",
                v.clamp(1, READ_FILE_MAX_LIMIT_LINES).to_string(),
            ));
        } else {
            let lim = p
                .get("limit_lines")
                .and_then(|v| v.as_i64())
                .unwrap_or(READ_FILE_DEFAULT_LIMIT_LINES)
                .clamp(1, READ_FILE_MAX_LIMIT_LINES);
            query.push(("limit_lines", lim.to_string()));
        }
        let max_bytes = p
            .get("max_bytes")
            .and_then(|v| v.as_i64())
            .unwrap_or(READ_FILE_DEFAULT_MAX_BYTES)
            .clamp(1024, READ_FILE_MAX_BYTES);
        query.push(("max_bytes", max_bytes.to_string()));

        let resp = get_pzagent(
            &self.0,
            &code,
            "/api/v1/agent/files/read",
            &query,
            Duration::from_secs(20),
        )
        .await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(CommandError::new(
                status.as_u16(),
                format!("读取测试机文件失败: {}", text.trim()),
            ));
        }
        let parsed: Value = serde_json::from_str(&text)
            .map_err(|e| CommandError::new(502, format!("解析 PZAgent 返回失败: {e}")))?;
        Ok(ok_data(parsed))
    }
}

struct MachineFileGlobCmd(Deps);
#[async_trait]
impl Command for MachineFileGlobCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "machine.file_glob",
            "machine",
            "递归通配符查找测试机文件",
            "在目标测试机指定目录（默认 PZAgent 工作区）按 glob 通配符（如 **/*.log、*.json）递归查找文件，按修改时间倒序返回，免审批直达",
            "/api/v1/machines/{machine_code}/files/glob",
            &["找文件", "通配符", "递归查找", "glob", "find", "日志文件"],
            json!({
                "machine_code": { "type": "string", "description": "目标测试机机器码" },
                "pattern": { "type": "string", "description": "通配符模式，例如 **/*.log、*.json、**/allure-results/*.json" },
                "path": { "type": "string", "description": "可选：搜索起始目录（留空为默认工作区）" },
                "include_dirs": { "type": "boolean", "default": false, "description": "是否包含目录本身" },
                "case_insensitive": { "type": "boolean", "default": true, "description": "是否忽略大小写（默认 true）" },
                "max_depth": { "type": "integer", "minimum": 1, "maximum": 20, "default": 8, "description": "最大递归目录深度" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50, "description": "最多返回条目数" },
                "sort": { "type": "string", "enum": ["mtime", "path"], "default": "mtime", "description": "排序方式：mtime（最新修改优先）或 path" }
            }),
            &["machine_code", "pattern"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "缺少必填查询参数",
            &[
                ("machine_code", "请填写 machine_code"),
                ("pattern", "请填写通配符 pattern"),
            ],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let pattern = str_val(p, "pattern");
        let path = str_val(p, "path");
        let include_dirs = bool_val(p, "include_dirs", false);
        let case_insensitive = bool_val(p, "case_insensitive", true);
        let max_depth = clamp_int(int_val(p, "max_depth", 8), 1, 20, 8);
        let limit = clamp_int(int_val(p, "limit", 50), 1, 200, 50);
        let sort = str_val(p, "sort");

        let mut query = vec![
            ("pattern", pattern),
            ("include_dirs", include_dirs.to_string()),
            ("case_insensitive", case_insensitive.to_string()),
            ("max_depth", max_depth.to_string()),
            ("limit", limit.to_string()),
        ];
        if !path.is_empty() {
            query.push(("path", path));
        }
        if !sort.is_empty() {
            query.push(("sort", sort));
        }

        let resp = get_pzagent(
            &self.0,
            &code,
            "/api/v1/agent/files/glob",
            &query,
            Duration::from_secs(20),
        )
        .await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            if status == reqwest::StatusCode::NOT_FOUND && text.trim().is_empty() {
                return Err(CommandError::new(
                    501,
                    "目标测试机 PZAgent 版本暂不支持 files/glob，请升级该测试机 PZAgent，或改用 machine.file_list 分层浏览",
                ));
            }
            return Err(CommandError::new(
                status.as_u16(),
                format!("查找测试机文件失败: {}", text.trim()),
            ));
        }
        let parsed: Value = serde_json::from_str(&text)
            .map_err(|e| CommandError::new(502, format!("解析 PZAgent 返回失败: {e}")))?;
        Ok(ok_data(parsed))
    }
}

struct MachineFileGrepCmd(Deps);
#[async_trait]
impl Command for MachineFileGrepCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "machine.file_grep",
            "machine",
            "在测试机文件或目录中检索内容",
            "在目标测试机的单个文件或目录下按关键词/正则搜索命中行及上下文（自动跳过二进制、支持 UTF-8/GB18030），免审批直达",
            "/api/v1/machines/{machine_code}/files/grep",
            &["搜索日志", "查报错", "文本检索", "grep", "search", "regex"],
            json!({
                "machine_code": { "type": "string", "description": "目标测试机机器码" },
                "pattern": { "type": "string", "description": "搜索关键词或正则表达式（默认字面量匹配，正则需设 is_regex=true）" },
                "path": { "type": "string", "description": "可选：目标文件路径或搜索目录（留空为默认工作区）" },
                "glob": { "type": "string", "description": "可选：目录检索时按文件名通配符过滤（如 *.log、**/*.json）" },
                "is_regex": { "type": "boolean", "default": false, "description": "是否按正则表达式解析 pattern" },
                "case_insensitive": { "type": "boolean", "default": true, "description": "是否忽略大小写（默认 true）" },
                "context_lines": { "type": "integer", "minimum": 0, "maximum": 5, "default": 1, "description": "每条命中前后附带的上下文行数" },
                "max_matches": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30, "description": "最多返回命中条数" },
                "max_files": { "type": "integer", "minimum": 1, "maximum": 500, "default": 200, "description": "目录检索最多扫描文件数" },
                "max_depth": { "type": "integer", "minimum": 1, "maximum": 20, "default": 8, "description": "目录最大递归深度" }
            }),
            &["machine_code", "pattern"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "缺少必填查询参数",
            &[
                ("machine_code", "请填写 machine_code"),
                ("pattern", "请填写搜索词 pattern"),
            ],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let pattern = str_val(p, "pattern");
        let path = str_val(p, "path");
        let glob = str_val(p, "glob");
        let is_regex = bool_val(p, "is_regex", false);
        let case_insensitive = bool_val(p, "case_insensitive", true);
        let context_lines = clamp_int(int_val(p, "context_lines", 1), 0, 5, 1);
        let max_matches = clamp_int(int_val(p, "max_matches", 30), 1, 100, 30);
        let max_files = clamp_int(int_val(p, "max_files", 200), 1, 500, 200);
        let max_depth = clamp_int(int_val(p, "max_depth", 8), 1, 20, 8);

        let mut query = vec![
            ("pattern", pattern),
            ("is_regex", is_regex.to_string()),
            ("case_insensitive", case_insensitive.to_string()),
            ("context_lines", context_lines.to_string()),
            ("max_matches", max_matches.to_string()),
            ("max_files", max_files.to_string()),
            ("max_depth", max_depth.to_string()),
        ];
        if !path.is_empty() {
            query.push(("path", path));
        }
        if !glob.is_empty() {
            query.push(("glob", glob));
        }

        let resp = get_pzagent(
            &self.0,
            &code,
            "/api/v1/agent/files/grep",
            &query,
            Duration::from_secs(25),
        )
        .await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            if status == reqwest::StatusCode::NOT_FOUND && text.trim().is_empty() {
                return Err(CommandError::new(
                    501,
                    "目标测试机 PZAgent 版本暂不支持 files/grep，请升级该测试机 PZAgent，或改用 machine.file_read 尾部读取",
                ));
            }
            return Err(CommandError::new(
                status.as_u16(),
                format!("检索测试机文件内容失败: {}", text.trim()),
            ));
        }
        let parsed: Value = serde_json::from_str(&text)
            .map_err(|e| CommandError::new(502, format!("解析 PZAgent 返回失败: {e}")))?;
        Ok(ok_data(parsed))
    }
}

struct MachineScreenshotCmd(Deps);
#[async_trait]
impl Command for MachineScreenshotCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "machine.screenshot",
            "machine",
            "截取测试机实时屏幕截图",
            "采集目标测试机当前桌面屏幕画面（PNG），用于排查 UI 卡死、弹窗报错或桌面状态",
            "/api/v1/machines/{machine_code}/screenshot",
            &[
                "截屏",
                "截图",
                "屏幕",
                "弹窗",
                "桌面",
                "screenshot",
                "screen",
            ],
            json!({
                "machine_code": { "type": "string", "description": "目标测试机机器码" }
            }),
            &["machine_code"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "缺少必填查询参数",
            &[("machine_code", "请填写 machine_code")],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let resp = get_pzagent(
            &self.0,
            &code,
            "/api/v1/agent/screen/capture",
            &[],
            Duration::from_secs(15),
        )
        .await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            let detail = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| {
                    v.get("message")
                        .or_else(|| v.get("detail"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| text.trim().to_string());
            return Err(CommandError::new(
                status.as_u16(),
                if detail.is_empty() {
                    format!("截屏失败 (HTTP {})", status.as_u16())
                } else {
                    detail
                },
            ));
        }

        let header_u32 = |name: &str| -> u32 {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0)
        };
        let width = header_u32("x-screen-width");
        let height = header_u32("x-screen-height");
        let monitor_count = header_u32("x-screen-monitors");
        let backend = resp
            .headers()
            .get("x-screen-backend")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("unknown")
            .to_string();
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| CommandError::new(502, format!("读取截屏数据失败: {e}")))?;
        let image_base64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Ok(ok_data(json!({
            "machine_code": code,
            "width": width,
            "height": height,
            "monitor_count": monitor_count,
            "backend": backend,
            "mime_type": "image/png",
            "bytes": bytes.len(),
            "image_base64": image_base64,
        })))
    }
}

struct MachineTerminalListCmd(Deps);
#[async_trait]
impl Command for MachineTerminalListCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "machine.terminal_list",
            "machine",
            "查看测试机活跃交互终端会话",
            "列出目标测试机上当前活跃的托管持久化交互终端会话（含 session_id、shell、cwd、运行状态与输出游标），免审批直达",
            "/api/v1/machines/{machine_code}",
            &["终端列表", "活跃终端", "terminal list", "pty sessions"],
            json!({
                "machine_code": { "type": "string", "description": "目标测试机机器码" }
            }),
            &["machine_code"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "缺少必填查询参数",
            &[("machine_code", "请填写 machine_code")],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let resp = get_pzagent(
            &self.0,
            &code,
            "/api/v1/agent/terminal/sessions",
            &[],
            Duration::from_secs(15),
        )
        .await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(map_pzagent_terminal_http_error(
                status,
                &text,
                "列出交互终端会话",
            ));
        }
        let mut parsed: Value = serde_json::from_str(&text)
            .map_err(|e| CommandError::new(502, format!("解析 PZAgent 返回失败: {e}")))?;
        if let Some(obj) = parsed.as_object_mut() {
            obj.insert("machine_code".into(), json!(code));
        }
        Ok(ok_data(parsed))
    }
}

struct MachineTerminalReadCmd(Deps);
#[async_trait]
impl Command for MachineTerminalReadCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "machine.terminal_read",
            "machine",
            "读取测试机交互终端增量输出",
            "按游标读取测试机托管交互终端会话的最新输出（自动清洗 ANSI 转义），适用于观察长跑命令、后台服务或交互提示的后续输出，免审批直达",
            "/api/v1/machines/{machine_code}",
            &["读取终端", "终端输出", "拉取输出", "terminal read", "pty output"],
            json!({
                "machine_code": { "type": "string", "description": "目标测试机机器码" },
                "session_id": { "type": "string", "description": "交互终端会话 ID" },
                "cursor": { "type": "integer", "minimum": 0, "description": "可选：上次返回的 next_cursor，用于只读增量输出（默认 0）" },
                "wait_ms": { "type": "integer", "minimum": 0, "maximum": 30000, "default": 1000, "description": "可选：若当前无新输出，最多阻塞等待的毫秒数（默认 1000）" },
                "max_chars": { "type": "integer", "minimum": 512, "maximum": 100000, "default": 20000, "description": "可选：最大返回字符数" },
                "raw": { "type": "boolean", "default": false, "description": "可选：是否保留原始 ANSI 转义序列（默认 false）" }
            }),
            &["machine_code", "session_id"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "缺少必填查询参数",
            &[
                ("machine_code", "请填写 machine_code"),
                ("session_id", "请填写 session_id"),
            ],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let sid = str_val(p, "session_id");
        let wait_ms = clamp_int(int_val(p, "wait_ms", 1000), 0, 30000, 1000);
        let mut q: Vec<(&str, String)> = vec![("wait_ms", wait_ms.to_string())];
        if let Some(cur) = p.get("cursor").and_then(parse_number) {
            if cur >= 0.0 {
                q.push(("cursor", (cur as u64).to_string()));
            }
        }
        if let Some(mc) = p.get("max_chars").and_then(parse_number) {
            q.push((
                "max_chars",
                clamp_int(mc as i32, 512, 100000, 20000).to_string(),
            ));
        }
        if bool_val(p, "raw", false) {
            q.push(("raw", "true".to_string()));
        }
        let encoded_sid: String =
            url::form_urlencoded::byte_serialize(sid.trim().as_bytes()).collect();
        let path = format!("/api/v1/agent/terminal/sessions/{encoded_sid}/output");
        let resp = get_pzagent(
            &self.0,
            &code,
            &path,
            &q,
            Duration::from_secs(((wait_ms as u64) / 1000) + 15),
        )
        .await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(map_pzagent_terminal_http_error(
                status,
                &text,
                "读取交互终端输出",
            ));
        }
        let mut parsed: Value = serde_json::from_str(&text)
            .map_err(|e| CommandError::new(502, format!("解析 PZAgent 返回失败: {e}")))?;
        if let Some(obj) = parsed.as_object_mut() {
            obj.insert("machine_code".into(), json!(code));
        }
        Ok(ok_data(parsed))
    }
}

struct AnalyticsMetaCmd(Deps);
#[async_trait]
impl Command for AnalyticsMetaCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "analytics.meta",
            "analytics",
            "查询语义分析数据集元数据",
            "获取受控语义分析引擎支持的数据集、度量指标与维度列表",
            "/api/v1/analytics/semantic/meta",
            &["指标目录", "维度", "度量", "数据集", "semantic meta"],
            json!({
                "dataset": { "type": "string", "description": "可选：仅返回指定数据集的元数据" }
            }),
            &[],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let svc = self
            .0
            .semantic_analytics
            .as_ref()
            .ok_or_else(|| CommandError::new(503, "语义分析服务未启用"))?;
        let ds = str_val(p, "dataset");
        let meta = svc.meta(if ds.is_empty() { None } else { Some(&ds) });
        Ok(ok_data(json!(meta)))
    }
}

struct AnalyticsQueryCmd(Deps);
#[async_trait]
impl Command for AnalyticsQueryCmd {
    fn meta(&self) -> Meta {
        let mut m = read_meta(
            "analytics.query",
            "analytics",
            "执行多维语义统计查询",
            "按受控数据集、度量、维度、过滤与时间范围执行只读聚合分析，并自动推荐可视化图表类型",
            "/api/v1/analytics/semantic/query",
            &[
                "统计",
                "报表",
                "聚合",
                "排行",
                "趋势",
                "分析",
                "semantic query",
            ],
            json!({
                "dataset": { "type": "string", "description": "数据集名：tasks / task_cases / projects / machines / failure_analyses / templates / alerts" },
                "measures": { "type": "array", "items": { "type": "string" } },
                "dimensions": { "type": "array", "items": { "type": "string" } },
                "filters": { "type": "array", "items": { "type": "object" } },
                "time_range": { "type": "object" },
                "order_by": { "type": "array", "items": { "type": "object" } },
                "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 }
            }),
            &["dataset"],
        );
        m.permission = Permission::new("POST", "/api/v1/analytics/semantic/query");
        m
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let svc = self
            .0
            .semantic_analytics
            .as_ref()
            .ok_or_else(|| CommandError::new(503, "语义分析服务未启用"))?;
        let req: SemanticQueryRequest = serde_json::from_value(Value::Object(p.clone()))
            .map_err(|e| CommandError::new(422, format!("统计查询参数不合法: {e}")))?;
        let res = svc
            .query(req)
            .await
            .map_err(|e| map_service_error(e, "数据集不存在", ""))?;
        Ok(ok_data(json!(res)))
    }
}

struct MachineDiagnosticStatusCmd(Deps);
#[async_trait]
impl Command for MachineDiagnosticStatusCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "machine.diagnostic_status",
            "machine",
            "查询 AI 排障开机/克隆进度或排障机租期状态",
            "查询 AI 排障克隆操作（operation_id）、开机唤醒操作（power_operation_id）或指定机器（machine_code）的实时上线状态、电源状态、维护状态、是否克隆机与销毁倒计时，免审批直达",
            "/api/v1/machines",
            &["排障进度", "克隆进度", "开机进度", "排障租期", "diagnostic status", "clone status", "boot status"],
            json!({
                "operation_id": { "type": "string", "description": "可选：machine.diagnostic_acquire 返回的克隆操作 ID" },
                "power_operation_id": { "type": "string", "description": "可选：machine.diagnostic_acquire 唤醒关机测试机返回的电源操作 ID" },
                "machine_code": { "type": "string", "description": "可选：机器码" }
            }),
            &[],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        if str_val(p, "operation_id").is_empty()
            && str_val(p, "power_operation_id").is_empty()
            && str_val(p, "machine_code").is_empty()
        {
            return Err(CommandError::new(
                422,
                "至少需要提供 operation_id、power_operation_id 或 machine_code 之一",
            ));
        }
        Ok(())
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let op_id = str_val(p, "operation_id");
        let power_op_id = str_val(p, "power_operation_id");
        let mut mc = str_val(p, "machine_code");
        let mut out = Map::new();

        if !power_op_id.is_empty() {
            let Some(ref hci) = self.0.hci else {
                return Err(CommandError::new(501, "未启用超融合（HCI）服务"));
            };
            let pop = hci
                .get_power_operation(&power_op_id)
                .await
                .map_err(|e| map_service_error(e, "电源操作不存在", ""))?;
            if mc.is_empty() && !pop.machine_code.is_empty() {
                mc = pop.machine_code.clone();
            }
            out.insert(
                "power_operation".into(),
                json!({
                    "id": pop.id,
                    "machine_code": pop.machine_code,
                    "action": pop.action,
                    "status": pop.status,
                    "error_message": pop.error_message,
                    "created_at": pop.created_at,
                    "completed_at": pop.completed_at,
                }),
            );
        }

        if !op_id.is_empty() {
            let Some(ref hci) = self.0.hci else {
                return Err(CommandError::new(501, "未启用超融合（HCI）服务"));
            };
            let op = hci
                .get_clone_operation(&op_id)
                .await
                .map_err(|e| map_service_error(e, "克隆操作不存在", ""))?;
            if mc.is_empty() && !op.claimed_machine_code.is_empty() {
                mc = op.claimed_machine_code.clone();
            }
            out.insert(
                "operation".into(),
                json!({
                    "id": op.id,
                    "status": op.status,
                    "trigger_source": op.trigger_source,
                    "template_id": op.template_id,
                    "target_vm_name": op.target_vm_name,
                    "claimed_machine_code": op.claimed_machine_code,
                    "auto_destroy_at": op.auto_destroy_at,
                    "error_message": op.error_message,
                    "created_at": op.created_at,
                    "completed_at": op.completed_at,
                }),
            );
        }

        if !mc.is_empty() {
            if let Some(ref bridge) = self.0.bridge {
                match bridge.get_machine(&mc).await {
                    Ok(m) => {
                        let remaining_secs = m
                            .hci_auto_destroy_at
                            .map(|exp| (exp - chrono::Utc::now()).num_seconds().max(0));
                        let occupied = !m.ai_diag_session_id.trim().is_empty();
                        let ready_for_diagnostics = m.agent_status == "online"
                            && !m.advertise_host.trim().is_empty()
                            && m.api_port > 0;
                        out.insert(
                            "machine".into(),
                            json!({
                                "machine_code": m.machine_code,
                                "name": m.display_name(),
                                "os_type": m.os_type,
                                "agent_status": m.agent_status,
                                "execution_status": m.execution_status,
                                "ready_for_diagnostics": ready_for_diagnostics,
                                "hci_managed": m.is_hci_managed(),
                                "hci_power_state": m.hci_power_state,
                                "hci_last_error": m.hci_last_error,
                                "hci_is_cloned": m.hci_is_cloned,
                                "hci_clone_purpose": m.hci_clone_purpose,
                                "ai_diag_occupied": occupied,
                                "ai_diag_session_id": m.ai_diag_session_id,
                                "ai_diag_acquired_at": m.ai_diag_acquired_at,
                                "ai_diag_released_at": m.ai_diag_released_at,
                                "ai_diag_idle_ttl_minutes": m.ai_diag_idle_ttl_minutes,
                                "hci_auto_destroy_at": m.hci_auto_destroy_at,
                                "remaining_seconds": remaining_secs,
                                "release_behavior": if m.hci_is_cloned {
                                    "release_occupancy_start_destroy_countdown"
                                } else {
                                    "release_occupancy_exit_maintenance"
                                },
                            }),
                        );
                    }
                    Err(_) => {
                        out.insert("machine".into(), Value::Null);
                    }
                }
            }
        }

        Ok(ok_data(Value::Object(out)))
    }
}

pub fn read_commands(deps: &Deps) -> Vec<Arc<dyn Command>> {
    let mut cmds: Vec<Arc<dyn Command>> = Vec::new();
    if deps.bridge.is_some() {
        cmds.extend([
            Arc::new(ExecutionListCmd(deps.clone())) as Arc<dyn Command>,
            Arc::new(ExecutionGetCmd(deps.clone())),
            Arc::new(ExecutionCasesCmd(deps.clone())),
            Arc::new(ExecutionLogsCmd(deps.clone())),
            Arc::new(ProjectListCmd(deps.clone())),
            Arc::new(MachineListCmd(deps.clone())),
            Arc::new(MachineGetCmd(deps.clone())),
            Arc::new(MachineFileListCmd(deps.clone())),
            Arc::new(MachineFileGlobCmd(deps.clone())),
            Arc::new(MachineFileGrepCmd(deps.clone())),
            Arc::new(MachineFileReadCmd(deps.clone())),
            Arc::new(MachineScreenshotCmd(deps.clone())),
            Arc::new(MachineTerminalListCmd(deps.clone())),
            Arc::new(MachineTerminalReadCmd(deps.clone())),
            Arc::new(MachineDiagnosticStatusCmd(deps.clone())),
        ]);
    }
    if deps.frameworks.is_some() {
        cmds.extend([
            Arc::new(FrameworkListCmd(deps.clone())) as Arc<dyn Command>,
            Arc::new(FrameworkGetCmd(deps.clone())),
        ]);
    }
    if deps.templates.is_some() {
        cmds.extend([
            Arc::new(TemplateListCmd(deps.clone())) as Arc<dyn Command>,
            Arc::new(TemplateGetCmd(deps.clone())),
        ]);
    }
    if deps.analytics.is_some() {
        cmds.extend([
            Arc::new(AnalyticsOverviewCmd(deps.clone())) as Arc<dyn Command>,
            Arc::new(FailureListCmd(deps.clone())),
        ]);
    }
    if deps.semantic_analytics.is_some() {
        cmds.extend([
            Arc::new(AnalyticsMetaCmd(deps.clone())) as Arc<dyn Command>,
            Arc::new(AnalyticsQueryCmd(deps.clone())),
        ]);
    }
    cmds
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{BridgeService, FrameworkService, HCIService, TokenService};
    use crate::store::memory::MemoryStore;
    use crate::store::Store;

    #[tokio::test]
    async fn execution_get_includes_machine_templates_and_resolved_framework_commands() {
        let store: Arc<dyn Store> = Arc::new(MemoryStore::new());
        let tokens = Arc::new(TokenService::new(Arc::clone(&store)));
        let bridge = Arc::new(BridgeService::new(Arc::clone(&store), tokens));
        let frameworks = Arc::new(FrameworkService::new(Arc::clone(&store)));
        let hci = Arc::new(HCIService::new(
            Arc::clone(&store),
            "test-secret",
            None,
            Duration::from_secs(60),
        ));

        let mut fw = domain::Framework {
            name: "markrunner".into(),
            display_name: "MarkRunner".into(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
                case_retry: true,
                ..Default::default()
            },
            execution_spec: domain::ExecutionSpec {
                shell: "powershell".into(),
                workdir: "tests".into(),
                env: BTreeMap::from([
                    ("APP_ENV".into(), "staging".into()),
                    ("API_TOKEN".into(), "top-secret".into()),
                ]),
                commands: domain::StageCommands {
                    run: domain::OSCommandSet {
                        windows: "markrunner run {{cli_args}}".into(),
                        windows_shell: "powershell".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            },
            retry_config: domain::RetryConfig {
                target_param: "--cases".into(),
                ..Default::default()
            },
            params: vec![
                domain::ParamSpec {
                    key: "-e".into(),
                    label: "环境".into(),
                    field_type: "string".into(),
                    apply_stage: "run".into(),
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "-k".into(),
                    label: "用例关键字筛选".into(),
                    field_type: "string".into(),
                    apply_stage: "run".into(),
                    description: "按用例名称关键字过滤".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        fw = store.create_framework(fw).await.unwrap();

        let proj = store
            .create_project(domain::Project {
                id: "proj-1".into(),
                name: "Demo Suite".into(),
                repository: "https://git.local/demo.git".into(),
                framework_name: fw.name.clone(),
                machine_codes: vec!["win10-clone-1".into()],
                ..Default::default()
            })
            .await
            .unwrap();

        let cluster = store
            .create_hci_cluster(domain::HCICluster {
                id: "cluster-1".into(),
                name: "SCP-A".into(),
                provider_type: "mock".into(),
                enabled: true,
                ..Default::default()
            })
            .await
            .unwrap();

        let tpl = store
            .create_hci_vm_template(domain::HCIVmTemplate {
                id: "tpl-win10".into(),
                cluster_id: cluster.id.clone(),
                name: "Win10-Base-Tpl".into(),
                os_type: "win10".into(),
                source_vm_id: "vm-src-1".into(),
                source_vm_name: "win10-tpl-vm".into(),
                project_ids: vec![proj.id.clone()],
                enabled: true,
                auto_scale_enabled: true,
                clone_type: "link".into(),
                reclaim_mode: "delete_after_idle".into(),
                ..Default::default()
            })
            .await
            .unwrap();

        store
            .upsert_machine(domain::Machine {
                machine_code: "win10-src".into(),
                name: "Win10 源模板机".into(),
                os_type: "win10".into(),
                agent_status: "offline".into(),
                execution_status: "idle".into(),
                hci_cluster_id: cluster.id.clone(),
                hci_vm_id: "vm-src-1".into(),
                hci_power_state: "stopped".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        store
            .upsert_machine(domain::Machine {
                machine_code: "win10-clone-1".into(),
                name: "Win10 克隆机 01".into(),
                os_type: "win10".into(),
                agent_status: "online".into(),
                execution_status: "idle".into(),
                hci_cluster_id: cluster.id.clone(),
                hci_vm_id: "vm-clone-1".into(),
                hci_template_id: tpl.id.clone(),
                hci_is_cloned: true,
                hci_power_state: "running".into(),
                ..Default::default()
            })
            .await
            .unwrap();

        let task = store
            .create_task(domain::Task {
                id: "task-1".into(),
                name: "回归任务".into(),
                project_id: proj.id.clone(),
                framework_name: fw.name.clone(),
                status: "completed".into(),
                result: "failed".into(),
                target_os_types: vec!["win10".into()],
                branch: "main".into(),
                params: BTreeMap::from([("-e".into(), json!("qa"))]),
                extra_cli_args: "--reruns 2".into(),
                setup_shell: "powershell".into(),
                setup_script: "if (!(Test-Path .venv)) { uv venv .venv }\n.\\.venv\\Scripts\\Activate.ps1\nuv pip install -r requirements.txt".into(),
                setup_env: BTreeMap::from([
                    ("VENV_DIR".into(), ".venv".into()),
                    ("PIP_SECRET_TOKEN".into(), "hidden".into()),
                ]),
                ..Default::default()
            })
            .await
            .unwrap();

        store
            .create_allocation(domain::Allocation {
                id: "alloc-1".into(),
                task_id: task.id.clone(),
                machine_code: "win10-clone-1".into(),
                role: "worker".into(),
                status: "released".into(),
                ..Default::default()
            })
            .await
            .unwrap();

        let deps = Deps {
            frameworks: Some(frameworks),
            bridge: Some(bridge),
            hci: Some(hci),
            ..Default::default()
        };

        let cmd = ExecutionGetCmd(deps.clone());
        let mut p = JsonMap::new();
        p.insert("task_id".into(), json!("task-1"));
        let res = cmd.execute(&CommandContext::default(), &p).await.unwrap();
        let data = res.data.unwrap();

        assert_eq!(data["project"]["workspace_subdir"], "Demo Suite");
        assert_eq!(data["allocations"][0]["machine_code"], "win10-clone-1");
        assert_eq!(data["machine_templates"][0]["id"], "tpl-win10");
        assert_eq!(
            data["machine_templates"][0]["source_machine"]["machine_code"],
            "win10-src"
        );
        assert_eq!(
            data["machine_templates"][0]["cloned_machines"][0]["machine_code"],
            "win10-clone-1"
        );
        assert_eq!(
            data["framework_execution"]["retry_config"]["target_param"],
            "--cases"
        );
        let run_cmd = data["framework_execution"]["resolved_commands"][0]["run_command"]
            .as_str()
            .unwrap();
        assert!(run_cmd.contains("markrunner run"), "run_cmd={run_cmd}");
        assert!(run_cmd.contains("-e"), "run_cmd={run_cmd}");
        assert!(run_cmd.contains("--reruns 2"), "run_cmd={run_cmd}");
        assert_eq!(
            data["framework_execution"]["resolved_commands"][0]["env"]["API_TOKEN"],
            "***"
        );
        assert_eq!(
            data["framework_execution"]["resolved_commands"][0]["env"]["APP_ENV"],
            "staging"
        );
        assert_eq!(
            data["framework_execution"]["effective_cwd_relative"],
            "Demo Suite/tests"
        );
        assert_eq!(
            data["framework_execution"]["resolved_commands"][0]["setup_shell"],
            "powershell"
        );
        assert_eq!(
            data["framework_execution"]["resolved_commands"][0]["setup_env"]["PIP_SECRET_TOKEN"],
            "***"
        );
        assert_eq!(
            data["framework_execution"]["params"]
                .as_array()
                .unwrap()
                .len(),
            2
        );

        // execution_pipeline 即使在默认 include_scripts=false 时也必须完整暴露项目目录、前置建虚拟环境脚本、框架参数与严禁回退规则
        let pipe = &data["execution_pipeline"];
        assert_eq!(pipe["driver_framework"], "markrunner");
        assert_eq!(pipe["repository"], "https://git.local/demo.git");
        assert_eq!(pipe["branch"], "main");
        assert_eq!(pipe["workspace_subdir"], "Demo Suite");
        assert_eq!(pipe["effective_cwd_relative"], "Demo Suite/tests");
        assert_eq!(pipe["setup"]["source"], "task");
        assert_eq!(pipe["setup"]["shell"], "powershell");
        assert!(pipe["setup"]["command"]
            .as_str()
            .unwrap()
            .contains("uv venv .venv"));
        assert_eq!(pipe["setup"]["env"]["VENV_DIR"], ".venv");
        assert_eq!(pipe["setup"]["env"]["PIP_SECRET_TOKEN"], "***");
        assert_eq!(pipe["run"]["framework_params"].as_array().unwrap().len(), 2);
        let rules = pipe["strict_rules"].as_array().unwrap();
        assert!(
            rules
                .iter()
                .any(|r| r.as_str().unwrap_or("").contains("严禁私自改用 `pytest`")),
            "rules={rules:?}"
        );

        let fw_cmd = FrameworkGetCmd(deps);
        let mut fp = JsonMap::new();
        fp.insert("name".into(), json!("markrunner"));
        fp.insert("project_id".into(), json!("proj-1"));
        let fres = fw_cmd
            .execute(&CommandContext::default(), &fp)
            .await
            .unwrap();
        let fdata = fres.data.unwrap();
        assert_eq!(
            fdata["execution_spec"]["commands"]["run"]["windows"],
            "markrunner run {{cli_args}}"
        );
        assert_eq!(fdata["merged_project"]["workspace_subdir"], "Demo Suite");
        assert_eq!(
            fdata["merged_project"]["effective_cwd_relative"],
            "Demo Suite/tests"
        );
    }

    #[test]
    fn terminal_commands_registered_and_404_distinguishes_old_agent_vs_missing_session() {
        let store: Arc<dyn Store> = Arc::new(MemoryStore::new());
        let tokens = Arc::new(TokenService::new(Arc::clone(&store)));
        let bridge = Arc::new(BridgeService::new(Arc::clone(&store), tokens));
        let deps = Deps {
            bridge: Some(bridge),
            ..Default::default()
        };
        let reads = read_commands(&deps);
        let read_ids: HashSet<String> = reads.iter().map(|c| c.meta().id).collect();
        assert!(read_ids.contains("machine.terminal_list"));
        assert!(read_ids.contains("machine.terminal_read"));

        let writes = crate::command::ops_assets::machine_commands(&deps);
        let write_ids: HashSet<String> = writes.iter().map(|c| c.meta().id).collect();
        for id in [
            "machine.terminal_open",
            "machine.terminal_exec",
            "machine.terminal_send",
            "machine.terminal_close",
        ] {
            assert!(write_ids.contains(id), "missing write command {id}");
        }

        // 旧版 pzagent 无路由返回空白 404 -> 升级提示 501
        let err_old =
            map_pzagent_terminal_http_error(reqwest::StatusCode::NOT_FOUND, "", "打开交互终端");
        assert_eq!(err_old.status_code, 501);
        assert!(err_old.message.contains("升级"));

        // 新版 pzagent 返回 JSON 404（session 不存在）-> 保留 404 与原信息
        let err_missing = map_pzagent_terminal_http_error(
            reqwest::StatusCode::NOT_FOUND,
            r#"{"ok":false,"message":"交互终端会话不存在或已过期: sid-1"}"#,
            "交互终端执行命令",
        );
        assert_eq!(err_missing.status_code, 404);
        assert!(err_missing.message.contains("sid-1"));
    }

    #[tokio::test]
    async fn ai_diagnostic_clone_bypasses_template_cap_enforces_resource_wall_and_reaps_ttl() {
        let store: Arc<dyn Store> = Arc::new(MemoryStore::new());
        let hci = Arc::new(HCIService::new(
            Arc::clone(&store),
            "test-secret",
            None,
            Duration::from_secs(60),
        ));

        // 构造一个使用 mock provider 的集群，设置 32 vCPU / 65536 MB 可用容量、模板上限 max_cloned_vms = 1
        let mut cluster = domain::HCICluster {
            id: "cluster-diag".into(),
            name: "Diag-Cluster".into(),
            provider_type: "mock".into(),
            enabled: true,
            min_free_vcpu_reserve: 4,
            min_free_memory_mb_reserve: 4096,
            max_cpu_usage_percent: 85.0,
            last_capacity_snapshot: Some(domain::HCICapacitySnapshot {
                total_vcpu: 32,
                allocated_vcpu: 8,
                available_vcpu: 24,
                total_memory_mb: 65536,
                allocated_memory_mb: 16384,
                allocatable_memory_mb: 65536,
                available_memory_mb: 49152,
                cpu_usage_percent: Some(40.0),
                memory_usage_percent: Some(30.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        cluster = store.create_hci_cluster(cluster).await.unwrap();

        let tpl = store
            .create_hci_vm_template(domain::HCIVmTemplate {
                id: "tpl-diag-win".into(),
                cluster_id: cluster.id.clone(),
                name: "Win10 排障模板".into(),
                os_type: "windows".into(),
                source_vm_id: "vm-src-1".into(),
                default_vcpu: 4,
                default_memory_mb: 8192,
                max_cloned_vms: 1,
                max_concurrent_cloning: 1,
                enabled: true,
                ..Default::default()
            })
            .await
            .unwrap();

        // 已存在 1 台普通克隆机 -> 模板 max_cloned_vms=1 已满
        store
            .upsert_machine(domain::Machine {
                machine_code: "existing-clone-1".into(),
                hci_cluster_id: cluster.id.clone(),
                hci_vm_id: "vm-existing-1".into(),
                hci_template_id: tpl.id.clone(),
                hci_is_cloned: true,
                hci_power_state: domain::HCI_POWER_RUNNING.into(),
                hci_vcpu: 4,
                hci_memory_mb: 8192,
                agent_status: "online".into(),
                execution_status: "idle".into(),
                ..Default::default()
            })
            .await
            .unwrap();

        // 1) 普通手工克隆应被模板上限拦截
        let manual_err = hci
            .manual_clone_from_template(
                &cluster.id,
                &tpl.id,
                crate::hci::ManualCloneInput {
                    count: 1,
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        assert!(
            manual_err.to_string().contains("超出模板最大克隆数上限"),
            "manual_err={manual_err}"
        );

        // 2) AI 排障克隆绕过模板 max_cloned_vms=1 上限，在资源墙余量充足时放行并绑定发起会话
        let op = hci
            .request_ai_diagnostic_clone(
                &tpl.id,
                crate::hci::AiDiagnosticCloneInput {
                    task_id: "task-99".into(),
                    ttl_minutes: Some(30),
                    user_id: "u1".into(),
                    session_id: "sess-A".into(),
                    reason: "AI 复现失败用例".into(),
                    project_ids: None,
                },
            )
            .await
            .expect("AI diagnostic clone should bypass template max_cloned_vms");
        assert_eq!(
            op.trigger_source,
            crate::hci::HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
        );
        assert_eq!(op.requested_by_session_id, "sess-A");
        assert_eq!(op.idle_ttl_minutes, 30);
        assert!(op.auto_destroy_at.is_some());
        assert_eq!(op.target_power_policy, domain::HCI_POLICY_MANUAL);

        // 3) 调紧集群资源墙（max_vcpu_budget = 8，而已占 4 + 在途 4 = 8，剩余 0）-> AI 克隆必须被资源墙拦截
        let mut tight = store.get_hci_cluster(&cluster.id).await.unwrap();
        tight.max_vcpu_budget = Some(8);
        store.update_hci_cluster(tight).await.unwrap();
        let wall_err = hci
            .request_ai_diagnostic_clone(
                &tpl.id,
                crate::hci::AiDiagnosticCloneInput {
                    ttl_minutes: Some(30),
                    session_id: "sess-B".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        assert!(
            wall_err.to_string().contains("超融合资源墙拦截"),
            "wall_err={wall_err}"
        );

        // 4) 认领 AI 排障克隆机自动进维护模式并由 sess-A 占用；占用期间不启动销毁倒计时（hci_auto_destroy_at=None）
        let mut pending_op = store.get_hci_clone_operation(&op.id).await.unwrap();
        pending_op.status = "waiting_claim".into();
        pending_op.new_vm_id = "vm-ai-diag-1".into();
        pending_op.new_mac_addresses = vec!["AA:BB:CC:DD:EE:01".into()];
        store.update_hci_clone_operation(pending_op).await.unwrap();

        store
            .upsert_machine(domain::Machine {
                machine_code: "ai-cloned-m1".into(),
                mac_address: "AA:BB:CC:DD:EE:01".into(),
                mac_addresses: vec!["AA:BB:CC:DD:EE:01".into()],
                agent_status: "online".into(),
                execution_status: "idle".into(),
                ..Default::default()
            })
            .await
            .unwrap();

        let claimed = hci
            .clone_service()
            .claim_cloned_machine("ai-cloned-m1")
            .await
            .unwrap();
        assert!(claimed);
        let claimed_m = store.get_machine("ai-cloned-m1").await.unwrap();
        assert!(claimed_m.hci_is_cloned);
        assert_eq!(
            claimed_m.hci_clone_purpose,
            crate::hci::HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
        );
        assert_eq!(claimed_m.execution_status, "maintenance");
        assert_eq!(claimed_m.ai_diag_session_id, "sess-A");
        assert_eq!(claimed_m.ai_diag_idle_ttl_minutes, 30);
        assert!(
            claimed_m.hci_auto_destroy_at.is_none(),
            "while occupied by sess-A, destroy countdown must not start yet"
        );

        // 5) 占用期间：sess-B 尝试占用被拒；即使手动设了一个过去时间，只要还在被占用(<8h)就不会误销毁
        let tokens = Arc::new(TokenService::new(Arc::clone(&store)));
        let bridge = Arc::new(BridgeService::new(Arc::clone(&store), tokens));
        let conflict = bridge
            .acquire_ai_diagnostic_lease("ai-cloned-m1", "sess-B", 30)
            .await
            .unwrap_err();
        assert!(conflict.to_string().contains("sess-A"), "err={conflict}");
        let reaped_while_occupied = hci
            .clone_service()
            .reap_expired_ai_diagnostic_clones()
            .await;
        assert_eq!(reaped_while_occupied, 0);

        // 6) sess-A 释放占用：不立即销毁克隆机，仅释放占用并从此刻起开始 30 分钟销毁倒计时
        let released = bridge
            .release_ai_diagnostic_lease("ai-cloned-m1", "sess-A", None)
            .await
            .unwrap();
        assert!(released.ai_diag_session_id.is_empty());
        assert_eq!(released.execution_status, "maintenance");
        assert!(released.ai_diag_released_at.is_some());
        assert!(released.hci_auto_destroy_at.is_some());
        let reaped_before = hci
            .clone_service()
            .reap_expired_ai_diagnostic_clones()
            .await;
        assert_eq!(reaped_before, 0);

        // 7) 在回收倒计时到期前，另一个 AI 会话 sess-B 温热复用该克隆机 -> 重新占用并取消销毁倒计时
        let reused = bridge
            .acquire_ai_diagnostic_lease("ai-cloned-m1", "sess-B", 20)
            .await
            .unwrap();
        assert_eq!(reused.ai_diag_session_id, "sess-B");
        assert!(reused.hci_auto_destroy_at.is_none());
        assert_eq!(reused.ai_diag_idle_ttl_minutes, 20);
        assert_eq!(
            hci.clone_service()
                .reap_expired_ai_diagnostic_clones()
                .await,
            0
        );

        // 8) sess-B 释放占用后若无人接手且倒计时到期 -> 看门狗自动销毁该克隆机
        let released_b = bridge
            .release_ai_diagnostic_lease("ai-cloned-m1", "sess-B", None)
            .await
            .unwrap();
        assert!(released_b.ai_diag_session_id.is_empty());
        assert!(released_b.hci_auto_destroy_at.is_some());

        let mut expired_m = store.get_machine("ai-cloned-m1").await.unwrap();
        expired_m.hci_auto_destroy_at = Some(chrono::Utc::now() - chrono::Duration::minutes(5));
        store.upsert_machine(expired_m).await.unwrap();

        let reaped_after = hci
            .clone_service()
            .reap_expired_ai_diagnostic_clones()
            .await;
        assert_eq!(reaped_after, 1);
        assert!(store.get_machine("ai-cloned-m1").await.is_err());
        // 原普通克隆机不受影响
        assert!(store.get_machine("existing-clone-1").await.is_ok());

        // 9) 常驻非克隆机释放占用后恢复为 idle 且永不设置自动销毁时间
        store
            .upsert_machine(domain::Machine {
                machine_code: "perm-m1".into(),
                hci_is_cloned: false,
                agent_status: "online".into(),
                execution_status: "idle".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let perm_acq = bridge
            .acquire_ai_diagnostic_lease("perm-m1", "sess-C", 30)
            .await
            .unwrap();
        assert_eq!(perm_acq.execution_status, "maintenance");
        assert_eq!(perm_acq.ai_diag_session_id, "sess-C");
        let perm_rel = bridge
            .release_ai_diagnostic_lease("perm-m1", "sess-C", None)
            .await
            .unwrap();
        assert!(perm_rel.ai_diag_session_id.is_empty());
        assert_eq!(perm_rel.execution_status, "idle");
        assert!(perm_rel.hci_auto_destroy_at.is_none());
    }

    #[tokio::test]
    async fn diagnostic_acquire_boots_stopped_existing_machine_instead_of_cloning_and_preserves_maintenance_on_register(
    ) {
        let store: Arc<dyn Store> = Arc::new(MemoryStore::new());
        let tokens = Arc::new(crate::service::TokenService::new(Arc::clone(&store)));
        let bridge = Arc::new(crate::service::BridgeService::new(
            Arc::clone(&store),
            Arc::clone(&tokens),
        ));
        let hci = Arc::new(HCIService::new(
            Arc::clone(&store),
            "test-secret",
            None,
            Duration::from_secs(60),
        ));

        let mock_url = "mock://cluster-boot-diag-test";
        crate::hci::set_mock_vm(
            mock_url,
            crate::hci::VMInfo {
                vm_id: "vm-worker-001".into(),
                name: "win10-worker-001".into(),
                power_state: domain::HCI_POWER_STOPPED.into(),
                vcpu: 4,
                memory_mb: 8192,
                os_family: "Win10".into(),
                ..Default::default()
            },
        );
        crate::hci::set_mock_vm(
            mock_url,
            crate::hci::VMInfo {
                vm_id: "vm-src-tpl".into(),
                name: "win10-template-src".into(),
                power_state: domain::HCI_POWER_STOPPED.into(),
                vcpu: 4,
                memory_mb: 8192,
                os_family: "Win10".into(),
                ..Default::default()
            },
        );

        let cluster = store
            .create_hci_cluster(domain::HCICluster {
                id: "cluster-boot".into(),
                name: "Boot-Cluster".into(),
                provider_type: "mock".into(),
                base_url: mock_url.into(),
                enabled: true,
                last_capacity_snapshot: Some(domain::HCICapacitySnapshot {
                    total_vcpu: 32,
                    allocated_vcpu: 4,
                    available_vcpu: 28,
                    total_memory_mb: 65536,
                    allocated_memory_mb: 8192,
                    allocatable_memory_mb: 65536,
                    available_memory_mb: 57344,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .await
            .unwrap();

        let tpl = store
            .create_hci_vm_template(domain::HCIVmTemplate {
                id: "tpl-boot-win".into(),
                cluster_id: cluster.id.clone(),
                name: "Win10 模板".into(),
                os_type: "windows".into(),
                source_vm_id: "vm-src-tpl".into(),
                default_vcpu: 4,
                default_memory_mb: 8192,
                max_cloned_vms: 5,
                max_concurrent_cloning: 2,
                enabled: true,
                ..Default::default()
            })
            .await
            .unwrap();

        // 原任务测试机目前处于关机休眠态（未销毁，hci_power_state = stopped）
        store
            .upsert_machine(domain::Machine {
                machine_code: "stopped-m1".into(),
                name: "win10-worker-001".into(),
                os_type: "windows".into(),
                hci_cluster_id: cluster.id.clone(),
                hci_vm_id: "vm-worker-001".into(),
                hci_vm_name: "win10-worker-001".into(),
                hci_template_id: tpl.id.clone(),
                hci_is_cloned: true,
                hci_power_state: domain::HCI_POWER_STOPPED.into(),
                agent_status: "offline".into(),
                execution_status: "unknown".into(),
                ..Default::default()
            })
            .await
            .unwrap();

        store
            .create_task(domain::Task {
                id: "task-stopped-1".into(),
                name: "失败任务".into(),
                status: "completed".into(),
                result: "failed".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        store
            .create_allocation(domain::Allocation {
                id: "alloc-stopped-1".into(),
                task_id: "task-stopped-1".into(),
                machine_code: "stopped-m1".into(),
                role: "worker".into(),
                status: "released".into(),
                ..Default::default()
            })
            .await
            .unwrap();

        let deps = Deps {
            bridge: Some(Arc::clone(&bridge)),
            hci: Some(Arc::clone(&hci)),
            ..Default::default()
        };

        // 1) execution.get 应明确暴露原机未销毁且可开机唤醒（exists_in_pool=true, can_power_on=true）
        let exec_get = ExecutionGetCmd(deps.clone());
        let mut gp = JsonMap::new();
        gp.insert("task_id".into(), json!("task-stopped-1"));
        let gres = exec_get
            .execute(&CommandContext::default(), &gp)
            .await
            .unwrap();
        let gdata = gres.data.unwrap();
        let alloc0 = &gdata["allocations"][0];
        assert_eq!(alloc0["machine_code"], "stopped-m1");
        assert_eq!(alloc0["exists_in_pool"], true);
        assert_eq!(alloc0["can_power_on"], true);
        assert_eq!(alloc0["hci_power_state"], "stopped");
        assert!(gdata["diagnostic_machine_hint"]
            .as_str()
            .unwrap_or("")
            .contains("stopped-m1"));

        // 2) 调用 machine.diagnostic_acquire(wait_ready_seconds=0)：应直接唤醒关机原机（booting_in_progress），绝不克隆新机
        let acq_cmd = crate::command::ops_assets::machine_commands(&deps)
            .into_iter()
            .find(|c| c.meta().id == "machine.diagnostic_acquire")
            .unwrap();
        let mut ap = JsonMap::new();
        ap.insert("task_id".into(), json!("task-stopped-1"));
        ap.insert("session_id".into(), json!("sess-boot"));
        ap.insert("wait_ready_seconds".into(), json!(0));
        let ares = acq_cmd
            .execute(&CommandContext::default(), &ap)
            .await
            .unwrap();
        let adata = ares.data.unwrap();
        assert_eq!(adata["action"], "booting_in_progress");
        assert_eq!(adata["machine_code"], "stopped-m1");
        let power_op_id = adata["power_operation_id"]
            .as_str()
            .unwrap_or("")
            .to_string();
        assert!(!power_op_id.is_empty());

        // 确认没有触发任何克隆单
        let clone_ops = hci
            .list_clone_operations_by_task("task-stopped-1")
            .await
            .unwrap();
        assert!(clone_ops.is_empty(), "关机但未销毁的机器不应触发克隆");

        // 3) 模拟该机唤醒后 PZAgent 以 idle 注册上线：必须自动保持 maintenance 与 AI 排障占用，不被常规调度抢走
        let registered = bridge
            .register_machine(domain::Machine {
                machine_code: "stopped-m1".into(),
                hostname: "win10-worker-001".into(),
                advertise_host: "127.0.0.1".into(),
                api_port: 19999,
                agent_instance_id: "inst-booted-1".into(),
                execution_status: "idle".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(registered.agent_status, "online");
        assert_eq!(registered.execution_status, "maintenance");
        assert_eq!(registered.ai_diag_session_id, "sess-boot");

        // 4) machine.diagnostic_status 返回 ready_for_diagnostics=true 及电源操作详情
        let status_cmd = MachineDiagnosticStatusCmd(deps);
        let mut sp = JsonMap::new();
        sp.insert("machine_code".into(), json!("stopped-m1"));
        sp.insert("power_operation_id".into(), json!(power_op_id));
        let sres = status_cmd
            .execute(&CommandContext::default(), &sp)
            .await
            .unwrap();
        let sdata = sres.data.unwrap();
        let sm = &sdata["machine"];
        assert_eq!(sm["ready_for_diagnostics"], true);
        assert_eq!(sm["execution_status"], "maintenance");
        assert_eq!(sm["ai_diag_session_id"], "sess-boot");
        assert_eq!(sdata["power_operation"]["id"], power_op_id);
    }

    #[tokio::test]
    async fn task_records_git_commit_on_create_and_lifecycle_and_exposes_it_to_execution_pipeline()
    {
        let store: Arc<dyn Store> = Arc::new(MemoryStore::new());
        let tokens = Arc::new(crate::service::TokenService::new(Arc::clone(&store)));
        let bridge = Arc::new(crate::service::BridgeService::new(
            Arc::clone(&store),
            Arc::clone(&tokens),
        ));
        let fw_svc = Arc::new(crate::service::FrameworkService::new(Arc::clone(&store)));
        fw_svc.ensure_default_frameworks().await.unwrap();

        // 1) 创建本地临时 Git 仓库，验证 create_task 自动解析锁定分支 Commit
        let tmp_dir = tempfile::tempdir().unwrap();
        let repo_dir = tmp_dir.path().join("demo-repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let git_ok = |args: &[&str]| {
            let st = std::process::Command::new("git")
                .args(args)
                .current_dir(&repo_dir)
                .status()
                .expect("git installed");
            assert!(st.success(), "git {args:?} failed");
        };
        git_ok(&["init", "-b", "main"]);
        git_ok(&["config", "user.email", "qa@example.com"]);
        git_ok(&["config", "user.name", "QA"]);
        std::fs::write(repo_dir.join("test_a.py"), "def test_ok(): pass\n").unwrap();
        git_ok(&["add", "test_a.py"]);
        git_ok(&["commit", "-m", "init commit"]);
        let expected_sha = String::from_utf8(
            std::process::Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(&repo_dir)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_string();

        let proj = store
            .create_project(domain::Project {
                id: "proj-git-commit".into(),
                name: "DemoCommitProj".into(),
                repository: repo_dir.to_string_lossy().into_owned(),
                framework_name: "pytest".into(),
                ..Default::default()
            })
            .await
            .unwrap();

        let created = bridge
            .create_task(crate::service::CreateTaskInput {
                name: "记录 Commit 测试任务".into(),
                project_id: proj.id.clone(),
                branch: "main".into(),
                parallelism: 1,
                timeout_seconds: 600,
                priority: 1,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(created.git_commit, expected_sha);

        // 2) execution.get 必须返回 task.git_commit、execution_pipeline.git_commit 及 Commit 对齐红线
        let deps = Deps {
            bridge: Some(Arc::clone(&bridge)),
            frameworks: Some(Arc::clone(&fw_svc)),
            ..Default::default()
        };
        let exec_get = ExecutionGetCmd(deps);
        let mut gp = JsonMap::new();
        gp.insert("task_id".into(), json!(created.id));
        let gres = exec_get
            .execute(&CommandContext::default(), &gp)
            .await
            .unwrap();
        let gdata = gres.data.unwrap();
        assert_eq!(gdata["git_commit"], expected_sha);
        assert_eq!(gdata["execution_pipeline"]["git_commit"], expected_sha);
        let rules = gdata["execution_pipeline"]["strict_rules"]
            .as_array()
            .unwrap();
        assert!(
            rules
                .iter()
                .any(|r| r.as_str().unwrap_or("").contains(&expected_sha)),
            "strict_rules 应显式包含任务锁定的 git_commit: {rules:?}"
        );

        // 3) 派发载荷应透传 git_commit（顶层与 spec.project）
        let fw = store.get_framework("pytest").await.unwrap();
        let cmds = crate::service::resolve_execution_commands_with_extra(
            &fw,
            &proj,
            "standalone",
            "linux",
            &created.params,
            &created.retry_targets,
            &created.branch,
            &created.extra_cli_args,
        )
        .unwrap();
        let payload = crate::service::build_bridge_execution_payload(
            &created,
            &proj,
            "alloc-1",
            "standalone",
            "standalone",
            "oneshot",
            &cmds,
            "",
            "http://127.0.0.1:18090/api/v1/open",
            "tok",
        );
        assert_eq!(payload["git_commit"], expected_sha);
        assert_eq!(payload["spec"]["project"]["git_commit"], expected_sha);

        // 4) 若任务创建时尚未解析出 git_commit（例如无仓库或服务端不可达），PZAgent 回报后应原子回填且不被后续覆盖
        let empty_proj = store
            .create_project(domain::Project {
                id: "proj-no-repo".into(),
                name: "NoRepoProj".into(),
                framework_name: "pytest".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let t2 = bridge
            .create_task(crate::service::CreateTaskInput {
                name: "Agent 回填 Commit 任务".into(),
                project_id: empty_proj.id,
                parallelism: 1,
                timeout_seconds: 600,
                priority: 1,
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(t2.git_commit.is_empty());

        let reported_sha = "1234567890abcdef1234567890abcdef12345678";
        bridge
            .handle_execution_lifecycle(crate::service::LifecycleInput {
                execution_id: "exec-missing".into(),
                task_id: t2.id.clone(),
                machine_code: "m1".into(),
                phase: "preparing".into(),
                stage: "git".into(),
                git_commit: reported_sha.to_ascii_uppercase(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            store.get_task(&t2.id).await.unwrap().git_commit,
            reported_sha
        );

        // 后续二次回报不同 commit 不得覆盖已锁定的 commit
        bridge
            .handle_execution_lifecycle(crate::service::LifecycleInput {
                execution_id: "exec-missing".into(),
                task_id: t2.id.clone(),
                machine_code: "m2".into(),
                phase: "preparing".into(),
                stage: "git".into(),
                git_commit: "ffffffffffffffffffffffffffffffffffffffff".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            store.get_task(&t2.id).await.unwrap().git_commit,
            reported_sha
        );
    }
}
