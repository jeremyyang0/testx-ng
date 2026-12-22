use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use crate::command::ops_core::{collect_machine_options, shell_mode_options};
use crate::command::{
    bool_val, clamp_int, f_area, f_choice, f_num, f_readonly, f_switch, f_text, int_val,
    map_service_error, opt, or_str, parse_bool_string, parse_number, raw_str_val, require_fields,
    str_slice_val, str_val, value_to_string, CmdResult, Command, CommandContext, CommandError,
    CommandResult, Deps, FormField, JsonMap, Meta, OptionItem, Permission, SummaryItem, TargetInfo,
    MODE_WRITE, WIDGET_MULTISELECT, WIDGET_RADIO, WIDGET_SELECT,
};
use crate::domain;
use crate::service::{MachineHCIBindingInput, UpdateMachineInput};

const MACHINE_EXEC_DEFAULT_TIMEOUT: i32 = 60;
const MACHINE_EXEC_MAX_TIMEOUT: i32 = 120;
const MACHINE_EXEC_MAX_OUTPUT_RUNES: usize = 20000;

fn project_type_options() -> Vec<OptionItem> {
    vec![
        opt("web", "Web UI"),
        opt("api", "API 接口"),
        opt("desktop", "桌面客户端"),
        opt("mobile", "移动端"),
        opt("performance", "性能测试"),
        opt("other", "其他"),
    ]
}

fn param_field_type_options() -> Vec<OptionItem> {
    vec![
        opt("string", "文本"),
        opt("int", "整数"),
        opt("float", "浮点数"),
        opt("boolean", "开关"),
        opt("select", "单选下拉"),
        opt("multi_select", "多选"),
    ]
}

fn param_apply_stage_options() -> Vec<OptionItem> {
    vec![
        opt("run", "执行阶段 (run)"),
        opt("collect", "收集阶段 (collect)"),
        opt("both", "收集 + 执行 (both)"),
    ]
}

// --- Project Commands ---

async fn project_base_fields(deps: &Deps, ex: Option<&domain::Project>) -> CmdResult<Vec<FormField>> {
    let mut fw_opts = Vec::new();
    let mut def_fw = String::new();
    if let Some(ref fws) = deps.frameworks {
        let list = fws
            .list()
            .await
            .map_err(|e| CommandError::new(500, format!("查询框架列表失败: {e}")))?;
        for fw in list {
            let matches_ex = ex.is_some_and(|e| fw.name.eq_ignore_ascii_case(&e.framework_name));
            if fw.is_active || matches_ex {
                let mut lbl = fw.display_name.clone();
                if !fw.is_active {
                    lbl.push_str("（已停用）");
                }
                fw_opts.push(opt(fw.name.clone(), &lbl));
                if def_fw.is_empty() && fw.is_active {
                    def_fw = fw.name;
                }
            }
        }
    }
    let mach_opts = if let Some(ref bridge) = deps.bridge {
        bridge
            .list_machines()
            .await
            .map(|ms| collect_machine_options(&ms, &[], ""))
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let (name_def, desc_def, repo_def, types_def, mach_def, dist_def, fail_def, cov_def) =
        if let Some(e) = ex {
            if !e.framework_name.is_empty() {
                def_fw = e.framework_name.clone();
            }
            (
                Some(json!(e.name)),
                Some(json!(e.description)),
                Some(json!(e.repository)),
                Some(json!(e.project_types)),
                Some(json!(e.machine_codes)),
                e.support_distributed,
                e.require_failure_handling,
                e.automation_coverage,
            )
        } else {
            (None, None, None, None, None, false, true, 0.0)
        };

    Ok(vec![
        f_text("name", "项目名称", "基础信息", true, name_def, 120, ""),
        f_area("description", "项目描述", "基础信息", false, desc_def, 2000, ""),
        f_text(
            "repository",
            "代码仓库地址",
            "基础信息",
            false,
            repo_def,
            500,
            "支持 HTTP/HTTPS/SSH Git 仓库地址，留空则不自动同步仓库",
        ),
        f_choice(
            "project_types",
            "项目类型",
            WIDGET_MULTISELECT,
            "基础信息",
            false,
            types_def,
            project_type_options(),
            "",
        ),
        f_choice(
            "framework_name",
            "测试框架",
            WIDGET_SELECT,
            "基础信息",
            true,
            if def_fw.is_empty() {
                None
            } else {
                Some(json!(def_fw))
            },
            fw_opts,
            "项目强绑定的测试框架，新建任务与任务模板自动沿用",
        ),
        f_choice(
            "machine_codes",
            "绑定测试机池",
            WIDGET_MULTISELECT,
            "运行设置",
            false,
            mach_def,
            mach_opts,
            "仅已关联该项目的测试机才会承接任务；未配置项目的测试机不会被分配任务",
        ),
        f_switch("support_distributed", "支持分布式运行", "运行设置", dist_def, ""),
        f_switch(
            "require_failure_handling",
            "任务失败后需要登记失败原因",
            "运行设置",
            fail_def,
            "",
        ),
        f_num(
            "automation_coverage",
            "自动化覆盖率 (%)",
            "运行设置",
            false,
            Some(json!(cov_def)),
            false,
            Some(0.0),
            Some(100.0),
            "",
        ),
    ])
}

fn project_target_info(p: &domain::Project) -> TargetInfo {
    let mut refs = JsonMap::new();
    refs.insert("project_id".to_string(), json!(p.id));
    refs.insert("project_path".to_string(), json!("/project/management"));
    TargetInfo {
        items: vec![
            SummaryItem {
                label: "项目".to_string(),
                value: json!(p.name),
            },
            SummaryItem {
                label: "项目 ID".to_string(),
                value: json!(p.id),
            },
            SummaryItem {
                label: "测试框架".to_string(),
                value: json!(p.framework_name),
            },
        ],
        refs,
        notices: Vec::new(),
    }
}

async fn dup_project_name_check(
    deps: &Deps,
    name: &str,
    exclude_id: &str,
) -> BTreeMap<String, String> {
    let mut fe = BTreeMap::new();
    let t = name.trim();
    if !t.is_empty() {
        if let Ok(list) = deps.bridge.as_ref().unwrap().list_projects().await {
            if list
                .iter()
                .any(|p| p.id != exclude_id && p.name.trim().eq_ignore_ascii_case(t))
            {
                fe.insert("name".to_string(), "项目名称已存在".to_string());
            }
        }
    }
    fe
}

async fn save_project(
    deps: &Deps,
    id: &str,
    p: &JsonMap,
    is_update: bool,
) -> CmdResult<CommandResult> {
    let mut val = Value::Object(p.clone());
    val.as_object_mut()
        .unwrap()
        .entry("require_failure_handling")
        .or_insert(json!(true));
    let mut proj: domain::Project = serde_json::from_value(val)
        .map_err(|e| CommandError::new(422, format!("项目参数格式错误: {e}")))?;
    proj.id = id.to_string();
    let bridge = deps.bridge.as_ref().unwrap();
    let saved = if is_update {
        bridge.update_project(proj).await
    } else {
        bridge.create_project(proj).await
    }
    .map_err(|e| {
        map_service_error(
            e,
            if is_update { "项目不存在" } else { "关联框架不存在" },
            "项目名称已存在",
        )
    })?;
    let mut summary = JsonMap::new();
    summary.insert("project_id".to_string(), json!(saved.id));
    summary.insert("project_path".to_string(), json!("/project/management"));
    Ok(CommandResult {
        data: serde_json::to_value(&saved).ok(),
        message: if is_update {
            "项目已更新"
        } else {
            "项目创建成功"
        }
        .to_string(),
        summary,
    })
}

struct ProjectCreateCmd(Deps);
#[async_trait]
impl Command for ProjectCreateCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "project.create".into(),
            domain: "project".into(),
            label: "新建项目".into(),
            summary: "创建自动化测试项目，绑定测试框架、代码仓库、测试机池与分布式设置".into(),
            keywords: ["项目", "新建项目", "创建项目", "project"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            batchable: true,
            permission: Permission::new("POST", "/api/v1/projects"),
            form_title: "新建项目".into(),
            submit_label: "创建项目".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        project_base_fields(&self.0, None).await
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        v: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(dup_project_name_check(&self.0, &str_val(v, "name"), "").await)
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "项目参数校验未通过",
            &[("name", "请填写项目名称"), ("framework_name", "请选择测试框架")],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        save_project(&self.0, "", p, false).await
    }
}

