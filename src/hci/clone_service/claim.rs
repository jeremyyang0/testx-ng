use anyhow::Result;
use chrono::{Duration as ChronoDuration, Utc};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

use crate::domain;
use crate::hci::VMInfo;
use crate::store::MachineHciStatePatch;

use super::helpers::*;
use super::types::*;
use super::CloneService;

impl CloneService {
    /// 检测已纳管机器收到的注册/心跳 MAC 是否实际属于另一台动态克隆机（克隆机沿用了模板机 `machine_code`）。
    /// 命中时拒绝污染原模板机记录，触发明确告警；若克隆流水仍处于待认领阶段，将排障提示写入 `op.error_message`（不提前置失败）。
    pub async fn detect_cloned_machine_code_conflict(
        &self,
        existing: &domain::Machine,
        incoming_macs: &[String],
    ) -> Option<String> {
        if !existing.is_hci_managed() || incoming_macs.is_empty() {
            return None;
        }
        let (_, mut norm_incoming) = domain::normalize_mac_list("", incoming_macs);
        if norm_incoming.is_empty() {
            return None;
        }
        norm_incoming.sort();

        let active_ops = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default();

        let matched_active = active_ops.into_iter().find(|op| {
            op.action == "clone"
                && !op.new_vm_id.is_empty()
                && !op.new_mac_addresses.is_empty()
                && !(op.cluster_id == existing.hci_cluster_id && op.new_vm_id == existing.hci_vm_id)
                && domain::has_mac_intersection(&op.new_mac_addresses, &norm_incoming)
        });

        if let Some(mut op) = matched_active {
            let reason = format!(
                "检测到动态克隆机 {} ({}) 上报 MAC {:?} 沿用了已有机器 {} ({}) 的 machine_code，已拒绝覆盖模板机状态；请升级模板机 pzagent 或清理模板机 data/machine_code 后重试",
                op.target_vm_name,
                op.new_vm_id,
                norm_incoming,
                existing.display_name(),
                existing.machine_code,
            );
            // 仅在尚未写入冲突提示时回填 error_message，避免周期心跳重复刷新 op.updated_at 干扰认领超时计时
            if op.error_message.trim().is_empty()
                || !op.error_message.contains(&existing.machine_code)
            {
                op.error_message = reason.clone();
                let _ = self.repo.update_hci_clone_operation(op.clone()).await;
            }
            let mut payload = BTreeMap::new();
            payload.insert("cluster_id".into(), json!(op.cluster_id));
            payload.insert("operation_id".into(), json!(op.id));
            payload.insert("template_id".into(), json!(op.template_id));
            payload.insert("clone_vm_id".into(), json!(op.new_vm_id));
            payload.insert("clone_vm_name".into(), json!(op.target_vm_name));
            payload.insert("clone_macs".into(), json!(op.new_mac_addresses));
            payload.insert("conflict_machine_code".into(), json!(existing.machine_code));
            payload.insert("conflict_vm_id".into(), json!(existing.hci_vm_id));
            self.raise_alert(
                domain::ALERT_LEVEL_WARNING,
                &format!("hci:clone_machine_code_conflict:{}", op.id),
                &format!(
                    "动态克隆机沿用了模板机 machine_code（{}）",
                    op.target_vm_name
                ),
                &reason,
                payload,
            )
            .await;
            warn!(
                clone_vm_name = %op.target_vm_name,
                clone_vm_id = %op.new_vm_id,
                conflict_machine_code = %existing.machine_code,
                incoming_macs = ?norm_incoming,
                "拒绝动态克隆机冒用模板机 machine_code 注册/心跳"
            );
            return Some(reason);
        }

        // 即使克隆流水已超时失败或结束，若克隆机仍开机并用模板机 machine_code 发心跳，同样拦截以防模板机状态闪烁
        let recent_ops = self
            .repo
            .list_hci_clone_operations(&existing.hci_cluster_id, 200)
            .await
            .unwrap_or_default();
        let deleted_vm_ids: HashSet<String> = recent_ops
            .iter()
            .filter(|op| op.action == "delete" && op.status == "succeeded")
            .flat_map(|op| [op.new_vm_id.as_str(), op.source_vm_id.as_str()])
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .collect();

        for op in recent_ops {
            if op.action != "clone"
                || op.new_vm_id.is_empty()
                || op.new_mac_addresses.is_empty()
                || deleted_vm_ids.contains(&op.new_vm_id)
            {
                continue;
            }
            if op.cluster_id == existing.hci_cluster_id && op.new_vm_id == existing.hci_vm_id {
                continue;
            }
            if domain::has_mac_intersection(&op.new_mac_addresses, &norm_incoming) {
                let reason = format!(
                    "检测到动态克隆机 {} ({}) 上报 MAC {:?} 沿用了已有机器 {} ({}) 的 machine_code，已拒绝覆盖模板机状态；请清理克隆机 data/machine_code 后重启 pzagent",
                    op.target_vm_name,
                    op.new_vm_id,
                    norm_incoming,
                    existing.display_name(),
                    existing.machine_code,
                );
                let mut payload = BTreeMap::new();
                payload.insert("cluster_id".into(), json!(op.cluster_id));
                payload.insert("operation_id".into(), json!(op.id));
                payload.insert("template_id".into(), json!(op.template_id));
                payload.insert("clone_vm_id".into(), json!(op.new_vm_id));
                payload.insert("clone_vm_name".into(), json!(op.target_vm_name));
                payload.insert("clone_macs".into(), json!(op.new_mac_addresses));
                payload.insert("conflict_machine_code".into(), json!(existing.machine_code));
                payload.insert("conflict_vm_id".into(), json!(existing.hci_vm_id));
                self.raise_alert(
                    domain::ALERT_LEVEL_WARNING,
                    &format!("hci:clone_machine_code_conflict:{}", op.id),
                    &format!(
                        "动态克隆机沿用了模板机 machine_code（{}）",
                        op.target_vm_name
                    ),
                    &reason,
                    payload,
                )
                .await;
                warn!(
                    clone_vm_name = %op.target_vm_name,
                    clone_vm_id = %op.new_vm_id,
                    conflict_machine_code = %existing.machine_code,
                    incoming_macs = ?norm_incoming,
                    "拦截已结束克隆流水的克隆机冒用模板机 machine_code"
                );
                return Some(reason);
            }
        }

        None
    }

