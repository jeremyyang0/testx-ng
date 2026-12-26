use anyhow::{anyhow, Result};
use chrono::Utc;
use futures_util::future::join_all;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};
use uuid::Uuid;

use crate::domain;
use crate::hci::{normalize_power_state, Provider};
use crate::store::{MachineExecutionPatch, MachineHciStatePatch};

use super::helpers::*;
use super::types::*;
use super::CloneService;

impl CloneService {
    async fn ensure_safe_to_destroy_cloned_machine(&self, machine: &domain::Machine) -> Result<()> {
        self.ensure_safe_to_destroy_cloned_machine_for_task(machine, None)
            .await
    }

    async fn ensure_safe_to_destroy_cloned_machine_for_task(
        &self,
        machine: &domain::Machine,
        allow_stopped_task_id: Option<&str>,
    ) -> Result<()> {
        if !machine.hci_is_cloned {
            return Err(anyhow!(
                "安全保护拦截：仅允许销毁由平台动态克隆生成的机器，禁止删除存量物理/虚拟机"
            ));
        }
        if !machine.is_hci_managed() {
            return Err(anyhow!("该机器未绑定超融合虚拟机"));
        }
        let templates = self
            .repo
            .list_hci_vm_templates(&machine.hci_cluster_id)
            .await
            .unwrap_or_default();
        if templates
            .iter()
            .any(|t| t.source_vm_id == machine.hci_vm_id)
        {
            return Err(anyhow!(
                "安全保护拦截：该虚拟机被配置为克隆模板源机，禁止销毁"
            ));
        }
        let active_allocs = self
            .repo
            .list_active_allocations()
            .await
            .unwrap_or_default();
        let has_blocking_lease = match allow_stopped_task_id {
            Some(stopped_tid) => active_allocs
                .iter()
                .any(|a| a.machine_code == machine.machine_code && a.task_id != stopped_tid),
            None => active_allocs
                .iter()
                .any(|a| a.machine_code == machine.machine_code),
        };
        let has_blocking_machine_task = match allow_stopped_task_id {
            Some(stopped_tid) => {
                (!machine.current_task_id.is_empty() && machine.current_task_id != stopped_tid)
                    || (machine.current_task_id.is_empty()
                        && !machine.current_execution_id.is_empty())
            }
            None => {
                !machine.current_task_id.is_empty()
                    || !machine.current_execution_id.is_empty()
                    || matches!(
                        machine.execution_status.as_str(),
                        "preparing" | "running" | "stopping"
                    )
            }
        };
        if has_blocking_lease || has_blocking_machine_task {
            return Err(anyhow!("该机器当前有运行中的任务或活跃租约，禁止销毁"));
        }
        if allow_stopped_task_id.is_none() && machine.execution_status == "deleting" {
            return Err(anyhow!("该机器当前正在删除中，请勿重复操作"));
        }
        if allow_stopped_task_id.is_none() {
            let active_power = self
                .repo
                .list_active_hci_power_operations()
                .await
                .unwrap_or_default();
            if active_power
                .iter()
                .any(|p| p.machine_code == machine.machine_code)
            {
                return Err(anyhow!("该机器当前有进行中的超融合电源操作，请稍候再试"));
            }
            if machine
                .hci_console_active_until
                .map(|u| u > Utc::now())
                .unwrap_or(false)
            {
                return Err(anyhow!("该机器当前正处于远程控制台活跃保护期，禁止销毁"));
            }
        }
        Ok(())
    }

    pub(super) async fn mark_machine_deleting(&self, machine: &domain::Machine) {
        let _ = self.mark_machine_deleting_guarded(machine, false).await;
    }

    pub(super) async fn mark_machine_deleting_guarded(
        &self,
        machine: &domain::Machine,
        reject_if_ai_leased: bool,
    ) -> bool {
        self.repo
            .update_machine_execution_state(
                &machine.machine_code,
                MachineExecutionPatch {
                    execution_status: Some("deleting".into()),
                    current_task_id: Some(String::new()),
                    current_execution_id: Some(String::new()),
                    hci_idle_since: Some(None),
                    reject_if_ai_leased,
                    ..Default::default()
                },
            )
            .await
            .unwrap_or(false)
    }

    pub(super) async fn restore_machine_after_delete_failure(
        &self,
        machine_code: &str,
        err_msg: &str,
    ) {
        if machine_code.trim().is_empty() {
            return;
        }
        if let Ok(m) = self.repo.get_machine(machine_code).await {
            if m.execution_status == "deleting" {
                let next_status = if m.agent_status == "online" {
                    "idle".to_string()
                } else {
                    "unknown".to_string()
                };
                let _ = self
                    .repo
                    .update_machine_execution_state(
                        machine_code,
                        MachineExecutionPatch {
                            execution_status: Some(next_status),
                            ..Default::default()
                        },
                    )
                    .await;
            }
            let _ = self
                .repo
                .update_machine_hci_state(
                    machine_code,
                    MachineHciStatePatch {
                        hci_last_error: Some(err_msg.chars().take(500).collect()),
                        ..Default::default()
                    },
                )
                .await;
        }
    }