struct ProjectUpdateCmd(Deps);
#[async_trait]
impl Command for ProjectUpdateCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "project.update".into(),
            domain: "project".into(),
            label: "编辑项目".into(),
            summary: "修改项目名称、代码仓库、绑定的测试框架、机器池及分布式设置".into(),
            keywords: ["编辑项目", "修改项目", "更新项目", "改仓库", "切换框架"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            batchable: true,
            permission: Permission::new("PUT", "/api/v1/projects/{id}"),
            form_title: "编辑项目".into(),
            submit_label: "保存修改".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<Vec<FormField>> {
        let id = str_val(v, "project_id");
        let ex = if !id.is_empty() {
            Some(
                self.0
                    .bridge
                    .as_ref()
                    .unwrap()
                    .get_project(&id)
                    .await
                    .map_err(|e| map_service_error(e, "项目不存在", ""))?,
            )
        } else {
            None
        };
        let mut fields = vec![f_readonly("project_id", "项目 ID")];
        fields.extend(project_base_fields(&self.0, ex.as_ref()).await?);
        Ok(fields)
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定项目 ID", &[("project_id", "请填写项目 ID")])?;
        let _ = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_project(&str_val(v, "project_id"))
            .await
            .map_err(|e| map_service_error(e, "项目不存在", ""))?;
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let id = str_val(v, "project_id");
        if id.is_empty() {
            return Ok(TargetInfo::default());
        }
        let p = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_project(&id)
            .await
            .map_err(|e| map_service_error(e, "项目不存在", ""))?;
        let mut info = project_target_info(&p);
        let nf = str_val(v, "framework_name");
        if !nf.is_empty() && !nf.eq_ignore_ascii_case(&p.framework_name) {
            info.notices.push(format!(
                "切换测试框架（{} -> {}）不影响历史任务，后续新建任务将按新框架执行。",
                p.framework_name, nf
            ));
        }
        Ok(info)
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        v: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(dup_project_name_check(&self.0, &str_val(v, "name"), &str_val(v, "project_id")).await)
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "项目参数校验未通过",
            &[
                ("project_id", "请填写项目 ID"),
                ("name", "请填写项目名称"),
                ("framework_name", "请选择测试框架"),
            ],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        save_project(&self.0, &str_val(p, "project_id"), p, true).await
    }
}

struct ProjectDeleteCmd(Deps);
#[async_trait]
impl Command for ProjectDeleteCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "project.delete".into(),
            domain: "project".into(),
            label: "删除项目".into(),
            summary: "永久删除项目（会级联清理关联数据，操作不可逆）".into(),
            keywords: ["删除项目", "delete project"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            danger: true,
            permission: Permission::new("DELETE", "/api/v1/projects/{id}"),
            form_title: "删除项目".into(),
            submit_label: "确认删除".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![f_readonly("project_id", "项目 ID")])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定项目 ID", &[("project_id", "请填写项目 ID")])?;
        let _ = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_project(&str_val(v, "project_id"))
            .await
            .map_err(|e| map_service_error(e, "项目不存在", ""))?;
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let id = str_val(v, "project_id");
        if id.is_empty() {
            return Ok(TargetInfo::default());
        }
        let p = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_project(&id)
            .await
            .map_err(|e| map_service_error(e, "项目不存在", ""))?;
        let mut ti = project_target_info(&p);
        ti.notices
            .push("删除项目属于高危不可逆操作，请确认该项目不再使用。".to_string());
        Ok(ti)
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少项目 ID", &[("project_id", "请填写项目 ID")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let id = str_val(p, "project_id");
        self.0
            .bridge
            .as_ref()
            .unwrap()
            .delete_project(&id)
            .await
            .map_err(|e| map_service_error(e, "项目不存在", ""))?;
        let mut summary = JsonMap::new();
        summary.insert("project_id".to_string(), json!(id));
        Ok(CommandResult {
            data: Some(json!({ "project_id": id, "deleted": true })),
            message: "项目已删除".to_string(),
            summary,
        })
    }
}

pub fn project_commands(deps: &Deps) -> Vec<Arc<dyn Command>> {
    vec![
        Arc::new(ProjectCreateCmd(deps.clone())),
        Arc::new(ProjectUpdateCmd(deps.clone())),
        Arc::new(ProjectDeleteCmd(deps.clone())),
    ]
}

// --- Framework & Param Commands ---

fn framework_target_info(fw: &domain::Framework) -> TargetInfo {
    let mut refs = JsonMap::new();
    refs.insert("framework_name".to_string(), json!(fw.name));
    refs.insert("framework_path".to_string(), json!("/test/framework"));
    TargetInfo {
        items: vec![
            SummaryItem {
                label: "框架名称".to_string(),
                value: json!(fw.display_name),
            },
            SummaryItem {
                label: "框架标识".to_string(),
                value: json!(fw.name),
            },
            SummaryItem {
                label: "参数数量".to_string(),
                value: json!(fw.params.len()),
            },
        ],
        refs,
        notices: Vec::new(),
    }
}

fn framework_fields(ex: Option<&domain::Framework>) -> Vec<FormField> {
    let mut name_f = f_text("name", "框架标识", "基础信息", true, None, 100, "");
    name_f.rules.pattern = "[A-Za-z0-9_.-]+".to_string();
    name_f.rules.pattern_message = "仅支持字母、数字、下划线、点或连字符".to_string();

    let (disp_def, desc_def, active_def, shell_def, run_def, col_def) = if let Some(fw) = ex {
        name_f = f_readonly("name", "框架标识");
        (
            Some(json!(fw.display_name)),
            Some(json!(fw.description)),
            fw.is_active,
            or_str(&fw.execution_spec.shell, "auto").to_string(),
            Some(json!(fw.execution_spec.commands.run.default)),
            Some(json!(fw.execution_spec.commands.collect.default)),
        )
    } else {
        (None, None, true, "auto".to_string(), None, None)
    };

    vec![
        name_f,
        f_text("display_name", "展示名称", "基础信息", true, disp_def, 150, ""),
        f_area("description", "框架描述", "基础信息", false, desc_def, 2000, ""),
        f_switch("is_active", "启用", "基础信息", active_def, ""),
        f_choice(
            "shell",
            "默认命令行模式",
            WIDGET_SELECT,
            "执行配方",
            false,
            Some(json!(shell_def)),
            shell_mode_options(),
            "",
        ),
        f_area("run_command", "执行命令模板", "执行配方", true, run_def, 4000, ""),
        f_area(
            "collect_command",
            "收集命令模板（可选）",
            "执行配方",
            false,
            col_def,
            4000,
            "",
        ),
    ]
}

fn parse_param_default_text(raw: &str, field_type: &str) -> Result<Option<Value>, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Ok(None);
    }
    match field_type {
        "int" | "float" => {
            let Some(n) = parse_number(&Value::String(t.to_string())) else {
                return Err(if field_type == "int" {
                    "整数参数的默认值必须是整数"
                } else {
                    "浮点数参数的默认值必须是有效数字"
                }
                .to_string());
            };
            if field_type == "int" {
                if n.trunc() != n {
                    return Err("整数参数的默认值必须是整数".to_string());
                }
                Ok(Some(json!(n as i64)))
            } else {
                Ok(Some(json!(n)))
            }
        }
        "boolean" => parse_bool_string(&Value::String(t.to_string()))
            .map(|b| Some(Value::Bool(b)))
            .ok_or_else(|| "开关参数的默认值请填写 true 或 false".to_string()),
        "multi_select" => {
            let items: Vec<Value> = t
                .replace('，', ",")
                .split(',')
                .map(|p| p.trim())
                .filter(|s| !s.is_empty())
                .map(|s| Value::String(s.to_string()))
                .collect();
            Ok(Some(Value::Array(items)))
        }
        _ => Ok(Some(Value::String(t.to_string()))),
    }
}

