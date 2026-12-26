use async_trait::async_trait;
use chrono::Local;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use crate::command::{
    f_area, f_choice, f_num, f_readonly, f_switch, f_text, get_path, int_val, map_service_error,
    nil_if_empty, opt, or_str, pick_choice_widget, raw_str_val, require_fields, str_slice_val,
    str_val, value_to_string, CmdResult, Command, CommandContext, CommandError, CommandResult,
    Deps, FieldRules, FormField, JsonMap, Meta, OptionItem, Permission, SummaryItem, TargetInfo,
    MODE_WRITE, WIDGET_INPUT, WIDGET_MULTISELECT, WIDGET_NUMBER, WIDGET_RADIO, WIDGET_SELECT,
    WIDGET_SWITCH,
};
use crate::domain;
use crate::service::{match_cron5, CreateTaskInput};

pub(crate) fn shell_mode_options() -> Vec<OptionItem> {
    vec![
        opt("auto", "自动（按机器系统）"),
        opt("cmd", "CMD (Windows)"),
        opt("powershell", "PowerShell"),
        opt("bash", "Bash (Linux)"),
        opt("sh", "sh (POSIX)"),
    ]
}

fn schedule_type_options() -> Vec<OptionItem> {
    vec![
        opt("none", "手动触发"),
        opt("interval", "固定间隔（分钟）"),
        opt("cron", "Cron 表达式（5 段）"),
    ]
}

fn failure_status_options() -> Vec<OptionItem> {
    vec![
        opt("pending", "待处理"),
        opt("in_progress", "排查中"),
        opt("resolved", "已解决"),
        opt("ignored", "已忽略"),
    ]
}

fn failure_cat_options() -> Vec<OptionItem> {
    vec![
        opt("product_bug", "产品缺陷"),
        opt("test_script", "脚本问题"),
        opt("environment", "测试环境"),
        opt("flaky", "偶发不稳定"),
        opt("infra", "平台/基础设施"),
        opt("other", "其他"),
    ]
}

// --- 新建任务 & 任务模板共享的运行配置字段 ---

