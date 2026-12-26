use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

use super::agent_http::{
    check_agent_ready, delete_pzagent, encode_uri_segment, machine_target_info,
    map_pzagent_terminal_http_error, post_pzagent, MACHINE_EXEC_DEFAULT_TIMEOUT,
    MACHINE_EXEC_MAX_OUTPUT_RUNES, MACHINE_EXEC_MAX_TIMEOUT,
};
use crate::command::{
    bool_val, clamp_int, f_area, f_choice, f_num, f_readonly, f_switch, f_text, int_val,
    map_service_error, opt, parse_number, raw_str_val, require_fields, str_val, CmdResult, Command,
    CommandContext, CommandError, CommandResult, Deps, FormField, JsonMap, Meta, Permission,
    SummaryItem, TargetInfo, MODE_WRITE, WIDGET_SELECT,
};

struct MachineTerminalOpenCmd(Deps);
#[async_trait]
impl Command for MachineTerminalOpenCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "machine.terminal_open".into(),
            domain: "machine".into(),
            label: "打开测试机持久化交互终端".into(),
            summary: "通过 PZAgent 在目标测试机启动持久化伪终端（Windows ConPTY / Win7 兼容 Pipe / Linux POSIX PTY），支持跨命令保留 cd、环境变量、虚拟环境与实时按键交互".into(),
            keywords: [
                "打开终端",
                "交互终端",
                "伪终端",
                "pty",
                "conpty",
                "terminal",
                "shell",
                "持续会话",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            mode: MODE_WRITE.into(),
            danger: true,
            permission: Permission::new("POST", "/api/v1/machines/{machine_code}/terminal"),
            form_title: "打开测试机交互终端".into(),
            submit_label: "打开终端".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<Vec<FormField>> {
        let mut def_sh = "auto";
        let mut sh_opts = vec![
            opt("auto", "自动（Windows 默认 PowerShell，Linux 默认 Bash）"),
            opt("powershell", "PowerShell"),
            opt("cmd", "CMD"),
            opt("pwsh", "PowerShell Core (pwsh)"),
            opt("bash", "Bash"),
            opt("sh", "sh"),
        ];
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
                def_sh = "powershell";
                sh_opts = vec![
                    opt("powershell", "PowerShell"),
                    opt("cmd", "CMD"),
                    opt("pwsh", "PowerShell Core (pwsh)"),
                    opt("auto", "自动"),
                ];
            } else if !lower.is_empty() {
                def_sh = "bash";
                sh_opts = vec![opt("bash", "Bash"), opt("sh", "sh"), opt("auto", "自动")];
            }
        }
        Ok(vec![
            f_readonly("machine_code", "机器码"),
            f_choice(
                "shell",
                "终端 Shell",
                WIDGET_SELECT,
                "终端配置",
                false,
                Some(json!(def_sh)),
                sh_opts,
                "",
            ),
            f_text(
                "cwd",
                "初始工作目录（可选）",
                "终端配置",
                false,
                None,
                500,
                "相对路径基于 PZAgent workspace；排查任务请优先传 execution_pipeline.effective_cwd_relative 进入对应项目目录",
            ),
            f_num(
                "cols",
                "列宽（可选）",
                "终端配置",
                false,
                Some(json!(220)),
                true,
                Some(20.0),
                Some(500.0),
                "",
            ),
            f_num(
                "rows",
                "行数（可选）",
                "终端配置",
                false,
                Some(json!(48)),
                true,
                Some(5.0),
                Some(200.0),
                "",
            ),
            f_num(
                "idle_timeout_secs",
                "空闲自动回收秒数（默认 1800）",
                "终端配置",
                false,
                Some(json!(1800)),
                true,
                Some(60.0),
                Some(7200.0),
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
        if m.agent_status.eq_ignore_ascii_case("offline") {
            return Err(CommandError::new(
                502,
                "目标测试机当前离线，无法打开交互终端",
            ));
        }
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
            "将在目标测试机启动常驻交互式终端会话，闲置超时后自动回收进程树。",
        );
        if m.execution_status.eq_ignore_ascii_case("busy") {
            ti.notices.push(
                "注意：目标测试机当前正在运行测试任务（busy），开启终端操作可能影响正在运行的测试现场。"
                    .to_string(),
            );
        }
        Ok(ti)
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少机器码", &[("machine_code", "请填写机器码")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let m = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&code)
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        if m.agent_status.eq_ignore_ascii_case("offline") {
            return Err(CommandError::new(
                502,
                "目标测试机当前离线，无法打开交互终端",
            ));
        }
        let mut body = json!({});
        let shell = str_val(p, "shell");
        if !shell.is_empty() {
            body["shell"] = json!(shell);
        }
        let cwd = str_val(p, "cwd");
        if !cwd.is_empty() {
            body["cwd"] = json!(cwd);
        }
        if let Some(cols) = p.get("cols").and_then(parse_number) {
            body["cols"] = json!(clamp_int(cols as i32, 20, 500, 220));
        }
        if let Some(rows) = p.get("rows").and_then(parse_number) {
            body["rows"] = json!(clamp_int(rows as i32, 5, 200, 48));
        }
        let idle_secs = if let Some(idle) = p.get("idle_timeout_secs").and_then(parse_number) {
            let clamped = clamp_int(idle as i32, 60, 7200, 1800);
            body["idle_timeout_secs"] = json!(clamped);
            clamped
        } else {
            1800
        };

        let resp = post_pzagent(
            &self.0,
            &code,
            "/api/v1/agent/terminal/sessions",
            &body,
            Duration::from_secs(20),
        )
        .await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(map_pzagent_terminal_http_error(
                status,
                &text,
                "打开交互终端",
            ));
        }
        if let Some(ref hci) = self.0.hci {
            hci.console_proxy()
                .touch_machine_activity(&code, Duration::from_secs(idle_secs.min(600) as u64))
                .await;
        }
        let mut parsed: Value = serde_json::from_str(&text)
            .map_err(|e| CommandError::new(502, format!("解析 PZAgent 返回失败: {e}")))?;
        if let Some(obj) = parsed.as_object_mut() {
            obj.insert("machine_code".into(), json!(code));
        }
        let sid = parsed
            .get("session_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let mut summary = JsonMap::new();
        summary.insert("machine_code".into(), json!(code));
        summary.insert("session_id".into(), json!(sid));
        if let Some(sh) = parsed.get("shell") {
            summary.insert("shell".into(), sh.clone());
        }
        if let Some(mode) = parsed.get("mode") {
            summary.insert("mode".into(), mode.clone());
        }
        Ok(CommandResult {
            data: Some(parsed),
            message: format!("交互终端会话已打开 (session_id={sid})"),
            summary,
        })
    }
}

