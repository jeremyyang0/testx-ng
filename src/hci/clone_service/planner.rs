use anyhow::Result;
use chrono::{Duration as ChronoDuration, Utc};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use tracing::info;
use uuid::Uuid;

use crate::domain;
use crate::store::StoreError;

use super::helpers::*;
use super::types::*;
use super::CloneService;

impl CloneService {
    /// 收敛超时的动态克隆等待认领操作并产生告警（不静默删 VM 以便人工排障），
    /// 同时巡检兜底清理已停止任务的残留活跃克隆单。
    pub async fn converge_in_flight_clones(
        self: &Arc<Self>,
        cluster: &domain::HCICluster,
        dry_run: bool,
    ) -> Result<()> {
        let active_ops = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default();
        let now = Utc::now();
        let claim_timeout = ChronoDuration::seconds(
            CLAIM_TIMEOUT_MIN_SECONDS.max((cluster.boot_timeout_seconds.max(60) as i64) * 2),
        );

        let mut stopped_task_ids: HashMap<String, bool> = HashMap::new();
        for op in &active_ops {
            if op.cluster_id != cluster.id
                || op.action != "clone"
                || op.trigger_source != "auto_demand"
                || op.trigger_task_id.is_empty()
            {
                continue;
            }
            if stopped_task_ids.contains_key(&op.trigger_task_id) {
                continue;
            }
            match self.repo.get_task(&op.trigger_task_id).await {
                Ok(t) if domain::is_terminal_task_status(&t.status) => {
                    stopped_task_ids.insert(
                        op.trigger_task_id.clone(),
                        domain::is_aborted_task_status(&t.status),
                    );
                }
                Err(StoreError::NotFound) => {
                    stopped_task_ids.insert(op.trigger_task_id.clone(), true);
                }
                _ => {}
            }
        }
        if !dry_run && !stopped_task_ids.is_empty() {
            for (tid, destroy_claimed) in &stopped_task_ids {
                self.on_task_stopped(
                    tid,
                    *destroy_claimed,
                    "巡检发现任务已停止，兜底清理残留克隆",
                )
                .await;
            }
        }

        for mut op in active_ops {
            if op.cluster_id != cluster.id || op.action != "clone" || op.status != "waiting_claim" {
                continue;
            }
            if stopped_task_ids.contains_key(&op.trigger_task_id) {
                continue;
            }
            let ref_time = op.started_at.unwrap_or(op.created_at).max(op.updated_at);
            if now - ref_time < claim_timeout {
                continue;
            }
            let err = format!(
                "克隆虚拟机 {} ({}) 开机超过 {} 秒仍未收到 PZAgent 按 MAC 注册认领",
                op.target_vm_name,
                op.new_vm_id,
                claim_timeout.num_seconds()
            );
            if !dry_run {
                op.status = "failed".into();
                op.completed_at = Some(now);
                op.error_message = err.clone();
                let _ = self.repo.update_hci_clone_operation(op.clone()).await;

                let mut payload = BTreeMap::new();
                payload.insert("cluster_id".into(), json!(cluster.id));
                payload.insert("template_id".into(), json!(op.template_id));
                payload.insert("operation_id".into(), json!(op.id));
                payload.insert("vm_id".into(), json!(op.new_vm_id));
                payload.insert("mac_addresses".into(), json!(op.new_mac_addresses));
                self.raise_alert(
                    domain::ALERT_LEVEL_WARNING,
                    &format!("hci:clone_timeout:{}", op.id),
                    "超融合动态克隆机上线认领超时",
                    &err,
                    payload,
                )
                .await;
            }
        }
        Ok(())
    }

