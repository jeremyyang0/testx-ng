use async_trait::async_trait;
use serde_json::json;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use super::agent_http::{machine_target_info, post_pzagent};
use crate::command::{
    bool_val, clamp_int, f_num, f_readonly, f_switch, f_text, int_val, map_service_error,
    parse_number, require_fields, str_val, CmdResult, Command, CommandContext, CommandError,
    CommandResult, Deps, FormField, JsonMap, Meta, Permission, SummaryItem, TargetInfo, MODE_WRITE,
};
use crate::domain;
use crate::hci::{
    AiDiagnosticCloneInput, AI_DIAGNOSTIC_DEFAULT_TTL_MINUTES, AI_DIAGNOSTIC_MAX_TTL_MINUTES,
    AI_DIAGNOSTIC_MIN_TTL_MINUTES, HCI_CLONE_PURPOSE_AI_DIAGNOSTIC,
};

fn diag_os_matches(template_os: &str, target_os: &str) -> bool {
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

async fn set_agent_maintenance_best_effort(
    deps: &Deps,
    code: &str,
    enabled: bool,
    reason: &str,
) -> CmdResult<()> {
    let resp = post_pzagent(
        deps,
        code,
        "/api/v1/agent/maintenance",
        &json!({ "enabled": enabled, "reason": reason }),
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
    let _ = deps
        .bridge
        .as_ref()
        .unwrap()
        .update_machine_status(code, exec_status)
        .await;
    Ok(())
}

struct MachineDiagnosticAcquireCmd(Deps);
#[async_trait]
impl Command for MachineDiagnosticAcquireCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "machine.diagnostic_acquire".into(),
            domain: "machine".into(),
            label: "获取并占用 AI 排障专用测试机".into(),
            summary: "AI 排查任务问题前调用：按优先级依次处理——① 复用原任务在线机器或已释放的温热排障克隆机；② 若原任务机器或已有排障克隆机仅处于关机休眠态（尚未销毁），自动开机唤醒并进入维护模式排查（无需克隆新机）；③ 仅当原机已销毁、均忙碌或无法开机且允许克隆时，才按超融合模板机自动克隆 1 台排障机（不受模板克隆数上限限制，仍严格受超融合资源墙限制；占用期间不触发销毁，仅在 AI 释放占用后才开始回收倒计时）".into(),
            keywords: [
                "排障机",
                "锁定机器",
                "占用排障机",
                "诊断克隆",
                "临时克隆",
                "维护模式",
                "diagnostic acquire",
                "ai clone",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            mode: MODE_WRITE.into(),
            danger: true,
            permission: Permission::new("POST", "/api/v1/machines/{machine_code}/debug/commands"),
            form_title: "获取并占用 AI 排障专用测试机".into(),
            submit_label: "确认占用".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![
            f_text(
                "task_id",
                "关联任务 ID（可选，自动识别原机器与对应模板）",
                "排障目标",
                false,
                None,
                128,
                "",
            ),
            f_text(
                "machine_code",
                "指定机器码（可选，优先复用该机）",
                "排障目标",
                false,
                None,
                128,
                "",
            ),
            f_text(
                "task_template_id",
                "关联任务模板 ID（可选）",
                "排障目标",
                false,
                None,
                128,
                "",
            ),
            f_text(
                "vm_template_id",
                "指定超融合克隆模板 ID（可选，留空自动推断）",
                "克隆策略",
                false,
                None,
                128,
                "",
            ),
            f_text(
                "session_id",
                "占用该机的 AI 会话 ID（可选，留空自动读取当前 AI 会话）",
                "排障目标",
                false,
                None,
                128,
                "",
            ),
            f_switch(
                "allow_clone",
                "无可用现有/温热排障机时按模板自动克隆",
                "克隆策略",
                true,
                "",
            ),
            f_num(
                "ttl_minutes",
                "释放占用后的克隆机回收倒计时（分钟，10~240，默认 60；占用期间不倒计时）",
                "克隆策略",
                false,
                Some(json!(AI_DIAGNOSTIC_DEFAULT_TTL_MINUTES)),
                true,
                Some(AI_DIAGNOSTIC_MIN_TTL_MINUTES as f64),
                Some(AI_DIAGNOSTIC_MAX_TTL_MINUTES as f64),
                "",
            ),
            f_num(
                "wait_ready_seconds",
                "开机唤醒或克隆时同步等待就绪秒数（0~900，默认 300）",
                "克隆策略",
                false,
                Some(json!(300)),
                true,
                Some(0.0),
                Some(900.0),
                "",
            ),
            f_text(
                "reason",
                "排障说明（可选）",
                "排障目标",
                false,
                None,
                300,
                "",
            ),
        ])
    }

    async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
        if str_val(v, "task_id").is_empty()
            && str_val(v, "machine_code").is_empty()
            && str_val(v, "task_template_id").is_empty()
            && str_val(v, "vm_template_id").is_empty()
        {
            return Err(CommandError::new(
                422,
                "至少需要提供 task_id、machine_code、task_template_id 或 vm_template_id 之一",
            ));
        }
        Ok(())
    }

    async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
        let mut ti = TargetInfo {
            items: Vec::new(),
            refs: JsonMap::new(),
            notices: vec![
                "优先复用未被其他 AI 会话占用的在线原机或温热克隆机；若原机或已有克隆机仅处于关机态（未销毁），优先自动开机唤醒排查而不克隆新机；仅当原机已销毁或均不可用时才按模板克隆排障机（不受模板上限影响，受超融合资源墙限制）。排查完只需释放 AI 会话占用，克隆机自释放占用时刻起倒计时回收。".to_string(),
            ],
        };
        let tid = str_val(v, "task_id");
        if !tid.is_empty() {
            ti.items.push(SummaryItem {
                label: "任务 ID".into(),
                value: json!(tid),
            });
            ti.refs.insert("task_id".into(), json!(tid));
        }
        let mc = str_val(v, "machine_code");
        if !mc.is_empty() {
            ti.items.push(SummaryItem {
                label: "目标机器".into(),
                value: json!(mc),
            });
            ti.refs.insert("machine_code".into(), json!(mc));
        }
        let ttl = clamp_int(
            int_val(v, "ttl_minutes", AI_DIAGNOSTIC_DEFAULT_TTL_MINUTES),
            AI_DIAGNOSTIC_MIN_TTL_MINUTES,
            AI_DIAGNOSTIC_MAX_TTL_MINUTES,
            AI_DIAGNOSTIC_DEFAULT_TTL_MINUTES,
        );
        ti.items.push(SummaryItem {
            label: "释放后回收时长".into(),
            value: json!(format!("释放占用后闲置 {ttl} 分钟自动销毁")),
        });
        Ok(ti)
    }

    async fn validate(&self, cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        self.precheck(cctx, p).await
    }

    async fn execute(&self, cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let bridge = self.0.bridge.as_ref().unwrap();
        let tid = str_val(p, "task_id");
        let explicit_mc = str_val(p, "machine_code");
        let explicit_task_tpl_id = str_val(p, "task_template_id");
        let explicit_vm_tpl_id = str_val(p, "vm_template_id");
        let allow_clone = bool_val(p, "allow_clone", true);
        let ttl_minutes = clamp_int(
            int_val(p, "ttl_minutes", AI_DIAGNOSTIC_DEFAULT_TTL_MINUTES),
            AI_DIAGNOSTIC_MIN_TTL_MINUTES,
            AI_DIAGNOSTIC_MAX_TTL_MINUTES,
            AI_DIAGNOSTIC_DEFAULT_TTL_MINUTES,
        );
        let wait_ready_secs = clamp_int(int_val(p, "wait_ready_seconds", 300), 0, 900, 300) as u64;
        let caller_session_id = {
            let from_param = str_val(p, "session_id");
            if !from_param.is_empty() {
                from_param
            } else if !cctx.session_id.trim().is_empty() {
                cctx.session_id.trim().to_string()
            } else {
                format!("user:{}", cctx.operator_name())
            }
        };
        let reason = {
            let r = str_val(p, "reason");
            if r.is_empty() {
                if !tid.is_empty() {
                    format!("AI 会话 {caller_session_id} 排查任务 {tid} 占用维护模式")
                } else {
                    format!("AI 会话 {caller_session_id} 排查问题占用维护模式")
                }
            } else {
                r
            }
        };

        let task_opt = if !tid.is_empty() {
            Some(
                bridge
                    .get_task(&tid)
                    .await
                    .map_err(|e| map_service_error(e, "任务不存在", ""))?,
            )
        } else {
            None
        };
        let task_git_commit = task_opt
            .as_ref()
            .map(|t| t.git_commit.trim().to_string())
            .unwrap_or_default();
        let task_commit_hint_suffix = if !task_git_commit.is_empty() {
            format!(
                "【代码版本要求】该任务锁定的 Git Commit 为 {task_git_commit}，排查复现前请务必在项目仓库执行 git rev-parse HEAD 核对，若不一致先执行 git fetch --all --prune && git checkout --force {task_git_commit} 保持代码完全一致。"
            )
        } else {
            String::new()
        };

        let resolved_task_tpl_id = if !explicit_task_tpl_id.is_empty() {
            explicit_task_tpl_id.clone()
        } else {
            task_opt
                .as_ref()
                .map(|t| t.template_id.clone())
                .unwrap_or_default()
        };
        let task_tpl_opt = if !resolved_task_tpl_id.is_empty() {
            if let Some(ref tsvc) = self.0.templates {
                tsvc.get(&resolved_task_tpl_id).await.ok()
            } else {
                None
            }
        } else {
            None
        };

        let all_vm_templates = if let Some(ref hci) = self.0.hci {
            hci.list_all_vm_templates().await.unwrap_or_default()
        } else {
            Vec::new()
        };
        let source_vm_keys: HashSet<(String, String)> = all_vm_templates
            .iter()
            .filter(|t| !t.source_vm_id.is_empty())
            .map(|t| (t.cluster_id.clone(), t.source_vm_id.clone()))
            .collect();

        let all_machines = bridge.list_machines().await.unwrap_or_default();
        let machine_by_code: std::collections::HashMap<&str, &domain::Machine> = all_machines
            .iter()
            .map(|m| (m.machine_code.as_str(), m))
            .collect();

        // 预先推断目标超融合模板 ID（既用于复用同一模板已释放的温热克隆机，也用于必要时新克隆）
        let target_project_id = task_opt
            .as_ref()
            .map(|t| t.project_id.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| task_tpl_opt.as_ref().map(|tt| tt.project_id.clone()))
            .unwrap_or_default();
        let target_os_types: Vec<String> = task_opt
            .as_ref()
            .filter(|t| !t.target_os_types.is_empty())
            .map(|t| t.target_os_types.clone())
            .or_else(|| task_tpl_opt.as_ref().map(|tt| tt.target_os_types.clone()))
            .unwrap_or_default();

        let mut inferred_vm_tpl_id = explicit_vm_tpl_id.clone();
        if inferred_vm_tpl_id.is_empty() && !tid.is_empty() {
            if let Some(ref hci) = self.0.hci {
                if let Ok(ops) = hci.list_clone_operations_by_task(&tid).await {
                    if let Some(op) = ops.into_iter().find(|o| !o.template_id.trim().is_empty()) {
                        inferred_vm_tpl_id = op.template_id;
                    }
                }
            }
        }

        // 1) 收集候选现有机器：显式 machine_code > 任务历史 allocations > 同模板/同项目温热待回收 AI 克隆机 > 任务模板 preferred_machine_code
        let mut candidate_codes: Vec<String> = Vec::new();
        let mut alloc_codes: Vec<String> = Vec::new();
        if !explicit_mc.is_empty() {
            candidate_codes.push(explicit_mc.clone());
        } else {
            if !tid.is_empty() {
                if let Ok(allocs) = bridge.list_allocations_by_task(&tid).await {
                    for a in allocs {
                        if !a.machine_code.trim().is_empty()
                            && !alloc_codes.contains(&a.machine_code)
                        {
                            if inferred_vm_tpl_id.is_empty() {
                                if let Some(m) = machine_by_code.get(a.machine_code.as_str()) {
                                    if !m.hci_template_id.trim().is_empty() {
                                        inferred_vm_tpl_id = m.hci_template_id.clone();
                                    }
                                }
                            }
                            alloc_codes.push(a.machine_code);
                        }
                    }
                }
            }
            if inferred_vm_tpl_id.is_empty() {
                let pick = all_vm_templates
                    .iter()
                    .filter(|t| t.enabled)
                    .find(|t| {
                        let proj_ok = !target_project_id.is_empty()
                            && t.project_ids.iter().any(|p| p == &target_project_id);
                        let os_ok = target_os_types.is_empty()
                            || target_os_types
                                .iter()
                                .any(|os| diag_os_matches(&t.os_type, os));
                        proj_ok && os_ok
                    })
                    .or_else(|| {
                        all_vm_templates.iter().filter(|t| t.enabled).find(|t| {
                            let proj_ok = t.project_ids.is_empty()
                                || (!target_project_id.is_empty()
                                    && t.project_ids.iter().any(|p| p == &target_project_id));
                            let os_ok = target_os_types.is_empty()
                                || target_os_types
                                    .iter()
                                    .any(|os| diag_os_matches(&t.os_type, os));
                            proj_ok && os_ok
                        })
                    });
                if let Some(tpl) = pick {
                    inferred_vm_tpl_id = tpl.id.clone();
                }
            }

            // 1a) 本会话已占用的同模板/同任务排障机最优先（幂等复用）
            for m in &all_machines {
                if m.ai_diag_session_id == caller_session_id
                    && (alloc_codes.contains(&m.machine_code)
                        || (!inferred_vm_tpl_id.is_empty()
                            && m.hci_template_id == inferred_vm_tpl_id))
                    && !candidate_codes.contains(&m.machine_code)
                {
                    candidate_codes.push(m.machine_code.clone());
                }
            }
            // 1b) 任务历史执行机
            for c in &alloc_codes {
                if !candidate_codes.contains(c) {
                    candidate_codes.push(c.clone());
                }
            }
            // 1c) 已释放占用、尚未销毁的同模板排障/已有克隆机（在线温热优先，其次已关机未销毁可唤醒复用，免重新克隆）
            let mut warm_clones: Vec<&domain::Machine> = all_machines
                .iter()
                .filter(|m| {
                    m.hci_is_cloned
                        && m.execution_status != "deleting"
                        && m.ai_diag_session_id.trim().is_empty()
                        && !source_vm_keys
                            .contains(&(m.hci_cluster_id.clone(), m.hci_vm_id.clone()))
                        && ((m.agent_status == "online"
                            && matches!(m.execution_status.as_str(), "idle" | "maintenance")
                            && m.hci_auto_destroy_at.is_some())
                            || (m.agent_status != "online"
                                && m.is_hci_managed()
                                && !matches!(
                                    m.execution_status.as_str(),
                                    "preparing" | "running" | "stopping"
                                )))
                        && ((!inferred_vm_tpl_id.is_empty()
                            && m.hci_template_id == inferred_vm_tpl_id)
                            || (inferred_vm_tpl_id.is_empty()
                                && (target_os_types.is_empty()
                                    || target_os_types
                                        .iter()
                                        .any(|os| diag_os_matches(&m.os_type, os)))))
                })
                .collect();
            warm_clones.sort_by_key(|m| (m.agent_status != "online", m.hci_auto_destroy_at));
            for m in warm_clones {
                if !candidate_codes.contains(&m.machine_code) {
                    candidate_codes.push(m.machine_code.clone());
                }
            }
            // 1d) 任务模板首选机器
            if let Some(ref tt) = task_tpl_opt {
                if !tt.preferred_machine_code.trim().is_empty()
                    && !candidate_codes.contains(&tt.preferred_machine_code)
                {
                    candidate_codes.push(tt.preferred_machine_code.clone());
                }
            }
        }

        let mut skipped_notes: Vec<String> = Vec::new();
        let mut bootable_candidates: Vec<domain::Machine> = Vec::new();
        let mut inferred_vm_tpl_from_machine: Option<String> = None;

        for code in &candidate_codes {
            match bridge.get_machine(code).await {
                Ok(m) => {
                    if !m.hci_template_id.trim().is_empty()
                        && inferred_vm_tpl_from_machine.is_none()
                    {
                        inferred_vm_tpl_from_machine = Some(m.hci_template_id.clone());
                    }
                    let is_source_vm = !m.hci_vm_id.is_empty()
                        && source_vm_keys
                            .contains(&(m.hci_cluster_id.clone(), m.hci_vm_id.clone()));
                    if is_source_vm {
                        skipped_notes.push(format!("{code} 为模板源机，跳过直接占用"));
                        continue;
                    }
                    if m.execution_status == "deleting" {
                        skipped_notes.push(format!("{code} 正在删除中"));
                        continue;
                    }
                    if !m.ai_diag_session_id.trim().is_empty()
                        && m.ai_diag_session_id != caller_session_id
                    {
                        skipped_notes.push(format!(
                            "{code} 正被另一 AI 会话（{}）占用中",
                            m.ai_diag_session_id
                        ));
                        continue;
                    }
                    if matches!(
                        m.execution_status.as_str(),
                        "preparing" | "running" | "stopping"
                    ) {
                        skipped_notes.push(format!(
                            "{code} 当前不可占用 (execution_status={})",
                            m.execution_status
                        ));
                        continue;
                    }
                    if m.agent_status != "online"
                        || m.advertise_host.trim().is_empty()
                        || m.api_port <= 0
                    {
                        // 已存在但仅处于关机/休眠/开机中（未销毁）的超融合纳管机：加入唤醒候选，优先开机排查而非克隆新机
                        if m.is_hci_managed()
                            && self.0.hci.is_some()
                            && m.hci_power_state != domain::HCI_POWER_STOPPING
                        {
                            bootable_candidates.push(m);
                        } else {
                            skipped_notes.push(format!(
                                "{code} 当前离线 (agent_status={}, hci_power_state={})",
                                m.agent_status,
                                if m.hci_power_state.is_empty() {
                                    "unmanaged"
                                } else {
                                    m.hci_power_state.as_str()
                                }
                            ));
                        }
                        continue;
                    }
                    if !matches!(m.execution_status.as_str(), "idle" | "maintenance") {
                        skipped_notes.push(format!(
                            "{code} 当前不可占用 (execution_status={})",
                            m.execution_status
                        ));
                        continue;
                    }

                    let was_same_session = m.ai_diag_session_id == caller_session_id;
                    let was_warm_released_clone = m.hci_is_cloned
                        && m.ai_diag_session_id.trim().is_empty()
                        && m.hci_auto_destroy_at.is_some();

                    // 命中可用现有/温热机器 -> 确保进入维护模式并登记本 AI 会话占用（同时取消待销毁倒计时）
                    set_agent_maintenance_best_effort(&self.0, &m.machine_code, true, &reason)
                        .await?;
                    let leased = bridge
                        .acquire_ai_diagnostic_lease(
                            &m.machine_code,
                            &caller_session_id,
                            ttl_minutes,
                        )
                        .await
                        .map_err(|e| {
                            map_service_error(e, "机器不存在", "机器正被其他 AI 会话占用")
                        })?;

                    let action = if was_same_session {
                        "reused_own_session"
                    } else if was_warm_released_clone {
                        "reused_warm_diagnostic_clone"
                    } else {
                        "acquired_existing"
                    };
                    let release_behavior = if leased.hci_is_cloned {
                        "release_occupancy_start_destroy_countdown"
                    } else {
                        "release_occupancy_exit_maintenance"
                    };
                    let mut summary = JsonMap::new();
                    summary.insert("action".into(), json!(action));
                    summary.insert("machine_code".into(), json!(leased.machine_code));
                    summary.insert("hci_is_cloned".into(), json!(leased.hci_is_cloned));
                    summary.insert(
                        "ai_diag_session_id".into(),
                        json!(leased.ai_diag_session_id),
                    );
                    summary.insert("release_behavior".into(), json!(release_behavior));
                    return Ok(CommandResult {
                        data: Some(json!({
                            "action": action,
                            "machine_code": leased.machine_code,
                            "machine_name": leased.display_name(),
                            "os_type": leased.os_type,
                            "hci_is_cloned": leased.hci_is_cloned,
                            "hci_template_id": leased.hci_template_id,
                            "ai_diag_session_id": leased.ai_diag_session_id,
                            "ai_diag_idle_ttl_minutes": leased.ai_diag_idle_ttl_minutes,
                            "hci_auto_destroy_at": leased.hci_auto_destroy_at,
                            "maintenance": true,
                            "execution_status": "maintenance",
                            "release_behavior": release_behavior,
                            "task_git_commit": task_git_commit,
                            "skipped_candidates": skipped_notes,
                            "hint": format!("{}{}", if leased.hci_is_cloned {
                                format!(
                                    "已由本 AI 会话占用克隆机 {}（占用期间不会触发销毁）。排查完成后只需调用 machine.diagnostic_release(machine_code=\"{}\") 释放本会话占用（无需主动销毁）；释放占用后若 {} 分钟内未被其他 AI 会话接手复用，平台将自动销毁该克隆机。",
                                    leased.machine_code, leased.machine_code, leased.ai_diag_idle_ttl_minutes
                                )
                            } else {
                                format!(
                                    "已由本 AI 会话占用常驻机 {} 并进入维护模式。排查完成后调用 machine.diagnostic_release(machine_code=\"{}\") 释放占用并退出维护模式。",
                                    leased.machine_code, leased.machine_code
                                )
                            }, task_commit_hint_suffix),
                        })),
                        message: match action {
                            "reused_own_session" => {
                                format!("继续复用当前 AI 会话已占用的测试机 {}", leased.machine_code)
                            }
                            "reused_warm_diagnostic_clone" => format!(
                                "已复用温热待回收克隆机 {} 并绑定本 AI 会话占用（已取消其回收倒计时）",
                                leased.machine_code
                            ),
                            _ => format!(
                                "已占用测试机 {} 进入维护模式（release_behavior={release_behavior}）",
                                leased.machine_code
                            ),
                        },
                        summary,
                    });
                }
                Err(_) => {
                    skipped_notes.push(format!("{code} 已不存在/已销毁"));
                }
            }
        }

        // 1.5) Pass 2：无现成在线机可用时，优先开启/唤醒已存在但仅处于关机休眠态（尚未销毁）的超融合测试机，避免无谓克隆新机
        let uid = cctx.user.as_ref().map(|u| u.id.as_str()).unwrap_or("");
        if !bootable_candidates.is_empty() {
            if let Some(ref hci) = self.0.hci {
                for cand in &bootable_candidates {
                    let Ok(latest) = bridge.get_machine(&cand.machine_code).await else {
                        skipped_notes.push(format!("{} 已不存在/已销毁", cand.machine_code));
                        continue;
                    };
                    if latest.execution_status == "deleting" {
                        skipped_notes.push(format!("{} 正在删除中", latest.machine_code));
                        continue;
                    }
                    if !latest.ai_diag_session_id.trim().is_empty()
                        && latest.ai_diag_session_id != caller_session_id
                    {
                        skipped_notes.push(format!(
                            "{} 正被另一 AI 会话（{}）占用中",
                            latest.machine_code, latest.ai_diag_session_id
                        ));
                        continue;
                    }

                    // 并发窗口下可能刚刚上线：直接占用无需再次开机
                    if latest.agent_status == "online"
                        && !latest.advertise_host.trim().is_empty()
                        && latest.api_port > 0
                        && matches!(latest.execution_status.as_str(), "idle" | "maintenance")
                    {
                        set_agent_maintenance_best_effort(
                            &self.0,
                            &latest.machine_code,
                            true,
                            &reason,
                        )
                        .await?;
                        let leased = bridge
                            .acquire_ai_diagnostic_lease(
                                &latest.machine_code,
                                &caller_session_id,
                                ttl_minutes,
                            )
                            .await
                            .map_err(|e| {
                                map_service_error(e, "机器不存在", "机器正被其他 AI 会话占用")
                            })?;
                        let release_behavior = if leased.hci_is_cloned {
                            "release_occupancy_start_destroy_countdown"
                        } else {
                            "release_occupancy_exit_maintenance"
                        };
                        let mut summary = JsonMap::new();
                        summary.insert("action".into(), json!("acquired_existing"));
                        summary.insert("machine_code".into(), json!(leased.machine_code));
                        summary.insert("hci_is_cloned".into(), json!(leased.hci_is_cloned));
                        summary.insert(
                            "ai_diag_session_id".into(),
                            json!(leased.ai_diag_session_id),
                        );
                        return Ok(CommandResult {
                            data: Some(json!({
                                "action": "acquired_existing",
                                "machine_code": leased.machine_code,
                                "machine_name": leased.display_name(),
                                "os_type": leased.os_type,
                                "hci_is_cloned": leased.hci_is_cloned,
                                "hci_template_id": leased.hci_template_id,
                                "ai_diag_session_id": leased.ai_diag_session_id,
                                "ai_diag_idle_ttl_minutes": leased.ai_diag_idle_ttl_minutes,
                                "hci_auto_destroy_at": leased.hci_auto_destroy_at,
                                "maintenance": true,
                                "execution_status": "maintenance",
                                "release_behavior": release_behavior,
                                "task_git_commit": task_git_commit,
                                "skipped_candidates": skipped_notes,
                                "hint": format!("已占用测试机 {} 进入维护模式。{}", leased.machine_code, task_commit_hint_suffix),
                            })),
                            message: format!("已占用测试机 {} 进入维护模式", leased.machine_code),
                            summary,
                        });
                    }

                    let prev_exec = latest.execution_status.clone();
                    let prev_sid = latest.ai_diag_session_id.clone();
                    let prev_acq = latest.ai_diag_acquired_at;
                    let prev_rel = latest.ai_diag_released_at;
                    let prev_destroy = latest.hci_auto_destroy_at;

                    // 先预登记 AI 排障占用与维护态，避免开机上线瞬间被常规任务抢占或被回收器销毁
                    let leased = match bridge
                        .acquire_ai_diagnostic_lease(
                            &latest.machine_code,
                            &caller_session_id,
                            ttl_minutes,
                        )
                        .await
                    {
                        Ok(l) => l,
                        Err(err) => {
                            skipped_notes.push(format!(
                                "{} 预占用失败，跳过唤醒: {err}",
                                latest.machine_code
                            ));
                            continue;
                        }
                    };

                    let already_starting = latest.hci_power_state == domain::HCI_POWER_STARTING;
                    let power_op_id = if already_starting {
                        hci.list_power_operations(&latest.hci_cluster_id, 50)
                            .await
                            .ok()
                            .and_then(|ops| {
                                ops.into_iter().find(|o| {
                                    o.machine_code == latest.machine_code
                                        && matches!(
                                            o.action.as_str(),
                                            "power_on" | "reboot" | "force_reboot"
                                        )
                                        && !matches!(
                                            o.status.as_str(),
                                            "succeeded" | "failed" | "cancelled"
                                        )
                                })
                            })
                            .map(|o| o.id)
                            .unwrap_or_default()
                    } else {
                        match hci
                            .power_on_machine(
                                &latest.machine_code,
                                &format!("AI 排障自动开启已关机测试机（{reason}）"),
                                uid,
                            )
                            .await
                        {
                            Ok(pop) => pop.id,
                            Err(err) => {
                                // 若并发窗口下已有进行中的开机/重启单，直接复用等待而不要误判为开机失败并回退克隆
                                let active_boot_op = if err.to_string().contains("已有进行中")
                                {
                                    hci.list_power_operations(&latest.hci_cluster_id, 50)
                                        .await
                                        .ok()
                                        .and_then(|ops| {
                                            ops.into_iter().find(|o| {
                                                o.machine_code == latest.machine_code
                                                    && matches!(
                                                        o.action.as_str(),
                                                        "power_on" | "reboot" | "force_reboot"
                                                    )
                                                    && !matches!(
                                                        o.status.as_str(),
                                                        "succeeded" | "failed" | "cancelled"
                                                    )
                                            })
                                        })
                                } else {
                                    None
                                };
                                if let Some(existing_op) = active_boot_op {
                                    existing_op.id
                                } else {
                                    let _ = bridge
                                        .rollback_ai_diagnostic_lease(
                                            &latest.machine_code,
                                            &caller_session_id,
                                            &prev_exec,
                                            &prev_sid,
                                            prev_acq,
                                            prev_rel,
                                            prev_destroy,
                                        )
                                        .await;
                                    skipped_notes.push(format!(
                                        "{} 处于关机态但尝试开机失败: {err}",
                                        latest.machine_code
                                    ));
                                    continue;
                                }
                            }
                        }
                    };

                    // 同步等待该已关机测试机开机并等待 PZAgent 上线
                    let deadline =
                        tokio::time::Instant::now() + Duration::from_secs(wait_ready_secs);
                    let mut power_failed_reason: Option<String> = None;
                    while tokio::time::Instant::now() < deadline {
                        if let Ok(cur) = bridge.get_machine(&latest.machine_code).await {
                            if cur.agent_status == "online"
                                && !cur.advertise_host.trim().is_empty()
                                && cur.api_port > 0
                            {
                                let _ = set_agent_maintenance_best_effort(
                                    &self.0,
                                    &cur.machine_code,
                                    true,
                                    &reason,
                                )
                                .await;
                                let final_leased = bridge
                                    .acquire_ai_diagnostic_lease(
                                        &cur.machine_code,
                                        &caller_session_id,
                                        ttl_minutes,
                                    )
                                    .await
                                    .unwrap_or(cur);
                                let release_behavior = if final_leased.hci_is_cloned {
                                    "release_occupancy_start_destroy_countdown"
                                } else {
                                    "release_occupancy_exit_maintenance"
                                };
                                let mut summary = JsonMap::new();
                                summary.insert("action".into(), json!("booted_existing"));
                                summary.insert(
                                    "machine_code".into(),
                                    json!(final_leased.machine_code),
                                );
                                summary.insert(
                                    "hci_is_cloned".into(),
                                    json!(final_leased.hci_is_cloned),
                                );
                                summary.insert(
                                    "ai_diag_session_id".into(),
                                    json!(final_leased.ai_diag_session_id),
                                );
                                if !power_op_id.is_empty() {
                                    summary.insert("power_operation_id".into(), json!(power_op_id));
                                }
                                return Ok(CommandResult {
                                    data: Some(json!({
                                        "action": "booted_existing",
                                        "machine_code": final_leased.machine_code,
                                        "machine_name": final_leased.display_name(),
                                        "os_type": final_leased.os_type,
                                        "power_operation_id": power_op_id,
                                        "hci_is_cloned": final_leased.hci_is_cloned,
                                        "hci_template_id": final_leased.hci_template_id,
                                        "ai_diag_session_id": final_leased.ai_diag_session_id,
                                        "ai_diag_idle_ttl_minutes": final_leased.ai_diag_idle_ttl_minutes,
                                        "hci_auto_destroy_at": final_leased.hci_auto_destroy_at,
                                        "maintenance": true,
                                        "execution_status": "maintenance",
                                        "release_behavior": release_behavior,
                                        "task_git_commit": task_git_commit,
                                        "skipped_candidates": skipped_notes,
                                        "hint": format!("{}{}", if final_leased.hci_is_cloned {
                                            format!(
                                                "原测试机 {} 仅处于关机态（未销毁），已直接开机唤醒并由本 AI 会话占用进入维护模式（无需克隆新机）。排查完成后只需调用 machine.diagnostic_release(machine_code=\"{}\") 释放本会话占用；释放占用后 {} 分钟内若无其他 AI 会话复用，平台将自动销毁该克隆机。",
                                                final_leased.machine_code, final_leased.machine_code, final_leased.ai_diag_idle_ttl_minutes
                                            )
                                        } else {
                                            format!(
                                                "原测试机 {} 仅处于关机态（未销毁），已直接开机唤醒并由本 AI 会话占用进入维护模式（无需克隆新机）。排查完成后调用 machine.diagnostic_release(machine_code=\"{}\") 释放占用并退出维护模式。",
                                                final_leased.machine_code, final_leased.machine_code
                                            )
                                        }, task_commit_hint_suffix),
                                    })),
                                    message: format!(
                                        "已自动开启未销毁的关机测试机 {} 并进入维护模式（无需克隆新机）",
                                        final_leased.machine_code
                                    ),
                                    summary,
                                });
                            }
                        }
                        if !power_op_id.is_empty() {
                            if let Ok(pop) = hci.get_power_operation(&power_op_id).await {
                                if matches!(pop.status.as_str(), "failed" | "cancelled") {
                                    power_failed_reason = Some(if pop.error_message.is_empty() {
                                        format!("开机任务结束状态={}", pop.status)
                                    } else {
                                        pop.error_message
                                    });
                                    break;
                                }
                            }
                        }
                        tokio::time::sleep(Duration::from_secs(3)).await;
                    }

                    if let Some(fail_msg) = power_failed_reason {
                        let _ = bridge
                            .rollback_ai_diagnostic_lease(
                                &latest.machine_code,
                                &caller_session_id,
                                &prev_exec,
                                &prev_sid,
                                prev_acq,
                                prev_rel,
                                prev_destroy,
                            )
                            .await;
                        skipped_notes
                            .push(format!("{} 自动开机失败: {fail_msg}", latest.machine_code));
                        continue;
                    }

                    // 仍在开机启动中：保留预占用并返回 booting_in_progress，告知 AI 轮询等待而不要另行克隆
                    let release_behavior = if leased.hci_is_cloned {
                        "release_occupancy_start_destroy_countdown"
                    } else {
                        "release_occupancy_exit_maintenance"
                    };
                    let mut summary = JsonMap::new();
                    summary.insert("action".into(), json!("booting_in_progress"));
                    summary.insert("machine_code".into(), json!(leased.machine_code));
                    summary.insert("hci_is_cloned".into(), json!(leased.hci_is_cloned));
                    summary.insert(
                        "ai_diag_session_id".into(),
                        json!(leased.ai_diag_session_id),
                    );
                    if !power_op_id.is_empty() {
                        summary.insert("power_operation_id".into(), json!(power_op_id));
                    }
                    return Ok(CommandResult {
                        data: Some(json!({
                            "action": "booting_in_progress",
                            "machine_code": leased.machine_code,
                            "machine_name": leased.display_name(),
                            "os_type": leased.os_type,
                            "power_operation_id": power_op_id,
                            "hci_is_cloned": leased.hci_is_cloned,
                            "hci_template_id": leased.hci_template_id,
                            "ai_diag_session_id": leased.ai_diag_session_id,
                            "ai_diag_idle_ttl_minutes": leased.ai_diag_idle_ttl_minutes,
                            "maintenance": true,
                            "execution_status": "maintenance",
                            "release_behavior": release_behavior,
                            "task_git_commit": task_git_commit,
                            "skipped_candidates": skipped_notes,
                            "hint": format!(
                                "测试机 {} 仅处于关机态（未销毁），已触发开机唤醒并预登记本 AI 会话占用（严禁另行克隆新机）。请调用只读能力 machine.diagnostic_status(machine_code=\"{}\") 轮询等待直到 ready_for_diagnostics=true（agent_status=online）后直接在该机排查。{}",
                                leased.machine_code, leased.machine_code, task_commit_hint_suffix
                            ),
                        })),
                        message: format!(
                            "测试机 {} 尚未销毁，已触发开机唤醒并预占用，正在等待 PZAgent 上线（无需克隆新机）",
                            leased.machine_code
                        ),
                        summary,
                    });
                }
            }
        }

        if !allow_clone {
            return Err(CommandError::new(
                409,
                format!(
                    "未找到可用的现有排障机器，且 allow_clone=false（详情：{}）",
                    if skipped_notes.is_empty() {
                        "无候选机器".to_string()
                    } else {
                        skipped_notes.join("；")
                    }
                ),
            ));
        }

        // 2) 对应机器确实已销毁或均不可用 -> 按任务/任务模板解析超融合 VM 模板并克隆 1 台排障机
        let Some(ref hci) = self.0.hci else {
            return Err(CommandError::new(
                501,
                "当前平台未启用超融合（HCI）服务，无法按模板克隆排障机",
            ));
        };

        let mut target_vm_tpl_id = inferred_vm_tpl_id;
        if target_vm_tpl_id.is_empty() {
            if let Some(id) = inferred_vm_tpl_from_machine {
                target_vm_tpl_id = id;
            }
        }

        if target_vm_tpl_id.is_empty() {
            return Err(CommandError::new(
                404,
                format!(
                    "原机器不可用（{}），且未找到与该任务/任务模板匹配的可用超融合克隆模板，请显式传入 vm_template_id",
                    if skipped_notes.is_empty() {
                        "无可用原机".to_string()
                    } else {
                        skipped_notes.join("；")
                    }
                ),
            ));
        }

        let op = hci
            .request_ai_diagnostic_clone(
                &target_vm_tpl_id,
                AiDiagnosticCloneInput {
                    task_id: tid.clone(),
                    ttl_minutes: Some(ttl_minutes),
                    user_id: uid.to_string(),
                    session_id: caller_session_id.clone(),
                    reason: reason.clone(),
                    project_ids: if target_project_id.is_empty() {
                        None
                    } else {
                        Some(vec![target_project_id.clone()])
                    },
                },
            )
            .await
            .map_err(|e| map_service_error(e, "超融合克隆模板不存在", ""))?;

        // 可选同步等待克隆机开机、认领并进入维护模式
        let deadline = tokio::time::Instant::now() + Duration::from_secs(wait_ready_secs);
        let mut latest_op = op.clone();
        while tokio::time::Instant::now() < deadline {
            if let Ok(cur) = hci.get_clone_operation(&op.id).await {
                latest_op = cur;
            }
            match latest_op.status.as_str() {
                "failed" | "cancelled" => {
                    return Err(CommandError::new(
                        502,
                        format!(
                            "AI 排障克隆失败 ({}): {}",
                            latest_op.status,
                            if latest_op.error_message.is_empty() {
                                "未知原因"
                            } else {
                                &latest_op.error_message
                            }
                        ),
                    ));
                }
                "succeeded" if !latest_op.claimed_machine_code.is_empty() => {
                    if let Ok(m) = bridge.get_machine(&latest_op.claimed_machine_code).await {
                        if m.agent_status == "online"
                            && !m.advertise_host.trim().is_empty()
                            && m.api_port > 0
                        {
                            let _ = set_agent_maintenance_best_effort(
                                &self.0,
                                &m.machine_code,
                                true,
                                &reason,
                            )
                            .await;
                            let leased = bridge
                                .acquire_ai_diagnostic_lease(
                                    &m.machine_code,
                                    &caller_session_id,
                                    ttl_minutes,
                                )
                                .await
                                .unwrap_or(m);
                            let mut summary = JsonMap::new();
                            summary.insert("action".into(), json!("cloned_new"));
                            summary.insert("machine_code".into(), json!(leased.machine_code));
                            summary.insert("operation_id".into(), json!(latest_op.id));
                            summary.insert(
                                "ai_diag_session_id".into(),
                                json!(leased.ai_diag_session_id),
                            );
                            return Ok(CommandResult {
                                data: Some(json!({
                                    "action": "cloned_new",
                                    "operation_id": latest_op.id,
                                    "vm_template_id": target_vm_tpl_id,
                                    "machine_code": leased.machine_code,
                                    "machine_name": leased.display_name(),
                                    "os_type": leased.os_type,
                                    "hci_is_cloned": true,
                                    "hci_clone_purpose": HCI_CLONE_PURPOSE_AI_DIAGNOSTIC,
                                    "ai_diag_session_id": leased.ai_diag_session_id,
                                    "ai_diag_idle_ttl_minutes": leased.ai_diag_idle_ttl_minutes,
                                    "hci_auto_destroy_at": leased.hci_auto_destroy_at,
                                    "maintenance": true,
                                    "execution_status": "maintenance",
                                    "release_behavior": "release_occupancy_start_destroy_countdown",
                                    "task_git_commit": task_git_commit,
                                    "skipped_candidates": skipped_notes,
                                    "hint": format!(
                                        "已按模板克隆并绑定本 AI 会话占用（占用期间不会倒计时销毁）。排查完成后只需调用 machine.diagnostic_release(machine_code=\"{}\") 释放本会话占用（无需主动销毁）；自释放占用起 {} 分钟内若无其他 AI 会话复用，平台将自动销毁该虚拟机。{}",
                                        leased.machine_code, ttl_minutes, task_commit_hint_suffix
                                    ),
                                })),
                                message: format!(
                                    "AI 排障克隆机 {} 已就绪并由本会话占用（释放占用后闲置 {} 分钟自动销毁）",
                                    leased.machine_code, ttl_minutes
                                ),
                                summary,
                            });
                        }
                    }
                }
                _ => {}
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }

        let mut summary = JsonMap::new();
        summary.insert("action".into(), json!("cloning_in_progress"));
        summary.insert("operation_id".into(), json!(latest_op.id));
        summary.insert("status".into(), json!(latest_op.status));
        summary.insert("idle_ttl_minutes".into(), json!(ttl_minutes));
        Ok(CommandResult {
            data: Some(json!({
                "action": "cloning_in_progress",
                "operation_id": latest_op.id,
                "vm_template_id": target_vm_tpl_id,
                "target_vm_name": latest_op.target_vm_name,
                "status": latest_op.status,
                "ai_diag_session_id": caller_session_id,
                "idle_ttl_minutes": ttl_minutes,
                "task_git_commit": task_git_commit,
                "skipped_candidates": skipped_notes,
                "hint": format!(
                    "排障克隆机仍在克隆/启动中，上线后将自动进入维护模式并归属本 AI 会话占用（释放占用后再开始销毁倒计时）。请调用只读能力 machine.diagnostic_status(operation_id=...) 轮询直到 status=succeeded 并拿到 machine_code。{}",
                    task_commit_hint_suffix
                ),
            })),
            message: format!(
                "已发起 AI 排障克隆（operation_id={}，当前状态={}，释放占用后闲置 {} 分钟自动销毁）",
                latest_op.id, latest_op.status, ttl_minutes
            ),
            summary,
        })
    }
}