    /// 校验铁律门禁后创建动态克隆机销毁操作并启动后台断电删除。
    pub async fn request_destroy_cloned_machine(
        self: &Arc<Self>,
        machine_code: &str,
        force_delete: bool,
        reason: &str,
        user_id: &str,
        trigger_source: &str,
    ) -> Result<domain::HCICloneOperation> {
        let created = {
            let _guard = self.claim_mu.lock().await;
            let machine = self.repo.get_machine(machine_code).await?;

            let active_ops = self
                .repo
                .list_active_hci_clone_operations()
                .await
                .unwrap_or_default();
            if let Some(existing) = active_ops
                .into_iter()
                .find(|op| op.action == "delete" && op.claimed_machine_code == machine.machine_code)
            {
                self.mark_machine_deleting(&machine).await;
                // 若该删除单因进程重启处于僵尸无协程状态，重新拉起后台执行
                if !self.is_op_active(&existing.id) {
                    if let Some(guard) =
                        self.try_register_active_ops(std::slice::from_ref(&existing.id))
                    {
                        let svc = Arc::clone(self);
                        let oid = existing.id.clone();
                        let eff_force = existing.force_delete || force_delete;
                        tokio::spawn(async move {
                            let _guard = guard;
                            if let Err(err) =
                                svc.execute_delete_operation_inner(&oid, eff_force).await
                            {
                                warn!(op_id = %oid, error = %err, "后台续跑销毁动态克隆机失败");
                            }
                        });
                    }
                }
                return Ok(existing);
            }

            self.ensure_safe_to_destroy_cloned_machine(&machine).await?;
            self.mark_machine_deleting(&machine).await;

            let cluster = self.repo.get_hci_cluster(&machine.hci_cluster_id).await?;
            let op = domain::HCICloneOperation {
                id: Uuid::new_v4().to_string(),
                cluster_id: cluster.id.clone(),
                template_id: machine.hci_template_id.clone(),
                action: "delete".into(),
                status: "pending".into(),
                trigger_source: if trigger_source.is_empty() {
                    "manual".into()
                } else {
                    trigger_source.to_string()
                },
                source_vm_id: machine.hci_vm_id.clone(),
                target_vm_name: if !machine.hci_vm_name.is_empty() {
                    machine.hci_vm_name.clone()
                } else {
                    machine.display_name().to_string()
                },
                target_vcpu: machine.hci_vcpu.max(1),
                target_memory_mb: machine.hci_memory_mb.max(512),
                new_vm_id: machine.hci_vm_id.clone(),
                claimed_machine_code: machine.machine_code.clone(),
                requested_by_user_id: user_id.to_string(),
                reason: if !reason.trim().is_empty() {
                    reason.trim().to_string()
                } else {
                    "销毁动态克隆测试机并回收超融合资源".into()
                },
                force_delete,
                ..Default::default()
            };
            self.repo.create_hci_clone_operation(op).await?
        };

        if let Some(guard) = self.try_register_active_ops(std::slice::from_ref(&created.id)) {
            let svc = Arc::clone(self);
            let op_id = created.id.clone();
            tokio::spawn(async move {
                let _guard = guard;
                if let Err(err) = svc
                    .execute_delete_operation_inner(&op_id, force_delete)
                    .await
                {
                    warn!(op_id = %op_id, error = %err, "后台销毁动态克隆机失败");
                }
            });
        }

        Ok(created)
    }

