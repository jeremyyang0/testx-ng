use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

use super::agent_http::{
    check_agent_ready, machine_target_info, post_pzagent, MACHINE_EXEC_DEFAULT_TIMEOUT,
    MACHINE_EXEC_MAX_OUTPUT_RUNES, MACHINE_EXEC_MAX_TIMEOUT,
};
use crate::command::ops_core::shell_mode_options;
use crate::command::{
    bool_val, clamp_int, f_area, f_choice, f_num, f_readonly, f_switch, f_text, int_val,
    map_service_error, opt, or_str, parse_bool_string, parse_number, raw_str_val, require_fields,
    str_slice_val, str_val, CmdResult, Command, CommandContext, CommandError, CommandResult, Deps,
    FormField, JsonMap, Meta, Permission, TargetInfo, MODE_WRITE, WIDGET_MULTISELECT,
    WIDGET_SELECT,
};
use crate::domain;
use crate::service::{MachineHCIBindingInput, UpdateMachineInput};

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
            f_text(
                "reason",
                "维护原因（可选）",
                "运维控制",
                false,
                None,
                300,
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
        let body_text = resp.text().await.unwrap_or_default();
        if !status_code.is_success() {
            return Err(CommandError::new(
                502,
                format!(
                    "PZAgent 维护模式切换失败 (HTTP {}): {}",
                    status_code.as_u16(),
                    body_text.trim()
                ),
            ));
        }
        let mut parsed = serde_json::from_str::<Value>(&body_text).unwrap_or_else(|_| json!({}));
        let actual_enabled = parsed
            .get("maintenance")
            .and_then(Value::as_bool)
            .unwrap_or(enabled);
        let exec_status = if actual_enabled {
            "maintenance"
        } else {
            "idle"
        };
        let _ = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .update_machine_status(&code, exec_status)
            .await;
        if let Some(obj) = parsed.as_object_mut() {
            obj.entry("machine_code".to_string())
                .or_insert_with(|| json!(code));
            obj.insert("maintenance".to_string(), json!(actual_enabled));
            obj.entry("execution_status".to_string())
                .or_insert_with(|| json!(exec_status));
        } else {
            parsed = json!({
                "machine_code": code,
                "maintenance": actual_enabled,
                "execution_status": exec_status,
            });
        }
        let mut summary = JsonMap::new();
        summary.insert("machine_code".into(), json!(code));
        summary.insert("maintenance".into(), json!(actual_enabled));
        Ok(CommandResult {
            data: Some(parsed),
            message: if actual_enabled {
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
            summary: "通过 PZAgent 在目标测试机同步执行 Shell 命令并返回截断后的输出与退出码"
                .into(),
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
            f_text(
                "cwd",
                "工作目录（可选）",
                "命令配置",
                false,
                None,
                500,
                "相对路径基于 PZAgent workspace；排查任务请填 execution_pipeline.effective_cwd_relative（对应任务项目目录）",
            ),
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
                "复现前须位于项目目录，先理解并检查任务 setup 准备的环境（缺失则补齐、已有则复用/激活），严格使用任务驱动框架（非 pytest 严禁改用 pytest）",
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
        let mut ti =
            machine_target_info(&m, "将在目标测试机真实执行该命令，请确认脚本内容安全无误。");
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
            &[
                ("machine_code", "请填写机器码"),
                ("command", "请填写执行命令"),
            ],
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
            (
                format!("{head}\n…（中间省略 {omitted} 个字符）…\n{tail}"),
                true,
            )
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

    async fn fields(&self, cctx: &CommandContext, v: &JsonMap) -> CmdResult<Vec<FormField>> {
        let bridge = self.0.bridge.as_ref().unwrap();
        let uid = cctx.effective_user_id();
        let (cur_name, cur_desc, cur_locked, cur_pids) =
            match bridge.get_machine(&str_val(v, "machine_code")).await {
                Ok(raw) => {
                    let m = bridge.enrich_machine(uid, raw.clone()).await.unwrap_or(raw);
                    (
                        Some(json!(m.name)),
                        Some(json!(m.description)),
                        m.hci_name_locked,
                        Some(json!(m.project_ids)),
                    )
                }
                Err(_) => (None, None, false, None),
            };
        let proj_opts = bridge
            .list_projects()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|p| opt(p.id, &p.name))
            .collect();
        Ok(vec![
            f_readonly("machine_code", "机器码"),
            f_text("name", "展示名称", "基础信息", false, cur_name, 150, ""),
            f_area(
                "description",
                "备注说明",
                "基础信息",
                false,
                cur_desc,
                1000,
                "",
            ),
            f_switch(
                "hci_name_locked",
                "锁定展示名（禁止超融合同步自动覆盖）",
                "基础信息",
                cur_locked,
                "",
            ),
            f_choice(
                "project_ids",
                "所属项目",
                WIDGET_MULTISELECT,
                "项目关联",
                false,
                cur_pids,
                proj_opts,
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

    async fn execute(&self, cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let hci_name_locked = p
            .get("hci_name_locked")
            .filter(|v| !v.is_null())
            .and_then(|v| v.as_bool().or_else(|| parse_bool_string(v)));
        let input = UpdateMachineInput {
            name: p
                .get("name")
                .filter(|v| !v.is_null())
                .map(|_| str_val(p, "name")),
            description: p
                .get("description")
                .filter(|v| !v.is_null())
                .map(|_| str_val(p, "description")),
            hci_name_locked,
            project_ids: p
                .get("project_ids")
                .filter(|v| !v.is_null())
                .map(|_| str_slice_val(p, "project_ids")),
        };
        let uid = cctx.effective_user_id();
        let updated = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .update_machine_with_actor(&code, input, uid)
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
        let uid = cctx.effective_user_id();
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
            keywords: [
                "超融合绑定",
                "电源策略",
                "hci binding",
                "elastic",
                "always_on",
            ]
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

    async fn fields(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<Vec<FormField>> {
        let pol_opts = vec![
            opt(domain::HCI_POLICY_ELASTIC, "弹性调度 (elastic)"),
            opt(domain::HCI_POLICY_ALWAYS_ON, "常驻保护 (always_on)"),
            opt(domain::HCI_POLICY_MANUAL, "仅手动控制 (manual)"),
            opt(domain::HCI_POLICY_UNMANAGED, "未托管 (unmanaged)"),
        ];
        let (cur_cluster, cur_vm_id, cur_vm_name, cur_policy, cur_vcpu, cur_mem) = match self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&str_val(v, "machine_code"))
            .await
        {
            Ok(m) => (
                Some(json!(m.hci_cluster_id)),
                Some(json!(m.hci_vm_id)),
                Some(json!(m.hci_vm_name)),
                Some(json!(or_str(
                    &m.hci_power_policy,
                    domain::HCI_POLICY_ELASTIC
                ))),
                Some(json!(m.hci_vcpu)),
                Some(json!(m.hci_memory_mb)),
            ),
            Err(_) => (
                None,
                None,
                None,
                Some(json!(domain::HCI_POLICY_ELASTIC)),
                None,
                None,
            ),
        };
        Ok(vec![
            f_readonly("machine_code", "机器码"),
            f_text(
                "cluster_id",
                "超融合集群 ID（留空解绑）",
                "超融合配置",
                false,
                cur_cluster,
                64,
                "",
            ),
            f_text(
                "vm_id",
                "超融合虚拟机 ID（留空解绑）",
                "超融合配置",
                false,
                cur_vm_id,
                128,
                "",
            ),
            f_text(
                "vm_name",
                "超融合虚拟机名称（可选）",
                "超融合配置",
                false,
                cur_vm_name,
                150,
                "",
            ),
            f_choice(
                "power_policy",
                "电源策略",
                WIDGET_SELECT,
                "超融合配置",
                false,
                cur_policy,
                pol_opts,
                "",
            ),
            f_num(
                "vcpu",
                "vCPU 核数（可选）",
                "超融合配置",
                false,
                cur_vcpu,
                true,
                Some(0.0),
                Some(256.0),
                "",
            ),
            f_num(
                "memory_mb",
                "内存大小 MB（可选）",
                "超融合配置",
                false,
                cur_mem,
                true,
                Some(0.0),
                Some(1048576.0),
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

    async fn execute(&self, cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let hci = self
            .0
            .hci
            .as_ref()
            .ok_or_else(|| CommandError::new(503, "超融合服务未启用"))?;
        let code = str_val(p, "machine_code");
        let mut saved = hci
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
        if let Some(ref bridge) = self.0.bridge {
            let uid = cctx.effective_user_id();
            if let Ok(enriched) = bridge.enrich_machine(uid, saved.clone()).await {
                saved = enriched;
            }
        }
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
                f_text(
                    "reason",
                    "操作原因（可选）",
                    "电源控制",
                    false,
                    None,
                    300,
                    "",
                ),
            ]),
            "power_off" => Ok(vec![
                f_readonly("machine_code", "机器码"),
                f_switch(
                    "force",
                    "强制断电（跳过 ACPI 优雅关机）",
                    "电源控制",
                    false,
                    "",
                ),
                f_text(
                    "reason",
                    "操作原因（可选）",
                    "电源控制",
                    false,
                    None,
                    300,
                    "",
                ),
            ]),
            _ => Ok(vec![
                f_readonly("machine_code", "机器码"),
                f_switch("force", "强制重启", "电源控制", false, ""),
                f_text(
                    "reason",
                    "操作原因（可选）",
                    "电源控制",
                    false,
                    None,
                    300,
                    "",
                ),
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
        let uid = cctx.effective_user_id();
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

pub(super) fn core_machine_commands(deps: &Deps) -> Vec<Arc<dyn Command>> {
    vec![
        Arc::new(MachineMaintenanceCmd(deps.clone())),
        Arc::new(MachineExecCmd(deps.clone())),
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