fn param_form_fields(ex: Option<&domain::ParamSpec>, key_editable: bool) -> Vec<FormField> {
    let (key_def, lbl_def, desc_def, ft_def, stage_def, req_def, clr_def, sort_def, opts_def, def_def) =
        if let Some(p) = ex {
            let opts_str = if p.options.is_empty() {
                None
            } else {
                Some(json!(p
                    .options
                    .iter()
                    .map(value_to_string)
                    .collect::<Vec<_>>()
                    .join("\n")))
            };
            let def_str = p
                .default_value
                .as_ref()
                .filter(|v| !v.is_null())
                .map(|v| json!(value_to_string(v)));
            (
                Some(json!(p.key)),
                Some(json!(p.label)),
                Some(json!(p.description)),
                or_str(&p.field_type, "string").to_string(),
                or_str(&p.apply_stage, "run").to_string(),
                p.required,
                p.clear_on_retry,
                p.sort_order,
                opts_str,
                def_str,
            )
        } else {
            (
                None,
                None,
                None,
                "string".to_string(),
                "run".to_string(),
                false,
                false,
                0,
                None,
                None,
            )
        };

    let mut key_f = f_text(
        "key",
        "参数键（如 -m、--job-start）",
        "",
        true,
        key_def,
        100,
        "",
    );
    key_f.readonly = !key_editable;

    let mut opts_f = f_area("options_text", "候选项（每行一个）", "", false, opts_def, 5000, "");
    opts_f
        .required_when
        .insert("field_type".to_string(), json!(["select", "multi_select"]));

    vec![
        f_readonly("framework_name", "框架标识"),
        key_f,
        f_text("label", "参数名", "", true, lbl_def, 150, ""),
        f_choice(
            "field_type",
            "参数类型",
            WIDGET_SELECT,
            "",
            true,
            Some(json!(ft_def)),
            param_field_type_options(),
            "",
        ),
        f_choice(
            "apply_stage",
            "适用阶段",
            WIDGET_RADIO,
            "",
            false,
            Some(json!(stage_def)),
            param_apply_stage_options(),
            "",
        ),
        f_switch("required", "是否必填", "", req_def, ""),
        f_switch("clear_on_retry", "重跑自动清理", "", clr_def, ""),
        opts_f,
        f_text(
            "default_text",
            "默认值",
            "",
            false,
            def_def,
            1000,
            "整数填整数，开关填 true/false，多选用逗号分隔",
        ),
        f_area("description", "参数描述", "", false, desc_def, 2000, ""),
        f_num(
            "sort_order",
            "排序",
            "",
            false,
            Some(json!(sort_def)),
            true,
            Some(0.0),
            Some(9999.0),
            "",
        ),
    ]
}

fn param_from_payload(p: &JsonMap) -> CmdResult<domain::ParamSpec> {
    if let Some(raw) = p.get("param").filter(|v| !v.is_null()) {
        return serde_json::from_value(raw.clone()).map_err(|e| {
            let mut fe = BTreeMap::new();
            fe.insert("param".to_string(), e.to_string());
            CommandError::field_error(422, "参数结构不合法", fe)
        });
    }
    let mut ps: domain::ParamSpec =
        serde_json::from_value(Value::Object(p.clone())).unwrap_or_default();
    if ps.field_type.trim().is_empty() {
        ps.field_type = "string".to_string();
    }
    if ps.options.is_empty() {
        let mut seen = HashSet::new();
        for line in raw_str_val(p, "options_text")
            .replace("\r\n", "\n")
            .split('\n')
        {
            let s = line.trim();
            if !s.is_empty() && seen.insert(s.to_string()) {
                ps.options.push(Value::String(s.to_string()));
            }
        }
    }
    if !p.contains_key("default_value") {
        match parse_param_default_text(&raw_str_val(p, "default_text"), &ps.field_type) {
            Ok(parsed) => ps.default_value = parsed,
            Err(msg) => {
                let mut fe = BTreeMap::new();
                fe.insert("default_text".to_string(), msg.clone());
                return Err(CommandError::field_error(422, msg, fe));
            }
        }
    }
    Ok(ps)
}

async fn save_fw(deps: &Deps, p: &JsonMap, is_update: bool) -> CmdResult<CommandResult> {
    let mut val = Value::Object(p.clone());
    val.as_object_mut()
        .unwrap()
        .entry("is_active")
        .or_insert(json!(true));
    let mut fw: domain::Framework = serde_json::from_value(val)
        .map_err(|e| CommandError::new(422, format!("框架配置格式不合法: {e}")))?;
    if p.get("execution_spec").is_none_or(Value::is_null) {
        let rc = raw_str_val(p, "run_command");
        if !rc.trim().is_empty() {
            fw.execution_spec.commands.run.default = rc.trim().to_string();
        }
        let cc = raw_str_val(p, "collect_command");
        if !cc.trim().is_empty() {
            fw.execution_spec.commands.collect.default = cc.trim().to_string();
        }
        let sh = str_val(p, "shell");
        if !sh.is_empty() {
            fw.execution_spec.shell = sh;
        }
    }
    let fws = deps.frameworks.as_ref().unwrap();
    let saved = if is_update {
        fws.update(fw).await
    } else {
        fws.register(fw).await
    }
    .map_err(|e| map_service_error(e, "框架不存在", "框架标识已存在"))?;
    let mut summary = JsonMap::new();
    summary.insert("framework_name".to_string(), json!(saved.name));
    summary.insert("framework_path".to_string(), json!("/test/framework"));
    Ok(CommandResult {
        data: serde_json::to_value(&saved).ok(),
        message: if is_update {
            "测试框架已更新"
        } else {
            "测试框架注册成功"
        }
        .to_string(),
        summary,
    })
}

struct FwCreateCmd(Deps);
#[async_trait]
impl Command for FwCreateCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "framework.create".into(),
            domain: "framework".into(),
            label: "注册测试框架".into(),
            summary: "在平台中心注册一个新的测试框架（含能力声明、跨 OS 执行配方与参数定义）"
                .into(),
            keywords: ["框架", "注册框架", "新建框架", "framework"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            batchable: true,
            permission: Permission::new("POST", "/api/v1/frameworks"),
            form_title: "注册测试框架".into(),
            submit_label: "注册框架".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(framework_fields(None))
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "框架参数校验未通过",
            &[("name", "请填写框架标识"), ("display_name", "请填写展示名称")],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        save_fw(&self.0, p, false).await
    }
}

struct FwUpdateCmd(Deps);
#[async_trait]
impl Command for FwUpdateCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "framework.update".into(),
            domain: "framework".into(),
            label: "更新测试框架".into(),
            summary: "更新已注册测试框架的基础信息、能力声明、执行配方或参数定义".into(),
            keywords: ["更新框架", "编辑框架", "修改框架", "update framework"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            batchable: true,
            permission: Permission::new("PUT", "/api/v1/frameworks/{name}"),
            form_title: "编辑测试框架".into(),
            submit_label: "保存修改".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<Vec<FormField>> {
        let name = str_val(v, "name");
        if !name.is_empty() {
            let fw = self
                .0
                .frameworks
                .as_ref()
                .unwrap()
                .get(&name)
                .await
                .map_err(|e| map_service_error(e, "框架不存在", ""))?;
            return Ok(framework_fields(Some(&fw)));
        }
        Ok(framework_fields(Some(&domain::Framework::default())))
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定框架标识", &[("name", "请填写框架标识")])?;
        let _ = self
            .0
            .frameworks
            .as_ref()
            .unwrap()
            .get(&str_val(v, "name"))
            .await
            .map_err(|e| map_service_error(e, "框架不存在", ""))?;
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let name = str_val(v, "name");
        if name.is_empty() {
            return Ok(TargetInfo::default());
        }
        let fw = self
            .0
            .frameworks
            .as_ref()
            .unwrap()
            .get(&name)
            .await
            .map_err(|e| map_service_error(e, "框架不存在", ""))?;
        Ok(framework_target_info(&fw))
    }

    async fn from_form(&self, _cctx: &CommandContext, v: JsonMap) -> CmdResult<JsonMap> {
        let ex = self
            .0
            .frameworks
            .as_ref()
            .unwrap()
            .get(&str_val(&v, "name"))
            .await
            .map_err(|e| map_service_error(e, "框架不存在", ""))?;
        let mut spec = ex.execution_spec.clone();
        let sh = str_val(&v, "shell");
        if !sh.is_empty() {
            spec.shell = sh;
        }
        let rc = raw_str_val(&v, "run_command");
        if !rc.trim().is_empty() {
            spec.commands.run.default = rc.trim().to_string();
        }
        spec.commands.collect.default = raw_str_val(&v, "collect_command");

        let mut out = JsonMap::new();
        out.insert("name".into(), json!(ex.name));
        out.insert("display_name".into(), json!(str_val(&v, "display_name")));
        out.insert("description".into(), json!(raw_str_val(&v, "description")));
        out.insert("is_active".into(), json!(bool_val(&v, "is_active", ex.is_active)));
        out.insert("capabilities".into(), json!(ex.capabilities));
        out.insert("execution_spec".into(), json!(spec));
        out.insert("retry_config".into(), json!(ex.retry_config));
        out.insert("params".into(), json!(ex.params));
        Ok(out)
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "框架参数校验未通过",
            &[("name", "请填写框架标识"), ("display_name", "请填写展示名称")],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        save_fw(&self.0, p, true).await
    }
}