    /// 校验铁律门禁后同步断电并删除超融合动态克隆机（含平台机器记录清理），失败时不孤立超融合虚拟机。
    pub async fn destroy_cloned_machine_now(
        self: &Arc<Self>,
        machine_code: &str,
        force_delete: bool,
        reason: &str,
        user_id: &str,
        trigger_source: &str,
    ) -> Result<domain::HCICloneOperation> {
        let created = {
            let _guard = self.claim_mu.lock().await;
            let machine = self.repo.get_machine(machine_code).await?;

            let active_ops = self
                .repo
                .list_active_hci_clone_operations()
                .await
                .unwrap_or_default();
            if let Some(existing) = active_ops
                .into_iter()
                .find(|op| op.action == "delete" && op.claimed_machine_code == machine.machine_code)
            {
                self.mark_machine_deleting(&machine).await;
                existing
            } else {
                self.ensure_safe_to_destroy_cloned_machine(&machine).await?;
                self.mark_machine_deleting(&machine).await;
                let cluster = self.repo.get_hci_cluster(&machine.hci_cluster_id).await?;
                let op = domain::HCICloneOperation {
                    id: Uuid::new_v4().to_string(),
                    cluster_id: cluster.id.clone(),
                    template_id: machine.hci_template_id.clone(),
                    action: "delete".into(),
                    status: "pending".into(),
                    trigger_source: if trigger_source.is_empty() {
                        "manual".into()
                    } else {
                        trigger_source.to_string()
                    },
                    source_vm_id: machine.hci_vm_id.clone(),
                    target_vm_name: if !machine.hci_vm_name.is_empty() {
                        machine.hci_vm_name.clone()
                    } else {
                        machine.display_name().to_string()
                    },
                    target_vcpu: machine.hci_vcpu.max(1),
                    target_memory_mb: machine.hci_memory_mb.max(512),
                    new_vm_id: machine.hci_vm_id.clone(),
                    claimed_machine_code: machine.machine_code.clone(),
                    requested_by_user_id: user_id.to_string(),
                    reason: if !reason.trim().is_empty() {
                        reason.trim().to_string()
                    } else {
                        "删除测试机时一并彻底删除超融合克隆虚拟机".into()
                    },
                    force_delete,
                    ..Default::default()
                };
                self.repo.create_hci_clone_operation(op).await?
            }
        };

        self.execute_delete_operation(&created.id, force_delete)
            .await?;
        let final_op = self
            .repo
            .get_hci_clone_operation(&created.id)
            .await
            .unwrap_or(created);
        Ok(final_op)
    }

    /// 执行动态克隆机销毁：若仍开机先强断电，再调用超融合 DELETE 并清理平台机器记录。
    pub async fn execute_delete_operation(&self, op_id: &str, force_delete: bool) -> Result<()> {
        let _guard = self.try_register_active_ops(&[op_id.to_string()]);
        self.execute_delete_operation_inner(op_id, force_delete)
            .await
    }

    pub(super) async fn execute_delete_operation_inner(
        &self,
        op_id: &str,
        force_delete: bool,
    ) -> Result<()> {
        let mut op = self.repo.get_hci_clone_operation(op_id).await?;
        if matches!(op.status.as_str(), "succeeded" | "failed" | "cancelled") {
            return Ok(());
        }
        op.status = "configuring".into();
        if op.started_at.is_none() {
            op.started_at = Some(Utc::now());
        }
        self.repo.update_hci_clone_operation(op.clone()).await?;

        let cluster = match self.repo.get_hci_cluster(&op.cluster_id).await {
            Ok(c) => c,
            Err(_) => {
                op.status = "failed".into();
                op.completed_at = Some(Utc::now());
                op.error_message = "关联超融合集群不存在".into();
                let _ = self.repo.update_hci_clone_operation(op).await;
                return Err(anyhow!("关联超融合集群不存在"));
            }
        };
        let provider = match self.build_provider(&cluster) {
            Ok(p) => p,
            Err(err) => {
                op.status = "failed".into();
                op.completed_at = Some(Utc::now());
                op.error_message = err.to_string();
                let _ = self.repo.update_hci_clone_operation(op).await;
                return Err(err);
            }
        };

        let vm_id = if !op.new_vm_id.is_empty() {
            op.new_vm_id.clone()
        } else {
            op.source_vm_id.clone()
        };

        let run_res: Result<String> = async {
            match provider.get_vm(&vm_id).await {
                Ok(remote) => {
                    if matches!(
                        normalize_power_state(&remote.power_state).as_str(),
                        domain::HCI_POWER_RUNNING | domain::HCI_POWER_STARTING
                    ) {
                        let off_res = provider
                            .power_off(&vm_id, &format!("{op_id}:off"), "销毁动态克隆机前断电")
                            .await
                            .map_err(|e| anyhow!("{e}"))?;
                        if !off_res.provider_task_id.is_empty() {
                            let _ = poll_provider_task(
                                provider.as_ref(),
                                &off_res.provider_task_id,
                                Duration::from_secs(60),
                            )
                            .await;
                        }
                        let _ = wait_vm_stopped(provider.as_ref(), &vm_id, Duration::from_secs(30))
                            .await;
                    }
                }
                Err(err) if err.is_not_found() => {}
                Err(err) => return Err(anyhow!("{err}")),
            }

            let del_res = provider
                .delete_vm(&vm_id, force_delete, op_id)
                .await
                .map_err(|e| anyhow!("{e}"))?;
            if !del_res.provider_task_id.is_empty() {
                poll_provider_task(
                    provider.as_ref(),
                    &del_res.provider_task_id,
                    Duration::from_secs(180),
                )
                .await
                .map_err(|e| anyhow!("{e}"))?;
            }
            Ok(del_res.provider_task_id)
        }
        .await;

        match run_res {
            Ok(provider_task_id) => {
                if !op.claimed_machine_code.is_empty() {
                    if let Ok(m) = self.repo.get_machine(&op.claimed_machine_code).await {
                        if m.hci_is_cloned || m.execution_status == "deleting" {
                            let _ = self.repo.delete_machine(&m.machine_code).await;
                        }
                    }
                }
                op.status = "succeeded".into();
                op.completed_at = Some(Utc::now());
                op.provider_task_id = provider_task_id;
                op.error_message.clear();
                let _ = self.repo.update_hci_clone_operation(op).await;
                Ok(())
            }
            Err(err) => {
                let err_str = err.to_string();
                self.restore_machine_after_delete_failure(&op.claimed_machine_code, &err_str)
                    .await;
                op.status = "failed".into();
                op.completed_at = Some(Utc::now());
                op.error_message = err_str.chars().take(4000).collect();
                let _ = self.repo.update_hci_clone_operation(op).await;
                Err(err)
            }
        }
    }