struct MachineTerminalExecCmd(Deps);
#[async_trait]
impl Command for MachineTerminalExecCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "machine.terminal_exec".into(),
            domain: "machine".into(),
            label: "在交互终端中执行命令".into(),
            summary: "在已打开的持久化交互终端会话中执行命令（完整保留 cd、环境变量、虚拟环境与真 TTY 行为），自动清洗 ANSI 转义并返回退出码与最新工作目录；超时不杀进程，可继续用 machine.terminal_send 交互或 machine.terminal_read 读取输出".into(),
            keywords: [
                "终端执行",
                "交互终端命令",
                "持久shell",
                "terminal exec",
                "pty exec",
                "复现用例",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            mode: MODE_WRITE.into(),
            danger: true,
            permission: Permission::new("POST", "/api/v1/machines/{machine_code}/terminal"),
            form_title: "在交互终端中执行命令".into(),
            submit_label: "确认执行".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![
            f_readonly("machine_code", "机器码"),
            f_text("session_id", "交互终端会话 ID", "终端参数", true, None, 128, ""),
            f_area(
                "command",
                "待执行命令 / 多行脚本",
                "终端参数",
                true,
                None,
                16384,
                "复现前须位于项目目录，先理解并检查 execution_pipeline.setup 的环境准备（缺则按 setup 补齐、有则复用/激活），严格使用任务驱动框架",
            ),
            f_num(
                "timeout_seconds",
                "等待结束超时秒数（超时不杀会话）",
                "终端参数",
                false,
                Some(json!(MACHINE_EXEC_DEFAULT_TIMEOUT)),
                true,
                Some(1.0),
                Some(MACHINE_EXEC_MAX_TIMEOUT as f64),
                "",
            ),
            f_num(
                "max_chars",
                "返回文本最大字符数（可选）",
                "终端参数",
                false,
                Some(json!(MACHINE_EXEC_MAX_OUTPUT_RUNES)),
                true,
                Some(512.0),
                Some(100000.0),
                "",
            ),
        ])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(
            v,
            "缺少必填参数",
            &[
                ("machine_code", "请填写机器码"),
                ("session_id", "请填写交互终端 session_id"),
            ],
        )?;
        let m = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&str_val(v, "machine_code"))
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        if m.agent_status.eq_ignore_ascii_case("offline") {
            return Err(CommandError::new(
                502,
                "目标测试机当前离线，无法打开交互终端",
            ));
        }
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
            "将在目标测试机的持久化交互终端内真实执行该命令，并保留其目录与环境变更。",
        );
        let sid = str_val(v, "session_id");
        if !sid.is_empty() {
            ti.items.push(SummaryItem {
                label: "终端会话".to_string(),
                value: json!(sid),
            });
        }
        if m.execution_status.eq_ignore_ascii_case("busy") {
            ti.notices.push(
                "注意：目标测试机当前正在运行测试任务（busy），执行命令可能影响正在运行的测试现场。"
                    .to_string(),
            );
        }
        Ok(ti)
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "交互终端命令参数不合法",
            &[
                ("machine_code", "请填写机器码"),
                ("session_id", "请填写 session_id"),
                ("command", "请填写执行命令"),
            ],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let sid = str_val(p, "session_id");
        let timeout_secs = clamp_int(
            int_val(p, "timeout_seconds", MACHINE_EXEC_DEFAULT_TIMEOUT),
            1,
            MACHINE_EXEC_MAX_TIMEOUT,
            MACHINE_EXEC_DEFAULT_TIMEOUT,
        );
        let mut body = json!({
            "command": raw_str_val(p, "command"),
            "timeout_seconds": timeout_secs,
        });
        if let Some(mc) = p.get("max_chars").and_then(parse_number) {
            body["max_chars"] = json!(clamp_int(
                mc as i32,
                512,
                100000,
                MACHINE_EXEC_MAX_OUTPUT_RUNES as i32
            ));
        }

        let path = format!(
            "/api/v1/agent/terminal/sessions/{}/exec",
            encode_uri_segment(&sid)
        );
        let resp = post_pzagent(
            &self.0,
            &code,
            &path,
            &body,
            Duration::from_secs((timeout_secs + 15) as u64),
        )
        .await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(map_pzagent_terminal_http_error(
                status,
                &text,
                "交互终端执行命令",
            ));
        }
        if let Some(ref hci) = self.0.hci {
            hci.console_proxy()
                .touch_machine_activity(&code, Duration::from_secs(300))
                .await;
        }
        let mut parsed: Value = serde_json::from_str(&text)
            .map_err(|e| CommandError::new(502, format!("解析 PZAgent 返回失败: {e}")))?;
        if let Some(obj) = parsed.as_object_mut() {
            obj.insert("machine_code".into(), json!(code));
        }
        let completed = parsed
            .get("completed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let succeeded = parsed
            .get("succeeded")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let rc = parsed.get("return_code").cloned().unwrap_or(Value::Null);
        let mut summary = JsonMap::new();
        summary.insert("machine_code".into(), json!(code));
        summary.insert("session_id".into(), json!(sid));
        summary.insert("completed".into(), json!(completed));
        summary.insert("succeeded".into(), json!(succeeded));
        summary.insert("return_code".into(), rc);
        Ok(CommandResult {
            data: Some(parsed),
            message: if completed {
                format!("交互终端命令执行完成（succeeded={succeeded}）")
            } else {
                "交互终端命令仍在运行或等待交互输入（会话保持存活）".to_string()
            },
            summary,
        })
    }
}