struct FwDeleteCmd(Deps);
#[async_trait]
impl Command for FwDeleteCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "framework.delete".into(),
            domain: "framework".into(),
            label: "删除测试框架".into(),
            summary: "从平台删除指定测试框架配置".into(),
            keywords: ["删除框架", "delete framework"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            danger: true,
            batchable: true,
            permission: Permission::new("DELETE", "/api/v1/frameworks/{name}"),
            form_title: "删除测试框架".into(),
            submit_label: "确认删除".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![f_readonly("name", "框架标识")])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定框架标识", &[("name", "请填写框架标识")])?;
        let _ = self
            .0
            .frameworks
            .as_ref()
            .unwrap()
            .get(&str_val(v, "name"))
            .await
            .map_err(|e| map_service_error(e, "框架不存在", ""))?;
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let name = str_val(v, "name");
        if name.is_empty() {
            return Ok(TargetInfo::default());
        }
        let fw = self
            .0
            .frameworks
            .as_ref()
            .unwrap()
            .get(&name)
            .await
            .map_err(|e| map_service_error(e, "框架不存在", ""))?;
        let mut ti = framework_target_info(&fw);
        ti.notices
            .push("删除框架后，若仍有项目绑定该框架将无法创建新任务。".to_string());
        Ok(ti)
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少框架标识", &[("name", "请填写框架标识")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let name = str_val(p, "name");
        self.0
            .frameworks
            .as_ref()
            .unwrap()
            .delete(&name)
            .await
            .map_err(|e| map_service_error(e, "框架不存在", ""))?;
        let mut summary = JsonMap::new();
        summary.insert("framework_name".to_string(), json!(name));
        Ok(CommandResult {
            data: Some(json!({ "name": name, "deleted": true })),
            message: "测试框架已删除".to_string(),
            summary,
        })
    }
}

struct FwParamCmd {
    deps: Deps,
    op: &'static str, // create | update | delete
}