    /// 存量关机机拉完后仍有缺口时，按已启用自动扩容的模板规划动态克隆。
    #[allow(clippy::too_many_arguments)]
    pub async fn plan_auto_clones(
        self: &Arc<Self>,
        cluster: &domain::HCICluster,
        unfulfilled_demands: &[(domain::Task, i32)],
        cluster_machines: &[domain::Machine],
        capacity: AutoCloneCapacity,
        cpu_overheated: bool,
        dry_run: bool,
    ) -> Result<(Vec<ReconcileClonePlanItem>, Vec<String>, i32, i32, i32)> {
        let mut planned_clones = Vec::new();
        let mut blocked_reasons = Vec::new();
        let initial_eff_vcpu = capacity.phys_free_vcpu.min(capacity.budget_free_vcpu);
        let initial_eff_mem = capacity.phys_free_mem.min(capacity.budget_free_mem);
        if unfulfilled_demands.is_empty() {
            return Ok((
                planned_clones,
                blocked_reasons,
                initial_eff_vcpu,
                initial_eff_mem,
                capacity.budget_free_slots,
            ));
        }

        let templates: Vec<domain::HCIVmTemplate> = self
            .repo
            .list_hci_vm_templates(&cluster.id)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|t| t.enabled && t.auto_scale_enabled)
            .collect();
        if templates.is_empty() {
            return Ok((
                planned_clones,
                blocked_reasons,
                initial_eff_vcpu,
                initial_eff_mem,
                capacity.budget_free_slots,
            ));
        }