struct MachineTerminalSendCmd(Deps);
#[async_trait]
impl Command for MachineTerminalSendCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "machine.terminal_send".into(),
            domain: "machine".into(),
            label: "向交互终端发送输入或控制信号".into(),
            summary: "向正在运行或等待交互的持久化终端会话发送实时按键输入（如 y/N 确认、REPL 代码、密码输入）或控制信号（ctrl_c / ctrl_d / enter / tab / esc / 方向键），并返回最新清洗输出".into(),
            keywords: [
                "终端输入",
                "交互输入",
                "发送按键",
                "ctrl_c",
                "中断命令",
                "terminal send",
                "stdin",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            mode: MODE_WRITE.into(),
            danger: true,
            permission: Permission::new("POST", "/api/v1/machines/{machine_code}/terminal"),
            form_title: "向交互终端发送输入".into(),
            submit_label: "发送输入".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![
            f_readonly("machine_code", "机器码"),
            f_text(
                "session_id",
                "交互终端会话 ID",
                "输入参数",
                true,
                None,
                128,
                "",
            ),
            f_area(
                "input",
                "发送文本（可选）",
                "输入参数",
                false,
                None,
                8192,
                "",
            ),
            f_switch(
                "append_newline",
                "末尾自动追加回车（Enter）",
                "输入参数",
                false,
                "",
            ),
            f_choice(
                "signal",
                "控制信号 / 特殊按键（可选）",
                WIDGET_SELECT,
                "输入参数",
                false,
                None,
                vec![
                    opt("", "无"),
                    opt("ctrl_c", "Ctrl+C (中断当前前景进程)"),
                    opt("ctrl_d", "Ctrl+D (EOF)"),
                    opt("ctrl_z", "Ctrl+Z"),
                    opt("enter", "Enter (回车)"),
                    opt("tab", "Tab"),
                    opt("esc", "Esc"),
                    opt("up", "方向键 Up"),
                    opt("down", "方向键 Down"),
                    opt("left", "方向键 Left"),
                    opt("right", "方向键 Right"),
                ],
                "",
            ),
            f_num(
                "wait_ms",
                "等待响应毫秒数（默认 800，最大 30000）",
                "输入参数",
                false,
                Some(json!(800)),
                true,
                Some(0.0),
                Some(30000.0),
                "",
            ),
        ])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(
            v,
            "缺少必填参数",
            &[
                ("machine_code", "请填写机器码"),
                ("session_id", "请填写 session_id"),
            ],
        )?;
        let m = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&str_val(v, "machine_code"))
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        if m.agent_status.eq_ignore_ascii_case("offline") {
            return Err(CommandError::new(
                502,
                "目标测试机当前离线，无法打开交互终端",
            ));
        }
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
            machine_target_info(&m, "将向目标测试机的持久化交互终端写入实时按键或控制信号。");
        let sid = str_val(v, "session_id");
        if !sid.is_empty() {
            ti.items.push(SummaryItem {
                label: "终端会话".to_string(),
                value: json!(sid),
            });
        }
        let sig = str_val(v, "signal");
        if !sig.is_empty() {
            ti.items.push(SummaryItem {
                label: "控制信号".to_string(),
                value: json!(sig),
            });
        }
        Ok(ti)
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "交互终端输入参数不合法",
            &[
                ("machine_code", "请填写机器码"),
                ("session_id", "请填写 session_id"),
            ],
        )?;
        let has_input = !raw_str_val(p, "input").is_empty();
        let has_nl = bool_val(p, "append_newline", false);
        let has_sig = !str_val(p, "signal").is_empty();
        if !has_input && !has_nl && !has_sig {
            return Err(CommandError::new(
                422,
                "至少需要提供 input、append_newline=true 或 signal 之一",
            ));
        }
        Ok(())
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let sid = str_val(p, "session_id");
        let wait_ms = clamp_int(int_val(p, "wait_ms", 800), 0, 30000, 800);
        let mut body = json!({
            "append_newline": bool_val(p, "append_newline", false),
            "wait_ms": wait_ms,
        });
        let input = raw_str_val(p, "input");
        if !input.is_empty() {
            body["input"] = json!(input);
        }
        let signal = str_val(p, "signal");
        if !signal.is_empty() {
            body["signal"] = json!(signal);
        }
        let path = format!(
            "/api/v1/agent/terminal/sessions/{}/input",
            encode_uri_segment(&sid)
        );
        let resp = post_pzagent(
            &self.0,
            &code,
            &path,
            &body,
            Duration::from_secs(((wait_ms as u64) / 1000) + 15),
        )
        .await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(map_pzagent_terminal_http_error(
                status,
                &text,
                "向交互终端发送输入",
            ));
        }
        if let Some(ref hci) = self.0.hci {
            hci.console_proxy()
                .touch_machine_activity(&code, Duration::from_secs(300))
                .await;
        }
        let mut parsed: Value = serde_json::from_str(&text)
            .map_err(|e| CommandError::new(502, format!("解析 PZAgent 返回失败: {e}")))?;
        if let Some(obj) = parsed.as_object_mut() {
            obj.insert("machine_code".into(), json!(code));
        }
        let mut summary = JsonMap::new();
        summary.insert("machine_code".into(), json!(code));
        summary.insert("session_id".into(), json!(sid));
        Ok(CommandResult {
            data: Some(parsed),
            message: "已向交互终端发送输入并获取最新输出".to_string(),
            summary,
        })
    }
}