#[async_trait]
impl Command for FwParamCmd {
    fn meta(&self) -> Meta {
        match self.op {
            "create" => Meta {
                id: "framework.param_create".into(),
                domain: "framework".into(),
                label: "新增框架参数".into(),
                summary: "为指定测试框架添加动态表单与 CLI 参数定义".into(),
                keywords: ["框架参数", "新增参数", "framework param"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
                mode: MODE_WRITE.into(),
                batchable: true,
                permission: Permission::new("POST", "/api/v1/frameworks/{name}/params"),
                form_title: "新增框架参数".into(),
                submit_label: "添加参数".into(),
                ..Default::default()
            },
            "update" => Meta {
                id: "framework.param_update".into(),
                domain: "framework".into(),
                label: "更新框架参数".into(),
                summary: "修改指定测试框架的单个参数元数据".into(),
                keywords: ["更新框架参数", "编辑参数"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
                mode: MODE_WRITE.into(),
                batchable: true,
                permission: Permission::new("PUT", "/api/v1/frameworks/{name}/params/{key}"),
                form_title: "编辑框架参数".into(),
                submit_label: "保存参数".into(),
                ..Default::default()
            },
            _ => Meta {
                id: "framework.param_delete".into(),
                domain: "framework".into(),
                label: "删除框架参数".into(),
                summary: "删除指定测试框架中的某个参数定义".into(),
                keywords: ["删除框架参数", "移除参数"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
                mode: MODE_WRITE.into(),
                danger: true,
                batchable: true,
                permission: Permission::new("DELETE", "/api/v1/frameworks/{name}/params/{key}"),
                form_title: "删除框架参数".into(),
                submit_label: "确认删除".into(),
                ..Default::default()
            },
        }
    }

    async fn fields(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<Vec<FormField>> {
        match self.op {
            "create" => Ok(param_form_fields(None, true)),
            "update" => {
                let mut ex = None;
                if let Ok(fw) = self
                    .deps
                    .frameworks
                    .as_ref()
                    .unwrap()
                    .get(&str_val(v, "framework_name"))
                    .await
                {
                    let key = str_val(v, "key");
                    ex = fw.params.into_iter().find(|p| p.key == key);
                }
                Ok(param_form_fields(ex.as_ref(), false))
            }
            _ => Ok(vec![
                f_readonly("framework_name", "框架标识"),
                f_readonly("key", "参数键"),
            ]),
        }
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        if self.op == "create" {
            require_fields(
                v,
                "请指定框架标识",
                &[("framework_name", "请填写框架标识")],
            )?;
            let _ = self
                .deps
                .frameworks
                .as_ref()
                .unwrap()
                .get(&str_val(v, "framework_name"))
                .await
                .map_err(|e| map_service_error(e, "框架不存在", ""))?;
        }
        Ok(())
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        v: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        let mut fe = BTreeMap::new();
        if self.op != "delete" {
            if let Err(msg) =
                parse_param_default_text(&raw_str_val(v, "default_text"), &str_val(v, "field_type"))
            {
                fe.insert("default_text".to_string(), msg);
            }
        }
        Ok(fe)
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let fw_name = str_val(p, "framework_name");
        let mut key = str_val(p, "key");
        let fws = self.deps.frameworks.as_ref().unwrap();
        let (fw, ok_msg) = match self.op {
            "delete" => {
                let fw = fws
                    .delete_param(&fw_name, &key)
                    .await
                    .map_err(|e| map_service_error(e, "框架或参数不存在", ""))?;
                (fw, "框架参数已删除")
            }
            "create" => {
                let ps = param_from_payload(p)?;
                if key.is_empty() {
                    key = ps.key.clone();
                }
                let fw = fws
                    .add_param(&fw_name, ps)
                    .await
                    .map_err(|e| map_service_error(e, "框架不存在", "参数键已存在"))?;
                (fw, "框架参数已添加")
            }
            _ => {
                let ps = param_from_payload(p)?;
                if key.is_empty() {
                    key = ps.key.clone();
                }
                let fw = fws
                    .update_param(&fw_name, &key, ps)
                    .await
                    .map_err(|e| map_service_error(e, "框架或参数不存在", ""))?;
                (fw, "框架参数已更新")
            }
        };
        let mut summary = JsonMap::new();
        summary.insert("framework_name".to_string(), json!(fw.name));
        summary.insert("param_key".to_string(), json!(key));
        Ok(CommandResult {
            data: serde_json::to_value(&fw).ok(),
            message: ok_msg.to_string(),
            summary,
        })
    }
}

pub fn framework_commands(deps: &Deps) -> Vec<Arc<dyn Command>> {
    if deps.frameworks.is_none() {
        return Vec::new();
    }
    vec![
        Arc::new(FwCreateCmd(deps.clone())),
        Arc::new(FwUpdateCmd(deps.clone())),
        Arc::new(FwDeleteCmd(deps.clone())),
        Arc::new(FwParamCmd {
            deps: deps.clone(),
            op: "create",
        }),
        Arc::new(FwParamCmd {
            deps: deps.clone(),
            op: "update",
        }),
        Arc::new(FwParamCmd {
            deps: deps.clone(),
            op: "delete",
        }),
    ]
}

// --- Machine Commands ---

pub(crate) fn check_agent_ready(m: &domain::Machine) -> CmdResult<()> {
    if m.advertise_host.trim().is_empty() || m.api_port <= 0 {
        return Err(CommandError::new(502, "目标机器未上报有效 PZAgent 控制面地址"));
    }
    Ok(())
}

pub(crate) async fn get_pzagent(
    deps: &Deps,
    code: &str,
    path: &str,
    query: &[(&str, String)],
    timeout: Duration,
) -> CmdResult<reqwest::Response> {
    let m = deps
        .bridge
        .as_ref()
        .unwrap()
        .get_machine(code)
        .await
        .map_err(|e| map_service_error(e, "机器不存在", ""))?;
    check_agent_ready(&m)?;
    let url = format!("http://{}:{}{}", m.advertise_host.trim(), m.api_port, path);
    let mut req = deps.client().get(&url);
    if !query.is_empty() {
        req = req.query(query);
    }
    if !timeout.is_zero() {
        req = req.timeout(timeout);
    }
    req.send()
        .await
        .map_err(|e| CommandError::new(502, format!("连接目标 PZAgent 失败: {e}")))
}

pub(crate) async fn post_pzagent(
    deps: &Deps,
    code: &str,
    path: &str,
    body: &Value,
    timeout: Duration,
) -> CmdResult<reqwest::Response> {
    let m = deps
        .bridge
        .as_ref()
        .unwrap()
        .get_machine(code)
        .await
        .map_err(|e| map_service_error(e, "机器不存在", ""))?;
    check_agent_ready(&m)?;
    let url = format!("http://{}:{}{}", m.advertise_host.trim(), m.api_port, path);
    let mut req = deps.client().post(&url).json(body);
    if !timeout.is_zero() {
        req = req.timeout(timeout);
    }
    req.send()
        .await
        .map_err(|e| CommandError::new(502, format!("连接目标 PZAgent 失败: {e}")))
}

fn machine_target_info(m: &domain::Machine, notice: &str) -> TargetInfo {
    let mut refs = JsonMap::new();
    refs.insert("machine_code".to_string(), json!(m.machine_code));
    refs.insert("machine_path".to_string(), json!("/test/machines"));
    let mut notices = Vec::new();
    if !notice.is_empty() {
        notices.push(notice.to_string());
    }
    TargetInfo {
        items: vec![
            SummaryItem {
                label: "机器码".to_string(),
                value: json!(m.machine_code),
            },
            SummaryItem {
                label: "主机名".to_string(),
                value: json!(m.hostname),
            },
            SummaryItem {
                label: "操作系统".to_string(),
                value: json!(m.os_type),
            },
            SummaryItem {
                label: "在线状态".to_string(),
                value: json!(m.agent_status),
            },
            SummaryItem {
                label: "执行状态".to_string(),
                value: json!(m.execution_status),
            },
        ],
        refs,
        notices,
    }
}

struct MachineMaintenanceCmd(Deps);
#[async_trait]
impl Command for MachineMaintenanceCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "machine.maintenance".into(),
            domain: "machine".into(),
            label: "切换机器维护模式".into(),
            summary: "开启或关闭测试机维护模式（维护期间停止向该机器派发新任务）".into(),
            keywords: ["维护", "机器维护", "暂停调度", "maintenance"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            batchable: true,
            permission: Permission::new("POST", "/api/v1/machines/{machine_code}/maintenance"),
            form_title: "切换机器维护模式".into(),
            submit_label: "保存状态".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<Vec<FormField>> {
        let mut en_def = true;
        if let Ok(m) = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&str_val(v, "machine_code"))
            .await
        {
            en_def = m.execution_status != "maintenance";
        }
        Ok(vec![
            f_readonly("machine_code", "机器码"),
            f_switch("enabled", "开启维护模式", "运维控制", en_def, ""),
            f_text("reason", "维护原因（可选）", "运维控制", false, None, 300, ""),
        ])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定机器码", &[("machine_code", "请填写机器码")])?;
        let m = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&str_val(v, "machine_code"))
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        check_agent_ready(&m)
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let code = str_val(v, "machine_code");
        if code.is_empty() {
            return Ok(TargetInfo::default());
        }
        let m = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&code)
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        Ok(machine_target_info(&m, ""))
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少机器码", &[("machine_code", "请填写机器码")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let enabled = bool_val(p, "enabled", true);
        let resp = post_pzagent(
            &self.0,
            &code,
            "/api/v1/agent/maintenance",
            &json!({ "enabled": enabled, "reason": str_val(p, "reason") }),
            Duration::from_secs(15),
        )
        .await?;
        let status_code = resp.status();
        if !status_code.is_success() {
            let rb = resp.text().await.unwrap_or_default();
            return Err(CommandError::new(
                502,
                format!(
                    "PZAgent 维护模式切换失败 (HTTP {}): {}",
                    status_code.as_u16(),
                    rb.trim()
                ),
            ));
        }
        let exec_status = if enabled { "maintenance" } else { "idle" };
        let _ = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .update_machine_status(&code, exec_status)
            .await;
        let mut summary = JsonMap::new();
        summary.insert("machine_code".into(), json!(code));
        summary.insert("maintenance".into(), json!(enabled));
        Ok(CommandResult {
            data: Some(json!({
                "machine_code": code,
                "maintenance": enabled,
                "execution_status": exec_status,
            })),
            message: if enabled {
                "已开启维护模式"
            } else {
                "已退出维护模式"
            }
            .to_string(),
            summary,
        })
    }
}

struct MachineExecCmd(Deps);
#[async_trait]
impl Command for MachineExecCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "machine.exec".into(),
            domain: "machine".into(),
            label: "在测试机执行远程命令".into(),
            summary: "通过 PZAgent 在目标测试机同步执行 Shell 命令并返回截断后的输出与退出码".into(),
            keywords: [
                "执行命令",
                "终端",
                "shell",
                "cmd",
                "powershell",
                "bash",
                "远程调试",
                "exec",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            mode: MODE_WRITE.into(),
            danger: true,
            permission: Permission::new("POST", "/api/v1/machines/{machine_code}/debug/commands"),
            form_title: "在测试机执行远程命令".into(),
            submit_label: "确认执行".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<Vec<FormField>> {
        let mut def_sh = "auto";
        let mut sh_opts = shell_mode_options();
        if let Ok(m) = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&str_val(v, "machine_code"))
            .await
        {
            let lower = m.os_type.trim().to_ascii_lowercase();
            if lower.starts_with("win") {
                def_sh = "cmd";
                sh_opts = vec![
                    opt("cmd", "CMD"),
                    opt("powershell", "PowerShell"),
                    opt("auto", "自动"),
                ];
            } else if !lower.is_empty() {
                def_sh = "bash";
                sh_opts = vec![
                    opt("bash", "Bash"),
                    opt("sh", "sh"),
                    opt("powershell", "PowerShell (pwsh)"),
                    opt("auto", "自动"),
                ];
            }
        }
        Ok(vec![
            f_readonly("machine_code", "机器码"),
            f_choice(
                "shell",
                "命令行模式",
                WIDGET_SELECT,
                "命令配置",
                true,
                Some(json!(def_sh)),
                sh_opts,
                "",
            ),
            f_text("cwd", "工作目录（可选）", "命令配置", false, None, 500, ""),
            f_num(
                "timeout_seconds",
                "超时秒数",
                "命令配置",
                false,
                Some(json!(MACHINE_EXEC_DEFAULT_TIMEOUT)),
                true,
                Some(1.0),
                Some(MACHINE_EXEC_MAX_TIMEOUT as f64),
                "",
            ),
            f_area(
                "command",
                "执行命令 / 多行脚本",
                "命令配置",
                true,
                None,
                10000,
                "",
            ),
        ])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定机器码", &[("machine_code", "请填写机器码")])?;
        let m = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&str_val(v, "machine_code"))
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        check_agent_ready(&m)
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let code = str_val(v, "machine_code");
        if code.is_empty() {
            return Ok(TargetInfo::default());
        }
        let m = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&code)
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        let mut ti = machine_target_info(
            &m,
            "将在目标测试机真实执行该命令，请确认脚本内容安全无误。",
        );
        if m.execution_status.eq_ignore_ascii_case("busy") {
            ti.notices.push(
                "注意：目标测试机当前正在运行测试任务（busy），执行远程命令可能影响正在运行的测试现场。"
                    .to_string(),
            );
        }
        Ok(ti)
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "远程命令参数不合法",
            &[("machine_code", "请填写机器码"), ("command", "请填写执行命令")],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let timeout_secs = clamp_int(
            int_val(p, "timeout_seconds", MACHINE_EXEC_DEFAULT_TIMEOUT),
            1,
            MACHINE_EXEC_MAX_TIMEOUT,
            MACHINE_EXEC_DEFAULT_TIMEOUT,
        );
        let shell_norm = domain::normalize_shell(&str_val(p, "shell"));
        let mut req_body = json!({
            "command": raw_str_val(p, "command"),
            "timeout_seconds": timeout_secs,
            "shell": or_str(shell_norm, "auto"),
        });
        let cwd = str_val(p, "cwd");
        if !cwd.is_empty() {
            req_body["cwd"] = json!(cwd);
        }
        let resp = post_pzagent(
            &self.0,
            &code,
            "/api/v1/agent/debug/commands",
            &req_body,
            Duration::from_secs((timeout_secs + 15) as u64),
        )
        .await?;
        let status = resp.status();
        let body_text = resp.text().await.unwrap_or_default();
        if status != reqwest::StatusCode::OK {
            let short: String = body_text.trim().chars().take(2048).collect();
            return Err(CommandError::new(
                502,
                format!(
                    "PZAgent 调试命令请求失败 (HTTP {}): {}",
                    status.as_u16(),
                    short
                ),
            ));
        }

        let mut exec_id = String::new();
        let mut rc: Option<i32> = None;
        let mut timed_out = false;
        let mut killed = false;
        let mut errs: Vec<String> = Vec::new();
        let mut out = String::new();

        for raw_line in body_text.lines() {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            let Ok(Value::Object(evt)) = serde_json::from_str::<Value>(line) else {
                out.push_str(line);
                out.push('\n');
                continue;
            };
            match str_val(&evt, "type").as_str() {
                "started" => exec_id = str_val(&evt, "execution_id"),
                "stdout" | "stderr" => out.push_str(&raw_str_val(&evt, "data")),
                "error" => {
                    let msg = {
                        let m = str_val(&evt, "message");
                        if m.is_empty() {
                            "执行错误".to_string()
                        } else {
                            m
                        }
                    };
                    out.push('\n');
                    out.push_str(&msg);
                    out.push('\n');
                    errs.push(msg);
                }
                "exit" => {
                    if let Some(n) = evt.get("return_code").and_then(parse_number) {
                        rc = Some(n as i32);
                    }
                }
                "done" => {
                    timed_out = bool_val(&evt, "timed_out", false);
                    killed = bool_val(&evt, "killed", false);
                }
                _ => {}
            }
        }

        let chars: Vec<char> = out.chars().collect();
        let (text, truncated) = if chars.len() > MACHINE_EXEC_MAX_OUTPUT_RUNES {
            let half = MACHINE_EXEC_MAX_OUTPUT_RUNES / 2;
            let omitted = chars.len() - half * 2;
            let head: String = chars[..half].iter().collect();
            let tail: String = chars[chars.len() - half..].iter().collect();
            (format!("{head}\n…（中间省略 {omitted} 个字符）…\n{tail}"), true)
        } else {
            (out, false)
        };

        let ok = errs.is_empty() && !timed_out && !killed && rc == Some(0);
        let mut summary = JsonMap::new();
        summary.insert("machine_code".into(), json!(code));
        summary.insert("succeeded".into(), json!(ok));
        summary.insert("return_code".into(), json!(rc));

        Ok(CommandResult {
            data: Some(json!({
                "machine_code": code,
                "execution_id": exec_id,
                "succeeded": ok,
                "return_code": rc,
                "timed_out": timed_out,
                "killed": killed,
                "errors": errs,
                "truncated": truncated,
                "output": text,
            })),
            message: format!("远程命令执行完成（succeeded={ok}）"),
            summary,
        })
    }
}

