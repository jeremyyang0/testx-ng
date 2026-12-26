use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::command::{
    f_area, f_choice, f_num, f_readonly, f_switch, f_text, map_service_error, opt, require_fields,
    str_val, CmdResult, Command, CommandContext, CommandError, CommandResult, Deps, FormField,
    JsonMap, Meta, OptionItem, Permission, SummaryItem, TargetInfo, MODE_WRITE, WIDGET_MULTISELECT,
    WIDGET_SELECT,
};
use crate::domain;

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

// --- Project Commands ---

async fn project_base_fields(
    deps: &Deps,
    ex: Option<&domain::Project>,
) -> CmdResult<Vec<FormField>> {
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
    let (name_def, desc_def, repo_def, types_def, dist_def, fail_def, cov_def) = if let Some(e) = ex
    {
        if !e.framework_name.is_empty() {
            def_fw = e.framework_name.clone();
        }
        (
            Some(json!(e.name)),
            Some(json!(e.description)),
            Some(json!(e.repository)),
            Some(json!(e.project_types)),
            e.support_distributed,
            e.require_failure_handling,
            e.automation_coverage,
        )
    } else {
        (None, None, None, None, false, true, 0.0)
    };

    Ok(vec![
        f_text("name", "项目名称", "基础信息", true, name_def, 120, ""),
        f_area(
            "description",
            "项目描述",
            "基础信息",
            false,
            desc_def,
            2000,
            "",
        ),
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
        f_switch(
            "support_distributed",
            "支持分布式运行",
            "运行设置",
            dist_def,
            "",
        ),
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
    let has_explicit_machine_codes = p.get("machine_codes").is_some_and(|v| !v.is_null());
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
        bridge
            .update_project_fields(proj, has_explicit_machine_codes)
            .await
    } else {
        bridge.create_project(proj).await
    }
    .map_err(|e| {
        map_service_error(
            e,
            if is_update {
                "项目不存在"
            } else {
                "关联框架不存在"
            },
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
            summary: "创建自动化测试项目，绑定测试框架、代码仓库与分布式设置（机器关联请在测试机配置中绑定）".into(),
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
            &[
                ("name", "请填写项目名称"),
                ("framework_name", "请选择测试框架"),
            ],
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
            summary: "修改项目名称、代码仓库、绑定的测试框架及分布式设置（保留已在机器配置中绑定的机器池）".into(),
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