async fn build_run_config_fields(
    deps: &Deps,
    values: &JsonMap,
    defaults: &JsonMap,
) -> CmdResult<(
    Vec<FormField>,
    Option<domain::Project>,
    Option<domain::Framework>,
    Vec<String>,
)> {
    let bridge = deps
        .bridge
        .as_ref()
        .ok_or_else(|| CommandError::new(500, "未初始化执行桥接服务"))?;

    let preset = |k: &str, fb: Value| -> Option<Value> {
        Some(get_path(defaults, k).cloned().unwrap_or(fb))
    };

    let projects = bridge
        .list_projects()
        .await
        .map_err(|e| CommandError::new(500, format!("查询项目列表失败: {e}")))?;

    let mut proj_opts = Vec::with_capacity(projects.len());
    let mut selected_proj: Option<domain::Project> = None;
    let picked_pid = {
        let a = str_val(values, "project_id");
        if a.is_empty() {
            str_val(defaults, "project_id")
        } else {
            a
        }
    };
    for p in projects {
        proj_opts.push(opt(p.id.clone(), &p.name));
        if p.id == picked_pid
            || (!picked_pid.is_empty() && p.name.eq_ignore_ascii_case(&picked_pid))
        {
            selected_proj = Some(p);
        }
    }

    let mut selected_fw: Option<domain::Framework> = None;
    if let (Some(ref proj), Some(ref fws)) = (&selected_proj, &deps.frameworks) {
        if let Ok(fw) = fws.get(&proj.framework_name).await {
            selected_fw = Some(fw);
        }
    }

    let machines = bridge.list_machines().await.unwrap_or_default();
    let eligible = filter_eligible_machines(&machines, selected_proj.as_ref());
    let mut picked_os = str_slice_val(values, "target_os_types");
    if picked_os.is_empty() {
        picked_os = str_slice_val(defaults, "target_os_types");
    }
    let os_opts = collect_os_options(&eligible, &str_slice_val(defaults, "target_os_types"));
    let machine_opts = collect_machine_options(
        &eligible,
        &picked_os,
        &str_val(defaults, "preferred_machine_code"),
    );

    let can_dist = selected_proj.as_ref().is_none_or(|p| {
        p.support_distributed
            && selected_fw
                .as_ref()
                .is_none_or(|fw| fw.capabilities.supports_distributed())
    });
    let (p_max, p_desc) = if can_dist {
        (
            200.0,
            "1 表示单机执行；>1 表示平台原生用例队列分布式并发执行",
        )
    } else {
        (
            1.0,
            "该项目或所绑定框架未开启分布式能力，固定以并行数 1 执行",
        )
    };
    let mut def_par = int_val(defaults, "parallelism", 1);
    if !can_dist || def_par < 1 {
        def_par = 1;
    }

    let mut notices = Vec::new();
    if let Some(ref proj) = selected_proj {
        if let Some(ref fw) = selected_fw {
            if !fw.is_active {
                notices.push(format!(
                    "项目绑定的框架 {} 当前处于停用状态",
                    fw.display_name
                ));
            }
        }
        if eligible.is_empty() && proj.machine_codes.is_empty() {
            notices.push("该项目尚未关联测试机，任务将保持排队直到关联可用测试机".to_string());
        }
    }

    let with_deps = |mut f: FormField, d: &[&str]| -> FormField {
        f.depends_on = d.iter().map(|s| (*s).to_string()).collect();
        f
    };

    let mut branch_opts: Vec<OptionItem> = Vec::new();
    let mut default_branch_opt: Option<String> = None;
    let mut branch_notice: Option<String> = None;
    if let Some(ref proj) = selected_proj {
        if !proj.repository.trim().is_empty() {
            match crate::service::query_project_branches(proj, deps.credentials.as_deref(), false)
                .await
            {
                Ok(res) if !res.branches.is_empty() => {
                    default_branch_opt = res.default_branch;
                    branch_opts = res
                        .branches
                        .into_iter()
                        .map(|b| opt(b.clone(), &b))
                        .collect();
                    let saved = str_val(defaults, "branch");
                    if !saved.is_empty() && !branch_opts.iter().any(|o| o.value == json!(saved)) {
                        branch_opts.push(opt(saved.clone(), &saved));
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    branch_notice = Some(err.to_string());
                }
            }
        }
    }

    let branch_field = if !branch_opts.is_empty() {
        let def_val = get_path(defaults, "branch")
            .cloned()
            .filter(|v| !v.as_str().unwrap_or_default().trim().is_empty())
            .or_else(|| default_branch_opt.map(|b| json!(b)));
        with_deps(
            f_choice(
                "branch",
                "代码分支",
                WIDGET_SELECT,
                "运行环境",
                false,
                def_val,
                branch_opts,
                "从项目配置的 Git 仓库实时获取的可选分支",
            ),
            &["project_id"],
        )
    } else {
        let desc = branch_notice
            .map(|e| format!("暂未获取到远端分支（{e}），可手动填写或留空使用默认分支"))
            .unwrap_or_else(|| "留空使用仓库默认分支".to_string());
        with_deps(
            f_text(
                "branch",
                "代码分支",
                "运行环境",
                false,
                get_path(defaults, "branch").cloned(),
                255,
                &desc,
            ),
            &["project_id"],
        )
    };

    let mut fields = vec![
        f_choice(
            "project_id",
            "项目",
            WIDGET_SELECT,
            "基础信息",
            true,
            get_path(defaults, "project_id").cloned(),
            proj_opts,
            "选择项目后自动沿用该项目绑定的测试框架与动态参数",
        ),
        with_deps(
            f_choice(
                "target_os_types",
                "目标系统",
                WIDGET_MULTISELECT,
                "运行环境",
                false,
                get_path(defaults, "target_os_types").cloned(),
                os_opts,
                "可选，限制仅在所选操作系统的机器上调度执行",
            ),
            &["project_id"],
        ),
        with_deps(
            f_num(
                "parallelism",
                "并行数",
                "运行环境",
                true,
                Some(json!(def_par)),
                true,
                Some(1.0),
                Some(p_max),
                p_desc,
            ),
            &["project_id"],
        ),
        with_deps(
            f_choice(
                "preferred_machine_code",
                "指定执行机（可选）",
                WIDGET_SELECT,
                "运行环境",
                false,
                get_path(defaults, "preferred_machine_code").cloned(),
                machine_opts,
                "留空则从匹配的空闲机器中自动调度",
            ),
            &["project_id", "target_os_types"],
        ),
        branch_field,
        f_num(
            "timeout_seconds",
            "超时秒数（0 为不限）",
            "运行环境",
            false,
            preset("timeout_seconds", json!(3600)),
            true,
            Some(0.0),
            Some(604800.0),
            "",
        ),
        f_num(
            "priority",
            "优先级",
            "运行环境",
            false,
            preset("priority", json!(1)),
            true,
            Some(1.0),
            Some(10.0),
            "",
        ),
        f_choice(
            "template_pre_clone_shell",
            "模板机执行 Shell",
            WIDGET_SELECT,
            "任务钩子",
            false,
            preset("template_pre_clone_shell", json!("auto")),
            shell_mode_options(),
            "模板机克隆前执行脚本使用的命令行模式",
        ),
        f_area(
            "template_pre_clone_script",
            "模板机执行",
            "任务钩子",
            false,
            get_path(defaults, "template_pre_clone_script").cloned(),
            10000,
            "仅在任务需要从超融合模板克隆机器时生效：克隆前先拉起模板机执行完成并关机再克隆（同任务仅生效一次）",
        ),
        f_choice(
            "setup_shell",
            "前置脚本 Shell",
            WIDGET_SELECT,
            "任务钩子",
            false,
            preset("setup_shell", json!("auto")),
            shell_mode_options(),
            "任务级前置准备脚本使用的命令行模式",
        ),
        f_area(
            "setup_script",
            "任务前执行脚本",
            "任务钩子",
            false,
            get_path(defaults, "setup_script").cloned(),
            10000,
            "平台级前置准备脚本（支持多行），在工作目录内由 PZAgent 执行",
        ),
    ];

    if let Some(ref fw) = selected_fw {
        if !fw.params.is_empty() {
            fields.extend(framework_param_form_fields(&fw.params, defaults));
        }
    }

    fields.extend([
        f_text(
            "extra_cli_args",
            "附加 CLI 参数",
            "框架参数",
            false,
            get_path(defaults, "extra_cli_args").cloned(),
            2000,
            "透传追加到框架命令末尾的原始命令行参数",
        ),
        f_choice(
            "teardown_shell",
            "后置脚本 Shell",
            WIDGET_SELECT,
            "任务钩子",
            false,
            preset("teardown_shell", json!("auto")),
            shell_mode_options(),
            "任务级后置清理脚本使用的命令行模式",
        ),
        f_area(
            "teardown_script",
            "任务后执行脚本",
            "任务钩子",
            false,
            get_path(defaults, "teardown_script").cloned(),
            10000,
            "任务进入终态后无论成功/失败/取消均执行一次的清理脚本",
        ),
    ]);

    Ok((fields, selected_proj, selected_fw, notices))
}

fn framework_param_form_fields(params: &[domain::ParamSpec], defaults: &JsonMap) -> Vec<FormField> {
    let mut sorted = params.to_vec();
    sorted.sort_by(|a, b| {
        a.sort_order
            .cmp(&b.sort_order)
            .then_with(|| a.key.cmp(&b.key))
    });

    let mut out = Vec::with_capacity(sorted.len());
    for p in sorted {
        let key = format!("params.{}", p.key);
        let def = get_path(defaults, &key)
            .cloned()
            .or_else(|| p.default_value.clone());
        let opts: Vec<OptionItem> = p
            .options
            .iter()
            .map(|ro| {
                if let Some(m) = ro.as_object() {
                    let val = m.get("value").cloned().unwrap_or(Value::Null);
                    let lbl = str_val(m, "label");
                    opt(val, &lbl)
                } else {
                    let lbl = value_to_string(ro);
                    opt(ro.clone(), &lbl)
                }
            })
            .collect();
        let mut f = FormField {
            key,
            label: p.label,
            widget: WIDGET_INPUT.to_string(),
            required: p.required,
            depends_on: vec!["project_id".to_string()],
            default: def,
            description: p.description,
            section: "框架参数".to_string(),
            ..Default::default()
        };
        match p.field_type.as_str() {
            "int" => {
                f.widget = WIDGET_NUMBER.to_string();
                f.rules = FieldRules {
                    integer: true,
                    ..Default::default()
                };
            }
            "float" => {
                f.widget = WIDGET_NUMBER.to_string();
            }
            "boolean" => {
                f.widget = WIDGET_SWITCH.to_string();
                if f.default.is_none() {
                    f.default = Some(Value::Bool(false));
                }
            }
            "select" => {
                f.widget = pick_choice_widget(&opts).to_string();
                f.options = opts;
            }
            "multi_select" => {
                f.widget = WIDGET_MULTISELECT.to_string();
                f.options = opts;
            }
            _ => {
                if !opts.is_empty() {
                    f.widget = WIDGET_SELECT.to_string();
                    f.options = opts;
                }
            }
        }
        out.push(f);
    }
    out
}

fn filter_eligible_machines(
    machines: &[domain::Machine],
    proj: Option<&domain::Project>,
) -> Vec<domain::Machine> {
    let Some(p) = proj else {
        return Vec::new();
    };
    if p.machine_codes.is_empty() {
        return Vec::new();
    }
    machines
        .iter()
        .filter(|m| p.machine_codes.contains(&m.machine_code))
        .cloned()
        .collect()
}

fn collect_os_options(machines: &[domain::Machine], saved: &[String]) -> Vec<OptionItem> {
    let mut seen = HashSet::new();
    let mut opts = Vec::new();
    let mut add = |v: &str, lbl: String| {
        if !v.is_empty() && seen.insert(v.to_string()) {
            opts.push(opt(v, &lbl));
        }
    };
    for m in machines {
        let os = m.os_type.trim();
        add(os, os.to_string());
    }
    for s in saved {
        add(s, format!("{s}（历史配置）"));
    }
    if opts.is_empty() {
        return vec![opt("windows", "windows"), opt("linux", "linux")];
    }
    opts
}

pub(crate) fn collect_machine_options(
    machines: &[domain::Machine],
    target_os: &[String],
    saved_code: &str,
) -> Vec<OptionItem> {
    let os_set: HashSet<String> = target_os
        .iter()
        .map(|o| o.trim().to_ascii_lowercase())
        .collect();
    let mut seen = HashSet::new();
    let mut opts = Vec::with_capacity(machines.len());
    for m in machines {
        if !os_set.is_empty() && !os_set.contains(&m.os_type.trim().to_ascii_lowercase()) {
            continue;
        }
        let h = m.hostname.trim();
        let lbl = if !h.is_empty() && h != m.machine_code {
            format!(
                "{} ({} / {} / {})",
                h, m.machine_code, m.os_type, m.agent_status
            )
        } else {
            format!("{} ({} / {})", m.machine_code, m.os_type, m.agent_status)
        };
        seen.insert(m.machine_code.clone());
        opts.push(opt(m.machine_code.clone(), &lbl));
    }
    if !saved_code.is_empty() && !seen.contains(saved_code) {
        opts.push(opt(saved_code, &format!("{saved_code}（历史配置）")));
    }
    opts
}

async fn run_config_target(deps: &Deps, values: &JsonMap) -> CmdResult<TargetInfo> {
    let (_, proj_opt, fw_opt, notices) =
        build_run_config_fields(deps, values, &JsonMap::new()).await?;
    let Some(proj) = proj_opt else {
        return Ok(TargetInfo {
            notices,
            ..Default::default()
        });
    };
    let fw_name = fw_opt
        .as_ref()
        .map(|fw| or_str(fw.display_name.trim(), &proj.framework_name))
        .unwrap_or(&proj.framework_name);
    Ok(TargetInfo {
        items: vec![
            SummaryItem {
                label: "项目".to_string(),
                value: Value::String(proj.name),
            },
            SummaryItem {
                label: "测试框架".to_string(),
                value: Value::String(format!("{fw_name}（由项目决定）")),
            },
        ],
        refs: JsonMap::new(),
        notices,
    })
}

fn task_target_info(t: &domain::Task) -> TargetInfo {
    let mut refs = JsonMap::new();
    refs.insert("task_id".to_string(), json!(t.id));
    refs.insert(
        "task_path".to_string(),
        json!(format!("/test/execution/{}", t.id)),
    );
    TargetInfo {
        items: vec![
            SummaryItem {
                label: "任务".to_string(),
                value: json!(t.name),
            },
            SummaryItem {
                label: "任务 ID".to_string(),
                value: json!(t.id),
            },
            SummaryItem {
                label: "框架".to_string(),
                value: json!(t.framework_name),
            },
            SummaryItem {
                label: "当前状态".to_string(),
                value: json!(t.status),
            },
        ],
        refs,
        notices: Vec::new(),
    }
}

fn task_result(t: &domain::Task, msg: &str) -> CommandResult {
    let mut summary = JsonMap::new();
    summary.insert("task_id".to_string(), json!(t.id));
    summary.insert(
        "task_path".to_string(),
        json!(format!("/test/execution/{}", t.id)),
    );
    CommandResult {
        data: serde_json::to_value(t).ok(),
        message: msg.to_string(),
        summary,
    }
}

// --- Execution Commands ---

struct ExecCreateCmd(Deps);
#[async_trait]
impl Command for ExecCreateCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "execution.create".into(),
            domain: "execution".into(),
            label: "新建测试任务".into(),
            summary:
                "按项目、目标系统、并行数、代码分支、任务前后脚本和框架动态参数创建并派发测试任务"
                    .into(),
            keywords: [
                "执行",
                "运行",
                "跑",
                "测试",
                "新建任务",
                "创建任务",
                "run",
                "execute",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            mode: MODE_WRITE.into(),
            batchable: true,
            permission: Permission::new("POST", "/api/v1/tasks"),
            form_title: "新建测试任务".into(),
            submit_label: "提交任务".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<Vec<FormField>> {
        let (run_fields, proj, _, _) = build_run_config_fields(&self.0, v, &JsonMap::new()).await?;
        let name_def = proj.map(|p| {
            Value::String(format!(
                "{} - {}",
                p.name,
                Local::now().format("%Y-%m-%d %H:%M")
            ))
        });
        let mut fields = vec![
            f_text("name", "任务名称", "基础信息", true, name_def, 200, ""),
            f_area("description", "任务描述", "基础信息", false, None, 2000, ""),
        ];
        fields.extend(run_fields);
        Ok(fields)
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        run_config_target(&self.0, v).await
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "参数校验未通过",
            &[("name", "请填写任务名称"), ("project_id", "请选择项目")],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let mut val = Value::Object(p.clone());
        let obj = val.as_object_mut().unwrap();
        obj.entry("parallelism").or_insert(json!(1));
        obj.entry("timeout_seconds").or_insert(json!(3600));
        obj.entry("priority").or_insert(json!(1));
        let input: CreateTaskInput = serde_json::from_value(val)
            .map_err(|e| CommandError::new(400, format!("任务参数格式错误: {e}")))?;
        let task = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .create_task(input)
            .await
            .map_err(|e| map_service_error(e, "项目或框架不存在", ""))?;
        Ok(task_result(&task, "测试执行任务创建成功"))
    }
}

struct ExecCancelCmd(Deps);
#[async_trait]
impl Command for ExecCancelCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "execution.cancel".into(),
            domain: "execution".into(),
            label: "取消测试任务".into(),
            summary: "取消尚未结束的测试执行任务并吊销全部 run_token".into(),
            keywords: ["取消", "停止", "终止", "cancel", "stop"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            batchable: true,
            permission: Permission::new("POST", "/api/v1/tasks/{task_id}/cancel"),
            form_title: "取消测试任务".into(),
            submit_label: "确认取消".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![
            f_readonly("task_id", "任务 ID"),
            f_area("reason", "取消原因", "操作说明", false, None, 500, ""),
        ])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定任务 ID", &[("task_id", "请填写任务 ID")])?;
        let t = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_task(&str_val(v, "task_id"))
            .await
            .map_err(|e| map_service_error(e, "任务不存在", ""))?;
        if domain::is_terminal_task_status(&t.status) {
            return Err(CommandError::new(
                400,
                format!("任务当前状态为 {}，已结束无法取消", t.status),
            ));
        }
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let id = str_val(v, "task_id");
        if id.is_empty() {
            return Ok(TargetInfo::default());
        }
        let t = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_task(&id)
            .await
            .map_err(|e| map_service_error(e, "任务不存在", ""))?;
        Ok(task_target_info(&t))
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少任务 ID", &[("task_id", "请填写任务 ID")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let t = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .cancel_task(&str_val(p, "task_id"), &str_val(p, "reason"))
            .await
            .map_err(|e| map_service_error(e, "任务不存在", ""))?;
        Ok(task_result(&t, "任务已取消"))
    }
}

