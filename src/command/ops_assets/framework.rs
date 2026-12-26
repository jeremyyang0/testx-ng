use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use crate::command::ops_core::shell_mode_options;
use crate::command::{
    bool_val, f_area, f_choice, f_num, f_readonly, f_switch, f_text, map_service_error, opt,
    or_str, parse_bool_string, parse_number, raw_str_val, require_fields, str_val, value_to_string,
    CmdResult, Command, CommandContext, CommandError, CommandResult, Deps, FormField, JsonMap,
    Meta, OptionItem, Permission, SummaryItem, TargetInfo, MODE_WRITE, WIDGET_RADIO, WIDGET_SELECT,
};
use crate::domain;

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
        f_text(
            "display_name",
            "展示名称",
            "基础信息",
            true,
            disp_def,
            150,
            "",
        ),
        f_area(
            "description",
            "框架描述",
            "基础信息",
            false,
            desc_def,
            2000,
            "",
        ),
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
        f_area(
            "run_command",
            "执行命令模板",
            "执行配方",
            true,
            run_def,
            4000,
            "",
        ),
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
    let (
        key_def,
        lbl_def,
        desc_def,
        ft_def,
        stage_def,
        req_def,
        clr_def,
        sort_def,
        opts_def,
        def_def,
    ) = if let Some(p) = ex {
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

    let mut opts_f = f_area(
        "options_text",
        "候选项（每行一个）",
        "",
        false,
        opts_def,
        5000,
        "",
    );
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
            &[
                ("name", "请填写框架标识"),
                ("display_name", "请填写展示名称"),
            ],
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
        out.insert(
            "is_active".into(),
            json!(bool_val(&v, "is_active", ex.is_active)),
        );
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
            &[
                ("name", "请填写框架标识"),
                ("display_name", "请填写展示名称"),
            ],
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
            require_fields(v, "请指定框架标识", &[("framework_name", "请填写框架标识")])?;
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

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        if self.op == "delete" {
            return require_fields(
                p,
                "框架参数校验未通过",
                &[
                    ("framework_name", "请填写框架标识"),
                    ("key", "请填写参数键"),
                ],
            );
        }
        require_fields(
            p,
            "框架参数校验未通过",
            &[("framework_name", "请填写框架标识")],
        )?;
        if let Some(param_obj) = p.get("param").and_then(Value::as_object) {
            if self.op == "create" {
                require_fields(param_obj, "框架参数校验未通过", &[("key", "请填写参数键")])?;
            } else if str_val(p, "key").is_empty() && str_val(param_obj, "key").is_empty() {
                return Err(CommandError::field_error(
                    422,
                    "框架参数校验未通过",
                    BTreeMap::from([("key".to_string(), "请填写参数键".to_string())]),
                ));
            }
            return Ok(());
        }
        require_fields(
            p,
            "框架参数校验未通过",
            &[("key", "请填写参数键"), ("label", "请填写参数展示名")],
        )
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