    /// 结合超融合实时 VM 列表补采未认领克隆单的缺失/变更 MAC，并对尚未认领或被 `auto_bind` 误绑的机器执行一次兜底认领/修复。
    pub async fn reconcile_clone_ops_with_vms(
        self: &Arc<Self>,
        cluster_id: &str,
        vms: &[VMInfo],
    ) -> usize {
        if vms.is_empty() {
            return 0;
        }
        let vm_by_id: HashMap<&str, &VMInfo> = vms.iter().map(|v| (v.vm_id.as_str(), v)).collect();
        let now = Utc::now();
        let lookback_cutoff = now - ChronoDuration::hours(LATE_CLAIM_LOOKBACK_HOURS);

        let mut candidate_ops: Vec<domain::HCICloneOperation> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        if let Ok(active) = self.repo.list_active_hci_clone_operations().await {
            for op in active {
                if op.cluster_id == cluster_id
                    && op.action == "clone"
                    && op.claimed_machine_code.is_empty()
                    && !op.new_vm_id.is_empty()
                    && seen_ids.insert(op.id.clone())
                {
                    candidate_ops.push(op);
                }
            }
        }
        if let Ok(recent) = self.repo.list_hci_clone_operations(cluster_id, 500).await {
            for op in recent {
                if op.cluster_id == cluster_id
                    && op.action == "clone"
                    && matches!(op.status.as_str(), "failed" | "cancelled")
                    && op.claimed_machine_code.is_empty()
                    && !op.new_vm_id.is_empty()
                    && op.created_at >= lookback_cutoff
                    && seen_ids.insert(op.id.clone())
                {
                    candidate_ops.push(op);
                }
            }
        }
        if candidate_ops.is_empty() {
            return 0;
        }

        let mut unclaimed_vm_ids: HashSet<String> = HashSet::new();
        for mut op in candidate_ops {
            unclaimed_vm_ids.insert(op.new_vm_id.clone());
            if let Some(vm) = vm_by_id.get(op.new_vm_id.as_str()) {
                let (_, live_macs) = domain::normalize_mac_list("", &vm.mac_addresses);
                let (_, mut existing_macs) = domain::normalize_mac_list("", &op.new_mac_addresses);
                let mut changed = false;
                for mac in live_macs {
                    if !existing_macs.iter().any(|m| m == &mac) {
                        existing_macs.push(mac);
                        changed = true;
                    }
                }
                if op.target_vm_name.trim().is_empty() && !vm.name.trim().is_empty() {
                    op.target_vm_name = vm.name.trim().to_string();
                    changed = true;
                }
                if changed {
                    op.new_mac_addresses = existing_macs;
                    let _ = self.repo.update_hci_clone_operation(op).await;
                }
            }
        }

        let machines = self.repo.list_machines().await.unwrap_or_default();
        let mut changed_count = 0usize;
        for m in machines {
            let needs_claim = !m.is_hci_managed()
                || (!m.hci_is_cloned
                    && m.hci_cluster_id == cluster_id
                    && unclaimed_vm_ids.contains(&m.hci_vm_id));
            if !needs_claim {
                continue;
            }
            if self
                .claim_cloned_machine(&m.machine_code)
                .await
                .unwrap_or(false)
            {
                changed_count += 1;
            }
        }
        changed_count
    }