struct ExecRetryCmd(Deps);
#[async_trait]
impl Command for ExecRetryCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "execution.retry".into(),
            domain: "execution".into(),
            label: "重跑任务".into(),
            summary: "支持整任务重跑（full）、仅重跑失败/错误用例（failed）或重跑选中用例（selected）；用例级重跑需框架启用 case_retry 能力。注意：默认 mode=full 会重跑整个任务，除非用户明确要求，排查分析任务时禁止整任务重跑".into(),
            keywords: ["重跑", "重试", "失败重跑", "retry", "rerun"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            batchable: true,
            permission: Permission::new("POST", "/api/v1/tasks/{task_id}/retry"),
            form_title: "重跑任务".into(),
            submit_label: "发起重跑".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<Vec<FormField>> {
        let task_id = str_val(v, "task_id");
        let bridge = self.0.bridge.as_ref().unwrap();
        let can_case_retry = bridge
            .get_task(&task_id)
            .await
            .map(|t| t.framework_snapshot.capabilities.case_retry)
            .unwrap_or(false);

        let mut mode_opts = vec![opt("full", "整任务重跑")];
        if can_case_retry {
            mode_opts.push(opt("failed", "仅重跑失败/错误用例"));
            mode_opts.push(opt("selected", "重跑指定用例"));
        }

        let mut fields = vec![
            f_readonly("task_id", "任务 ID"),
            f_choice(
                "mode",
                "重跑方式",
                WIDGET_SELECT,
                "重跑范围",
                false,
                Some(json!("full")),
                mode_opts,
                "默认按原参数整任务重跑",
            ),
        ];

        if can_case_retry {
            let mut opts = Vec::new();
            if let Ok(cases) = bridge.list_cases_by_task(&task_id).await {
                for cs in cases.into_iter().take(300) {
                    let lbl = if cs.status.is_empty() {
                        cs.case_key.clone()
                    } else {
                        format!("[{}] {}", cs.status, cs.case_key)
                    };
                    opts.push(opt(cs.case_key, &lbl));
                }
            }
            fields.push(f_choice(
                "case_keys",
                "指定用例（仅重跑指定用例时填写）",
                WIDGET_MULTISELECT,
                "重跑范围",
                false,
                None,
                opts,
                "选择具体用例后将以选中用例重跑",
            ));
        }

        Ok(fields)
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定任务 ID", &[("task_id", "请填写任务 ID")])?;
        let t = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_task(&str_val(v, "task_id"))
            .await
            .map_err(|e| map_service_error(e, "源任务不存在", ""))?;
        let keys = str_slice_val(v, "case_keys");
        let mode = str_val(v, "mode").trim().to_ascii_lowercase();
        let needs_case_retry = mode == "failed"
            || mode == "selected"
            || (mode.is_empty() && keys.iter().any(|k| !k.trim().is_empty()));
        if needs_case_retry && !t.framework_snapshot.capabilities.case_retry {
            return Err(CommandError::new(
                403,
                "当前任务绑定的测试框架未启用 case_retry 能力",
            ));
        }
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let id = str_val(v, "task_id");
        if id.is_empty() {
            return Ok(TargetInfo::default());
        }
        let t = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_task(&id)
            .await
            .map_err(|e| map_service_error(e, "源任务不存在", ""))?;
        let mut info = task_target_info(&t);
        info.items.push(SummaryItem {
            label: "失败 / 错误用例数".to_string(),
            value: json!(format!("{} 失败 / {} 错误", t.failed_cases, t.error_cases)),
        });
        Ok(info)
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少任务 ID", &[("task_id", "请填写任务 ID")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let keys = str_slice_val(p, "case_keys");
        let mode = str_val(p, "mode");
        let t = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .retry_task(&str_val(p, "task_id"), &keys, &mode)
            .await
            .map_err(|e| map_service_error(e, "源任务不存在", ""))?;
        Ok(task_result(&t, "重跑任务已创建"))
    }
}