struct MachineUpdateCmd(Deps);
#[async_trait]
impl Command for MachineUpdateCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "machine.update".into(),
            domain: "machine".into(),
            label: "编辑测试机信息".into(),
            summary: "更新测试机展示名、备注及所属项目列表".into(),
            keywords: ["编辑机器", "机器名称", "机器备注", "machine update"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            batchable: true,
            permission: Permission::new("PUT", "/api/v1/machines/{machine_code}"),
            form_title: "编辑测试机".into(),
            submit_label: "保存".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<Vec<FormField>> {
        let (cur_name, cur_desc) = match self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&str_val(v, "machine_code"))
            .await
        {
            Ok(m) => (Some(json!(m.name)), Some(json!(m.description))),
            Err(_) => (None, None),
        };
        Ok(vec![
            f_readonly("machine_code", "机器码"),
            f_text("name", "展示名称", "基础信息", false, cur_name, 150, ""),
            f_area("description", "备注说明", "基础信息", false, cur_desc, 1000, ""),
        ])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定机器码", &[("machine_code", "请填写机器码")])?;
        let _ = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&str_val(v, "machine_code"))
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let code = str_val(v, "machine_code");
        if code.is_empty() {
            return Ok(TargetInfo::default());
        }
        let m = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&code)
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        Ok(machine_target_info(&m, ""))
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少机器码", &[("machine_code", "请填写机器码")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let input = UpdateMachineInput {
            name: p.contains_key("name").then(|| str_val(p, "name")),
            description: p
                .contains_key("description")
                .then(|| str_val(p, "description")),
            hci_name_locked: None,
            project_ids: p
                .contains_key("project_ids")
                .then(|| str_slice_val(p, "project_ids")),
        };
        let updated = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .update_machine(&code, input)
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        let mut summary = JsonMap::new();
        summary.insert("machine_code".into(), json!(code));
        summary.insert("name".into(), json!(updated.display_name()));
        Ok(CommandResult {
            data: serde_json::to_value(&updated).ok(),
            message: "测试机信息已更新".to_string(),
            summary,
        })
    }
}

struct MachineDeleteCmd(Deps);
#[async_trait]
impl Command for MachineDeleteCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "machine.delete".into(),
            domain: "machine".into(),
            label: "删除测试机".into(),
            summary: "删除测试机记录；若为超融合动态克隆机，将一并彻底删除超融合上的虚拟机（不进入回收站；有活跃任务时拒绝删除）".into(),
            keywords: ["删除机器", "移除测试机", "delete machine"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            danger: true,
            batchable: true,
            permission: Permission::new("DELETE", "/api/v1/machines/{machine_code}"),
            form_title: "确认删除测试机".into(),
            submit_label: "确认删除".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![f_readonly("machine_code", "机器码")])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定机器码", &[("machine_code", "请填写机器码")])?;
        let _ = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&str_val(v, "machine_code"))
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let code = str_val(v, "machine_code");
        if code.is_empty() {
            return Ok(TargetInfo::default());
        }
        let m = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&code)
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        let notice = if m.hci_is_cloned && m.is_hci_managed() {
            "该机器为超融合动态克隆机，删除后将断电并彻底删除超融合虚拟机（不进入回收站），同时移除平台记录与项目关联。"
        } else {
            "删除后该机器记录及项目关联将被移除。"
        };
        Ok(machine_target_info(&m, notice))
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少机器码", &[("machine_code", "请填写机器码")])
    }

    async fn execute(&self, cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let uid = cctx.user.as_ref().map(|u| u.id.as_str()).unwrap_or("");
        let hci_deleted = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .delete_machine_with_actor(&code, uid)
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        let mut summary = JsonMap::new();
        summary.insert("machine_code".into(), json!(code));
        summary.insert("hci_vm_deleted".into(), json!(hci_deleted));
        Ok(CommandResult {
            data: Some(json!({
                "machine_code": code,
                "deleted": true,
                "hci_vm_deleted": hci_deleted,
            })),
            message: if hci_deleted {
                "测试机及超融合克隆虚拟机已彻底删除".to_string()
            } else {
                "测试机已删除".to_string()
            },
            summary,
        })
    }
}