    /// 批量销毁动态克隆测试机：按集群分组执行「阶段 1 原生批量断电关机 → 阶段 2 并发彻底删除（不进回收站）→ 阶段 3 清理平台记录」。
    pub async fn destroy_cloned_machines_batch(
        &self,
        machine_codes: &[String],
        force_delete: bool,
        reason: &str,
        user_id: &str,
        trigger_source: &str,
    ) -> Vec<BatchDestroyOutcome> {
        let mut outcomes: Vec<BatchDestroyOutcome> = Vec::new();
        let mut targets: Vec<BatchDestroyTarget> = Vec::new();

        {
            let _guard = self.claim_mu.lock().await;
            let mut seen_codes: HashSet<String> = HashSet::new();
            for raw in machine_codes {
                let code = raw.trim();
                if code.is_empty() || !seen_codes.insert(code.to_string()) {
                    continue;
                }
                let machine = match self.repo.get_machine(code).await {
                    Ok(m) => m,
                    Err(_) => {
                        outcomes.push(BatchDestroyOutcome {
                            machine_code: code.to_string(),
                            vm_id: String::new(),
                            ok: false,
                            error: "机器不存在".into(),
                        });
                        continue;
                    }
                };
                if let Err(err) = self.ensure_safe_to_destroy_cloned_machine(&machine).await {
                    outcomes.push(BatchDestroyOutcome {
                        machine_code: machine.machine_code,
                        vm_id: machine.hci_vm_id,
                        ok: false,
                        error: err.to_string(),
                    });
                    continue;
                }
                self.mark_machine_deleting(&machine).await;
                let (_, macs) =
                    domain::normalize_mac_list(&machine.mac_address, &machine.mac_addresses);
                targets.push(BatchDestroyTarget {
                    cluster_id: machine.hci_cluster_id.clone(),
                    vm_id: machine.hci_vm_id.clone(),
                    vm_name: if !machine.hci_vm_name.is_empty() {
                        machine.hci_vm_name.clone()
                    } else {
                        machine.display_name().to_string()
                    },
                    template_id: machine.hci_template_id.clone(),
                    machine_code: machine.machine_code.clone(),
                    mac_addresses: macs,
                    vcpu: machine.hci_vcpu.max(1),
                    memory_mb: machine.hci_memory_mb.max(512),
                    trigger_task_id: String::new(),
                });
            }
        }

        if !targets.is_empty() {
            let batch_res = self
                .destroy_targets_batch(targets, force_delete, reason, user_id, trigger_source)
                .await;
            outcomes.extend(batch_res);
        }
        outcomes
    }