struct ExecDeleteCmd(Deps);
#[async_trait]
impl Command for ExecDeleteCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "execution.delete".into(),
            domain: "execution".into(),
            label: "删除测试任务".into(),
            summary: "永久删除已结束的测试执行任务及其用例、日志等关联明细".into(),
            keywords: ["删除任务", "清理任务", "delete task"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            danger: true,
            batchable: true,
            permission: Permission::new("DELETE", "/api/v1/tasks/{task_id}"),
            form_title: "删除测试任务".into(),
            submit_label: "确认删除".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![f_readonly("task_id", "任务 ID")])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定任务 ID", &[("task_id", "请填写任务 ID")])?;
        let t = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_task(&str_val(v, "task_id"))
            .await
            .map_err(|e| map_service_error(e, "任务不存在", ""))?;
        if !domain::is_terminal_task_status(&t.status) {
            return Err(CommandError::new(400, "进行中的任务请先取消后再删除"));
        }
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let id = str_val(v, "task_id");
        if id.is_empty() {
            return Ok(TargetInfo::default());
        }
        let t = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_task(&id)
            .await
            .map_err(|e| map_service_error(e, "任务不存在", ""))?;
        let mut ti = task_target_info(&t);
        ti.notices
            .push("删除后该任务及其用例明细与日志不可恢复。".to_string());
        Ok(ti)
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少任务 ID", &[("task_id", "请填写任务 ID")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let id = str_val(p, "task_id");
        self.0
            .bridge
            .as_ref()
            .unwrap()
            .delete_task(&id)
            .await
            .map_err(|e| map_service_error(e, "任务不存在", ""))?;
        let mut summary = JsonMap::new();
        summary.insert("task_id".to_string(), json!(id));
        Ok(CommandResult {
            data: Some(json!({ "task_id": id, "deleted": true })),
            message: "测试任务已删除".to_string(),
            summary,
        })
    }
}

