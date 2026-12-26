use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

use super::agent_http::{check_agent_ready, machine_target_info, post_pzagent};
use crate::command::{
    bool_val, f_area, f_readonly, f_switch, f_text, map_service_error, raw_str_val, require_fields,
    str_val, CmdResult, Command, CommandContext, CommandError, CommandResult, Deps, FormField,
    JsonMap, Meta, Permission, SummaryItem, TargetInfo, MODE_WRITE,
};

struct MachineFileWriteCmd(Deps);
#[async_trait]
impl Command for MachineFileWriteCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "machine.file_write".into(),
            domain: "machine".into(),
            label: "写入测试机文本文件".into(),
            summary: "通过 PZAgent 在目标测试机原子创建或覆盖 UTF-8 文本文件（受系统保护路径拦截）"
                .into(),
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
            f_area(
                "content",
                "文件文本内容",
                "文件配置",
                true,
                None,
                512 * 1024,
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
            &[
                ("machine_code", "请填写机器码"),
                ("path", "请填写目标文件路径"),
            ],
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
        summary.insert(
            "path".into(),
            parsed.get("path").cloned().unwrap_or(json!(path)),
        );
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
            f_area(
                "old_text",
                "待替换原文本",
                "编辑参数",
                true,
                None,
                256 * 1024,
                "",
            ),
            f_area(
                "new_text",
                "替换后新文本",
                "编辑参数",
                false,
                Some(json!("")),
                256 * 1024,
                "",
            ),
            f_switch(
                "replace_all",
                "替换全部匹配处（默认仅允许唯一匹配）",
                "编辑参数",
                false,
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
        summary.insert(
            "path".into(),
            parsed.get("path").cloned().unwrap_or(json!(path)),
        );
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

pub(super) fn file_machine_commands(deps: &Deps) -> Vec<Arc<dyn Command>> {
    vec![
        Arc::new(MachineFileWriteCmd(deps.clone())),
        Arc::new(MachineFileEditCmd(deps.clone())),
    ]
}