    /// 返回集群内需被通用 `auto_bind` 避让的未认领克隆 VM ID 与 MAC 集合（涵盖活跃单与近期未认领的 `failed`/`cancelled` 单）。
    pub async fn collect_unclaimed_clone_guards(
        &self,
        cluster_id: &str,
    ) -> (HashSet<String>, HashSet<String>) {
        let mut vm_ids: HashSet<String> = HashSet::new();
        let mut macs: HashSet<String> = HashSet::new();
        let cutoff = Utc::now() - ChronoDuration::hours(LATE_CLAIM_LOOKBACK_HOURS);

        let mut push_op = |op: &domain::HCICloneOperation| {
            if op.cluster_id != cluster_id
                || op.action != "clone"
                || !op.claimed_machine_code.is_empty()
            {
                return;
            }
            if !op.new_vm_id.trim().is_empty() {
                vm_ids.insert(op.new_vm_id.trim().to_string());
            }
            for raw_mac in &op.new_mac_addresses {
                let norm = domain::normalize_mac_address(raw_mac);
                if !norm.is_empty() {
                    macs.insert(norm);
                }
            }
        };

        if let Ok(active) = self.repo.list_active_hci_clone_operations().await {
            for op in &active {
                push_op(op);
            }
        }
        if let Ok(recent) = self.repo.list_hci_clone_operations(cluster_id, 500).await {
            for op in &recent {
                if matches!(op.status.as_str(), "failed" | "cancelled") && op.created_at >= cutoff {
                    push_op(op);
                }
            }
        }
        (vm_ids, macs)
    }