struct ExecFailureHandleCmd(Deps);
#[async_trait]
impl Command for ExecFailureHandleCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "execution.failure_handle".into(),
            domain: "execution".into(),
            label: "登记任务失败分析".into(),
            summary: "为失败或异常任务填写处理状态、失败分类、责任人、根因与缺陷链接".into(),
            keywords: ["失败分析", "归因", "失败处理", "triage", "failure"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            batchable: true,
            permission: Permission::new("PUT", "/api/v1/tasks/{id}/failure-analysis"),
            form_title: "登记失败原因分析".into(),
            submit_label: "保存归因".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<Vec<FormField>> {
        let fa = self
            .0
            .analytics
            .as_ref()
            .unwrap()
            .get_failure_analysis(&str_val(v, "task_id"))
            .await
            .unwrap_or_default();
        Ok(vec![
            f_readonly("task_id", "任务 ID"),
            f_choice(
                "status",
                "处理状态",
                WIDGET_RADIO,
                "失败归因",
                true,
                Some(json!(or_str(&fa.status, "resolved"))),
                failure_status_options(),
                "",
            ),
            f_choice(
                "category",
                "失败原因类别",
                WIDGET_SELECT,
                "失败归因",
                true,
                Some(json!(or_str(&fa.category, "product_bug"))),
                failure_cat_options(),
                "",
            ),
            f_text(
                "owner",
                "责任人",
                "失败归因",
                false,
                nil_if_empty(&fa.owner),
                100,
                "",
            ),
            f_area(
                "root_cause",
                "根因分析",
                "失败归因",
                true,
                nil_if_empty(&fa.root_cause),
                2000,
                "",
            ),
            f_area(
                "resolution",
                "处理方案/结论",
                "失败归因",
                false,
                nil_if_empty(&fa.resolution),
                2000,
                "",
            ),
            f_text(
                "issue_url",
                "关联缺陷链接",
                "失败归因",
                false,
                nil_if_empty(&fa.issue_url),
                500,
                "",
            ),
        ])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定任务 ID", &[("task_id", "请填写任务 ID")])?;
        let _ = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_task(&str_val(v, "task_id"))
            .await
            .map_err(|e| map_service_error(e, "任务不存在", ""))?;
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let id = str_val(v, "task_id");
        if id.is_empty() {
            return Ok(TargetInfo::default());
        }
        let t = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_task(&id)
            .await
            .map_err(|e| map_service_error(e, "任务不存在", ""))?;
        Ok(task_target_info(&t))
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少任务 ID", &[("task_id", "请填写任务 ID")])
    }

    async fn execute(&self, cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let mut input: domain::FailureAnalysis =
            serde_json::from_value(Value::Object(p.clone())).unwrap_or_default();
        input.root_cause = input.root_cause.trim().to_string();
        input.resolution = input.resolution.trim().to_string();
        if input.updated_by.trim().is_empty() {
            input.updated_by = cctx.operator_name();
        }
        let fa = self
            .0
            .analytics
            .as_ref()
            .unwrap()
            .save_failure_analysis(input)
            .await
            .map_err(|e| map_service_error(e, "任务不存在", ""))?;
        let mut summary = JsonMap::new();
        summary.insert("task_id".to_string(), json!(fa.task_id));
        summary.insert("status".to_string(), json!(fa.status));
        summary.insert("category".to_string(), json!(fa.category));
        Ok(CommandResult {
            data: serde_json::to_value(&fa).ok(),
            message: "失败分析已保存".to_string(),
            summary,
        })
    }
}