        let active_clone_ops: Vec<domain::HCICloneOperation> = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|op| op.cluster_id == cluster.id && op.action == "clone")
            .collect();
        let all_cluster_ops = self
            .repo
            .list_hci_clone_operations(&cluster.id, 500)
            .await
            .unwrap_or_default();

        let mut existing_names: HashSet<String> = HashSet::new();
        for m in cluster_machines {
            if !m.name.is_empty() {
                existing_names.insert(m.name.clone());
            }
            if !m.hci_vm_name.is_empty() {
                existing_names.insert(m.hci_vm_name.clone());
            }
        }
        for op in &all_cluster_ops {
            if !op.target_vm_name.is_empty() {
                existing_names.insert(op.target_vm_name.clone());
            }
        }

        let mut cloned_count_by_tpl: HashMap<String, usize> = HashMap::new();
        let mut machines_by_code: HashMap<String, &domain::Machine> = HashMap::new();
        for m in cluster_machines {
            machines_by_code.insert(m.machine_code.clone(), m);
            if m.hci_is_cloned
                && !m.hci_template_id.is_empty()
                && m.hci_clone_purpose != HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
            {
                *cloned_count_by_tpl
                    .entry(m.hci_template_id.clone())
                    .or_insert(0) += 1;
            }
        }

        // total_active_by_tpl：全部未认领在途（含 booting/waiting_claim），用于扣减任务缺口、模板总额与平台人工预算
        // cloning_by_tpl / stage1_busy_sources：仅阶段 1 存储克隆中，用于控制 max_concurrent_cloning 与整批满额克隆
        let mut total_active_by_tpl: HashMap<String, usize> = HashMap::new();
        let mut cloning_by_tpl: HashMap<String, usize> = HashMap::new();
        let mut stage1_busy_sources: HashSet<String> = HashSet::new();
        for op in &active_clone_ops {
            if !op.template_id.is_empty() && op.trigger_source != HCI_CLONE_PURPOSE_AI_DIAGNOSTIC {
                *total_active_by_tpl
                    .entry(op.template_id.clone())
                    .or_insert(0) += 1;
                if is_stage1_cloning_status(&op.status) {
                    *cloning_by_tpl.entry(op.template_id.clone()).or_insert(0) += 1;
                }
            }
            if is_stage1_cloning_status(&op.status) && !op.source_vm_id.is_empty() {
                stage1_busy_sources.insert(op.source_vm_id.clone());
            }
        }
        let mut unclaimed_in_flight_by_tpl = total_active_by_tpl.clone();

        let mut succeeded_ops_by_task_tpl: HashMap<
            (String, String),
            Vec<&domain::HCICloneOperation>,
        > = HashMap::new();
        for op in &all_cluster_ops {
            if op.action == "clone"
                && op.status == "succeeded"
                && !op.template_id.is_empty()
                && !op.trigger_task_id.is_empty()
                && !op.claimed_machine_code.is_empty()
            {
                succeeded_ops_by_task_tpl
                    .entry((op.trigger_task_id.clone(), op.template_id.clone()))
                    .or_default()
                    .push(op);
            }
        }

        // 物理实盘余量仅扣减“尚未在超融合实盘开机”的在途克隆，避免已开机 waiting_claim VM 被重复扣减；
        // 平台人工预算与最大运行 VM 槽位则扣减全部未认领在途克隆（因尚未入池绑定到 machines）
        let mut unbooted_vcpu = 0i32;
        let mut unbooted_mem = 0i32;
        let mut all_in_flight_vcpu = 0i32;
        let mut all_in_flight_mem = 0i32;
        for o in &active_clone_ops {
            let v = if o.target_vcpu > 0 { o.target_vcpu } else { 4 };
            let m = if o.target_memory_mb > 0 {
                o.target_memory_mb
            } else {
                8192
            };
            all_in_flight_vcpu += v;
            all_in_flight_mem += m;
            let already_running_in_provider = if capacity.has_live_running_vm_ids {
                !o.new_vm_id.is_empty() && capacity.running_vm_ids.contains(&o.new_vm_id)
            } else {
                o.status == "waiting_claim"
            };
            if !already_running_in_provider {
                unbooted_vcpu += v;
                unbooted_mem += m;
            }
        }
        let mut rem_phys_vcpu = (capacity.phys_free_vcpu - unbooted_vcpu).max(0);
        let mut rem_phys_mem = (capacity.phys_free_mem - unbooted_mem).max(0);
        let mut rem_budget_vcpu = (capacity.budget_free_vcpu - all_in_flight_vcpu).max(0);
        let mut rem_budget_mem = (capacity.budget_free_mem - all_in_flight_mem).max(0);
        let mut rem_vcpu = rem_phys_vcpu.min(rem_budget_vcpu);
        let mut rem_mem = rem_phys_mem.min(rem_budget_mem);
        let mut rem_slots = (capacity.budget_free_slots - active_clone_ops.len() as i32).max(0);

        let mut auto_batches_by_key: HashMap<
            (String, String, String, String, String),
            Vec<String>,
        > = HashMap::new();
        let mut planned_tpl_by_source: HashMap<String, String> = HashMap::new();

        for (task, orig_shortfall) in unfulfilled_demands {
            let mut shortfall = *orig_shortfall;
            if shortfall <= 0 {
                continue;
            }
            if self.is_task_stopped(&task.id).await {
                continue;
            }
            let has_pre_clone_script = !task.template_pre_clone_script.trim().is_empty();
            if has_pre_clone_script && task.template_pre_clone_status == "failed" {
                blocked_reasons.push(format!(
                    "任务「{}」的模板机执行已失败，已暂停自动克隆，请排查后重跑任务",
                    task.name
                ));
                continue;
            }
            let pre_clone_in_flight = has_pre_clone_script
                && !task.template_pre_clone_done
                && (task.template_pre_clone_status == "running"
                    || active_clone_ops.iter().any(|op| {
                        op.trigger_task_id == task.id
                            && matches!(op.status.as_str(), "pending" | "preparing_template")
                    }));
            if pre_clone_in_flight {
                blocked_reasons.push(format!(
                    "任务「{}」正在执行模板机克隆前命令，待执行完成并关机后再继续克隆",
                    task.name
                ));
                continue;
            }
            let target_os_list: Vec<String> = task
                .target_os_types
                .iter()
                .map(|o| o.trim().to_ascii_lowercase())
                .filter(|o| !o.is_empty())
                .collect();

            let matching_templates: Vec<&domain::HCIVmTemplate> = templates
                .iter()
                .filter(|tpl| {
                    let os_ok = target_os_list.is_empty()
                        || target_os_list.contains(&tpl.os_type.trim().to_ascii_lowercase());
                    // 严格项目授权：克隆模板未勾选任何项目则代表不绑定任何项目，不参与自动克隆
                    let proj_ok = !task.project_id.trim().is_empty()
                        && !tpl.project_ids.is_empty()
                        && tpl
                            .project_ids
                            .iter()
                            .any(|pid| pid.trim() == task.project_id.trim());
                    os_ok && proj_ok
                })
                .collect();
            if matching_templates.is_empty() {
                continue;
            }

            // 跨全部匹配模板统一扣减本轮前已在途克隆供给，避免多模板场景重复克隆
            for tpl in &matching_templates {
                if shortfall <= 0 {
                    break;
                }
                let in_flight_same = *unclaimed_in_flight_by_tpl.get(&tpl.id).unwrap_or(&0) as i32;
                if in_flight_same > 0 {
                    let used = shortfall.min(in_flight_same);
                    unclaimed_in_flight_by_tpl
                        .insert(tpl.id.clone(), (in_flight_same - used) as usize);
                    shortfall -= used;
                }
            }
            if shortfall <= 0 {
                continue;
            }

            for tpl in matching_templates {
                if shortfall <= 0 {
                    break;
                }
                let before_planned = planned_clones.len();

                // 防失控循环克隆熔断：已克隆上线机器实际 Agent 上报的 os_type 与任务目标系统不匹配时立即停止继续克隆
                if !target_os_list.is_empty() {
                    let mut mismatched: Option<&domain::Machine> = None;
                    if let Some(prev_ops) =
                        succeeded_ops_by_task_tpl.get(&(task.id.clone(), tpl.id.clone()))
                    {
                        for prev in prev_ops {
                            if let Some(claimed_m) =
                                machines_by_code.get(&prev.claimed_machine_code)
                            {
                                if matches!(
                                    claimed_m.hci_power_state.as_str(),
                                    domain::HCI_POWER_RUNNING | domain::HCI_POWER_STARTING
                                ) && matches!(
                                    claimed_m.agent_status.as_str(),
                                    "online" | "starting"
                                ) && !target_os_list
                                    .contains(&claimed_m.os_type.trim().to_ascii_lowercase())
                                {
                                    mismatched = Some(*claimed_m);
                                    break;
                                }
                            }
                        }
                    }
                    if let Some(mm) = mismatched {
                        blocked_reasons.push(format!(
                            "模板「{}」配置系统标识为「{}」，但已克隆上线机器「{}」实际 Agent 上报系统为「{}」，与任务目标系统不匹配，已暂停继续自动克隆，请核对克隆模板的系统标识",
                            tpl.name,
                            tpl.os_type,
                            mm.display_name(),
                            mm.os_type
                        ));
                        continue;
                    }
                }

                // 防失控循环克隆熔断：任务要求交互桌面可用，但同模板已克隆上线超过 60 秒的机器仍上报无可用桌面时立即停止继续克隆
                let require_screen = task
                    .params
                    .get("require_screen")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                if require_screen {
                    let now_check = Utc::now();
                    let mut headless: Option<&domain::Machine> = None;
                    if let Some(prev_ops) =
                        succeeded_ops_by_task_tpl.get(&(task.id.clone(), tpl.id.clone()))
                    {
                        for prev in prev_ops {
                            if let Some(claimed_m) =
                                machines_by_code.get(&prev.claimed_machine_code)
                            {
                                let warmed_up = claimed_m.hci_last_boot_at.is_none_or(|boot_at| {
                                    now_check - boot_at >= ChronoDuration::seconds(60)
                                });
                                if claimed_m.hci_power_state == domain::HCI_POWER_RUNNING
                                    && claimed_m.agent_status == "online"
                                    && warmed_up
                                    && !claimed_m.screen_available
                                {
                                    headless = Some(*claimed_m);
                                    break;
                                }
                            }
                        }
                    }
                    if let Some(hm) = headless {
                        let reason_suffix = if hm.screen_reason.trim().is_empty() {
                            String::new()
                        } else {
                            format!("（原因：{}）", hm.screen_reason.trim())
                        };
                        blocked_reasons.push(format!(
                            "模板「{}」已克隆上线机器「{}」未检测到可用交互桌面{}，但任务勾选了「要求交互桌面可用」，已暂停继续自动克隆，请检查模板机自动登录桌面配置",
                            tpl.name,
                            hm.display_name(),
                            reason_suffix
                        ));
                        continue;
                    }
                }

                // 若同一源模板机当前已有上一轮阶段 1 克隆批次正在执行（持有 source_vm_lock），
                // 或本轮已由另一模板占用该源模板机，则等待其释放锁后立即整批满额克隆，
                // 避免在途中穿插规划零星小批次导致后续退化为 1~2 台逐批克隆（同模板多任务仍可合并进同一满额批次）
                let other_tpl_claimed_source = !tpl.source_vm_id.is_empty()
                    && planned_tpl_by_source
                        .get(&tpl.source_vm_id)
                        .is_some_and(|owner| owner != &tpl.id);
                if !tpl.source_vm_id.is_empty()
                    && (stage1_busy_sources.contains(&tpl.source_vm_id) || other_tpl_claimed_source)
                {
                    let cur_cloning = *cloning_by_tpl.get(&tpl.id).unwrap_or(&0);
                    blocked_reasons.push(format!(
                        "模板「{}」源模板机正在执行上一批克隆（当前克隆中 {} 台），完成后将立即接棒下一批满额并发克隆",
                        tpl.name, cur_cloning
                    ));
                    continue;
                }

                while shortfall > 0 {
                    let used_total = *cloned_count_by_tpl.get(&tpl.id).unwrap_or(&0)
                        + *total_active_by_tpl.get(&tpl.id).unwrap_or(&0);
                    let max_vms = tpl.max_cloned_vms.max(1) as usize;
                    if used_total >= max_vms {
                        blocked_reasons.push(format!(
                            "模板「{}」已达最大克隆数上限 ({} 台)",
                            tpl.name, max_vms
                        ));
                        break;
                    }
                    let max_conc = tpl.max_concurrent_cloning.max(1) as usize;
                    if *cloning_by_tpl.get(&tpl.id).unwrap_or(&0) >= max_conc {
                        blocked_reasons.push(format!(
                            "模板「{}」已达最大并发克隆限制 ({} 台)",
                            tpl.name, max_conc
                        ));
                        break;
                    }
                    if cpu_overheated {
                        blocked_reasons.push("集群物理 CPU 使用率触及熔断线，暂缓自动克隆".into());
                        break;
                    }

                    let req_vcpu = tpl.default_vcpu.max(1);
                    let req_mem = tpl.default_memory_mb.max(512);
                    if rem_slots <= 0 || rem_vcpu < req_vcpu || rem_mem < req_mem {
                        blocked_reasons.push(format!(
                            "算力不足无法自动克隆「{}」（需 {}C/{}MB，当前剩余可配 {}C/{}MB）",
                            tpl.name,
                            req_vcpu,
                            req_mem,
                            rem_vcpu.max(0),
                            rem_mem.max(0)
                        ));
                        break;
                    }

                    let prefix = if !tpl.name_prefix.trim().is_empty() {
                        tpl.name_prefix.as_str()
                    } else {
                        tpl.os_type.as_str()
                    };
                    let vm_name = next_clone_vm_names(prefix, 1, &existing_names)
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| {
                            format!("auto-{}", &Uuid::new_v4().simple().to_string()[..6])
                        });
                    existing_names.insert(vm_name.clone());

                    let clone_type = if tpl.clone_type.is_empty() {
                        domain::HCI_CLONE_TYPE_LINK.to_string()
                    } else {
                        tpl.clone_type.clone()
                    };
                    let clone_reason = if has_pre_clone_script && !task.template_pre_clone_done {
                        format!(
                            "为任务「{}」({}) 自动按模板「{}」克隆扩容 ({}C/{}MB，克隆前执行模板机命令)",
                            task.name, tpl.os_type, tpl.name, req_vcpu, req_mem
                        )
                    } else {
                        format!(
                            "为任务「{}」({}) 自动按模板「{}」克隆扩容 ({}C/{}MB)",
                            task.name, tpl.os_type, tpl.name, req_vcpu, req_mem
                        )
                    };
                    // 配置了「模板机执行」时，必须基于模板机最新磁盘状态克隆，不能回退到旧快照
                    let effective_snapshot_id = if has_pre_clone_script {
                        String::new()
                    } else {
                        tpl.source_snapshot_id.clone()
                    };
                    let mut op_id = String::new();
                    if !dry_run {
                        op_id = Uuid::new_v4().to_string();
                        let mut proj_ids = tpl.project_ids.clone();
                        if !task.project_id.is_empty() && !proj_ids.contains(&task.project_id) {
                            proj_ids.push(task.project_id.clone());
                        }
                        let op = domain::HCICloneOperation {
                            id: op_id.clone(),
                            cluster_id: cluster.id.clone(),
                            template_id: tpl.id.clone(),
                            action: "clone".into(),
                            status: "pending".into(),
                            trigger_source: "auto_demand".into(),
                            trigger_task_id: task.id.clone(),
                            source_vm_id: tpl.source_vm_id.clone(),
                            source_snapshot_id: effective_snapshot_id.clone(),
                            clone_type: clone_type.clone(),
                            target_vm_name: vm_name.clone(),
                            target_vcpu: req_vcpu,
                            target_memory_mb: req_mem,
                            target_project_ids: proj_ids,
                            target_power_policy: if tpl.default_power_policy.is_empty() {
                                domain::HCI_POLICY_ELASTIC.into()
                            } else {
                                tpl.default_power_policy.clone()
                            },
                            reason: clone_reason.clone(),
                            ..Default::default()
                        };
                        if self.repo.create_hci_clone_operation(op).await.is_ok() {
                            let task_batch_key = if has_pre_clone_script {
                                task.id.clone()
                            } else {
                                String::new()
                            };
                            let batch_key = (
                                tpl.id.clone(),
                                tpl.source_vm_id.clone(),
                                effective_snapshot_id,
                                clone_type.clone(),
                                task_batch_key,
                            );
                            auto_batches_by_key
                                .entry(batch_key)
                                .or_default()
                                .push(op_id.clone());
                        }
                    }

                    *total_active_by_tpl.entry(tpl.id.clone()).or_insert(0) += 1;
                    *cloning_by_tpl.entry(tpl.id.clone()).or_insert(0) += 1;
                    rem_phys_vcpu = (rem_phys_vcpu - req_vcpu).max(0);
                    rem_phys_mem = (rem_phys_mem - req_mem).max(0);
                    rem_budget_vcpu = (rem_budget_vcpu - req_vcpu).max(0);
                    rem_budget_mem = (rem_budget_mem - req_mem).max(0);
                    rem_vcpu = rem_phys_vcpu.min(rem_budget_vcpu);
                    rem_mem = rem_phys_mem.min(rem_budget_mem);
                    rem_slots -= 1;
                    shortfall -= 1;
                    planned_clones.push(ReconcileClonePlanItem {
                        operation_id: op_id,
                        template_id: tpl.id.clone(),
                        template_name: tpl.name.clone(),
                        os_type: tpl.os_type.clone(),
                        target_vm_name: vm_name,
                        vcpu: req_vcpu,
                        memory_mb: req_mem,
                        clone_type,
                        for_task_id: task.id.clone(),
                        reason: clone_reason,
                    });
                }
                if planned_clones.len() > before_planned && !tpl.source_vm_id.is_empty() {
                    planned_tpl_by_source
                        .entry(tpl.source_vm_id.clone())
                        .or_insert_with(|| tpl.id.clone());
                }
                // 若任务尚未完成「模板机执行」，首轮仅围绕首个命中的模板规划串行执行与克隆，
                // 避免同时向多台不同源模板机并发建单。
                if has_pre_clone_script
                    && !task.template_pre_clone_done
                    && planned_clones.len() > before_planned
                {
                    break;
                }
            }
        }

        if !dry_run {
            for (_, batch_ids) in auto_batches_by_key {
                self.spawn_clone_batches(cluster.id.clone(), batch_ids);
            }
        }

        Ok((
            planned_clones,
            blocked_reasons,
            rem_vcpu,
            rem_mem,
            rem_slots,
        ))
    }

    /// 第二阶段回收：对配置为 `delete_after_idle` 的模板，将已关机超期的动态克隆机安全销毁回收。
    pub async fn plan_cloned_machine_reclaims(
        self: &Arc<Self>,
        cluster: &domain::HCICluster,
        cluster_machines: &[domain::Machine],
        busy_machines: &HashSet<String>,
        active_power_codes: &HashSet<String>,
        dry_run: bool,
    ) -> Result<Vec<ReconcileReclaimPlanItem>> {
        let all_templates = self
            .repo
            .list_hci_vm_templates(&cluster.id)
            .await
            .unwrap_or_default();
        let all_source_vm_ids: HashSet<String> = all_templates
            .iter()
            .map(|t| t.source_vm_id.clone())
            .filter(|id| !id.is_empty())
            .collect();
        let reclaim_tpls: HashMap<String, domain::HCIVmTemplate> = all_templates
            .into_iter()
            .filter(|t| t.reclaim_mode == domain::HCI_RECLAIM_DELETE_AFTER_IDLE)
            .map(|t| (t.id.clone(), t))
            .collect();
        if reclaim_tpls.is_empty() {
            return Ok(Vec::new());
        }

        let active_del_codes: HashSet<String> = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|op| op.cluster_id == cluster.id && op.action == "delete")
            .map(|op| op.claimed_machine_code)
            .collect();

        let now = Utc::now();
        let mut planned = Vec::new();
        for m in cluster_machines {
            if !m.hci_is_cloned || m.hci_template_id.is_empty() {
                continue;
            }
            // AI 排障专用克隆机或当前正被 AI 会话占用的机器，统一由 AI 排障回收看门狗管理
            if m.hci_clone_purpose == HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
                || !m.ai_diag_session_id.trim().is_empty()
            {
                continue;
            }
            let Some(tpl) = reclaim_tpls.get(&m.hci_template_id) else {
                continue;
            };
            if all_source_vm_ids.contains(&m.hci_vm_id) {
                continue;
            }
            if m.hci_power_state != domain::HCI_POWER_STOPPED {
                continue;
            }
            if busy_machines.contains(&m.machine_code)
                || active_power_codes.contains(&m.machine_code)
                || active_del_codes.contains(&m.machine_code)
                || !m.current_task_id.is_empty()
                || !m.current_execution_id.is_empty()
            {
                continue;
            }
            if m.hci_console_active_until.map(|u| u > now).unwrap_or(false) {
                continue;
            }
            let Some(stopped_since) = m.hci_stopped_since else {
                continue;
            };
            let threshold = ChronoDuration::hours(tpl.reclaim_idle_hours.max(1) as i64);
            if now - stopped_since < threshold {
                continue;
            }

            let stopped_hours =
                (((now - stopped_since).num_seconds() as f64 / 3600.0) * 10.0).round() / 10.0;
            let reason = format!(
                "动态克隆机 {} 已关机闲置 {:.1} 小时（超过模板「{}」回收阈值 {} 小时），自动销毁回收",
                m.display_name(),
                stopped_hours,
                tpl.name,
                tpl.reclaim_idle_hours.max(1)
            );
            let mut op_id = String::new();
            if !dry_run {
                if let Ok(op) = self
                    .request_destroy_cloned_machine(
                        &m.machine_code,
                        tpl.reclaim_force_delete,
                        &reason,
                        "",
                        "auto_reclaim",
                    )
                    .await
                {
                    op_id = op.id;
                }
            }
            planned.push(ReconcileReclaimPlanItem {
                operation_id: op_id,
                machine_code: m.machine_code.clone(),
                machine_name: m.display_name().to_string(),
                vm_id: m.hci_vm_id.clone(),
                template_id: tpl.id.clone(),
                template_name: tpl.name.clone(),
                stopped_hours,
                force_delete: tpl.reclaim_force_delete,
                reason,
            });
        }

        Ok(planned)
    }

    /// 强制销毁已超过 `hci_auto_destroy_at` 时限的 AI 排障克隆机与超时未认领的孤儿排障克隆 VM，
    /// 防止 AI 忘记释放造成超融合资源泄漏。返回本次发起销毁的目标数量。
    pub async fn reap_expired_ai_diagnostic_clones(self: &Arc<Self>) -> usize {
        let now = Utc::now();
        let mut targets: Vec<BatchDestroyTarget> = Vec::new();
        let mut seen_vms: HashSet<(String, String)> = HashSet::new();

        let mut source_vm_ids: HashSet<(String, String)> = HashSet::new();
        if let Ok(clusters) = self.repo.list_hci_clusters().await {
            for c in clusters {
                if let Ok(tpls) = self.repo.list_hci_vm_templates(&c.id).await {
                    for t in tpls {
                        if !t.source_vm_id.is_empty() {
                            source_vm_ids.insert((t.cluster_id, t.source_vm_id));
                        }
                    }
                }
            }
        }

        let active_alloc_machines: HashSet<String> = self
            .repo
            .list_active_allocations()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|a| a.machine_code)
            .collect();

        let active_ops = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default();
        let active_del_codes: HashSet<String> = active_ops
            .iter()
            .filter(|op| op.action == "delete")
            .map(|op| op.claimed_machine_code.clone())
            .collect();

        // 1) 扫描已释放占用且到达销毁时间的克隆机（以及被 AI 会话遗忘超 8 小时的 AI 排障克隆机极端兜底）
        let machines = self.repo.list_machines().await.unwrap_or_default();
        for m in machines {
            if !m.hci_is_cloned || !m.is_hci_managed() {
                continue;
            }
            let occupied = !m.ai_diag_session_id.trim().is_empty();
            let expired = if !occupied {
                // 正常路径：AI 已释放占用，且销毁倒计时（从释放占用时刻起算）已到期且无其他 AI 会话接手占用
                m.hci_auto_destroy_at.is_some_and(|exp| exp <= now)
            } else {
                // 极端兜底：仅针对 AI 克隆机且同一会话异常占用超过 8 小时仍未释放，防永久泄漏
                m.hci_clone_purpose == HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
                    && m.ai_diag_acquired_at.is_some_and(|acq| {
                        now - acq >= ChronoDuration::hours(AI_DIAGNOSTIC_MAX_OCCUPIED_SAFETY_HOURS)
                    })
            };
            if !expired {
                continue;
            }
            if m.execution_status == "deleting"
                || active_del_codes.contains(&m.machine_code)
                || active_alloc_machines.contains(&m.machine_code)
                || !m.current_task_id.is_empty()
                || !m.current_execution_id.is_empty()
            {
                continue;
            }
            if source_vm_ids.contains(&(m.hci_cluster_id.clone(), m.hci_vm_id.clone())) {
                continue;
            }
            if seen_vms.insert((m.hci_cluster_id.clone(), m.hci_vm_id.clone())) {
                // 若按未占用到期触发回收，原子守卫确保在扫表窗口内若已被新 AI 会话占用则绝不误删
                if !self.mark_machine_deleting_guarded(&m, !occupied).await {
                    continue;
                }
                let (_, macs) = domain::normalize_mac_list(&m.mac_address, &m.mac_addresses);
                let vm_name = m.display_name().to_string();
                targets.push(BatchDestroyTarget {
                    cluster_id: m.hci_cluster_id,
                    vm_id: m.hci_vm_id,
                    vm_name,
                    template_id: m.hci_template_id,
                    machine_code: m.machine_code,
                    mac_addresses: macs,
                    vcpu: m.hci_vcpu,
                    memory_mb: m.hci_memory_mb,
                    trigger_task_id: String::new(),
                });
            }
        }

        // 2) 扫描已过期但尚未认领入池的 AI 排障克隆操作（防止开机失败/Agent 未上线形成孤儿 VM）
        for mut op in active_ops {
            if op.action != "clone" || op.trigger_source != HCI_CLONE_PURPOSE_AI_DIAGNOSTIC {
                continue;
            }
            let Some(exp) = op.auto_destroy_at else {
                continue;
            };
            if exp > now {
                continue;
            }
            op.status = "cancelled".into();
            op.completed_at = Some(now);
            op.error_message = "AI 排障克隆机已到达最大使用期限，自动取消并回收虚拟机".into();
            let _ = self.repo.update_hci_clone_operation(op.clone()).await;

            if !op.new_vm_id.is_empty()
                && !source_vm_ids.contains(&(op.cluster_id.clone(), op.new_vm_id.clone()))
                && seen_vms.insert((op.cluster_id.clone(), op.new_vm_id.clone()))
            {
                targets.push(BatchDestroyTarget {
                    cluster_id: op.cluster_id,
                    vm_id: op.new_vm_id,
                    vm_name: op.target_vm_name,
                    template_id: op.template_id,
                    machine_code: op.claimed_machine_code,
                    mac_addresses: op.new_mac_addresses,
                    vcpu: op.target_vcpu,
                    memory_mb: op.target_memory_mb,
                    trigger_task_id: op.trigger_task_id,
                });
            }
        }

        let count = targets.len();
        if count > 0 {
            info!(
                count,
                "检测到已超过使用期限的 AI 排障克隆机，开始自动强制销毁释放资源"
            );
            let _ = self
                .destroy_targets_batch(
                    targets,
                    true,
                    "AI 排障克隆机超过最大使用期限，自动强制销毁释放超融合资源",
                    "system",
                    "ai_ttl_expired",
                )
                .await;
        }
        count
    }
}