struct MachineHCIBindingCmd(Deps);
#[async_trait]
impl Command for MachineHCIBindingCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "machine.hci_binding".into(),
            domain: "machine".into(),
            label: "配置机器超融合绑定".into(),
            summary: "为测试机绑定/解绑超融合集群、虚拟机 ID 与电源策略".into(),
            keywords: ["超融合绑定", "电源策略", "hci binding", "elastic", "always_on"]
                .into_iter()
                .map(String::from)
                .collect(),
            mode: MODE_WRITE.into(),
            batchable: true,
            permission: Permission::new("PUT", "/api/v1/machines/{machine_code}/hci-binding"),
            form_title: "配置超融合绑定与电源策略".into(),
            submit_label: "保存绑定".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        let pol_opts = vec![
            opt(domain::HCI_POLICY_ELASTIC, "弹性调度 (elastic)"),
            opt(domain::HCI_POLICY_ALWAYS_ON, "常驻保护 (always_on)"),
            opt(domain::HCI_POLICY_MANUAL, "仅手动控制 (manual)"),
            opt(domain::HCI_POLICY_UNMANAGED, "未托管 (unmanaged)"),
        ];
        Ok(vec![
            f_readonly("machine_code", "机器码"),
            f_text("cluster_id", "超融合集群 ID（留空解绑）", "超融合配置", false, None, 64, ""),
            f_text("vm_id", "超融合虚拟机 ID（留空解绑）", "超融合配置", false, None, 128, ""),
            f_choice(
                "power_policy",
                "电源策略",
                WIDGET_SELECT,
                "超融合配置",
                false,
                Some(json!(domain::HCI_POLICY_ELASTIC)),
                pol_opts,
                "",
            ),
        ])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定机器码", &[("machine_code", "请填写机器码")])?;
        let _ = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&str_val(v, "machine_code"))
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let code = str_val(v, "machine_code");
        if code.is_empty() {
            return Ok(TargetInfo::default());
        }
        let m = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&code)
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        Ok(machine_target_info(&m, ""))
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少机器码", &[("machine_code", "请填写机器码")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let hci = self
            .0
            .hci
            .as_ref()
            .ok_or_else(|| CommandError::new(503, "超融合服务未启用"))?;
        let code = str_val(p, "machine_code");
        let saved = hci
            .update_machine_hci_binding(
                &code,
                MachineHCIBindingInput {
                    cluster_id: str_val(p, "cluster_id"),
                    vm_id: str_val(p, "vm_id"),
                    vm_name: str_val(p, "vm_name"),
                    power_policy: str_val(p, "power_policy"),
                    vcpu: int_val(p, "vcpu", 0),
                    memory_mb: int_val(p, "memory_mb", 0),
                },
            )
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        let mut summary = JsonMap::new();
        summary.insert("machine_code".into(), json!(code));
        summary.insert("hci_vm_id".into(), json!(saved.hci_vm_id));
        summary.insert("hci_power_policy".into(), json!(saved.hci_power_policy));
        Ok(CommandResult {
            data: serde_json::to_value(&saved).ok(),
            message: "超融合绑定已保存".to_string(),
            summary,
        })
    }
}

struct MachinePowerCmd {
    deps: Deps,
    action: &'static str, // power_on | power_off | reboot
}

#[async_trait]
impl Command for MachinePowerCmd {
    fn meta(&self) -> Meta {
        match self.action {
            "power_on" => Meta {
                id: "machine.power_on".into(),
                domain: "machine".into(),
                label: "超融合虚拟机开机".into(),
                summary: "手动拉起已绑定超融合的测试机并清除历史开机退避".into(),
                keywords: ["开机", "唤醒", "power on", "启动虚拟机"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
                mode: MODE_WRITE.into(),
                batchable: true,
                permission: Permission::new("POST", "/api/v1/machines/{machine_code}/power-on"),
                form_title: "确认拉起虚拟机".into(),
                submit_label: "立即开机".into(),
                ..Default::default()
            },
            "power_off" => Meta {
                id: "machine.power_off".into(),
                domain: "machine".into(),
                label: "超融合虚拟机关机".into(),
                summary: "对已绑定超融合且无运行中任务的测试机执行优雅关机或强制断电".into(),
                keywords: ["关机", "断电", "power off", "shutdown"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
                mode: MODE_WRITE.into(),
                danger: true,
                batchable: true,
                permission: Permission::new("POST", "/api/v1/machines/{machine_code}/power-off"),
                form_title: "确认关闭虚拟机".into(),
                submit_label: "确认关机".into(),
                ..Default::default()
            },
            _ => Meta {
                id: "machine.reboot".into(),
                domain: "machine".into(),
                label: "超融合虚拟机重启".into(),
                summary: "对已绑定超融合且无运行中任务的测试机执行优雅或强制重启".into(),
                keywords: ["重启", "reboot", "重启虚拟机"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
                mode: MODE_WRITE.into(),
                danger: true,
                batchable: true,
                permission: Permission::new("POST", "/api/v1/machines/{machine_code}/reboot"),
                form_title: "确认重启虚拟机".into(),
                submit_label: "确认重启".into(),
                ..Default::default()
            },
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        match self.action {
            "power_on" => Ok(vec![
                f_readonly("machine_code", "机器码"),
                f_text("reason", "操作原因（可选）", "电源控制", false, None, 300, ""),
            ]),
            "power_off" => Ok(vec![
                f_readonly("machine_code", "机器码"),
                f_switch("force", "强制断电（跳过 ACPI 优雅关机）", "电源控制", false, ""),
                f_text("reason", "操作原因（可选）", "电源控制", false, None, 300, ""),
            ]),
            _ => Ok(vec![
                f_readonly("machine_code", "机器码"),
                f_switch("force", "强制重启", "电源控制", false, ""),
                f_text("reason", "操作原因（可选）", "电源控制", false, None, 300, ""),
            ]),
        }
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定机器码", &[("machine_code", "请填写机器码")])?;
        let _ = self
            .deps
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&str_val(v, "machine_code"))
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let code = str_val(v, "machine_code");
        if code.is_empty() {
            return Ok(TargetInfo::default());
        }
        let m = self
            .deps
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&code)
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        let notice = if self.action == "power_off" {
            "请确认该机无未保存的手动排障现场。"
        } else {
            ""
        };
        Ok(machine_target_info(&m, notice))
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少机器码", &[("machine_code", "请填写机器码")])
    }

    async fn execute(&self, cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let hci = self
            .deps
            .hci
            .as_ref()
            .ok_or_else(|| CommandError::new(503, "超融合服务未启用"))?;
        let uid = cctx.user.as_ref().map(|u| u.id.as_str()).unwrap_or("");
        let code = str_val(p, "machine_code");
        let reason = str_val(p, "reason");
        let force = bool_val(p, "force", false);

        let (op, msg) = match self.action {
            "power_on" => (
                hci.power_on_machine(&code, &reason, uid)
                    .await
                    .map_err(|e| map_service_error(e, "机器不存在", ""))?,
                "已发送开机指令",
            ),
            "power_off" => (
                hci.power_off_machine(&code, force, &reason, uid)
                    .await
                    .map_err(|e| map_service_error(e, "机器不存在", ""))?,
                "已发送关机指令",
            ),
            _ => (
                hci.reboot_machine(&code, force, &reason, uid)
                    .await
                    .map_err(|e| map_service_error(e, "机器不存在", ""))?,
                "已发送重启指令",
            ),
        };
        let mut summary = JsonMap::new();
        summary.insert("machine_code".into(), json!(op.machine_code));
        summary.insert("operation_id".into(), json!(op.id));
        summary.insert("status".into(), json!(op.status));
        Ok(CommandResult {
            data: serde_json::to_value(&op).ok(),
            message: msg.to_string(),
            summary,
        })
    }
}

struct MachineFileWriteCmd(Deps);
#[async_trait]
impl Command for MachineFileWriteCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "machine.file_write".into(),
            domain: "machine".into(),
            label: "写入测试机文本文件".into(),
            summary: "通过 PZAgent 在目标测试机原子创建或覆盖 UTF-8 文本文件（受系统保护路径拦截）".into(),
            keywords: [
                "写文件",
                "修改配置",
                "创建文件",
                "覆盖文件",
                "write file",
                "machine file",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            mode: MODE_WRITE.into(),
            danger: true,
            permission: Permission::new("POST", "/api/v1/machines/{machine_code}/files/write"),
            form_title: "写入测试机文本文件".into(),
            submit_label: "确认写入".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![
            f_readonly("machine_code", "机器码"),
            f_text("path", "目标文件路径", "文件配置", true, None, 1000, ""),
            f_switch("overwrite", "允许覆盖已有文件", "文件配置", true, ""),
            f_switch("create_parents", "自动创建父目录", "文件配置", true, ""),
            f_area("content", "文件文本内容", "文件配置", true, None, 512 * 1024, ""),
        ])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定机器码", &[("machine_code", "请填写机器码")])?;
        let m = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&str_val(v, "machine_code"))
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        check_agent_ready(&m)
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let code = str_val(v, "machine_code");
        if code.is_empty() {
            return Ok(TargetInfo::default());
        }
        let m = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&code)
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        let mut ti = machine_target_info(
            &m,
            "将在目标测试机以原子替换方式写入文件，请仔细确认路径与内容。",
        );
        let path = str_val(v, "path");
        if !path.is_empty() {
            ti.items.push(SummaryItem {
                label: "目标路径".to_string(),
                value: json!(path),
            });
            ti.refs.insert("path".to_string(), json!(path));
        }
        let content_len = raw_str_val(v, "content").len();
        ti.items.push(SummaryItem {
            label: "写入字节数".to_string(),
            value: json!(content_len),
        });
        if m.execution_status.eq_ignore_ascii_case("busy") {
            ti.notices.push(
                "注意：目标测试机当前正在运行测试任务（busy），修改文件可能影响正在运行的测试。"
                    .to_string(),
            );
        }
        Ok(ti)
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "写文件参数不合法",
            &[("machine_code", "请填写机器码"), ("path", "请填写目标文件路径")],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let path = str_val(p, "path");
        let body = json!({
            "path": path,
            "content": raw_str_val(p, "content"),
            "overwrite": bool_val(p, "overwrite", true),
            "create_parents": bool_val(p, "create_parents", true),
        });
        let resp = post_pzagent(
            &self.0,
            &code,
            "/api/v1/agent/files/write",
            &body,
            Duration::from_secs(30),
        )
        .await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(CommandError::new(
                status.as_u16(),
                format!("写入测试机文件失败: {}", text.trim()),
            ));
        }
        let parsed: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "ok": true }));
        let mut summary = JsonMap::new();
        summary.insert("machine_code".into(), json!(code));
        summary.insert("path".into(), parsed.get("path").cloned().unwrap_or(json!(path)));
        Ok(CommandResult {
            data: Some(parsed),
            message: "测试机文件已原子写入".to_string(),
            summary,
        })
    }
}