pub fn execution_commands(deps: &Deps) -> Vec<Arc<dyn Command>> {
    let mut cmds: Vec<Arc<dyn Command>> = vec![
        Arc::new(ExecCreateCmd(deps.clone())),
        Arc::new(ExecCancelCmd(deps.clone())),
        Arc::new(ExecRetryCmd(deps.clone())),
        Arc::new(ExecDeleteCmd(deps.clone())),
    ];
    if deps.analytics.is_some() {
        cmds.push(Arc::new(ExecFailureHandleCmd(deps.clone())));
    }
    cmds
}

// --- Template Commands ---

fn template_schedule_fields(tpl: Option<&domain::TaskTemplate>) -> Vec<FormField> {
    let (st_def, en_def, cron_def, int_def) = match tpl {
        Some(t) => (
            or_str(t.schedule_type.trim(), "none").to_string(),
            t.cron_enabled,
            nil_if_empty(&t.cron_expr),
            if t.interval_minutes > 0 {
                Some(json!(t.interval_minutes))
            } else {
                None
            },
        ),
        None => ("none".to_string(), false, None, None),
    };
    let mut int_f = f_num(
        "interval_minutes",
        "间隔分钟",
        "定时调度",
        true,
        int_def,
        true,
        Some(1.0),
        Some(525600.0),
        "",
    );
    int_f
        .visible_when
        .insert("schedule_type".to_string(), json!("interval"));

    let mut cron_f = f_text(
        "cron_expr",
        "Cron 表达式",
        "定时调度",
        true,
        cron_def,
        100,
        "标准 5 段格式，例如 0 2 * * * 表示每天凌晨 2 点",
    );
    cron_f
        .visible_when
        .insert("schedule_type".to_string(), json!("cron"));

    let mut en_f = f_switch("cron_enabled", "启用定时触发", "定时调度", en_def, "");
    en_f.visible_when
        .insert("schedule_type".to_string(), json!(["interval", "cron"]));

    vec![
        f_choice(
            "schedule_type",
            "触发方式",
            WIDGET_RADIO,
            "定时调度",
            false,
            Some(json!(st_def)),
            schedule_type_options(),
            "",
        ),
        int_f,
        cron_f,
        en_f,
    ]
}

fn check_template_schedule(v: &JsonMap) -> BTreeMap<String, String> {
    let mut fe = BTreeMap::new();
    if str_val(v, "schedule_type").eq_ignore_ascii_case("cron") {
        let expr = str_val(v, "cron_expr");
        if !expr.is_empty() {
            if let Err(err) = match_cron5(&expr, Local::now()) {
                fe.insert("cron_expr".to_string(), format!("Cron 表达式无效：{err}"));
            }
        }
    }
    fe
}

fn payload_to_template(id: &str, p: &JsonMap) -> domain::TaskTemplate {
    let mut val = Value::Object(p.clone());
    let obj = val.as_object_mut().unwrap();
    obj.entry("parallelism").or_insert(json!(1));
    obj.entry("timeout_seconds").or_insert(json!(3600));
    let mut tpl: domain::TaskTemplate = serde_json::from_value(val).unwrap_or_default();
    tpl.id = id.to_string();
    tpl.schedule_type = tpl.schedule_type.trim().to_ascii_lowercase();
    if tpl.schedule_type == "none" {
        tpl.cron_expr.clear();
        tpl.interval_minutes = 0;
        tpl.cron_enabled = false;
    }
    tpl
}

