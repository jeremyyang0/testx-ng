use chrono::Utc;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};
use uuid::Uuid;

use crate::domain;
use crate::hci::{normalize_power_state, VMInfo};
use crate::store::MachineExecutionPatch;

use super::helpers::poll_provider_task;
use super::types::{
    BatchDestroyTarget, FinalizeOutcome, CLONE_TASK_TIMEOUT, HCI_CLONE_PURPOSE_AI_DIAGNOSTIC,
};
use super::CloneService;

/// 进程重启后 HCI 克隆/删除/改配流水线断点恢复摘要。
#[derive(Debug, Clone, Default)]
pub struct RecoveryReport {
    pub recovered_pending_clones: usize,
    pub recovered_preparing_clones: usize,
    pub recovered_cloning_ops: usize,
    pub recovered_finalizing_ops: usize,
    pub recovered_delete_ops: usize,
    pub recovered_resize_ops: usize,
    pub recovered_orphan_deleting_machines: usize,
    pub reset_stuck_pre_clone_tasks: usize,
    pub cleaned_orphan_vms: usize,
}

impl CloneService {
    /// 进程重启后的持久化恢复入口：
    /// 1. 解除被中断的 `tasks.template_pre_clone_status = "running"` 死锁；
    /// 2. 续跑未终态的 `pending` / `preparing_template` / `cloning` / `configuring` / `booting` 克隆流水，
    ///    在 `cloning` 崩溃窗口主动探测超融合侧是否已建出孤儿虚拟机并收编或销毁，绝不永久锁死源模板；
    /// 3. 续跑未终态的 `delete` 与 `resize` 操作（保留持久化 `force_delete`）；
    /// 4. 清扫无活跃删除单对应的 `execution_status == "deleting"` 僵尸机器。
    pub async fn recover_interrupted_operations(self: &Arc<Self>) -> RecoveryReport {
        let mut report = RecoveryReport::default();
        let now = Utc::now();

        let active_ops = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default();

        // 1) 重置没有存活 preparing_template 协程支撑的卡死预执行状态，解除 plan_auto_clones 死锁
        let live_preparing_tasks: HashSet<String> = active_ops
            .iter()
            .filter(|op| {
                op.action == "clone"
                    && op.status == "preparing_template"
                    && !op.trigger_task_id.is_empty()
                    && self.is_op_active(&op.id)
            })
            .map(|op| op.trigger_task_id.clone())
            .collect();
        if let Ok(active_tasks) = self.repo.list_active_tasks().await {
            for task in active_tasks {
                if task.template_pre_clone_status == "running"
                    && !task.template_pre_clone_done
                    && !live_preparing_tasks.contains(&task.id)
                    && self
                        .repo
                        .update_task_template_pre_clone(
                            &task.id,
                            "",
                            false,
                            None,
                            "进程重启恢复：重置中断的模板机预执行状态以便重新拉起",
                        )
                        .await
                        .is_ok()
                {
                    report.reset_stuck_pre_clone_tasks += 1;
                }
            }
        }

        // 缓存各集群已绑定与已认领 VM，辅助识别崩溃窗口生成的孤儿虚拟机
        let all_machines = self.repo.list_machines().await.unwrap_or_default();
        let bound_vms_by_cluster: HashMap<String, HashSet<String>> = {
            let mut m: HashMap<String, HashSet<String>> = HashMap::new();
            for mach in &all_machines {
                if mach.is_hci_managed() {
                    m.entry(mach.hci_cluster_id.clone())
                        .or_default()
                        .insert(mach.hci_vm_id.clone());
                }
            }
            m
        };
        let known_op_vm_ids: HashSet<(String, String)> = active_ops
            .iter()
            .filter(|op| !op.new_vm_id.is_empty())
            .map(|op| (op.cluster_id.clone(), op.new_vm_id.clone()))
            .collect();

        // 按批次分组需要重新拉起的 pending / preparing_template 克隆单
        type BatchGroupKey = (String, String, String, String, String, String);
        let mut pending_batches: BTreeMap<BatchGroupKey, Vec<String>> = BTreeMap::new();
        let mut active_delete_machine_codes: HashSet<String> = HashSet::new();

        for op in active_ops {
            if op.action == "delete" && !op.claimed_machine_code.is_empty() {
                active_delete_machine_codes.insert(op.claimed_machine_code.clone());
            }
            if self.is_op_active(&op.id) {
                continue;
            }

            match op.action.as_str() {
                "delete" => {
                    let effective_force = op.force_delete
                        || matches!(
                            op.trigger_source.as_str(),
                            "task_abort"
                                | "machine_delete"
                                | "machine_batch_delete"
                                | "ai_ttl_expired"
                                | "restart_recovery"
                        );
                    let Some(guard) = self.try_register_active_ops(std::slice::from_ref(&op.id))
                    else {
                        continue;
                    };
                    report.recovered_delete_ops += 1;
                    let svc = Arc::clone(self);
                    let op_id = op.id.clone();
                    tokio::spawn(async move {
                        let _guard = guard;
                        if let Err(err) = svc
                            .execute_delete_operation_inner(&op_id, effective_force)
                            .await
                        {
                            warn!(op_id = %op_id, error = %err, "重启恢复删除动态克隆机失败");
                        }
                    });
                }
                "resize" => {
                    let Some(guard) = self.try_register_active_ops(std::slice::from_ref(&op.id))
                    else {
                        continue;
                    };
                    report.recovered_resize_ops += 1;
                    let svc = Arc::clone(self);
                    let op_clone = op.clone();
                    tokio::spawn(async move {
                        let _guard = guard;
                        svc.recover_resize_operation(op_clone).await;
                    });
                }
                "clone" => {
                    if op.status == "waiting_claim" {
                        continue;
                    }

                    // 优先检查该克隆单所属任务是否已终止，或 AI 排障单是否已超期
                    let task_stopped = op.trigger_source == "auto_demand"
                        && !op.trigger_task_id.is_empty()
                        && self.is_task_stopped(&op.trigger_task_id).await;
                    let ai_expired = op.trigger_source == HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
                        && op.auto_destroy_at.is_some_and(|exp| exp <= now);

                    if task_stopped || ai_expired {
                        let cancel_reason = if ai_expired {
                            "进程重启恢复：AI 排障克隆单已超过最大使用期限，自动取消并回收虚拟机"
                        } else {
                            "进程重启恢复：所属测试任务已终止，自动取消中断的克隆单并清理虚拟机"
                        };
                        let mut cancelled = op.clone();
                        cancelled.status = "cancelled".into();
                        cancelled.completed_at = Some(now);
                        cancelled.error_message = cancel_reason.into();
                        let _ = self.repo.update_hci_clone_operation(cancelled).await;

                        // 若已记录 new_vm_id 或超融合侧已建出同名孤儿 VM，则创建持久化删除单彻底回收
                        let orphan_vm_id = if !op.new_vm_id.is_empty() {
                            Some(op.new_vm_id.clone())
                        } else if op.status == "cloning" {
                            self.probe_orphan_vm_for_clone_op(
                                &op,
                                &bound_vms_by_cluster,
                                &known_op_vm_ids,
                            )
                            .await
                            .map(|vm| vm.vm_id)
                        } else {
                            None
                        };
                        if let Some(vm_id) = orphan_vm_id {
                            report.cleaned_orphan_vms += 1;
                            self.spawn_durable_orphan_destroy(
                                &op,
                                &vm_id,
                                cancel_reason,
                                if ai_expired {
                                    "ai_ttl_expired"
                                } else {
                                    "task_abort"
                                },
                            )
                            .await;
                        }
                        continue;
                    }

                    match op.status.as_str() {
                        "pending" => {
                            let group_key = (
                                op.cluster_id.clone(),
                                op.template_id.clone(),
                                op.source_vm_id.clone(),
                                op.source_snapshot_id.clone(),
                                op.clone_type.clone(),
                                if op.batch_key.is_empty() {
                                    op.trigger_task_id.clone()
                                } else {
                                    op.batch_key.clone()
                                },
                            );
                            pending_batches
                                .entry(group_key)
                                .or_default()
                                .push(op.id.clone());
                            report.recovered_pending_clones += 1;
                        }
                        "preparing_template" => {
                            let mut reset = op.clone();
                            reset.status = "pending".into();
                            let _ = self.repo.update_hci_clone_operation(reset).await;
                            let group_key = (
                                op.cluster_id.clone(),
                                op.template_id.clone(),
                                op.source_vm_id.clone(),
                                op.source_snapshot_id.clone(),
                                op.clone_type.clone(),
                                if op.batch_key.is_empty() {
                                    op.trigger_task_id.clone()
                                } else {
                                    op.batch_key.clone()
                                },
                            );
                            pending_batches
                                .entry(group_key)
                                .or_default()
                                .push(op.id.clone());
                            report.recovered_preparing_clones += 1;
                        }
                        "cloning" => {
                            let Some(guard) =
                                self.try_register_active_ops(std::slice::from_ref(&op.id))
                            else {
                                continue;
                            };
                            report.recovered_cloning_ops += 1;
                            let svc = Arc::clone(self);
                            let op_clone = op.clone();
                            let bound_snapshot = bound_vms_by_cluster.clone();
                            let known_snapshot = known_op_vm_ids.clone();
                            tokio::spawn(async move {
                                let _guard = guard;
                                svc.recover_cloning_operation(
                                    op_clone,
                                    bound_snapshot,
                                    known_snapshot,
                                )
                                .await;
                            });
                        }
                        "configuring" | "booting" => {
                            let Some(guard) =
                                self.try_register_active_ops(std::slice::from_ref(&op.id))
                            else {
                                continue;
                            };
                            report.recovered_finalizing_ops += 1;
                            let svc = Arc::clone(self);
                            let op_clone = op.clone();
                            let bound_snapshot = bound_vms_by_cluster.clone();
                            let known_snapshot = known_op_vm_ids.clone();
                            tokio::spawn(async move {
                                let _guard = guard;
                                svc.recover_finalizing_operation(
                                    op_clone,
                                    bound_snapshot,
                                    known_snapshot,
                                )
                                .await;
                            });
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }

        // 重新拉起所有待执行的 pending / preparing_template 克隆批次
        for ((cluster_id, ..), op_ids) in pending_batches {
            self.spawn_clone_batches(cluster_id, op_ids);
        }

        // 4) 清扫没有活跃删除单对应的 `execution_status == "deleting"` 僵尸机器
        for m in all_machines {
            if m.execution_status != "deleting" {
                continue;
            }
            if active_delete_machine_codes.contains(&m.machine_code) {
                continue;
            }
            report.recovered_orphan_deleting_machines += 1;
            if m.hci_is_cloned && m.is_hci_managed() {
                let op = domain::HCICloneOperation {
                    id: Uuid::new_v4().to_string(),
                    cluster_id: m.hci_cluster_id.clone(),
                    template_id: m.hci_template_id.clone(),
                    action: "delete".into(),
                    status: "pending".into(),
                    trigger_source: "restart_recovery".into(),
                    source_vm_id: m.hci_vm_id.clone(),
                    target_vm_name: if !m.hci_vm_name.is_empty() {
                        m.hci_vm_name.clone()
                    } else {
                        m.display_name().to_string()
                    },
                    target_vcpu: m.hci_vcpu.max(1),
                    target_memory_mb: m.hci_memory_mb.max(512),
                    new_vm_id: m.hci_vm_id.clone(),
                    claimed_machine_code: m.machine_code.clone(),
                    reason: "进程重启恢复：续跑未完成的动态克隆机销毁流程".into(),
                    force_delete: true,
                    ..Default::default()
                };
                if let Ok(created) = self.repo.create_hci_clone_operation(op).await {
                    if let Some(guard) =
                        self.try_register_active_ops(std::slice::from_ref(&created.id))
                    {
                        let svc = Arc::clone(self);
                        let oid = created.id.clone();
                        tokio::spawn(async move {
                            let _guard = guard;
                            if let Err(err) = svc.execute_delete_operation_inner(&oid, true).await {
                                warn!(op_id = %oid, error = %err, "重启恢复清理 deleting 克隆机失败");
                            }
                        });
                    }
                }
            } else {
                let next_status = if m.agent_status == "online" {
                    "idle".to_string()
                } else {
                    "unknown".to_string()
                };
                let _ = self
                    .repo
                    .update_machine_execution_state(
                        &m.machine_code,
                        MachineExecutionPatch {
                            execution_status: Some(next_status),
                            ..Default::default()
                        },
                    )
                    .await;
            }
        }

        let total = report.recovered_pending_clones
            + report.recovered_preparing_clones
            + report.recovered_cloning_ops
            + report.recovered_finalizing_ops
            + report.recovered_delete_ops
            + report.recovered_resize_ops
            + report.recovered_orphan_deleting_machines
            + report.reset_stuck_pre_clone_tasks
            + report.cleaned_orphan_vms;
        if total > 0 {
            info!(
                pending = report.recovered_pending_clones,
                preparing = report.recovered_preparing_clones,
                cloning = report.recovered_cloning_ops,
                finalizing = report.recovered_finalizing_ops,
                deletes = report.recovered_delete_ops,
                resizes = report.recovered_resize_ops,
                deleting_machines = report.recovered_orphan_deleting_machines,
                reset_pre_clone = report.reset_stuck_pre_clone_tasks,
                orphan_vms = report.cleaned_orphan_vms,
                "HCI 克隆/删除流水线重启持久化恢复已启动"
            );
            self.notify_hci();
        }
        report
    }

    async fn probe_orphan_vm_for_clone_op(
        &self,
        op: &domain::HCICloneOperation,
        bound_vms_by_cluster: &HashMap<String, HashSet<String>>,
        known_op_vm_ids: &HashSet<(String, String)>,
    ) -> Option<VMInfo> {
        let target_name = op.target_vm_name.trim();
        if target_name.is_empty() {
            return None;
        }
        let cluster = self.repo.get_hci_cluster(&op.cluster_id).await.ok()?;
        let provider = self.build_provider(&cluster).ok()?;
        let vms = provider.list_vms().await.ok()?;
        let bound_in_cluster = bound_vms_by_cluster.get(&op.cluster_id);
        vms.into_iter().find(|vm| {
            vm.vm_id != op.source_vm_id
                && vm.name.trim().eq_ignore_ascii_case(target_name)
                && !bound_in_cluster.is_some_and(|set| set.contains(&vm.vm_id))
                && !known_op_vm_ids.contains(&(op.cluster_id.clone(), vm.vm_id.clone()))
        })
    }

    async fn spawn_durable_orphan_destroy(
        self: &Arc<Self>,
        op: &domain::HCICloneOperation,
        vm_id: &str,
        reason: &str,
        trigger_source: &str,
    ) {
        let del_op = domain::HCICloneOperation {
            id: Uuid::new_v4().to_string(),
            cluster_id: op.cluster_id.clone(),
            template_id: op.template_id.clone(),
            action: "delete".into(),
            status: "pending".into(),
            trigger_source: trigger_source.into(),
            trigger_task_id: op.trigger_task_id.clone(),
            source_vm_id: vm_id.to_string(),
            target_vm_name: if !op.target_vm_name.is_empty() {
                op.target_vm_name.clone()
            } else {
                vm_id.to_string()
            },
            target_vcpu: op.target_vcpu.max(1),
            target_memory_mb: op.target_memory_mb.max(512),
            new_vm_id: vm_id.to_string(),
            new_mac_addresses: op.new_mac_addresses.clone(),
            claimed_machine_code: op.claimed_machine_code.clone(),
            reason: reason.into(),
            force_delete: true,
            ..Default::default()
        };
        if let Ok(created) = self.repo.create_hci_clone_operation(del_op).await {
            if let Some(guard) = self.try_register_active_ops(std::slice::from_ref(&created.id)) {
                let svc = Arc::clone(self);
                let oid = created.id.clone();
                tokio::spawn(async move {
                    let _guard = guard;
                    if let Err(err) = svc.execute_delete_operation_inner(&oid, true).await {
                        warn!(op_id = %oid, error = %err, "重启恢复销毁孤儿克隆虚拟机失败");
                    }
                });
            }
        }
    }

    async fn recover_cloning_operation(
        self: &Arc<Self>,
        mut op: domain::HCICloneOperation,
        bound_vms_by_cluster: HashMap<String, HashSet<String>>,
        known_op_vm_ids: HashSet<(String, String)>,
    ) {
        let cluster = match self.repo.get_hci_cluster(&op.cluster_id).await {
            Ok(c) => c,
            Err(_) => {
                self.fail_clone_operations(
                    std::slice::from_ref(&op.id),
                    "进程重启恢复失败：关联超融合集群不存在",
                )
                .await;
                return;
            }
        };
        let provider = match self.build_provider(&cluster) {
            Ok(p) => p,
            Err(err) => {
                self.fail_clone_operations(
                    std::slice::from_ref(&op.id),
                    &format!("进程重启恢复失败：初始化集群连接失败: {err}"),
                )
                .await;
                return;
            }
        };

        let src_lock = self.source_vm_lock(&op.cluster_id, &op.source_vm_id);
        let _src_guard = src_lock.lock().await;

        let mut resolved_vm_id = op.new_vm_id.clone();
        if !op.provider_task_id.is_empty() {
            match poll_provider_task(provider.as_ref(), &op.provider_task_id, CLONE_TASK_TIMEOUT)
                .await
            {
                Ok(Some(ts)) => {
                    if resolved_vm_id.is_empty() && !ts.object_id.trim().is_empty() {
                        resolved_vm_id = ts.object_id.trim().to_string();
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    if let Some(orphan) = self
                        .probe_orphan_vm_for_clone_op(&op, &bound_vms_by_cluster, &known_op_vm_ids)
                        .await
                    {
                        self.spawn_durable_orphan_destroy(
                            &op,
                            &orphan.vm_id,
                            "重启恢复检测到克隆失败但残留孤儿虚拟机，自动强制删除",
                            "restart_recovery",
                        )
                        .await;
                    }
                    self.fail_clone_operations(
                        std::slice::from_ref(&op.id),
                        &format!("进程重启恢复：远端克隆任务失败: {err}"),
                    )
                    .await;
                    return;
                }
            }
        }

        if resolved_vm_id.is_empty() {
            if let Some(found) = self
                .probe_orphan_vm_for_clone_op(&op, &bound_vms_by_cluster, &known_op_vm_ids)
                .await
            {
                resolved_vm_id = found.vm_id;
            }
        }

        if resolved_vm_id.is_empty() {
            self.fail_clone_operations(
                std::slice::from_ref(&op.id),
                "进程重启恢复：克隆请求中断且超融合侧未发现对应虚拟机，已释放源模板锁",
            )
            .await;
            return;
        }

        op.new_vm_id = resolved_vm_id.clone();
        op.status = "configuring".into();
        let _ = self.repo.update_hci_clone_operation(op.clone()).await;
        drop(_src_guard);
        self.notify_hci();

        // 若任务已停止，直接销毁刚发现的 VM，避免孤儿泄漏
        if op.trigger_source == "auto_demand"
            && !op.trigger_task_id.is_empty()
            && self.is_task_stopped(&op.trigger_task_id).await
        {
            self.cancel_clone_operations(
                std::slice::from_ref(&op.id),
                "进程重启恢复：所属测试任务已停止，自动清理克隆虚拟机",
            )
            .await;
            self.spawn_durable_orphan_destroy(
                &op,
                &resolved_vm_id,
                "进程重启恢复：所属测试任务已停止，自动彻底删除克隆虚拟机",
                "task_abort",
            )
            .await;
            return;
        }

        let target_group_id = if !op.template_id.is_empty() {
            self.repo
                .get_hci_vm_template(&op.template_id)
                .await
                .map(|t| t.target_group_id)
                .unwrap_or_default()
        } else {
            String::new()
        };
        let group_opt = (!target_group_id.trim().is_empty()).then_some(target_group_id.as_str());
        if let Ok(FinalizeOutcome::Cancelled(target)) = self
            .finalize_single_cloned_vm(provider.as_ref(), &op.id, &resolved_vm_id, group_opt)
            .await
        {
            let _ = self
                .destroy_targets_batch(
                    vec![target],
                    true,
                    "进程重启恢复期间任务已停止，自动彻底删除克隆虚拟机",
                    "",
                    "task_abort",
                )
                .await;
        }
    }

    async fn recover_finalizing_operation(
        self: &Arc<Self>,
        mut op: domain::HCICloneOperation,
        bound_vms_by_cluster: HashMap<String, HashSet<String>>,
        known_op_vm_ids: HashSet<(String, String)>,
    ) {
        let cluster = match self.repo.get_hci_cluster(&op.cluster_id).await {
            Ok(c) => c,
            Err(_) => {
                self.fail_clone_operations(
                    std::slice::from_ref(&op.id),
                    "进程重启恢复失败：关联超融合集群不存在",
                )
                .await;
                return;
            }
        };
        let provider = match self.build_provider(&cluster) {
            Ok(p) => p,
            Err(err) => {
                self.fail_clone_operations(
                    std::slice::from_ref(&op.id),
                    &format!("进程重启恢复失败：初始化集群连接失败: {err}"),
                )
                .await;
                return;
            }
        };

        let vm_id = if !op.new_vm_id.is_empty() {
            op.new_vm_id.clone()
        } else if let Some(found) = self
            .probe_orphan_vm_for_clone_op(&op, &bound_vms_by_cluster, &known_op_vm_ids)
            .await
        {
            op.new_vm_id = found.vm_id.clone();
            let _ = self.repo.update_hci_clone_operation(op.clone()).await;
            found.vm_id
        } else {
            self.fail_clone_operations(
                std::slice::from_ref(&op.id),
                "进程重启恢复失败：缺少已创建虚拟机 ID",
            )
            .await;
            return;
        };

        match provider.get_vm(&vm_id).await {
            Ok(vm) => {
                if normalize_power_state(&vm.power_state) == domain::HCI_POWER_RUNNING {
                    let (_, macs) = domain::normalize_mac_list("", &vm.mac_addresses);
                    if !macs.is_empty() {
                        op.new_mac_addresses = macs;
                    }
                    op.status = "waiting_claim".into();
                    let _ = self.repo.update_hci_clone_operation(op.clone()).await;
                    let _ = self
                        .reconcile_clone_ops_with_vms(&op.cluster_id, &[vm])
                        .await;
                    return;
                }
            }
            Err(err) if err.is_not_found() => {
                self.fail_clone_operations(
                    std::slice::from_ref(&op.id),
                    "进程重启恢复：目标克隆虚拟机在超融合侧已不存在",
                )
                .await;
                return;
            }
            Err(err) => {
                warn!(op_id = %op.id, vm_id = %vm_id, error = %err, "重启恢复查询克隆虚拟机失败，继续尝试收尾");
            }
        }

        let target_group_id = if !op.template_id.is_empty() {
            self.repo
                .get_hci_vm_template(&op.template_id)
                .await
                .map(|t| t.target_group_id)
                .unwrap_or_default()
        } else {
            String::new()
        };
        let group_opt = (!target_group_id.trim().is_empty()).then_some(target_group_id.as_str());
        if let Ok(FinalizeOutcome::Cancelled(target)) = self
            .finalize_single_cloned_vm(provider.as_ref(), &op.id, &vm_id, group_opt)
            .await
        {
            let _ = self
                .destroy_targets_batch(
                    vec![target],
                    true,
                    "进程重启恢复期间任务已停止，自动彻底删除克隆虚拟机",
                    "",
                    "task_abort",
                )
                .await;
        }
    }

    async fn recover_resize_operation(&self, mut op: domain::HCICloneOperation) {
        let now = Utc::now();
        let Ok(cluster) = self.repo.get_hci_cluster(&op.cluster_id).await else {
            op.status = "failed".into();
            op.completed_at = Some(now);
            op.error_message = "进程重启恢复失败：关联超融合集群不存在".into();
            let _ = self.repo.update_hci_clone_operation(op).await;
            return;
        };
        let Ok(provider) = self.build_provider(&cluster) else {
            op.status = "failed".into();
            op.completed_at = Some(now);
            op.error_message = "进程重启恢复失败：无法连接超融合集群".into();
            let _ = self.repo.update_hci_clone_operation(op).await;
            return;
        };
        if !op.provider_task_id.is_empty() {
            if let Err(err) = poll_provider_task(
                provider.as_ref(),
                &op.provider_task_id,
                Duration::from_secs(180),
            )
            .await
            {
                op.status = "failed".into();
                op.completed_at = Some(now);
                op.error_message = format!("进程重启恢复：改配远端任务失败: {err}");
                let _ = self.repo.update_hci_clone_operation(op).await;
                return;
            }
        }
        let vm_id = if !op.new_vm_id.is_empty() {
            op.new_vm_id.clone()
        } else {
            op.source_vm_id.clone()
        };
        if let Ok(vm) = provider.get_vm(&vm_id).await {
            if !op.claimed_machine_code.is_empty() {
                let _ = self
                    .repo
                    .update_machine_hci_state(
                        &op.claimed_machine_code,
                        crate::store::MachineHciStatePatch {
                            hci_vcpu: Some(vm.vcpu.max(op.target_vcpu)),
                            hci_memory_mb: Some(vm.memory_mb.max(op.target_memory_mb)),
                            hci_power_updated_at: Some(Some(Utc::now())),
                            hci_last_error: Some(String::new()),
                            ..Default::default()
                        },
                    )
                    .await;
            }
            op.status = "succeeded".into();
            op.completed_at = Some(Utc::now());
            op.error_message.clear();
            let _ = self.repo.update_hci_clone_operation(op).await;
        } else {
            op.status = "failed".into();
            op.completed_at = Some(Utc::now());
            op.error_message = "进程重启恢复：改配操作中断且无法确认远端规格".into();
            let _ = self.repo.update_hci_clone_operation(op).await;
        }
    }

    /// 创建持久化删除单并后台销毁（供 stale-claim 拒绝入池时使用，杜绝先删 machines 行后崩溃导致的孤儿虚拟机）。
    pub(super) async fn enqueue_durable_stale_destroy(
        self: &Arc<Self>,
        target: BatchDestroyTarget,
        reason: &str,
        trigger_source: &str,
    ) {
        let del_op = domain::HCICloneOperation {
            id: Uuid::new_v4().to_string(),
            cluster_id: target.cluster_id.clone(),
            template_id: target.template_id.clone(),
            action: "delete".into(),
            status: "pending".into(),
            trigger_source: trigger_source.into(),
            trigger_task_id: target.trigger_task_id.clone(),
            source_vm_id: target.vm_id.clone(),
            target_vm_name: if !target.vm_name.is_empty() {
                target.vm_name.clone()
            } else {
                target.vm_id.clone()
            },
            target_vcpu: target.vcpu.max(1),
            target_memory_mb: target.memory_mb.max(512),
            new_vm_id: target.vm_id.clone(),
            new_mac_addresses: target.mac_addresses.clone(),
            claimed_machine_code: target.machine_code.clone(),
            reason: reason.into(),
            force_delete: true,
            ..Default::default()
        };
        if let Ok(created) = self.repo.create_hci_clone_operation(del_op).await {
            // 持久化删除单已落库（崩溃重启也能恢复销毁远端 VM），现在可安全立即移除幽灵测试机记录避免污染资源池
            if !target.machine_code.trim().is_empty() {
                let _ = self.repo.delete_machine(&target.machine_code).await;
            }
            if let Some(guard) = self.try_register_active_ops(std::slice::from_ref(&created.id)) {
                let svc = Arc::clone(self);
                let oid = created.id.clone();
                tokio::spawn(async move {
                    let _guard = guard;
                    if let Err(err) = svc.execute_delete_operation_inner(&oid, true).await {
                        warn!(op_id = %oid, error = %err, "后台销毁过期克隆虚拟机失败");
                    }
                });
            }
        }
    }
}