struct MachineFileEditCmd(Deps);
#[async_trait]
impl Command for MachineFileEditCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "machine.file_edit".into(),
            domain: "machine".into(),
            label: "局部编辑测试机文本文件".into(),
            summary: "按精确文本片段替换测试机上的配置或脚本，审批前自动生成 Diff 预览".into(),
            keywords: [
                "编辑文件",
                "替换配置",
                "修改文件",
                "patch",
                "diff",
                "edit file",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            mode: MODE_WRITE.into(),
            danger: true,
            permission: Permission::new("POST", "/api/v1/machines/{machine_code}/files/edit"),
            form_title: "局部编辑测试机文件".into(),
            submit_label: "确认应用修改".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![
            f_readonly("machine_code", "机器码"),
            f_text("path", "目标文件路径", "编辑参数", true, None, 1000, ""),
            f_area("old_text", "待替换原文本", "编辑参数", true, None, 256 * 1024, ""),
            f_area("new_text", "替换后新文本", "编辑参数", false, Some(json!("")), 256 * 1024, ""),
            f_switch("replace_all", "替换全部匹配处（默认仅允许唯一匹配）", "编辑参数", false, ""),
        ])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(v, "请指定机器码", &[("machine_code", "请填写机器码")])?;
        let m = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&str_val(v, "machine_code"))
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        check_agent_ready(&m)
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let code = str_val(v, "machine_code");
        if code.is_empty() {
            return Ok(TargetInfo::default());
        }
        let m = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&code)
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        let mut ti = machine_target_info(
            &m,
            "将对目标测试机文件执行局部文本替换并保留原编码，请核对下方差异预览。",
        );
        let path = str_val(v, "path");
        let old_text = raw_str_val(v, "old_text");
        if !path.is_empty() {
            ti.items.push(SummaryItem {
                label: "目标路径".to_string(),
                value: json!(path),
            });
            ti.refs.insert("path".to_string(), json!(path));
        }
        if !path.is_empty() && !old_text.is_empty() {
            let preview_body = json!({
                "path": path,
                "old_text": old_text,
                "new_text": raw_str_val(v, "new_text"),
                "replace_all": bool_val(v, "replace_all", false),
                "dry_run": true,
            });
            if let Ok(resp) = post_pzagent(
                &self.0,
                &code,
                "/api/v1/agent/files/edit",
                &preview_body,
                Duration::from_secs(10),
            )
            .await
            {
                let status = resp.status();
                if let Ok(val) = resp.json::<Value>().await {
                    if status.is_success() {
                        if let Some(diff) = val.get("diff_preview").and_then(Value::as_str) {
                            ti.refs.insert("diff_preview".to_string(), json!(diff));
                        }
                        if let Some(reps) = val.get("replacements").and_then(Value::as_u64) {
                            ti.items.push(SummaryItem {
                                label: "预计替换次数".to_string(),
                                value: json!(reps),
                            });
                        }
                        if let Some(enc) = val.get("encoding").and_then(Value::as_str) {
                            ti.items.push(SummaryItem {
                                label: "原文件编码".to_string(),
                                value: json!(enc),
                            });
                        }
                    } else if let Some(msg) = val.get("message").and_then(Value::as_str) {
                        ti.notices.push(format!("差异预检提示：{msg}"));
                    }
                }
            }
        }
        if m.execution_status.eq_ignore_ascii_case("busy") {
            ti.notices.push(
                "注意：目标测试机当前正在运行测试任务（busy），编辑文件可能影响正在运行的测试。"
                    .to_string(),
            );
        }
        Ok(ti)
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "编辑文件参数不合法",
            &[
                ("machine_code", "请填写机器码"),
                ("path", "请填写目标文件路径"),
                ("old_text", "请填写待替换的原文本"),
            ],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let path = str_val(p, "path");
        let body = json!({
            "path": path,
            "old_text": raw_str_val(p, "old_text"),
            "new_text": raw_str_val(p, "new_text"),
            "replace_all": bool_val(p, "replace_all", false),
            "dry_run": false,
        });
        let resp = post_pzagent(
            &self.0,
            &code,
            "/api/v1/agent/files/edit",
            &body,
            Duration::from_secs(30),
        )
        .await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(CommandError::new(
                status.as_u16(),
                format!("编辑测试机文件失败: {}", text.trim()),
            ));
        }
        let parsed: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "ok": true }));
        let mut summary = JsonMap::new();
        summary.insert("machine_code".into(), json!(code));
        summary.insert("path".into(), parsed.get("path").cloned().unwrap_or(json!(path)));
        if let Some(reps) = parsed.get("replacements") {
            summary.insert("replacements".into(), reps.clone());
        }
        Ok(CommandResult {
            data: Some(parsed),
            message: "测试机文件局部替换已完成".to_string(),
            summary,
        })
    }
}

pub fn machine_commands(deps: &Deps) -> Vec<Arc<dyn Command>> {
    vec![
        Arc::new(MachineMaintenanceCmd(deps.clone())),
        Arc::new(MachineExecCmd(deps.clone())),
        Arc::new(MachineFileWriteCmd(deps.clone())),
        Arc::new(MachineFileEditCmd(deps.clone())),
        Arc::new(MachineUpdateCmd(deps.clone())),
        Arc::new(MachineDeleteCmd(deps.clone())),
        Arc::new(MachineHCIBindingCmd(deps.clone())),
        Arc::new(MachinePowerCmd {
            deps: deps.clone(),
            action: "power_on",
        }),
        Arc::new(MachinePowerCmd {
            deps: deps.clone(),
            action: "power_off",
        }),
        Arc::new(MachinePowerCmd {
            deps: deps.clone(),
            action: "reboot",
        }),
    ]
}