fn template_target_info(tpl: &domain::TaskTemplate) -> TargetInfo {
    let mut sched = match tpl.schedule_type.as_str() {
        "interval" => format!("固定间隔（每 {} 分钟）", tpl.interval_minutes),
        "cron" => format!("Cron（{}）", tpl.cron_expr),
        _ => "手动触发".to_string(),
    };
    if tpl.cron_enabled {
        sched.push_str("，已启用");
    }
    let mut refs = JsonMap::new();
    refs.insert("template_id".to_string(), json!(tpl.id));
    refs.insert("template_path".to_string(), json!("/test/templates"));
    TargetInfo {
        items: vec![
            SummaryItem {
                label: "模板".to_string(),
                value: json!(tpl.name),
            },
            SummaryItem {
                label: "模板 ID".to_string(),
                value: json!(tpl.id),
            },
            SummaryItem {
                label: "项目 ID".to_string(),
                value: json!(tpl.project_id),
            },
            SummaryItem {
                label: "触发方式".to_string(),
                value: json!(sched),
            },
        ],
        refs,
        notices: Vec::new(),
    }
}

async fn tpl_form(deps: &Deps, v: &JsonMap, is_update: bool) -> CmdResult<Vec<FormField>> {
    let mut ex: Option<domain::TaskTemplate> = None;
    let mut defs = JsonMap::new();
    let mut head = Vec::new();
    if is_update {
        let id = str_val(v, "template_id");
        if !id.is_empty() {
            let tpl = deps
                .templates
                .as_ref()
                .unwrap()
                .get(&id)
                .await
                .map_err(|e| map_service_error(e, "模板不存在", ""))?;
            if let Ok(Value::Object(m)) = serde_json::to_value(&tpl) {
                defs = m;
            }
            ex = Some(tpl);
        }
        head.push(f_readonly("template_id", "模板 ID"));
    }
    let (run_fields, _, _, _) = build_run_config_fields(deps, v, &defs).await?;
    let (name_def, desc_def) = match &ex {
        Some(t) => (Some(json!(t.name)), Some(json!(t.description))),
        None => (None, None),
    };
    head.push(f_text(
        "name",
        "模板名称",
        "基础信息",
        true,
        name_def,
        150,
        "",
    ));
    head.push(f_area(
        "description",
        "模板描述",
        "基础信息",
        false,
        desc_def,
        500,
        "",
    ));
    head.extend(run_fields);
    head.extend(template_schedule_fields(ex.as_ref()));
    Ok(head)
}

fn validate_tpl(p: &JsonMap, need_id: bool) -> CmdResult<()> {
    let mut pairs = vec![("name", "请填写模板名称"), ("project_id", "请选择项目")];
    if need_id {
        pairs.insert(0, ("template_id", "请填写模板 ID"));
    }
    let mut fe = check_template_schedule(p);
    if let Err(err) = require_fields(p, "模板配置校验未通过", &pairs) {
        for (k, v) in err.field_errors {
            fe.insert(k, v);
        }
    }
    if !fe.is_empty() {
        return Err(CommandError::field_error(422, "模板配置校验未通过", fe));
    }
    Ok(())
}

struct TemplateCreateCmd(Deps);
#[async_trait]
impl Command for TemplateCreateCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "template.create".into(),
            domain: "template".into(),
            label: "新建任务模板".into(),
            summary: "将一套测试执行配置保存为可复用模板，支持固定间隔或 5 段 Cron 定时自动触发"
                .into(),
            keywords: [
                "模板",
                "定时",
                "计划",
                "周期",
                "新建模板",
                "创建模板",
                "schedule",
                "template",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            mode: MODE_WRITE.into(),
            batchable: true,
            permission: Permission::new("POST", "/api/v1/templates"),
            form_title: "新建任务模板".into(),
            submit_label: "保存模板".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<Vec<FormField>> {
        tpl_form(&self.0, v, false).await
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        run_config_target(&self.0, v).await
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        v: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(check_template_schedule(v))
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        validate_tpl(p, false)
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let tpl = self
            .0
            .templates
            .as_ref()
            .unwrap()
            .create(payload_to_template("", p))
            .await
            .map_err(|e| map_service_error(e, "所属项目不存在", "模板名称已存在"))?;
        let mut summary = JsonMap::new();
        summary.insert("template_id".to_string(), json!(tpl.id));
        summary.insert("template_path".to_string(), json!("/test/templates"));
        Ok(CommandResult {
            data: serde_json::to_value(&tpl).ok(),
            message: "任务模板创建成功".to_string(),
            summary,
        })
    }
}