struct MachineTerminalCloseCmd(Deps);
#[async_trait]
impl Command for MachineTerminalCloseCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "machine.terminal_close".into(),
            domain: "machine".into(),
            label: "关闭测试机交互终端会话".into(),
            summary: "关闭指定的持久化交互终端会话并彻底回收其子进程树".into(),
            keywords: [
                "关闭终端",
                "退出终端",
                "回收终端",
                "terminal close",
                "close pty",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            mode: MODE_WRITE.into(),
            danger: false,
            permission: Permission::new(
                "DELETE",
                "/api/v1/machines/{machine_code}/terminal/{session_id}",
            ),
            form_title: "关闭交互终端会话".into(),
            submit_label: "确认关闭".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![
            f_readonly("machine_code", "机器码"),
            f_text(
                "session_id",
                "交互终端会话 ID",
                "终端参数",
                true,
                None,
                128,
                "",
            ),
        ])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        require_fields(
            v,
            "缺少必填参数",
            &[
                ("machine_code", "请填写机器码"),
                ("session_id", "请填写 session_id"),
            ],
        )?;
        let m = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_machine(&str_val(v, "machine_code"))
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        if m.agent_status.eq_ignore_ascii_case("offline") {
            return Err(CommandError::new(
                502,
                "目标测试机当前离线，无法打开交互终端",
            ));
        }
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
        let mut ti = machine_target_info(&m, "将关闭指定交互终端会话并结束其子进程树。");
        let sid = str_val(v, "session_id");
        if !sid.is_empty() {
            ti.items.push(SummaryItem {
                label: "终端会话".to_string(),
                value: json!(sid),
            });
        }
        Ok(ti)
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "关闭终端参数不合法",
            &[
                ("machine_code", "请填写机器码"),
                ("session_id", "请填写 session_id"),
            ],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let sid = str_val(p, "session_id");
        let path = format!(
            "/api/v1/agent/terminal/sessions/{}",
            encode_uri_segment(&sid)
        );
        let resp = delete_pzagent(&self.0, &code, &path, Duration::from_secs(15)).await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(map_pzagent_terminal_http_error(
                status,
                &text,
                "关闭交互终端",
            ));
        }
        let mut parsed: Value = serde_json::from_str(&text)
            .unwrap_or_else(|_| json!({ "ok": true, "session_id": sid, "closed": true }));
        if let Some(obj) = parsed.as_object_mut() {
            obj.insert("machine_code".into(), json!(code));
        }
        let mut summary = JsonMap::new();
        summary.insert("machine_code".into(), json!(code));
        summary.insert("session_id".into(), json!(sid));
        Ok(CommandResult {
            data: Some(parsed),
            message: "交互终端会话已关闭".to_string(),
            summary,
        })
    }
}

pub(super) fn terminal_machine_commands(deps: &Deps) -> Vec<Arc<dyn Command>> {
    vec![
        Arc::new(MachineTerminalOpenCmd(deps.clone())),
        Arc::new(MachineTerminalExecCmd(deps.clone())),
        Arc::new(MachineTerminalSendCmd(deps.clone())),
        Arc::new(MachineTerminalCloseCmd(deps.clone())),
    ]
}