    /// 在机器注册、心跳或集群同步时按 MAC（兼容未升级旧 Agent 的 4 格式 MAC-MD5）或已误绑 `vm_id` 自动认领动态克隆机：
    /// - 优先匹配活跃克隆单（`cloning` / `configuring` / `booting` / `waiting_claim`）；
    /// - 活跃单未命中时回查近期（24h 内）未认领的 `failed` / `cancelled` 克隆单，杜绝迟到开机或误绑导致未改名、丢失动态克隆机标签。
    pub async fn claim_cloned_machine(self: &Arc<Self>, machine_code: &str) -> Result<bool> {
        let mut stale_destroy_target: Option<BatchDestroyTarget> = None;
        let mut ai_diag_maint_target: Option<(String, String, i32)> = None;
        let claimed = {
            let _guard = self.claim_mu.lock().await;
            let Ok(mut machine) = self.repo.get_machine(machine_code).await else {
                return Ok(false);
            };
            if machine.hci_is_cloned {
                return Ok(false);
            }
            let already_managed = machine.is_hci_managed();
            let now = Utc::now();
            let lookback_cutoff = now - ChronoDuration::hours(LATE_CLAIM_LOOKBACK_HOURS);

            let active_ops = self.repo.list_active_hci_clone_operations().await?;
            let mut active_candidates: Vec<domain::HCICloneOperation> = active_ops
                .into_iter()
                .filter(|op| {
                    op.action == "clone"
                        && matches!(
                            op.status.as_str(),
                            "cloning" | "configuring" | "booting" | "waiting_claim"
                        )
                        && op.claimed_machine_code.is_empty()
                        && !op.new_vm_id.is_empty()
                })
                .collect();
            active_candidates.sort_by_key(|op| op.created_at);

            let active_ids: HashSet<String> =
                active_candidates.iter().map(|o| o.id.clone()).collect();
            let recent_cluster_filter = if already_managed {
                machine.hci_cluster_id.as_str()
            } else {
                ""
            };
            let mut late_candidates: Vec<domain::HCICloneOperation> = self
                .repo
                .list_hci_clone_operations(recent_cluster_filter, 500)
                .await
                .unwrap_or_default()
                .into_iter()
                .filter(|op| {
                    !active_ids.contains(&op.id)
                        && op.action == "clone"
                        && matches!(op.status.as_str(), "failed" | "cancelled")
                        && op.claimed_machine_code.is_empty()
                        && !op.new_vm_id.is_empty()
                        && op.created_at >= lookback_cutoff
                })
                .collect();
            late_candidates.sort_by_key(|a| std::cmp::Reverse(a.created_at));

            let mut all_candidates = active_candidates;
            all_candidates.extend(late_candidates);
            if all_candidates.is_empty() {
                return Ok(false);
            }

            let (_, machine_macs_vec) =
                domain::normalize_mac_list(&machine.mac_address, &machine.mac_addresses);
            let machine_macs: HashSet<String> = machine_macs_vec.into_iter().collect();
            let code_lower = machine.machine_code.trim().to_ascii_lowercase();

            let mut matched_op: Option<domain::HCICloneOperation> = None;
            for op in all_candidates {
                if op.new_vm_id == op.source_vm_id {
                    continue;
                }
                if already_managed {
                    // 已被通用 auto_bind 误绑的机器：仅按 (hci_cluster_id, hci_vm_id) 精确匹配对应克隆单，绝不误伤源模板机或常驻机
                    if op.cluster_id == machine.hci_cluster_id && op.new_vm_id == machine.hci_vm_id
                    {
                        matched_op = Some(op);
                        break;
                    }
                    continue;
                }
                let (_, op_macs_vec) = domain::normalize_mac_list("", &op.new_mac_addresses);
                let op_macs: HashSet<String> = op_macs_vec.into_iter().collect();
                if op_macs.is_empty() {
                    continue;
                }
                if !machine_macs.is_empty() && machine_macs.iter().any(|m| op_macs.contains(m)) {
                    matched_op = Some(op);
                    break;
                }
                if machine_macs.is_empty() && !code_lower.is_empty() {
                    let mut candidates = HashSet::new();
                    for mac in &op_macs {
                        candidates.extend(domain::mac_machine_code_candidates(mac));
                    }
                    if candidates.contains(&code_lower) {
                        matched_op = Some(op);
                        break;
                    }
                }
            }

            let Some(mut op) = matched_op else {
                return Ok(false);
            };
            let was_late_recovery = matches!(op.status.as_str(), "failed" | "cancelled");

            let is_stale_cancelled = op.status == "cancelled"
                || (op.trigger_source == "auto_demand"
                    && !op.trigger_task_id.is_empty()
                    && self.is_task_stopped(&op.trigger_task_id).await);

            // 若该克隆单已取消或所属任务已停止：只要机器没有承载活跃任务租约，拒绝入池、删除幽灵记录并异步彻底销毁超融合 VM
            let active_allocs_busy = if is_stale_cancelled {
                let active_allocs = self
                    .repo
                    .list_active_allocations()
                    .await
                    .unwrap_or_default();
                active_allocs
                    .iter()
                    .any(|a| a.machine_code == machine.machine_code)
                    || !machine.current_task_id.is_empty()
                    || !machine.current_execution_id.is_empty()
                    || matches!(
                        machine.execution_status.as_str(),
                        "preparing" | "running" | "stopping"
                    )
            } else {
                false
            };

            if is_stale_cancelled && !active_allocs_busy {
                op.status = "cancelled".into();
                op.completed_at = Some(now);
                op.error_message =
                    "克隆单已取消或所属任务已停止，拒绝认领入池并自动彻底删除该克隆虚拟机".into();
                let _ = self.repo.update_hci_clone_operation(op.clone()).await;
                // 先将机器置为 deleting 而不是直接 delete_machine，由持久化删除单在真正删完超融合 VM 后再清理机器行，杜绝崩溃产生孤儿 VM
                self.mark_machine_deleting(&machine).await;
                stale_destroy_target = Some(BatchDestroyTarget {
                    cluster_id: op.cluster_id,
                    vm_id: op.new_vm_id,
                    vm_name: op.target_vm_name,
                    template_id: op.template_id,
                    machine_code: machine.machine_code.clone(),
                    mac_addresses: op.new_mac_addresses,
                    vcpu: op.target_vcpu,
                    memory_mb: op.target_memory_mb,
                    trigger_task_id: op.trigger_task_id,
                });
                true
            } else {
                // 防御性检查：避免重复认领同一个 vm_id
                let all_machines = self.repo.list_machines().await.unwrap_or_default();
                if all_machines.iter().any(|other| {
                    other.machine_code != machine.machine_code
                        && other.hci_cluster_id == op.cluster_id
                        && other.hci_vm_id == op.new_vm_id
                }) {
                    return Ok(false);
                }

                let tpl_opt = if !op.template_id.is_empty() {
                    self.repo.get_hci_vm_template(&op.template_id).await.ok()
                } else {
                    None
                };
                let tpl_os_type = tpl_opt
                    .as_ref()
                    .map(|t| t.os_type.trim().to_string())
                    .unwrap_or_default();

                let is_ai_diag = op.trigger_source == HCI_CLONE_PURPOSE_AI_DIAGNOSTIC;
                let resolved_target_name = if !op.target_vm_name.trim().is_empty() {
                    op.target_vm_name.trim().to_string()
                } else if !machine.hci_vm_name.trim().is_empty() {
                    machine.hci_vm_name.trim().to_string()
                } else {
                    machine.name.clone()
                };
                machine.hci_cluster_id = op.cluster_id.clone();
                machine.hci_vm_id = op.new_vm_id.clone();
                machine.hci_vm_name = resolved_target_name.clone();
                if !resolved_target_name.is_empty() {
                    machine.name = resolved_target_name.clone();
                    machine.hci_name_locked = true;
                }
                machine.hci_is_cloned = true;
                machine.hci_template_id = op.template_id.clone();
                if is_ai_diag {
                    let idle_ttl = if op.idle_ttl_minutes > 0 {
                        op.idle_ttl_minutes
                            .clamp(AI_DIAGNOSTIC_MIN_TTL_MINUTES, AI_DIAGNOSTIC_MAX_TTL_MINUTES)
                    } else {
                        AI_DIAGNOSTIC_DEFAULT_TTL_MINUTES
                    };
                    machine.hci_clone_purpose = HCI_CLONE_PURPOSE_AI_DIAGNOSTIC.into();
                    machine.execution_status = "maintenance".into();
                    machine.ai_diag_idle_ttl_minutes = idle_ttl;
                    let req_sid = op.requested_by_session_id.trim();
                    if !req_sid.is_empty() {
                        // 认领上线后直接由发起克隆的 AI 会话占用；销毁倒计时从 AI 释放占用时再起算
                        machine.ai_diag_session_id = req_sid.to_string();
                        machine.ai_diag_acquired_at = Some(now);
                        machine.ai_diag_released_at = None;
                        machine.hci_auto_destroy_at = None;
                    } else {
                        // 未绑定会话 ID 时视为已处于待复用/待回收态
                        machine.ai_diag_session_id.clear();
                        machine.ai_diag_acquired_at = None;
                        machine.ai_diag_released_at = Some(now);
                        machine.hci_auto_destroy_at = op
                            .auto_destroy_at
                            .or_else(|| Some(now + ChronoDuration::minutes(idle_ttl as i64)));
                    }
                }
                machine.hci_power_policy = if op.target_power_policy.is_empty() {
                    domain::HCI_POLICY_ELASTIC.into()
                } else {
                    op.target_power_policy.clone()
                };
                machine.hci_power_state = if machine.agent_status == "online" {
                    domain::HCI_POWER_RUNNING.into()
                } else {
                    domain::HCI_POWER_STARTING.into()
                };
                machine.hci_vcpu = op.target_vcpu.max(1);
                machine.hci_memory_mb = op.target_memory_mb.max(512);
                if machine.hci_last_boot_at.is_none() {
                    machine.hci_last_boot_at = Some(now);
                }
                machine.hci_stopped_since = None;
                machine.hci_power_updated_at = Some(now);
                machine.hci_last_error.clear();
                if !tpl_os_type.is_empty()
                    && (machine.os_type.trim().is_empty()
                        || machine.os_type.trim().eq_ignore_ascii_case("unknown"))
                {
                    machine.os_type = tpl_os_type;
                }
                let is_online = machine.agent_status == "online";
                if is_ai_diag && !machine.advertise_host.trim().is_empty() && machine.api_port > 0 {
                    ai_diag_maint_target = Some((
                        machine.machine_code.clone(),
                        machine.advertise_host.trim().to_string(),
                        machine.api_port,
                    ));
                }
                let mut hci_patch = MachineHciStatePatch {
                    hci_cluster_id: Some(machine.hci_cluster_id.clone()),
                    hci_vm_id: Some(machine.hci_vm_id.clone()),
                    hci_vm_name: Some(machine.hci_vm_name.clone()),
                    hci_power_policy: Some(machine.hci_power_policy.clone()),
                    hci_power_state: Some(machine.hci_power_state.clone()),
                    hci_vcpu: Some(machine.hci_vcpu),
                    hci_memory_mb: Some(machine.hci_memory_mb),
                    hci_power_updated_at: Some(machine.hci_power_updated_at),
                    hci_last_boot_at: Some(machine.hci_last_boot_at),
                    hci_stopped_since: Some(machine.hci_stopped_since),
                    hci_last_error: Some(String::new()),
                    hci_template_id: Some(machine.hci_template_id.clone()),
                    hci_is_cloned: Some(true),
                    name: (!resolved_target_name.is_empty())
                        .then_some(resolved_target_name.clone()),
                    os_type: (!machine.os_type.trim().is_empty())
                        .then_some(machine.os_type.clone()),
                    hci_name_locked: (!resolved_target_name.is_empty()).then_some(true),
                    ..Default::default()
                };
                if is_ai_diag {
                    hci_patch.hci_clone_purpose = Some(machine.hci_clone_purpose.clone());
                    hci_patch.execution_status = Some("maintenance".into());
                    hci_patch.hci_idle_since = Some(None);
                    hci_patch.ai_diag_idle_ttl_minutes = Some(machine.ai_diag_idle_ttl_minutes);
                    hci_patch.ai_diag_session_id = Some(machine.ai_diag_session_id.clone());
                    hci_patch.ai_diag_acquired_at = Some(machine.ai_diag_acquired_at);
                    hci_patch.ai_diag_released_at = Some(machine.ai_diag_released_at);
                    hci_patch.hci_auto_destroy_at = Some(machine.hci_auto_destroy_at);
                }
                self.repo
                    .update_machine_hci_state(&machine.machine_code, hci_patch)
                    .await?;

                // 合并下单快照与模板当前勾选的关联项目（原子追加，避免覆盖并发绑定的其他项目）
                let mut desired_project_ids: Vec<String> = Vec::new();
                for pid in &op.target_project_ids {
                    let trimmed = pid.trim();
                    if !trimmed.is_empty() && !desired_project_ids.iter().any(|p| p == trimmed) {
                        desired_project_ids.push(trimmed.to_string());
                    }
                }
                if let Some(ref tpl) = tpl_opt {
                    for pid in &tpl.project_ids {
                        let trimmed = pid.trim();
                        if !trimmed.is_empty() && !desired_project_ids.iter().any(|p| p == trimmed)
                        {
                            desired_project_ids.push(trimmed.to_string());
                        }
                    }
                }
                if !desired_project_ids.is_empty() {
                    if let Err(err) = self
                        .repo
                        .add_machine_projects(&machine.machine_code, &desired_project_ids)
                        .await
                    {
                        warn!(
                            machine_code = %machine.machine_code,
                            template_id = %op.template_id,
                            project_ids = ?desired_project_ids,
                            error = %err,
                            "动态克隆机认领后绑定关联项目失败"
                        );
                    }
                }

                op.claimed_machine_code = machine.machine_code.clone();
                op.status = "succeeded".into();
                op.completed_at = Some(now);
                op.error_message.clear();
                self.repo.update_hci_clone_operation(op.clone()).await?;
                self.resolve_alert(&format!("hci:clone_machine_code_conflict:{}", op.id))
                    .await;
                self.resolve_alert(&format!("hci:clone_timeout:{}", op.id))
                    .await;

                info!(
                    target_vm_name = %resolved_target_name,
                    vm_id = %op.new_vm_id,
                    machine_code = %machine.machine_code,
                    ai_diagnostic = is_ai_diag,
                    late_claim = was_late_recovery,
                    repaired_from_autobind = already_managed,
                    "动态克隆机已通过 MAC/VM 自动认领入池"
                );
                if is_online && !is_ai_diag {
                    self.notify_dispatcher();
                }
                true
            }
        };

        if let Some((mc, host, port)) = ai_diag_maint_target {
            tokio::spawn(async move {
                let url = format!(
                    "{}/api/v1/agent/maintenance",
                    format_agent_base_url(&host, port)
                );
                let client = reqwest::Client::builder()
                    .no_proxy()
                    .timeout(Duration::from_secs(10))
                    .build()
                    .unwrap_or_else(|_| reqwest::Client::new());
                if let Err(err) = client
                    .post(&url)
                    .json(&serde_json::json!({
                        "enabled": true,
                        "reason": "AI 排障专用克隆机（自动进入维护模式，到期自动销毁）",
                    }))
                    .send()
                    .await
                {
                    warn!(machine_code = %mc, error = %err, "AI 排障克隆机认领后自动通知 PZAgent 进入维护模式失败");
                }
            });
        }

        if let Some(target) = stale_destroy_target {
            self.enqueue_durable_stale_destroy(
                target,
                "任务已停止，拒绝认领并自动彻底删除该克隆虚拟机",
                "task_abort",
            )
            .await;
        }

        Ok(claimed)
    }
}