    /// 两阶段批量销毁超融合虚拟机（同时兼容已认领机器与未认领克隆 VM）：
    /// - 阶段 1：按集群一次性查询状态 + 原生批量强断电 (`POST /servers/action poweroff_servers_action`) + 批量等停机；
    /// - 阶段 2：`force_delete=true` 时高并发调用 `DELETE /servers/{id} {"force":1}` 跳过回收站一步彻底删除并并发等任务收敛；
    /// - 阶段 3：清理平台机器记录与幽灵未绑定 MAC 记录，落库 `HCICloneOperation(action="delete")`。
    pub async fn destroy_targets_batch(
        &self,
        targets: Vec<BatchDestroyTarget>,
        force_delete: bool,
        reason: &str,
        user_id: &str,
        trigger_source: &str,
    ) -> Vec<BatchDestroyOutcome> {
        if targets.is_empty() {
            return Vec::new();
        }

        // 按 (cluster_id, vm_id) 去重
        let mut dedup: Vec<BatchDestroyTarget> = Vec::with_capacity(targets.len());
        let mut seen: HashSet<(String, String)> = HashSet::new();
        for t in targets {
            if t.cluster_id.trim().is_empty() || t.vm_id.trim().is_empty() {
                continue;
            }
            if seen.insert((t.cluster_id.clone(), t.vm_id.clone())) {
                dedup.push(t);
            }
        }
        if dedup.is_empty() {
            return Vec::new();
        }

        // 为每台目标创建/复用 delete 流水
        let mut by_cluster: BTreeMap<
            String,
            Vec<(BatchDestroyTarget, Option<domain::HCICloneOperation>)>,
        > = BTreeMap::new();
        let active_ops = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default();
        let now = Utc::now();
        let clean_trigger = if trigger_source.trim().is_empty() {
            "manual"
        } else {
            trigger_source.trim()
        };
        let clean_reason = if reason.trim().is_empty() {
            "批量彻底删除超融合克隆虚拟机"
        } else {
            reason.trim()
        };

        for target in dedup {
            let existing = active_ops.iter().find(|op| {
                op.action == "delete"
                    && op.cluster_id == target.cluster_id
                    && (op.new_vm_id == target.vm_id || op.source_vm_id == target.vm_id)
            });
            let op_opt = if let Some(ex) = existing {
                let mut upd = ex.clone();
                upd.status = "configuring".into();
                if upd.started_at.is_none() {
                    upd.started_at = Some(now);
                }
                let _ = self.repo.update_hci_clone_operation(upd.clone()).await;
                Some(upd)
            } else {
                let op = domain::HCICloneOperation {
                    id: Uuid::new_v4().to_string(),
                    cluster_id: target.cluster_id.clone(),
                    template_id: target.template_id.clone(),
                    action: "delete".into(),
                    status: "configuring".into(),
                    trigger_source: clean_trigger.into(),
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
                    requested_by_user_id: user_id.to_string(),
                    reason: clean_reason.into(),
                    started_at: Some(now),
                    force_delete,
                    ..Default::default()
                };
                self.repo.create_hci_clone_operation(op).await.ok()
            };
            by_cluster
                .entry(target.cluster_id.clone())
                .or_default()
                .push((target, op_opt));
        }
        let batch_op_ids: Vec<String> = by_cluster
            .values()
            .flat_map(|items| {
                items
                    .iter()
                    .filter_map(|(_, op)| op.as_ref().map(|o| o.id.clone()))
            })
            .collect();
        let _batch_active_guard = self.try_register_active_ops(&batch_op_ids);

        let mut all_outcomes: Vec<BatchDestroyOutcome> = Vec::new();
        for (cluster_id, items) in by_cluster {
            let cluster = match self.repo.get_hci_cluster(&cluster_id).await {
                Ok(c) => c,
                Err(_) => {
                    for (t, op_opt) in items {
                        self.restore_machine_after_delete_failure(
                            &t.machine_code,
                            "关联超融合集群不存在",
                        )
                        .await;
                        if let Some(mut op) = op_opt {
                            op.status = "failed".into();
                            op.completed_at = Some(Utc::now());
                            op.error_message = "关联超融合集群不存在".into();
                            let _ = self.repo.update_hci_clone_operation(op).await;
                        }
                        all_outcomes.push(BatchDestroyOutcome {
                            machine_code: t.machine_code,
                            vm_id: t.vm_id,
                            ok: false,
                            error: "关联超融合集群不存在".into(),
                        });
                    }
                    continue;
                }
            };
            let provider: Arc<dyn Provider> = match self.build_provider(&cluster) {
                Ok(p) => Arc::from(p),
                Err(err) => {
                    let msg = err.to_string();
                    for (t, op_opt) in items {
                        self.restore_machine_after_delete_failure(&t.machine_code, &msg)
                            .await;
                        if let Some(mut op) = op_opt {
                            op.status = "failed".into();
                            op.completed_at = Some(Utc::now());
                            op.error_message = msg.clone();
                            let _ = self.repo.update_hci_clone_operation(op).await;
                        }
                        all_outcomes.push(BatchDestroyOutcome {
                            machine_code: t.machine_code,
                            vm_id: t.vm_id,
                            ok: false,
                            error: msg.clone(),
                        });
                    }
                    continue;
                }
            };

            // 铁律二次防护：严禁删除任何克隆模板源机
            let source_vm_ids: HashSet<String> = self
                .repo
                .list_hci_vm_templates(&cluster_id)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|t| t.source_vm_id)
                .filter(|id| !id.is_empty())
                .collect();

            let mut safe_items: Vec<(BatchDestroyTarget, Option<domain::HCICloneOperation>)> =
                Vec::with_capacity(items.len());
            for (t, op_opt) in items {
                if source_vm_ids.contains(&t.vm_id) {
                    let msg = "安全保护拦截：禁止销毁克隆模板源虚拟机".to_string();
                    self.restore_machine_after_delete_failure(&t.machine_code, &msg)
                        .await;
                    if let Some(mut op) = op_opt {
                        op.status = "failed".into();
                        op.completed_at = Some(Utc::now());
                        op.error_message = msg.clone();
                        let _ = self.repo.update_hci_clone_operation(op).await;
                    }
                    all_outcomes.push(BatchDestroyOutcome {
                        machine_code: t.machine_code,
                        vm_id: t.vm_id,
                        ok: false,
                        error: msg,
                    });
                } else {
                    safe_items.push((t, op_opt));
                }
            }
            if safe_items.is_empty() {
                continue;
            }

            let batch_req_id = format!("bdel-{}", &Uuid::new_v4().simple().to_string()[..8]);
            let all_vm_ids: Vec<String> = safe_items.iter().map(|(t, _)| t.vm_id.clone()).collect();

            // 阶段 1：一次性批量拉取电源态 → 原生批量断电关机 → 批量轮询等待全部停机
            let need_stop_ids: Vec<String> = match provider.batch_get_vms(&all_vm_ids).await {
                Ok(live_map) => all_vm_ids
                    .iter()
                    .filter(|vid| {
                        live_map
                            .get(*vid)
                            .map(|vm| {
                                normalize_power_state(&vm.power_state) != domain::HCI_POWER_STOPPED
                            })
                            .unwrap_or(false)
                    })
                    .cloned()
                    .collect(),
                Err(_) => all_vm_ids.clone(),
            };
            if !need_stop_ids.is_empty() {
                info!(
                    cluster_id = %cluster_id,
                    count = need_stop_ids.len(),
                    "批量销毁阶段 1：发起原生批量强断电关机"
                );
                if let Err(err) = provider
                    .batch_power_off(&need_stop_ids, &batch_req_id, clean_reason)
                    .await
                {
                    warn!(
                        cluster_id = %cluster_id,
                        error = %err,
                        "批量断电存在部分异常，继续核验停机状态并尝试删除已关机节点"
                    );
                }
                wait_vms_stopped_batch(
                    provider.as_ref(),
                    &need_stop_ids,
                    Duration::from_secs(60),
                    &batch_req_id,
                )
                .await;
            }

            // 阶段 2：全批关机后并发彻底删除（force=true 直接跳过回收站一步彻底删除）
            info!(
                cluster_id = %cluster_id,
                count = safe_items.len(),
                force_delete = force_delete,
                "批量销毁阶段 2：并发发起超融合删除"
            );
            let mut per_item_res: Vec<Result<String, String>> =
                vec![Ok(String::new()); safe_items.len()];

            if force_delete {
                let mut pending_tasks: Vec<(usize, String)> = Vec::new();
                for chunk_start in (0..safe_items.len()).step_by(8) {
                    let chunk_end = (chunk_start + 8).min(safe_items.len());
                    let futs = (chunk_start..chunk_end).map(|idx| {
                        let prov = Arc::clone(&provider);
                        let vid = safe_items[idx].0.vm_id.clone();
                        let req_id = safe_items[idx]
                            .1
                            .as_ref()
                            .map(|o| o.id.clone())
                            .unwrap_or_else(|| format!("{batch_req_id}:{idx}"));
                        async move {
                            let r =
                                delete_vm_with_busy_retry(prov.as_ref(), &vid, true, &req_id).await;
                            (idx, r)
                        }
                    });
                    for (idx, res) in join_all(futs).await {
                        match res {
                            Ok(del_res) => {
                                if !del_res.provider_task_id.is_empty() {
                                    pending_tasks.push((idx, del_res.provider_task_id.clone()));
                                }
                                per_item_res[idx] = Ok(del_res.provider_task_id);
                            }
                            Err(err) => {
                                per_item_res[idx] = Err(err.to_string());
                            }
                        }
                    }
                }

                // 并发轮询全部超融合异步彻底删除任务
                for chunk in pending_tasks.chunks(8) {
                    let futs = chunk.iter().map(|(idx, task_id)| {
                        let prov = Arc::clone(&provider);
                        let idx = *idx;
                        let tid = task_id.clone();
                        async move {
                            let r =
                                poll_provider_task(prov.as_ref(), &tid, Duration::from_secs(180))
                                    .await;
                            (idx, r)
                        }
                    });
                    for (idx, res) in join_all(futs).await {
                        if let Err(err) = res {
                            per_item_res[idx] = Err(err.to_string());
                        }
                    }
                }
            } else {
                if let Err(err) = provider
                    .batch_soft_delete_vms(&all_vm_ids, &batch_req_id)
                    .await
                {
                    let msg = err.to_string();
                    for slot in &mut per_item_res {
                        *slot = Err(msg.clone());
                    }
                }
            }

            // 阶段 3：清理平台数据库记录与未绑定幽灵 MAC 记录
            let all_machines_after = self.repo.list_machines().await.unwrap_or_default();
            for ((target, op_opt), res) in safe_items.into_iter().zip(per_item_res) {
                match res {
                    Ok(provider_task_id) => {
                        if !target.machine_code.is_empty() {
                            if let Ok(m) = self.repo.get_machine(&target.machine_code).await {
                                if m.hci_is_cloned {
                                    let _ = self.repo.delete_machine(&m.machine_code).await;
                                }
                            }
                        }
                        // 同步清理同 (cluster_id, vm_id) 的克隆机器或刚上线但尚未认领的幽灵 MAC 机器
                        let (_, target_macs) =
                            domain::normalize_mac_list("", &target.mac_addresses);
                        for m in &all_machines_after {
                            if m.machine_code == target.machine_code {
                                continue;
                            }
                            let same_cloned_vm = m.hci_is_cloned
                                && m.hci_cluster_id == target.cluster_id
                                && m.hci_vm_id == target.vm_id;
                            let ghost_unbound_mac =
                                !m.is_hci_managed() && !target_macs.is_empty() && {
                                    let (_, mm) = domain::normalize_mac_list(
                                        &m.mac_address,
                                        &m.mac_addresses,
                                    );
                                    !mm.is_empty()
                                        && domain::has_mac_intersection(&target_macs, &mm)
                                };
                            if same_cloned_vm || ghost_unbound_mac {
                                let _ = self.repo.delete_machine(&m.machine_code).await;
                            }
                        }
                        if let Some(mut op) = op_opt {
                            op.status = "succeeded".into();
                            op.completed_at = Some(Utc::now());
                            op.provider_task_id = provider_task_id;
                            op.error_message.clear();
                            let _ = self.repo.update_hci_clone_operation(op).await;
                        }
                        all_outcomes.push(BatchDestroyOutcome {
                            machine_code: target.machine_code,
                            vm_id: target.vm_id,
                            ok: true,
                            error: String::new(),
                        });
                    }
                    Err(err_msg) => {
                        self.restore_machine_after_delete_failure(&target.machine_code, &err_msg)
                            .await;
                        if let Some(mut op) = op_opt {
                            op.status = "failed".into();
                            op.completed_at = Some(Utc::now());
                            op.error_message = err_msg.chars().take(4000).collect();
                            let _ = self.repo.update_hci_clone_operation(op).await;
                        }
                        all_outcomes.push(BatchDestroyOutcome {
                            machine_code: target.machine_code,
                            vm_id: target.vm_id,
                            ok: false,
                            error: err_msg,
                        });
                    }
                }
            }
        }

