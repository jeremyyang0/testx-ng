use anyhow::{anyhow, Result};
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::domain;
use crate::hci::{normalize_power_state, Provider};
use crate::store::MachineHciStatePatch;

use super::helpers::*;
use super::types::*;
use super::CloneService;

impl CloneService {
    pub(super) async fn execute_template_pre_clone(
        &self,
        cluster: &domain::HCICluster,
        provider: &dyn Provider,
        source_vm_id: &str,
        task: &domain::Task,
        request_id: &str,
        cancel_token: &CancellationToken,
    ) -> Result<PreCloneOutcome> {
        if cancel_token.is_cancelled() || self.is_task_stopped(&task.id).await {
            let _ = self
                .repo
                .update_task_template_pre_clone(
                    &task.id,
                    "cancelled",
                    false,
                    Some(Utc::now()),
                    "任务已停止，已取消模板机执行",
                )
                .await;
            return Ok(PreCloneOutcome::Cancelled);
        }

        let rendered_cmd = crate::service::framework_service::render_command_template(
            &task.template_pre_clone_script,
            &task.params,
            &task.retry_targets,
            &task.branch,
        );
        let trimmed_cmd = rendered_cmd.trim().to_string();
        if trimmed_cmd.is_empty() {
            let _ = self
                .repo
                .update_task_template_pre_clone(&task.id, "succeeded", true, Some(Utc::now()), "")
                .await;
            return Ok(PreCloneOutcome::Completed);
        }

        let src_vm = provider
            .get_vm(source_vm_id)
            .await
            .map_err(|e| anyhow!("读取源模板虚拟机失败: {e}"))?;
        let vm_label = if src_vm.name.trim().is_empty() {
            source_vm_id.to_string()
        } else {
            src_vm.name.clone()
        };
        let initial_state = normalize_power_state(&src_vm.power_state);

        // 先检查源模板机是否正承载活跃测试任务，避免打断正在运行的任务
        let machines = self.repo.list_machines().await.unwrap_or_default();
        let initial_bound = find_source_vm_machine(&machines, &cluster.id, source_vm_id, &src_vm);
        if let Some(ref m) = initial_bound {
            let active_allocs = self
                .repo
                .list_active_allocations()
                .await
                .unwrap_or_default();
            let has_lease = active_allocs
                .iter()
                .any(|a| a.machine_code == m.machine_code);
            if has_lease
                || !m.current_task_id.is_empty()
                || !m.current_execution_id.is_empty()
                || matches!(
                    m.execution_status.as_str(),
                    "preparing" | "running" | "stopping"
                )
            {
                return Err(anyhow!(
                    "模板机执行失败：源模板机「{}」当前正有活跃任务运行，无法执行克隆前命令",
                    vm_label
                ));
            }
        }

        let mut booted_by_us = false;
        if initial_state != domain::HCI_POWER_RUNNING {
            if cancel_token.is_cancelled() || self.is_task_stopped(&task.id).await {
                let _ = self
                    .repo
                    .update_task_template_pre_clone(
                        &task.id,
                        "cancelled",
                        false,
                        Some(Utc::now()),
                        "任务已停止，已取消模板机开机与预执行",
                    )
                    .await;
                return Ok(PreCloneOutcome::Cancelled);
            }
            let boot_started_at = Utc::now();
            if let Some(m) = initial_bound.clone() {
                let _ = self
                    .repo
                    .update_machine_hci_state(
                        &m.machine_code,
                        MachineHciStatePatch {
                            hci_power_state: Some(domain::HCI_POWER_STARTING.into()),
                            hci_last_boot_at: Some(Some(boot_started_at)),
                            hci_power_updated_at: Some(Some(boot_started_at)),
                            force_offline: m.agent_status == "online",
                            ..Default::default()
                        },
                    )
                    .await;
            }
            info!(
                task_id = %task.id,
                source_vm_id = %source_vm_id,
                vm_name = %vm_label,
                "模板机执行：克隆前先拉起源模板虚拟机"
            );
            let power_res = provider
                .power_on(source_vm_id, &format!("{request_id}:tpl-boot"))
                .await
                .map_err(|e| anyhow!("模板机执行失败：拉起源模板机「{vm_label}」失败: {e}"))?;
            booted_by_us = true;
            if !power_res.provider_task_id.is_empty() {
                let poll_res = tokio::select! {
                    biased;
                    _ = cancel_token.cancelled() => None,
                    r = poll_provider_task(
                        provider,
                        &power_res.provider_task_id,
                        Duration::from_secs(180),
                    ) => Some(r),
                };
                match poll_res {
                    None => {
                        let _ = self
                            .ensure_source_vm_stopped_before_clone(
                                cluster,
                                provider,
                                source_vm_id,
                                &format!("{request_id}:tpl-boot-cancel-stop"),
                            )
                            .await;
                        let _ = self
                            .repo
                            .update_task_template_pre_clone(
                                &task.id,
                                "cancelled",
                                false,
                                Some(Utc::now()),
                                "任务已停止，已安全关闭源模板机并中止后续克隆",
                            )
                            .await;
                        return Ok(PreCloneOutcome::Cancelled);
                    }
                    Some(Err(err)) => {
                        let _ = self
                            .ensure_source_vm_stopped_before_clone(
                                cluster,
                                provider,
                                source_vm_id,
                                &format!("{request_id}:tpl-boot-fail-stop"),
                            )
                            .await;
                        return Err(anyhow!(
                            "模板机执行失败：等待源模板机「{vm_label}」开机任务完成失败: {err}"
                        ));
                    }
                    Some(Ok(_)) => {}
                }
            }
        }

        // 等待模板机 PZAgent 上线并就绪（支持任务停止时即时中断并关机源模板机）
        let boot_timeout = Duration::from_secs(cluster.boot_timeout_seconds.max(30) as u64);
        let ready_res = self
            .wait_source_vm_agent_ready(
                cluster,
                provider,
                source_vm_id,
                &vm_label,
                boot_timeout,
                &task.id,
                cancel_token,
            )
            .await;

        let target_machine = match ready_res {
            Ok(Some(m)) => m,
            Ok(None) => {
                let _ = self
                    .ensure_source_vm_stopped_before_clone(
                        cluster,
                        provider,
                        source_vm_id,
                        &format!("{request_id}:tpl-wait-cancel-stop"),
                    )
                    .await;
                let _ = self
                    .repo
                    .update_task_template_pre_clone(
                        &task.id,
                        "cancelled",
                        false,
                        Some(Utc::now()),
                        "任务已停止，已安全关闭源模板机并中止后续克隆",
                    )
                    .await;
                return Ok(PreCloneOutcome::Cancelled);
            }
            Err(err) => {
                let _ = self
                    .ensure_source_vm_stopped_before_clone(
                        cluster,
                        provider,
                        source_vm_id,
                        &format!("{request_id}:tpl-wait-fail-stop"),
                    )
                    .await;
                let _ = self
                    .repo
                    .update_task_template_pre_clone(
                        &task.id,
                        "failed",
                        false,
                        Some(Utc::now()),
                        &truncate_tail_chars(&err.to_string(), TEMPLATE_PRE_CLONE_OUTPUT_MAX_CHARS),
                    )
                    .await;
                return Err(err);
            }
        };

        if cancel_token.is_cancelled() || self.is_task_stopped(&task.id).await {
            let _ = self
                .ensure_source_vm_stopped_before_clone(
                    cluster,
                    provider,
                    source_vm_id,
                    &format!("{request_id}:tpl-pre-cmd-cancel-stop"),
                )
                .await;
            let _ = self
                .repo
                .update_task_template_pre_clone(
                    &task.id,
                    "cancelled",
                    false,
                    Some(Utc::now()),
                    "任务已停止，已安全关闭源模板机并中止后续克隆",
                )
                .await;
            return Ok(PreCloneOutcome::Cancelled);
        }

        // 在模板机上执行预命令（流式读取 NDJSON，任务被停止时立即向 PZAgent 发取消并关机）
        let cmd_timeout_secs: u64 = if task.timeout_seconds > 0 {
            (task.timeout_seconds as u64).clamp(60, 1800)
        } else {
            TEMPLATE_PRE_CLONE_CMD_TIMEOUT_SECS
        };
        let shell_norm = domain::normalize_shell(&task.template_pre_clone_shell);
        let shell_str = if shell_norm.is_empty() {
            "auto"
        } else {
            shell_norm
        };

        info!(
            task_id = %task.id,
            source_vm_id = %source_vm_id,
            machine_code = %target_machine.machine_code,
            shell = %shell_str,
            booted_by_us = booted_by_us,
            "模板机执行：源模板机 PZAgent 已就绪，开始执行克隆前命令"
        );

        let exec_res = self
            .run_agent_debug_command(
                &target_machine,
                &trimmed_cmd,
                shell_str,
                cmd_timeout_secs,
                &task.id,
                cancel_token,
            )
            .await;

        // 无论预命令成功、取消还是失败，均先安全关机模板机（避免源机残留开机状态）
        let stop_res = self
            .ensure_source_vm_stopped_before_clone(
                cluster,
                provider,
                source_vm_id,
                &format!("{request_id}:tpl-post-stop"),
            )
            .await;

        match exec_res {
            AgentCmdOutcome::Succeeded(output) => {
                if cancel_token.is_cancelled() || self.is_task_stopped(&task.id).await {
                    let stored_out = truncate_tail_chars(
                        &format!("{output}\n\n[已取消] 任务已停止，不再继续克隆"),
                        TEMPLATE_PRE_CLONE_OUTPUT_MAX_CHARS,
                    );
                    let _ = self
                        .repo
                        .update_task_template_pre_clone(
                            &task.id,
                            "cancelled",
                            false,
                            Some(Utc::now()),
                            &stored_out,
                        )
                        .await;
                    return Ok(PreCloneOutcome::Cancelled);
                }
                if let Err(stop_err) = stop_res {
                    let msg = format!(
                        "模板机预命令已执行成功，但关闭源模板机「{vm_label}」失败，已中止克隆: {stop_err}"
                    );
                    let stored_out = if output.trim().is_empty() {
                        msg.clone()
                    } else {
                        truncate_tail_chars(
                            &format!("{output}\n\n[关机失败] {stop_err}"),
                            TEMPLATE_PRE_CLONE_OUTPUT_MAX_CHARS,
                        )
                    };
                    let _ = self
                        .repo
                        .update_task_template_pre_clone(
                            &task.id,
                            "failed",
                            false,
                            Some(Utc::now()),
                            &stored_out,
                        )
                        .await;
                    return Err(anyhow!(msg));
                }
                let stored_out = truncate_tail_chars(&output, TEMPLATE_PRE_CLONE_OUTPUT_MAX_CHARS);
                let _ = self
                    .repo
                    .update_task_template_pre_clone(
                        &task.id,
                        "succeeded",
                        true,
                        Some(Utc::now()),
                        &stored_out,
                    )
                    .await;
                info!(
                    task_id = %task.id,
                    source_vm_id = %source_vm_id,
                    machine_code = %target_machine.machine_code,
                    "模板机执行完成并已关机，即将开始克隆机器"
                );
                Ok(PreCloneOutcome::Completed)
            }
            AgentCmdOutcome::Cancelled(output) => {
                if let Err(stop_err) = stop_res {
                    warn!(
                        task_id = %task.id,
                        source_vm_id = %source_vm_id,
                        error = %stop_err,
                        "任务取消后尝试关机源模板机仍异常"
                    );
                }
                let combined_out = if output.trim().is_empty() {
                    "任务已停止，已中止模板机执行并关闭源模板机".to_string()
                } else {
                    truncate_tail_chars(
                        &format!("{output}\n\n[已取消] 任务已停止，已中止模板机执行并关闭源模板机"),
                        TEMPLATE_PRE_CLONE_OUTPUT_MAX_CHARS,
                    )
                };
                let _ = self
                    .repo
                    .update_task_template_pre_clone(
                        &task.id,
                        "cancelled",
                        false,
                        Some(Utc::now()),
                        &combined_out,
                    )
                    .await;
                info!(
                    task_id = %task.id,
                    source_vm_id = %source_vm_id,
                    "任务已停止，已中止模板机执行并关闭源模板机"
                );
                Ok(PreCloneOutcome::Cancelled)
            }
            AgentCmdOutcome::Failed(err_msg, output) => {
                if let Err(stop_err) = stop_res {
                    warn!(
                        task_id = %task.id,
                        source_vm_id = %source_vm_id,
                        error = %stop_err,
                        "模板机预命令失败后尝试关机源模板机仍异常"
                    );
                }
                let combined_out = if output.trim().is_empty() {
                    err_msg.clone()
                } else {
                    truncate_tail_chars(
                        &format!("{output}\n\n[错误] {err_msg}"),
                        TEMPLATE_PRE_CLONE_OUTPUT_MAX_CHARS,
                    )
                };
                let _ = self
                    .repo
                    .update_task_template_pre_clone(
                        &task.id,
                        "failed",
                        false,
                        Some(Utc::now()),
                        &combined_out,
                    )
                    .await;
                Err(anyhow!(err_msg))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn wait_source_vm_agent_ready(
        &self,
        cluster: &domain::HCICluster,
        provider: &dyn Provider,
        source_vm_id: &str,
        vm_label: &str,
        timeout: Duration,
        task_id: &str,
        cancel_token: &CancellationToken,
    ) -> Result<Option<domain::Machine>> {
        let deadline = Instant::now() + timeout;
        let mut attempt = 0u32;
        loop {
            if cancel_token.is_cancelled() || self.is_task_stopped(task_id).await {
                return Ok(None);
            }
            let cur_vm = provider.get_vm(source_vm_id).await.ok();
            let machines = self.repo.list_machines().await.unwrap_or_default();
            let matched = cur_vm
                .as_ref()
                .and_then(|vm| find_source_vm_machine(&machines, &cluster.id, source_vm_id, vm))
                .or_else(|| {
                    machines
                        .iter()
                        .find(|m| m.hci_cluster_id == cluster.id && m.hci_vm_id == source_vm_id)
                        .cloned()
                });

            if let Some(m) = matched {
                if m.agent_status == "online"
                    && !m.advertise_host.trim().is_empty()
                    && m.api_port > 0
                {
                    let base = format_agent_base_url(&m.advertise_host, m.api_port);
                    // 真实 PZAgent 暴露 /api/v1/agent/health；若返回 404 则兼容回退 /healthz
                    let primary_url = format!("{base}/api/v1/agent/health");
                    let ready = match self
                        .http_client
                        .get(&primary_url)
                        .timeout(Duration::from_secs(3))
                        .send()
                        .await
                    {
                        Ok(resp) if resp.status().is_success() => true,
                        Ok(resp) if resp.status() == reqwest::StatusCode::NOT_FOUND => {
                            let legacy_url = format!("{base}/healthz");
                            self.http_client
                                .get(&legacy_url)
                                .timeout(Duration::from_secs(3))
                                .send()
                                .await
                                .is_ok_and(|r| r.status().is_success())
                        }
                        _ => false,
                    };
                    if ready {
                        return Ok(Some(m));
                    }
                }
            }

            if Instant::now() >= deadline {
                return Err(anyhow!(
                    "模板机执行失败：源模板机「{}」拉起超过 {} 秒仍未检测到 PZAgent 在线就绪（请确认模板机已安装并自启 PZAgent 且网络互通）",
                    vm_label,
                    timeout.as_secs()
                ));
            }
            attempt = attempt.saturating_add(1);
            let sleep_dur = if attempt <= 10 {
                TEMPLATE_PRE_CLONE_FAST_POLL_INTERVAL
            } else {
                TEMPLATE_PRE_CLONE_SLOW_POLL_INTERVAL
            };
            tokio::select! {
                biased;
                _ = cancel_token.cancelled() => return Ok(None),
                _ = tokio::time::sleep(sleep_dur) => {}
            }
        }
    }

    async fn run_agent_debug_command(
        &self,
        machine: &domain::Machine,
        command: &str,
        shell: &str,
        timeout_secs: u64,
        task_id: &str,
        cancel_token: &CancellationToken,
    ) -> AgentCmdOutcome {
        let base_url = format_agent_base_url(&machine.advertise_host, machine.api_port);
        let url = format!("{base_url}/api/v1/agent/debug/commands");
        let body = json!({
            "command": command,
            "shell": shell,
            "timeout_seconds": timeout_secs,
        });
        let send_res = tokio::select! {
            biased;
            _ = cancel_token.cancelled() => {
                return AgentCmdOutcome::Cancelled(String::new());
            }
            res = self
                .http_client
                .post(&url)
                .json(&body)
                .timeout(Duration::from_secs(timeout_secs + 30))
                .send() => res,
        };
        let mut resp = match send_res {
            Ok(r) => r,
            Err(e) => {
                if cancel_token.is_cancelled() || self.is_task_stopped(task_id).await {
                    return AgentCmdOutcome::Cancelled(String::new());
                }
                return AgentCmdOutcome::Failed(
                    format!(
                        "模板机执行失败：调用模板机 {} PZAgent 命令接口异常: {e}",
                        machine.display_name()
                    ),
                    String::new(),
                );
            }
        };

        let status = resp.status();
        if !status.is_success() {
            let body_text = resp.text().await.unwrap_or_default();
            let short = truncate_tail_chars(body_text.trim(), 1000);
            return AgentCmdOutcome::Failed(
                format!(
                    "模板机执行失败：PZAgent 返回 HTTP {}: {}",
                    status.as_u16(),
                    short
                ),
                body_text,
            );
        }

        let mut rc: Option<i32> = None;
        let mut timed_out = false;
        let mut killed = false;
        let mut errs: Vec<String> = Vec::new();
        let mut out = String::new();
        let mut agent_exec_id = String::new();
        let mut line_buf = String::new();

        let process_line = |raw_line: &str,
                            rc: &mut Option<i32>,
                            timed_out: &mut bool,
                            killed: &mut bool,
                            errs: &mut Vec<String>,
                            out: &mut String,
                            agent_exec_id: &mut String| {
            let line = raw_line.trim();
            if line.is_empty() {
                return;
            }
            let Ok(Value::Object(evt)) = serde_json::from_str::<Value>(line) else {
                out.push_str(line);
                out.push('\n');
                return;
            };
            let kind = evt.get("type").and_then(Value::as_str).unwrap_or("");
            match kind {
                "started" => {
                    if let Some(eid) = evt.get("execution_id").and_then(Value::as_str) {
                        if !eid.trim().is_empty() {
                            *agent_exec_id = eid.trim().to_string();
                        }
                    }
                }
                "stdout" | "stderr" => {
                    if let Some(data) = evt.get("data").and_then(Value::as_str) {
                        out.push_str(data);
                    }
                }
                "error" => {
                    let msg = evt
                        .get("message")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("执行异常")
                        .to_string();
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(&msg);
                    out.push('\n');
                    errs.push(msg);
                }
                "exit" => {
                    if let Some(code) = evt.get("return_code").and_then(Value::as_i64) {
                        *rc = Some(code as i32);
                    }
                }
                "done" => {
                    *timed_out = evt
                        .get("timed_out")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    *killed = evt.get("killed").and_then(Value::as_bool).unwrap_or(false);
                }
                _ => {}
            }
        };

        loop {
            let next_chunk = tokio::select! {
                biased;
                _ = cancel_token.cancelled() => {
                    if !agent_exec_id.is_empty() {
                        let cancel_url = format!(
                            "{base_url}/api/v1/agent/debug/commands/{}/cancel",
                            url::form_urlencoded::byte_serialize(agent_exec_id.as_bytes())
                                .collect::<String>()
                        );
                        let _ = self
                            .http_client
                            .post(&cancel_url)
                            .timeout(Duration::from_secs(3))
                            .send()
                            .await;
                    }
                    return AgentCmdOutcome::Cancelled(out);
                }
                chunk = resp.chunk() => chunk,
            };
            match next_chunk {
                Ok(Some(bytes)) => {
                    line_buf.push_str(&String::from_utf8_lossy(&bytes));
                    while let Some(pos) = line_buf.find('\n') {
                        let raw_line: String = line_buf.drain(..=pos).collect();
                        process_line(
                            &raw_line,
                            &mut rc,
                            &mut timed_out,
                            &mut killed,
                            &mut errs,
                            &mut out,
                            &mut agent_exec_id,
                        );
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    if cancel_token.is_cancelled() || self.is_task_stopped(task_id).await {
                        return AgentCmdOutcome::Cancelled(out);
                    }
                    errs.push(format!("读取 PZAgent 命令流异常: {e}"));
                    break;
                }
            }
        }
        if !line_buf.trim().is_empty() {
            process_line(
                &line_buf,
                &mut rc,
                &mut timed_out,
                &mut killed,
                &mut errs,
                &mut out,
                &mut agent_exec_id,
            );
        }

        if cancel_token.is_cancelled() || self.is_task_stopped(task_id).await {
            return AgentCmdOutcome::Cancelled(out);
        }
        if errs.is_empty() && !timed_out && !killed && rc == Some(0) {
            return AgentCmdOutcome::Succeeded(out);
        }

        let detail = if timed_out {
            format!("模板机执行命令超时（>{timeout_secs}s）")
        } else if killed {
            "模板机执行命令被中止".to_string()
        } else if !errs.is_empty() {
            format!("模板机执行命令出错：{}", errs.join("; "))
        } else if let Some(code) = rc {
            format!("模板机执行命令失败（退出码 {code}）")
        } else {
            "模板机执行命令未返回退出码".to_string()
        };
        let snippet = truncate_tail_chars(out.trim(), 400);
        let full_err = if snippet.is_empty() {
            detail
        } else {
            format!("{detail} | 输出摘要: {snippet}")
        };
        AgentCmdOutcome::Failed(full_err, out)
    }

    pub(super) async fn handle_template_pre_clone_failure(
        &self,
        cluster: &domain::HCICluster,
        source_vm_id: &str,
        task: &domain::Task,
        err_msg: &str,
    ) {
        let mut payload = BTreeMap::new();
        payload.insert("cluster_id".into(), json!(cluster.id));
        payload.insert("source_vm_id".into(), json!(source_vm_id));
        payload.insert("task_id".into(), json!(task.id));
        payload.insert("task_name".into(), json!(task.name));
        self.raise_alert(
            domain::ALERT_LEVEL_WARNING,
            &format!("hci:template_pre_clone_failed:{}", task.id),
            &format!("模板机执行失败（任务：{}）", task.name),
            err_msg,
            payload,
        )
        .await;

        // 若任务仍处于 queued、无活跃租约、且项目机器池中没有其他可承接该任务的非模板源机器，
        // 则直接置任务 failed，避免任务无限期卡在 queued 等待克隆。
        let Ok(mut latest) = self.repo.get_task(&task.id).await else {
            return;
        };
        if latest.status != "queued" {
            return;
        }
        let allocs = self
            .repo
            .list_allocations_by_task(&task.id)
            .await
            .unwrap_or_default();
        if !allocs.is_empty() {
            return;
        }
        let Ok(proj) = self.repo.get_project(&latest.project_id).await else {
            return;
        };
        let all_machines = self.repo.list_machines().await.unwrap_or_default();
        let has_other_candidate = all_machines.iter().any(|m| {
            if !proj.machine_codes.iter().any(|c| c == &m.machine_code) {
                return false;
            }
            if m.hci_cluster_id == cluster.id && m.hci_vm_id == source_vm_id {
                return false;
            }
            if !latest.target_os_types.is_empty()
                && !latest
                    .target_os_types
                    .iter()
                    .any(|os| os.trim().eq_ignore_ascii_case(m.os_type.trim()))
            {
                return false;
            }
            let online_candidate = m.agent_status == "online"
                && !matches!(m.execution_status.as_str(), "maintenance" | "deleting");
            let wakeable_candidate = m.is_hci_managed()
                && m.execution_status != "deleting"
                && m.effective_hci_power_policy() != domain::HCI_POLICY_UNMANAGED
                && matches!(
                    m.hci_power_state.as_str(),
                    domain::HCI_POWER_STOPPED
                        | domain::HCI_POWER_STARTING
                        | domain::HCI_POWER_RUNNING
                );
            online_candidate || wakeable_candidate
        });
        if !has_other_candidate {
            let now = Utc::now();
            latest.status = "failed".into();
            latest.result = "failed".into();
            latest.error_message = err_msg.chars().take(2000).collect();
            latest.completed_at = Some(now);
            let tid = latest.id.clone();
            let _ = self.repo.update_task(latest).await;
            self.cancel_task_token(&tid);
        }
    }
}