struct MachineDiagnosticReleaseCmd(Deps);
#[async_trait]
impl Command for MachineDiagnosticReleaseCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "machine.diagnostic_release".into(),
            domain: "machine".into(),
            label: "释放 AI 对排障测试机的占用".into(),
            summary: "AI 排查完成后调用，仅释放当前 AI 会话对该机器的占用（不主动销毁克隆虚拟机）：若为克隆机则保持温热待复用状态并从此刻起开始回收倒计时，到期前未被其他 AI 会话占用则由平台自动销毁；若为常驻机则退出维护模式恢复正常调度".into(),
            keywords: [
                "释放排障机",
                "释放占用",
                "归还排障机",
                "退出维护",
                "释放机器",
                "diagnostic release",
                "release occupancy",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            mode: MODE_WRITE.into(),
            danger: false,
            permission: Permission::new("POST", "/api/v1/machines/{machine_code}/debug/commands"),
            form_title: "释放 AI 对排障测试机的占用".into(),
            submit_label: "确认释放占用".into(),
            ..Default::default()
        }
    }

    async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![
            f_readonly("machine_code", "机器码"),
            f_text(
                "session_id",
                "释放的 AI 会话 ID（可选，留空自动匹配当前 AI 会话）",
                "释放配置",
                false,
                None,
                128,
                "",
            ),
            f_num(
                "idle_ttl_minutes",
                "克隆机释放后的闲置销毁倒计时（分钟，可选，10~240，留空沿用占用时设置或默认 60）",
                "释放配置",
                false,
                None,
                true,
                Some(AI_DIAGNOSTIC_MIN_TTL_MINUTES as f64),
                Some(AI_DIAGNOSTIC_MAX_TTL_MINUTES as f64),
                "",
            ),
            f_text(
                "reason",
                "释放说明（可选）",
                "释放配置",
                false,
                None,
                300,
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
        let eff_ttl = if m.ai_diag_idle_ttl_minutes > 0 {
            m.ai_diag_idle_ttl_minutes
        } else {
            AI_DIAGNOSTIC_DEFAULT_TTL_MINUTES
        };
        let notice = if m.hci_is_cloned {
            format!(
                "仅释放当前 AI 会话对该克隆机的占用（不会立刻销毁虚拟机）；释放后自当前起 {eff_ttl} 分钟内若未被其他 AI 会话复用，平台将自动销毁该虚拟机。"
            )
        } else {
            "该机器为常驻测试机，释放 AI 占用后将退出维护模式并恢复正常任务调度。".to_string()
        };
        Ok(machine_target_info(&m, &notice))
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少机器码", &[("machine_code", "请填写机器码")])
    }

    async fn execute(&self, cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let code = str_val(p, "machine_code");
        let reason = {
            let r = str_val(p, "reason");
            if r.is_empty() {
                "AI 排查完成释放占用".to_string()
            } else {
                r
            }
        };
        let caller_session_id = {
            let from_param = str_val(p, "session_id");
            if !from_param.is_empty() {
                from_param
            } else {
                cctx.session_id.trim().to_string()
            }
        };
        let idle_ttl_override = p
            .get("idle_ttl_minutes")
            .and_then(parse_number)
            .map(|n| n as i32)
            .filter(|&v| v > 0);

        let bridge = self.0.bridge.as_ref().unwrap();
        let saved = bridge
            .release_ai_diagnostic_lease(&code, &caller_session_id, idle_ttl_override)
            .await
            .map_err(|e| map_service_error(e, "机器不存在", "机器当前由另一 AI 会话占用"))?;

        if saved.hci_is_cloned {
            let mut summary = JsonMap::new();
            summary.insert("action".into(), json!("released_occupancy_pending_destroy"));
            summary.insert("machine_code".into(), json!(code));
            summary.insert("hci_is_cloned".into(), json!(true));
            summary.insert(
                "idle_ttl_minutes".into(),
                json!(saved.ai_diag_idle_ttl_minutes),
            );
            summary.insert("auto_destroy_at".into(), json!(saved.hci_auto_destroy_at));
            return Ok(CommandResult {
                data: Some(json!({
                    "action": "released_occupancy_pending_destroy",
                    "machine_code": code,
                    "hci_is_cloned": true,
                    "occupied": false,
                    "released_at": saved.ai_diag_released_at,
                    "idle_ttl_minutes": saved.ai_diag_idle_ttl_minutes,
                    "auto_destroy_at": saved.hci_auto_destroy_at,
                    "destroyed_now": false,
                })),
                message: format!(
                    "已释放 AI 会话对克隆机 {code} 的占用（未主动销毁）；自此刻起 {} 分钟内若无其他 AI 会话复用，平台将自动销毁该虚拟机",
                    saved.ai_diag_idle_ttl_minutes
                ),
                summary,
            });
        }

        let _ = set_agent_maintenance_best_effort(&self.0, &code, false, &reason).await;
        let mut summary = JsonMap::new();
        summary.insert(
            "action".into(),
            json!("released_occupancy_exited_maintenance"),
        );
        summary.insert("machine_code".into(), json!(code));
        summary.insert("maintenance".into(), json!(false));
        Ok(CommandResult {
            data: Some(json!({
                "action": "released_occupancy_exited_maintenance",
                "machine_code": code,
                "hci_is_cloned": false,
                "occupied": false,
                "released_at": saved.ai_diag_released_at,
                "maintenance": false,
                "execution_status": "idle",
            })),
            message: format!("已释放 AI 会话对常驻机 {code} 的占用并退出维护模式"),
            summary,
        })
    }
}

pub(super) fn diagnostic_machine_commands(deps: &Deps) -> Vec<Arc<dyn Command>> {
    vec![
        Arc::new(MachineDiagnosticAcquireCmd(deps.clone())),
        Arc::new(MachineDiagnosticReleaseCmd(deps.clone())),
    ]
}