        all_outcomes
    }

    /// 内部收集并取消指定已停止任务的全部剩余克隆单，返回需彻底销毁的克隆 VM 目标清单。
    async fn prepare_stopped_task_cleanup(
        &self,
        task_id: &str,
        destroy_claimed: bool,
        reason: &str,
    ) -> Vec<BatchDestroyTarget> {
        let tid = task_id.trim();
        if tid.is_empty() {
            return Vec::new();
        }
        self.cancel_task_token(tid);

        let _guard = self.claim_mu.lock().await;
        let ops = match self.repo.list_hci_clone_operations_by_task(tid).await {
            Ok(list) => list,
            Err(_) => return Vec::new(),
        };
        if ops.is_empty() {
            return Vec::new();
        }

        let now = Utc::now();
        let cancel_msg = if reason.trim().is_empty() {
            "任务已停止，自动取消剩余克隆任务并彻底删除相关已克隆机".to_string()
        } else {
            format!("任务已停止（{}），自动取消剩余克隆任务", reason.trim())
        };

        let mut targets: Vec<BatchDestroyTarget> = Vec::new();
        let mut seen_vms: HashSet<(String, String)> = HashSet::new();

        for mut op in ops {
            if op.action != "clone" {
                continue;
            }
            if domain::is_active_hci_clone_status(&op.status) {
                op.status = "cancelled".into();
                op.completed_at = Some(now);
                op.error_message = cancel_msg.clone();
                let _ = self.repo.update_hci_clone_operation(op.clone()).await;
            }

            // 1. 已认领入池的本任务克隆机：仅在任务取消/异常终止 (`destroy_claimed == true`) 时彻底删除
            if !op.claimed_machine_code.is_empty() {
                if !destroy_claimed {
                    continue;
                }
                let Ok(machine) = self.repo.get_machine(&op.claimed_machine_code).await else {
                    // 平台机器记录已被清理，但若超融合 VM ID 仍存在也尝试兜底核验删除
                    if !op.new_vm_id.is_empty()
                        && seen_vms.insert((op.cluster_id.clone(), op.new_vm_id.clone()))
                    {
                        targets.push(BatchDestroyTarget {
                            cluster_id: op.cluster_id.clone(),
                            vm_id: op.new_vm_id.clone(),
                            vm_name: op.target_vm_name.clone(),
                            template_id: op.template_id.clone(),
                            machine_code: String::new(),
                            mac_addresses: op.new_mac_addresses.clone(),
                            vcpu: op.target_vcpu,
                            memory_mb: op.target_memory_mb,
                            trigger_task_id: tid.to_string(),
                        });
                    }
                    continue;
                };
                if let Err(err) = self
                    .ensure_safe_to_destroy_cloned_machine_for_task(&machine, Some(tid))
                    .await
                {
                    warn!(
                        task_id = %tid,
                        machine_code = %machine.machine_code,
                        error = %err,
                        "任务停止后跳过销毁该已克隆机（安全保护或正被其他任务占用）"
                    );
                    continue;
                }

                // 立即释放仅属于当前已停止任务的活跃租约，避免自锁阻塞销毁
                if let Ok(task_allocs) = self.repo.list_allocations_by_task(tid).await {
                    for mut a in task_allocs {
                        if a.machine_code == machine.machine_code
                            && matches!(a.status.as_str(), "allocated" | "running" | "cancelling")
                        {
                            a.status = "cancelled".into();
                            if a.failure_reason.is_empty() {
                                a.failure_reason = "任务已停止，回收并销毁动态克隆机".into();
                            }
                            a.released_at = Some(now);
                            let _ = self.repo.update_allocation(a).await;
                        }
                    }
                }
                // 立即将机器置为 deleting（删除中），禁止后续调度器向该机派发新任务
                self.mark_machine_deleting(&machine).await;

                if seen_vms.insert((machine.hci_cluster_id.clone(), machine.hci_vm_id.clone())) {
                    let (_, mut macs) =
                        domain::normalize_mac_list(&machine.mac_address, &machine.mac_addresses);
                    if macs.is_empty() {
                        macs = op.new_mac_addresses.clone();
                    }
                    targets.push(BatchDestroyTarget {
                        cluster_id: machine.hci_cluster_id.clone(),
                        vm_id: machine.hci_vm_id.clone(),
                        vm_name: if !machine.hci_vm_name.is_empty() {
                            machine.hci_vm_name.clone()
                        } else {
                            machine.display_name().to_string()
                        },
                        template_id: machine.hci_template_id.clone(),
                        machine_code: machine.machine_code.clone(),
                        mac_addresses: macs,
                        vcpu: machine.hci_vcpu.max(1),
                        memory_mb: machine.hci_memory_mb.max(512),
                        trigger_task_id: tid.to_string(),
                    });
                }
            } else if !op.new_vm_id.is_empty() {
                // 2. 尚未认领入池但已在超融合侧创建出的克隆 VM：无论取消/异常终止还是已完成均需彻底清理
                if seen_vms.insert((op.cluster_id.clone(), op.new_vm_id.clone())) {
                    targets.push(BatchDestroyTarget {
                        cluster_id: op.cluster_id.clone(),
                        vm_id: op.new_vm_id.clone(),
                        vm_name: op.target_vm_name.clone(),
                        template_id: op.template_id.clone(),
                        machine_code: String::new(),
                        mac_addresses: op.new_mac_addresses.clone(),
                        vcpu: op.target_vcpu,
                        memory_mb: op.target_memory_mb,
                        trigger_task_id: tid.to_string(),
                    });
                }
            }
        }

        targets
    }

    /// 任务停止（取消或异常终止）时调用：同步取消全部在途克隆单与预执行令牌，并后台批量断电彻底删除相关已克隆机。
    pub async fn on_task_stopped(
        self: &Arc<Self>,
        task_id: &str,
        destroy_claimed: bool,
        reason: &str,
    ) {
        let targets = self
            .prepare_stopped_task_cleanup(task_id, destroy_claimed, reason)
            .await;
        if targets.is_empty() {
            return;
        }
        info!(
            task_id = %task_id,
            destroy_claimed = destroy_claimed,
            vm_count = targets.len(),
            "任务已停止，后台批量断电并彻底删除关联克隆机"
        );
        let svc = Arc::clone(self);
        let clean_reason = if reason.trim().is_empty() {
            "任务已停止，自动彻底删除该任务关联的全部克隆机".to_string()
        } else {
            format!("任务已停止（{}），自动彻底删除关联克隆机", reason.trim())
        };
        tokio::spawn(async move {
            let _ = svc
                .destroy_targets_batch(targets, true, &clean_reason, "", "task_abort")
                .await;
        });
    }

    /// 同步等待版任务停止克隆清理（主要用于自动化测试或需要等待销毁完成的场景）。
    pub async fn cleanup_stopped_task_clones_now(
        &self,
        task_id: &str,
        destroy_claimed: bool,
        reason: &str,
    ) -> Vec<BatchDestroyOutcome> {
        let targets = self
            .prepare_stopped_task_cleanup(task_id, destroy_claimed, reason)
            .await;
        if targets.is_empty() {
            return Vec::new();
        }
        let clean_reason = if reason.trim().is_empty() {
            "任务已停止，自动彻底删除该任务关联的全部克隆机".to_string()
        } else {
            format!("任务已停止（{}），自动彻底删除关联克隆机", reason.trim())
        };
        self.destroy_targets_batch(targets, true, &clean_reason, "", "task_abort")
            .await
    }
}