struct TemplateUpdateCmd(Deps);
#[async_trait]
impl Command for TemplateUpdateCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "template.update".into(),
            domain: "template".into(),
            label: "编辑任务模板".into(),
            summary: "更新任务模板的运行配置、框架参数或定时触发策略".into(),
            keywords: [
                "编辑模板",
                "修改模板",
                "更新模板",
                "定时开关",
                "update template",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            mode: MODE_WRITE.into(),
            batchable: true,
            permission: Permission::new("PUT", "/api/v1/templates/{id}"),
            form_title: "编辑任务模板".into(),
            submit_label: "保存修改".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<Vec<FormField>> {
        tpl_form(&self.0, v, true).await
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定模板 ID", &[("template_id", "请填写模板 ID")])?;
        let _ = self
            .0
            .templates
            .as_ref()
            .unwrap()
            .get(&str_val(v, "template_id"))
            .await
            .map_err(|e| map_service_error(e, "模板不存在", ""))?;
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let id = str_val(v, "template_id");
        if id.is_empty() {
            return Ok(TargetInfo::default());
        }
        let tpl = self
            .0
            .templates
            .as_ref()
            .unwrap()
            .get(&id)
            .await
            .map_err(|e| map_service_error(e, "模板不存在", ""))?;
        Ok(template_target_info(&tpl))
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        v: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(check_template_schedule(v))
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        validate_tpl(p, true)
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let tpl = self
            .0
            .templates
            .as_ref()
            .unwrap()
            .update(payload_to_template(&str_val(p, "template_id"), p))
            .await
            .map_err(|e| map_service_error(e, "模板不存在", "模板名称已存在"))?;
        let mut summary = JsonMap::new();
        summary.insert("template_id".to_string(), json!(tpl.id));
        summary.insert("template_path".to_string(), json!("/test/templates"));
        Ok(CommandResult {
            data: serde_json::to_value(&tpl).ok(),
            message: "任务模板已更新".to_string(),
            summary,
        })
    }
}

struct TemplateDeleteCmd(Deps);
#[async_trait]
impl Command for TemplateDeleteCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "template.delete".into(),
            domain: "template".into(),
            label: "删除任务模板".into(),
            summary: "永久删除指定任务模板（历史由其触发的任务记录仍会保留）".into(),
            keywords: ["删除模板", "delete template"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            danger: true,
            batchable: true,
            permission: Permission::new("DELETE", "/api/v1/templates/{id}"),
            form_title: "删除任务模板".into(),
            submit_label: "确认删除".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![f_readonly("template_id", "模板 ID")])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定模板 ID", &[("template_id", "请填写模板 ID")])?;
        let _ = self
            .0
            .templates
            .as_ref()
            .unwrap()
            .get(&str_val(v, "template_id"))
            .await
            .map_err(|e| map_service_error(e, "模板不存在", ""))?;
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let id = str_val(v, "template_id");
        if id.is_empty() {
            return Ok(TargetInfo::default());
        }
        let tpl = self
            .0
            .templates
            .as_ref()
            .unwrap()
            .get(&id)
            .await
            .map_err(|e| map_service_error(e, "模板不存在", ""))?;
        let mut ti = template_target_info(&tpl);
        ti.notices
            .push("删除模板后不可恢复，关联的定时计划也会停止。".to_string());
        Ok(ti)
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少模板 ID", &[("template_id", "请填写模板 ID")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let id = str_val(p, "template_id");
        self.0
            .templates
            .as_ref()
            .unwrap()
            .delete(&id)
            .await
            .map_err(|e| map_service_error(e, "模板不存在", ""))?;
        let mut summary = JsonMap::new();
        summary.insert("template_id".to_string(), json!(id));
        Ok(CommandResult {
            data: Some(json!({ "template_id": id, "deleted": true })),
            message: "任务模板已删除".to_string(),
            summary,
        })
    }
}

struct TemplateRunCmd(Deps);
#[async_trait]
impl Command for TemplateRunCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "template.run".into(),
            domain: "template".into(),
            label: "从模板立即执行任务".into(),
            summary: "按模板配置一键触发一次测试执行任务，可选自定义本次任务名称和描述".into(),
            keywords: ["运行模板", "触发模板", "执行模板", "run template"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            batchable: true,
            permission: Permission::new("POST", "/api/v1/templates/{id}/run"),
            form_title: "运行任务模板".into(),
            submit_label: "立即执行".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![
            f_readonly("template_id", "模板 ID"),
            f_text(
                "name",
                "本次任务名称（可选）",
                "执行覆盖",
                false,
                None,
                200,
                "留空自动按「模板名 (月-日 时:分)」命名",
            ),
            f_area(
                "description",
                "本次任务描述（可选）",
                "执行覆盖",
                false,
                None,
                2000,
                "",
            ),
        ])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定模板 ID", &[("template_id", "请填写模板 ID")])?;
        let _ = self
            .0
            .templates
            .as_ref()
            .unwrap()
            .get(&str_val(v, "template_id"))
            .await
            .map_err(|e| map_service_error(e, "模板不存在", ""))?;
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let id = str_val(v, "template_id");
        if id.is_empty() {
            return Ok(TargetInfo::default());
        }
        let tpl = self
            .0
            .templates
            .as_ref()
            .unwrap()
            .get(&id)
            .await
            .map_err(|e| map_service_error(e, "模板不存在", ""))?;
        Ok(template_target_info(&tpl))
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少模板 ID", &[("template_id", "请填写模板 ID")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let task = self
            .0
            .templates
            .as_ref()
            .unwrap()
            .run_template_with_options(
                &str_val(p, "template_id"),
                &str_val(p, "name"),
                &raw_str_val(p, "description"),
            )
            .await
            .map_err(|e| map_service_error(e, "模板不存在", ""))?;
        let mut summary = JsonMap::new();
        summary.insert("task_id".to_string(), json!(task.id));
        summary.insert(
            "task_path".to_string(),
            json!(format!("/test/execution/{}", task.id)),
        );
        Ok(CommandResult {
            data: serde_json::to_value(&task).ok(),
            message: "已从模板触发测试任务".to_string(),
            summary,
        })
    }
}

pub fn template_commands(deps: &Deps) -> Vec<Arc<dyn Command>> {
    if deps.templates.is_none() {
        return Vec::new();
    }
    vec![
        Arc::new(TemplateCreateCmd(deps.clone())),
        Arc::new(TemplateUpdateCmd(deps.clone())),
        Arc::new(TemplateDeleteCmd(deps.clone())),
        Arc::new(TemplateRunCmd(deps.clone())),
    ]
}
