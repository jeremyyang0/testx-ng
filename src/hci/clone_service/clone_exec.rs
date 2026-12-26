use anyhow::{anyhow, Result};
use chrono::{Duration as ChronoDuration, Utc};
use futures_util::future::join_all;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{info, warn};
use uuid::Uuid;

use crate::domain;
use crate::hci::{
    is_hci_busy_retryable_error, normalize_power_state, CloneVMRequest, ErrorKind, Provider,
    ProviderError, ResizeVMRequest,
};
use crate::store::MachineHciStatePatch;

use super::helpers::*;
use super::types::*;
use super::CloneService;

impl CloneService {
    /// 校验集群容量上限与模板配额后，创建手工动态克隆操作并启动后台批量克隆任务。
    pub async fn request_manual_clone_from_template(
        self: &Arc<Self>,
        cluster_id: &str,
        template_id: &str,
        input: ManualCloneInput,
    ) -> Result<Vec<domain::HCICloneOperation>> {
        let cluster = self.repo.get_hci_cluster(cluster_id).await?;
        if !cluster.enabled {
            return Err(anyhow!("超融合集群已停用，无法克隆虚拟机"));
        }
        let tpl = self.repo.get_hci_vm_template(template_id).await?;
        if tpl.cluster_id != cluster.id {
            return Err(anyhow!("克隆模板不属于指定超融合集群"));
        }
        if !tpl.enabled {
            return Err(anyhow!("该克隆模板已停用"));
        }

        let target_count = input.count.max(1) as usize;
        let resolved_clone_type = if input.clone_type.trim().is_empty() {
            if tpl.clone_type.trim().is_empty() {
                domain::HCI_CLONE_TYPE_LINK.to_string()
            } else {
                tpl.clone_type.trim().to_ascii_lowercase()
            }
        } else {
            input.clone_type.trim().to_ascii_lowercase()
        };
        if !domain::valid_hci_clone_type(&resolved_clone_type) {
            return Err(anyhow!("不支持的克隆方式: {resolved_clone_type}"));
        }
        let resolved_policy = if input.power_policy.trim().is_empty() {
            if tpl.default_power_policy.trim().is_empty() {
                domain::HCI_POLICY_ELASTIC.to_string()
            } else {
                tpl.default_power_policy.trim().to_ascii_lowercase()
            }
        } else {
            input.power_policy.trim().to_ascii_lowercase()
        };
        if !matches!(
            resolved_policy.as_str(),
            domain::HCI_POLICY_ELASTIC | domain::HCI_POLICY_ALWAYS_ON | domain::HCI_POLICY_MANUAL
        ) {
            return Err(anyhow!("电源策略仅支持 elastic、always_on 或 manual"));
        }

        // 毫秒级受理：直接沿用模板已记录规格 + 本地缓存容量快照预检（不做阻塞远端 SCP 探测），
        // 真实源机规格同步与实盘余量复核下沉到后台异步克隆批次启动前执行。
        let target_vcpu = tpl.default_vcpu.max(1);
        let target_mem = tpl.default_memory_mb.max(512);

        let limits = self
            .compute_cluster_clone_limits_inner(&cluster, None, false, Duration::ZERO, None)
            .await?;
        if limits.has_capacity_snapshot {
            let total_req_vcpu = target_vcpu * target_count as i32;
            let total_req_mem = target_mem * target_count as i32;
            if total_req_vcpu > limits.cluster_free_vcpu {
                return Err(anyhow!(
                    "集群当前可配 vCPU 余量不足：本次需 {} 核（{} 台 × 模板 {} 核），当前可配余量仅 {} 核",
                    total_req_vcpu,
                    target_count,
                    target_vcpu,
                    limits.cluster_free_vcpu
                ));
            }
            if total_req_mem > limits.cluster_free_memory_mb {
                return Err(anyhow!(
                    "集群当前可配内存余量不足：本次需 {} MB（{} 台 × 模板 {} MB），当前可配余量仅 {} MB",
                    total_req_mem,
                    target_count,
                    target_mem,
                    limits.cluster_free_memory_mb
                ));
            }
        }

        let resolved_project_ids = input
            .project_ids
            .unwrap_or_else(|| tpl.project_ids.clone())
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>();
        let raw_prefix = if !input.name_prefix.trim().is_empty() {
            input.name_prefix.as_str()
        } else if !tpl.name_prefix.trim().is_empty() {
            tpl.name_prefix.as_str()
        } else {
            tpl.os_type.as_str()
        };
        let resolved_prefix = sanitize_name_prefix(raw_prefix);
        let op_reason = if !input.reason.trim().is_empty() {
            input.reason.trim().to_string()
        } else {
            format!(
                "管理员按模板「{}」手动克隆扩容（沿用模板 {}C/{}MB）",
                tpl.name, target_vcpu, target_mem
            )
        };

        let created_ops = {
            let _guard = self.claim_mu.lock().await;
            let all_machines = self.repo.list_machines().await.unwrap_or_default();
            let existing_cloned = all_machines
                .iter()
                .filter(|m| {
                    m.hci_is_cloned
                        && m.hci_template_id == tpl.id
                        && m.hci_clone_purpose != HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
                })
                .count();
            let active_ops = self
                .repo
                .list_active_hci_clone_operations()
                .await
                .unwrap_or_default();
            let active_tpl_ops = active_ops
                .iter()
                .filter(|op| {
                    op.template_id == tpl.id
                        && op.action == "clone"
                        && op.trigger_source != HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
                })
                .count();
            let cloning_tpl_ops = active_ops
                .iter()
                .filter(|op| {
                    op.template_id == tpl.id
                        && op.action == "clone"
                        && is_stage1_cloning_status(&op.status)
                })
                .count();
            let max_cloned = tpl.max_cloned_vms.max(1) as usize;
            let used_quota = existing_cloned + active_tpl_ops;
            let remaining_quota = max_cloned.saturating_sub(used_quota);
            if target_count > remaining_quota {
                return Err(anyhow!(
                    "超出模板最大克隆数上限（上限 {} 台，当前已有/在途 {} 台，最多还可克隆 {} 台）",
                    max_cloned,
                    used_quota,
                    remaining_quota
                ));
            }
            let max_conc = tpl.max_concurrent_cloning.max(1) as usize;
            let concurrent_free = max_conc.saturating_sub(cloning_tpl_ops);
            if target_count > concurrent_free {
                return Err(anyhow!(
                    "超出模板最大并发克隆限制（上限 {} 台，当前克隆中 {} 台，剩余并发槽位 {}）",
                    max_conc,
                    cloning_tpl_ops,
                    concurrent_free
                ));
            }

            let cluster_ops = self
                .repo
                .list_hci_clone_operations(&cluster.id, 500)
                .await
                .unwrap_or_default();
            let mut existing_names = HashSet::new();
            for m in &all_machines {
                if m.hci_cluster_id == cluster.id {
                    if !m.name.is_empty() {
                        existing_names.insert(m.name.clone());
                    }
                    if !m.hci_vm_name.is_empty() {
                        existing_names.insert(m.hci_vm_name.clone());
                    }
                }
            }
            for op in &cluster_ops {
                if !op.target_vm_name.is_empty() {
                    existing_names.insert(op.target_vm_name.clone());
                }
            }

            let vm_names = next_clone_vm_names(&resolved_prefix, target_count, &existing_names);
            let mut created = Vec::with_capacity(vm_names.len());
            for vm_name in vm_names {
                let op = domain::HCICloneOperation {
                    id: Uuid::new_v4().to_string(),
                    cluster_id: cluster.id.clone(),
                    template_id: tpl.id.clone(),
                    action: "clone".into(),
                    status: "pending".into(),
                    trigger_source: "manual".into(),
                    trigger_task_id: String::new(),
                    source_vm_id: tpl.source_vm_id.clone(),
                    source_snapshot_id: tpl.source_snapshot_id.clone(),
                    clone_type: resolved_clone_type.clone(),
                    target_vm_name: vm_name,
                    target_vcpu,
                    target_memory_mb: target_mem,
                    target_project_ids: resolved_project_ids.clone(),
                    target_power_policy: resolved_policy.clone(),
                    new_vm_id: String::new(),
                    new_mac_addresses: Vec::new(),
                    claimed_machine_code: String::new(),
                    provider_task_id: String::new(),
                    requested_by_user_id: input.user_id.clone(),
                    reason: op_reason.clone(),
                    error_message: String::new(),
                    ..Default::default()
                };
                created.push(self.repo.create_hci_clone_operation(op).await?);
            }
            created
        };

        let op_ids: Vec<String> = created_ops.iter().map(|o| o.id.clone()).collect();
        self.spawn_clone_batches(cluster.id.clone(), op_ids);
        Ok(created_ops)
    }

    /// 为 AI 排障按指定模板克隆 1 台临时诊断测试机：
    /// - **不受模板最大克隆数上限（`max_cloned_vms`）限制**；
    /// - **严格受超融合集群资源墙限制**（CPU 使用率红线、物理保留余量与 vCPU/内存预算上限）；
    /// - **强制绑定到期自动销毁时间（`auto_destroy_at`）**，防止 AI 忘记释放造成资源泄漏；
    /// - 认领上线后自动置入维护模式，不参与普通测试任务调度。
    pub async fn request_ai_diagnostic_clone(
        self: &Arc<Self>,
        template_id: &str,
        input: AiDiagnosticCloneInput,
    ) -> Result<domain::HCICloneOperation> {
        let tpl = self.repo.get_hci_vm_template(template_id).await?;
        if !tpl.enabled {
            return Err(anyhow!("该克隆模板已停用，无法克隆排障机"));
        }
        let cluster = self.repo.get_hci_cluster(&tpl.cluster_id).await?;
        if !cluster.enabled {
            return Err(anyhow!("所属超融合集群已停用，无法克隆排障机"));
        }

        let resolved_clone_type = if tpl.clone_type.trim().is_empty() {
            domain::HCI_CLONE_TYPE_LINK.to_string()
        } else {
            tpl.clone_type.trim().to_ascii_lowercase()
        };
        let target_vcpu = tpl.default_vcpu.max(1);
        let target_mem = tpl.default_memory_mb.max(512);
        let ttl_minutes = input
            .ttl_minutes
            .unwrap_or(AI_DIAGNOSTIC_DEFAULT_TTL_MINUTES)
            .clamp(AI_DIAGNOSTIC_MIN_TTL_MINUTES, AI_DIAGNOSTIC_MAX_TTL_MINUTES);

        // 严格校验超融合集群资源墙（含 CPU 使用率红线、物理保留余量与预算上限），绕过模板 max_cloned_vms 上限
        let limits = match self
            .compute_cluster_clone_limits_inner(&cluster, None, true, Duration::from_secs(15), None)
            .await
        {
            Ok(l) => l,
            Err(_) => {
                self.compute_cluster_clone_limits_inner(&cluster, None, false, Duration::ZERO, None)
                    .await?
            }
        };
        if limits.cpu_usage_blocked {
            return Err(anyhow!(
                "触发超融合资源墙拦截：集群「{}」当前 CPU 使用率 {:.1}% 已达或超过上限 {:.1}%，禁止克隆排障机",
                cluster.name,
                limits.cpu_usage_percent.unwrap_or(0.0),
                limits.max_cpu_usage_percent.unwrap_or(0.0)
            ));
        }
        if limits.has_capacity_snapshot {
            if target_vcpu > limits.cluster_free_vcpu {
                return Err(anyhow!(
                    "触发超融合资源墙拦截：集群「{}」可配 vCPU 余量不足（本次需 {} 核，当前可配余量仅 {} 核）",
                    cluster.name,
                    target_vcpu,
                    limits.cluster_free_vcpu
                ));
            }
            if target_mem > limits.cluster_free_memory_mb {
                return Err(anyhow!(
                    "触发超融合资源墙拦截：集群「{}」可配内存余量不足（本次需 {} MB，当前可配余量仅 {} MB）",
                    cluster.name,
                    target_mem,
                    limits.cluster_free_memory_mb
                ));
            }
        }

        let resolved_project_ids = input
            .project_ids
            .unwrap_or_else(|| tpl.project_ids.clone())
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>();
        let base_prefix = if !tpl.name_prefix.trim().is_empty() {
            tpl.name_prefix.as_str()
        } else {
            tpl.os_type.as_str()
        };
        let resolved_prefix = sanitize_name_prefix(&format!("ai-diag-{base_prefix}"));
        // op.auto_destroy_at 仅用于克隆开机/认领超时前的孤儿 VM 回收兜底；
        // 认领上线并被 AI 会话占用后，机器本身的销毁倒计时将在 AI 释放占用时起算（idle_ttl_minutes）。
        let orphan_deadline = Utc::now() + ChronoDuration::minutes(ttl_minutes.max(60) as i64);
        let req_session_id = input.session_id.trim().to_string();
        let op_reason = if !input.reason.trim().is_empty() {
            input.reason.trim().to_string()
        } else {
            format!(
                "AI 排障按模板「{}」临时克隆（释放占用后闲置 {} 分钟自动销毁）",
                tpl.name, ttl_minutes
            )
        };

        let created = {
            let _guard = self.claim_mu.lock().await;
            let all_machines = self.repo.list_machines().await.unwrap_or_default();
            let cluster_ops = self
                .repo
                .list_hci_clone_operations(&cluster.id, 500)
                .await
                .unwrap_or_default();
            let mut existing_names = HashSet::new();
            for m in &all_machines {
                if m.hci_cluster_id == cluster.id {
                    if !m.name.is_empty() {
                        existing_names.insert(m.name.clone());
                    }
                    if !m.hci_vm_name.is_empty() {
                        existing_names.insert(m.hci_vm_name.clone());
                    }
                }
            }
            for op in &cluster_ops {
                if !op.target_vm_name.is_empty() {
                    existing_names.insert(op.target_vm_name.clone());
                }
            }
            let vm_name = next_clone_vm_names(&resolved_prefix, 1, &existing_names)
                .into_iter()
                .next()
                .unwrap_or_else(|| format!("{resolved_prefix}-1"));

            let op = domain::HCICloneOperation {
                id: Uuid::new_v4().to_string(),
                cluster_id: cluster.id.clone(),
                template_id: tpl.id.clone(),
                action: "clone".into(),
                status: "pending".into(),
                trigger_source: HCI_CLONE_PURPOSE_AI_DIAGNOSTIC.into(),
                trigger_task_id: input.task_id.trim().to_string(),
                source_vm_id: tpl.source_vm_id.clone(),
                source_snapshot_id: tpl.source_snapshot_id.clone(),
                clone_type: resolved_clone_type,
                target_vm_name: vm_name,
                target_vcpu,
                target_memory_mb: target_mem,
                target_project_ids: resolved_project_ids,
                target_power_policy: domain::HCI_POLICY_MANUAL.into(),
                new_vm_id: String::new(),
                new_mac_addresses: Vec::new(),
                claimed_machine_code: String::new(),
                provider_task_id: String::new(),
                requested_by_user_id: input.user_id,
                reason: op_reason,
                error_message: String::new(),
                auto_destroy_at: Some(orphan_deadline),
                idle_ttl_minutes: ttl_minutes,
                requested_by_session_id: req_session_id,
                ..Default::default()
            };
            self.repo.create_hci_clone_operation(op).await?
        };

        self.spawn_clone_batches(cluster.id.clone(), vec![created.id.clone()]);
        Ok(created)
    }

    pub fn spawn_clone_batches(self: &Arc<Self>, cluster_id: String, op_ids: Vec<String>) {
        for chunk in op_ids.chunks(MAX_PROVIDER_BATCH_CLONE_COUNT) {
            let batch_ids = chunk.to_vec();
            let Some(guard) = self.try_register_active_ops(&batch_ids) else {
                continue;
            };
            let svc = Arc::clone(self);
            let cid = cluster_id.clone();
            tokio::spawn(async move {
                let _guard = guard;
                if let Err(err) = svc.execute_clone_batch(&cid, &batch_ids).await {
                    warn!(cluster_id = %cid, error = %err, "后台动态克隆批次执行失败");
                }
            });
        }
    }

    /// 执行同源同批克隆操作：阶段 1（源机加锁关机 + 原生 count=N 批量克隆）→ 阶段 2（并发联网/归组/开机/认领）。
    pub async fn execute_clone_batch(
        self: &Arc<Self>,
        cluster_id: &str,
        op_ids: &[String],
    ) -> Result<()> {
        if op_ids.is_empty() {
            return Ok(());
        }
        let cluster = match self.repo.get_hci_cluster(cluster_id).await {
            Ok(c) => c,
            Err(_) => {
                self.fail_clone_operations(op_ids, "关联超融合集群不存在")
                    .await;
                return Err(anyhow!("关联超融合集群不存在"));
            }
        };
        let provider: Arc<dyn Provider> = match self.build_provider(&cluster) {
            Ok(p) => Arc::from(p),
            Err(err) => {
                self.fail_clone_operations(op_ids, &err.to_string()).await;
                return Err(err);
            }
        };

        let mut ops = Vec::new();
        for oid in op_ids {
            if let Ok(op) = self.repo.get_hci_clone_operation(oid).await {
                if !matches!(
                    op.status.as_str(),
                    "succeeded" | "failed" | "cancelled" | "waiting_claim"
                ) {
                    ops.push(op);
                }
            }
        }
        if ops.is_empty() {
            return Ok(());
        }

        let source_vm_id = ops[0].source_vm_id.clone();
        let template_id = ops[0].template_id.clone();
        let target_group_id = if !template_id.is_empty() {
            self.repo
                .get_hci_vm_template(&template_id)
                .await
                .ok()
                .map(|t| t.target_group_id)
                .filter(|g| !g.trim().is_empty())
        } else {
            None
        };

        let mut phase2_items: Vec<(String, String)> = Vec::new();
        let mut aborted_phase1_targets: Vec<BatchDestroyTarget> = Vec::new();

        // 若为任务触发且配置了「模板机执行」，按全局锁顺序 Level-1(task_pre_clone_lock) → Level-2(source_vm_lock) 加锁，
        // 保证同一任务即便产生多个克隆批次，模板机预执行也严格只执行一次且无死锁。
        let auto_task_id: Option<String> = ops
            .first()
            .filter(|op| op.trigger_source == "auto_demand" && !op.trigger_task_id.is_empty())
            .map(|op| op.trigger_task_id.clone());

        if let Some(ref tid) = auto_task_id {
            if self.is_task_stopped(tid).await {
                let ids: Vec<String> = ops.iter().map(|o| o.id.clone()).collect();
                self.cancel_clone_operations(&ids, "任务已停止，自动取消剩余克隆任务")
                    .await;
                return Ok(());
            }
        }

        let _task_pre_clone_guard = if let Some(ref tid) = auto_task_id {
            let needs_lock = self
                .repo
                .get_task(tid)
                .await
                .ok()
                .map(|t| {
                    !domain::is_terminal_task_status(&t.status)
                        && !t.template_pre_clone_script.trim().is_empty()
                        && !t.template_pre_clone_done
                })
                .unwrap_or(false);
            if needs_lock {
                let lock = self.task_pre_clone_lock(tid);
                Some(lock.lock_owned().await)
            } else {
                None
            }
        } else {
            None
        };

        // 阶段 1：按 (cluster_id, source_vm_id) 加锁，确保必要时先拉起模板机执行预命令并关机，再以 count=N 一次克隆
        {
            let src_lock = self.source_vm_lock(cluster_id, &source_vm_id);
            let _lock_guard = src_lock.lock().await;

            // 拿到锁后重新核验任务与操作状态，防止排队等待锁期间任务已被取消/终止
            let mut phase1_ops = Vec::new();
            let now = Utc::now();
            for stale_op in ops {
                let Ok(mut op) = self.repo.get_hci_clone_operation(&stale_op.id).await else {
                    continue;
                };
                if matches!(
                    op.status.as_str(),
                    "succeeded" | "failed" | "cancelled" | "waiting_claim"
                ) {
                    continue;
                }
                if !op.new_vm_id.is_empty()
                    && matches!(op.status.as_str(), "configuring" | "booting")
                {
                    phase2_items.push((op.id.clone(), op.new_vm_id.clone()));
                    continue;
                }
                if op.started_at.is_none() {
                    op.started_at = Some(now);
                }
                phase1_ops.push(op);
            }

            if !phase1_ops.is_empty() {
                let mut leader = phase1_ops[0].clone();
                let batch_count = phase1_ops.len();
                let phase1_ids: Vec<String> = phase1_ops.iter().map(|o| o.id.clone()).collect();
                let phase1_id_set: HashSet<String> = phase1_ids.iter().cloned().collect();

                if let Some(ref tid) = auto_task_id {
                    if self.is_task_stopped(tid).await {
                        self.cancel_clone_operations(
                            &phase1_ids,
                            "任务已停止，自动取消剩余克隆任务",
                        )
                        .await;
                        return Ok(());
                    }
                }

                // 若触发任务配置了「模板机执行」，在克隆前先拉起模板机执行完并关机（同任务仅生效一次）
                if leader.trigger_source == "auto_demand" && !leader.trigger_task_id.is_empty() {
                    if let Ok(task) = self.repo.get_task(&leader.trigger_task_id).await {
                        if domain::is_terminal_task_status(&task.status) {
                            self.cancel_clone_operations(
                                &phase1_ids,
                                "任务已停止，自动取消剩余克隆任务",
                            )
                            .await;
                            return Ok(());
                        }
                        if !task.template_pre_clone_script.trim().is_empty() {
                            if task.template_pre_clone_status == "failed" {
                                let msg = "该任务的模板机执行已失败，已中止自动克隆";
                                self.fail_clone_operations(&phase1_ids, msg).await;
                                return Err(anyhow!(msg));
                            }
                            if !task.template_pre_clone_done {
                                for op in &mut phase1_ops {
                                    op.status = "preparing_template".into();
                                    let _ = self.repo.update_hci_clone_operation(op.clone()).await;
                                }
                                let _ = self
                                    .repo
                                    .update_task_template_pre_clone(
                                        &task.id, "running", false, None, "",
                                    )
                                    .await;

                                let cancel_tok = self.task_cancel_token(&task.id);
                                match self
                                    .execute_template_pre_clone(
                                        &cluster,
                                        provider.as_ref(),
                                        &source_vm_id,
                                        &task,
                                        &leader.id,
                                        &cancel_tok,
                                    )
                                    .await
                                {
                                    Ok(PreCloneOutcome::Completed) => {}
                                    Ok(PreCloneOutcome::Cancelled) => {
                                        self.cancel_clone_operations(
                                            &phase1_ids,
                                            "任务已停止，已中止模板机执行并取消后续克隆",
                                        )
                                        .await;
                                        return Ok(());
                                    }
                                    Err(err) => {
                                        if self.is_task_stopped(&task.id).await {
                                            self.cancel_clone_operations(
                                                &phase1_ids,
                                                "任务已停止，已中止模板机执行并取消后续克隆",
                                            )
                                            .await;
                                            return Ok(());
                                        }
                                        let msg = err.to_string();
                                        self.fail_clone_operations(&phase1_ids, &msg).await;
                                        self.handle_template_pre_clone_failure(
                                            &cluster,
                                            &source_vm_id,
                                            &task,
                                            &msg,
                                        )
                                        .await;
                                        return Err(err);
                                    }
                                }
                            }
                        }
                    }
                }

                // 模板机执行并关机后、发起实际克隆前再次校验任务是否已被取消/终止
                if let Some(ref tid) = auto_task_id {
                    if self.is_task_stopped(tid).await {
                        self.cancel_clone_operations(&phase1_ids, "任务已停止，取消后续克隆操作")
                            .await;
                        return Ok(());
                    }
                }

                for op in &mut phase1_ops {
                    op.status = "cloning".into();
                    let _ = self.repo.update_hci_clone_operation(op.clone()).await;
                }
                leader.status = "cloning".into();

                // 异步后台实盘规格同步与实时容量复核（不阻塞前台点击；超限时将流水精准置 failed 并写明原因）
                let mut verified_vcpu = leader.target_vcpu.max(1);
                let mut verified_mem = leader.target_memory_mb.max(512);
                if let Ok(src_vm) = provider.get_vm(&source_vm_id).await {
                    let v = src_vm.vcpu.max(1);
                    let m = src_vm.memory_mb.max(512);
                    verified_vcpu = v;
                    verified_mem = m;
                    if !template_id.is_empty() {
                        if let Ok(mut tpl) = self.repo.get_hci_vm_template(&template_id).await {
                            if tpl.default_vcpu != v
                                || tpl.default_memory_mb != m
                                || (!src_vm.name.is_empty() && tpl.source_vm_name.is_empty())
                            {
                                if !src_vm.name.is_empty() {
                                    tpl.source_vm_name = src_vm.name.clone();
                                }
                                tpl.default_vcpu = v;
                                tpl.min_vcpu = tpl.min_vcpu.min(v).max(1);
                                tpl.max_vcpu = tpl.max_vcpu.max(v);
                                tpl.default_memory_mb = m;
                                tpl.min_memory_mb = tpl.min_memory_mb.min(m).max(512);
                                tpl.max_memory_mb = tpl.max_memory_mb.max(m);
                                let _ = self.repo.update_hci_vm_template(tpl).await;
                            }
                        }
                    }
                    if leader.target_vcpu != v || leader.target_memory_mb != m {
                        leader.target_vcpu = v;
                        leader.target_memory_mb = m;
                        for oid in &phase1_ids {
                            if let Ok(mut op) = self.repo.get_hci_clone_operation(oid).await {
                                op.target_vcpu = v;
                                op.target_memory_mb = m;
                                let _ = self.repo.update_hci_clone_operation(op).await;
                            }
                        }
                    }
                }
                if matches!(
                    leader.trigger_source.as_str(),
                    "manual" | HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
                ) {
                    match self
                        .compute_cluster_clone_limits_inner(
                            &cluster,
                            None,
                            true,
                            Duration::from_secs(15),
                            Some(&phase1_id_set),
                        )
                        .await
                    {
                        Ok(live_limits) => {
                            if live_limits.cpu_usage_blocked {
                                let msg = format!(
                                    "后台实盘复核失败：触发超融合资源墙拦截，集群当前 CPU 使用率 {:.1}% 已达上限 {:.1}%",
                                    live_limits.cpu_usage_percent.unwrap_or(0.0),
                                    live_limits.max_cpu_usage_percent.unwrap_or(0.0)
                                );
                                self.fail_clone_operations(&phase1_ids, &msg).await;
                                return Err(anyhow!(msg));
                            }
                            if live_limits.has_capacity_snapshot {
                                let total_req_vcpu = verified_vcpu * batch_count as i32;
                                let total_req_mem = verified_mem * batch_count as i32;
                                if total_req_vcpu > live_limits.cluster_free_vcpu {
                                    let msg = format!(
                                        "后台实盘复核失败：集群当前可配 vCPU 余量不足，本次需 {} 核（{} 台 × {} 核），实盘可配余量仅 {} 核",
                                        total_req_vcpu,
                                        batch_count,
                                        verified_vcpu,
                                        live_limits.cluster_free_vcpu
                                    );
                                    self.fail_clone_operations(&phase1_ids, &msg).await;
                                    return Err(anyhow!(msg));
                                }
                                if total_req_mem > live_limits.cluster_free_memory_mb {
                                    let msg = format!(
                                        "后台实盘复核失败：集群当前可配内存余量不足，本次需 {} MB（{} 台 × {} MB），实盘可配余量仅 {} MB",
                                        total_req_mem,
                                        batch_count,
                                        verified_mem,
                                        live_limits.cluster_free_memory_mb
                                    );
                                    self.fail_clone_operations(&phase1_ids, &msg).await;
                                    return Err(anyhow!(msg));
                                }
                            }
                        }
                        Err(err) => {
                            warn!(
                                cluster_id = %cluster.id,
                                error = %err,
                                "后台克隆前实盘容量复核拉取失败，沿用预检结果继续执行"
                            );
                        }
                    }
                }

                let batch_name = leader.target_vm_name.clone();
                let busy_deadline = Instant::now() + CLONE_BUSY_RETRY_TIMEOUT;
                let mut clone_attempt = 0u32;
                let mut pre_clone_vm_ids: HashSet<String> = HashSet::new();

                let phase1_res: Result<Vec<String>> = loop {
                    if let Some(ref tid) = auto_task_id {
                        if self.is_task_stopped(tid).await {
                            self.cancel_clone_operations(
                                &phase1_ids,
                                "任务已停止，自动取消剩余克隆任务",
                            )
                            .await;
                            return Ok(());
                        }
                    }
                    let req_token = if clone_attempt == 0 {
                        leader.id.clone()
                    } else {
                        format!("{}:r{clone_attempt}", leader.id)
                    };

                    let step_res: Result<Vec<String>, ProviderError> = async {
                        self.ensure_source_vm_stopped_before_clone(
                            &cluster,
                            provider.as_ref(),
                            &source_vm_id,
                            &req_token,
                        )
                        .await?;

                        if let Some(ref tid) = auto_task_id {
                            if self.is_task_stopped(tid).await {
                                return Ok(Vec::new());
                            }
                        }

                        if batch_count > 1 {
                            if let Ok(vms) = provider.list_vms().await {
                                pre_clone_vm_ids = vms.into_iter().map(|v| v.vm_id).collect();
                            }
                        }

                        let short_id = &leader.id[..leader.id.len().min(8)];
                        let desc = if batch_count == 1 {
                            format!("TestX 动态克隆 ({short_id})")
                        } else {
                            format!("TestX 批量动态克隆 x{batch_count} ({short_id})")
                        };
                        let clone_res = provider
                            .clone_vm(CloneVMRequest {
                                source_vm_id: source_vm_id.clone(),
                                name: batch_name.clone(),
                                count: batch_count as i32,
                                clone_type: leader.clone_type.clone(),
                                snapshot_id: if leader.source_snapshot_id.is_empty() {
                                    None
                                } else {
                                    Some(leader.source_snapshot_id.clone())
                                },
                                group_id: target_group_id.clone(),
                                power_on: false,
                                connect_network: true,
                                description: desc,
                                request_id: req_token.clone(),
                            })
                            .await?;

                        let mut vm_ids: Vec<String> = clone_res
                            .vm_ids
                            .into_iter()
                            .map(|u| u.trim().to_string())
                            .filter(|u| !u.is_empty())
                            .collect();
                        let provider_task_id = clone_res.provider_task_id;

                        for (idx, oid) in phase1_ids.iter().enumerate() {
                            if let Ok(mut op) = self.repo.get_hci_clone_operation(oid).await {
                                op.provider_task_id = provider_task_id.clone();
                                if let Some(vid) = vm_ids.get(idx) {
                                    op.new_vm_id = vid.clone();
                                }
                                let _ = self.repo.update_hci_clone_operation(op).await;
                            }
                        }

                        let task_status = poll_provider_task(
                            provider.as_ref(),
                            &provider_task_id,
                            CLONE_TASK_TIMEOUT,
                        )
                        .await?;

                        if vm_ids.len() < batch_count {
                            if batch_count == 1 {
                                if let Some(ref ts) = task_status {
                                    if !ts.object_id.trim().is_empty() {
                                        vm_ids.push(ts.object_id.trim().to_string());
                                    }
                                }
                            }
                            if vm_ids.len() < batch_count {
                                let all_vms = provider.list_vms().await.unwrap_or_default();
                                let mut used_ids: HashSet<String> =
                                    vm_ids.iter().cloned().collect();
                                used_ids.insert(source_vm_id.clone());
                                if batch_count == 1 {
                                    let matched: Vec<_> = all_vms
                                        .into_iter()
                                        .filter(|v| {
                                            v.name == batch_name && !used_ids.contains(&v.vm_id)
                                        })
                                        .collect();
                                    if matched.len() == 1 {
                                        vm_ids.push(matched[0].vm_id.clone());
                                    }
                                } else {
                                    let target_names: HashSet<String> = phase1_ops
                                        .iter()
                                        .map(|o| o.target_vm_name.clone())
                                        .collect();
                                    let mut newly: Vec<_> = all_vms
                                        .into_iter()
                                        .filter(|v| {
                                            !used_ids.contains(&v.vm_id)
                                                && !pre_clone_vm_ids.contains(&v.vm_id)
                                        })
                                        .collect();
                                    newly.sort_by(|a, b| {
                                        let pa = if target_names.contains(&a.name)
                                            || a.name.starts_with(&batch_name)
                                        {
                                            0
                                        } else {
                                            1
                                        };
                                        let pb = if target_names.contains(&b.name)
                                            || b.name.starts_with(&batch_name)
                                        {
                                            0
                                        } else {
                                            1
                                        };
                                        pa.cmp(&pb)
                                            .then_with(|| a.name.cmp(&b.name))
                                            .then_with(|| a.vm_id.cmp(&b.vm_id))
                                    });
                                    for cand in newly {
                                        if vm_ids.len() >= batch_count {
                                            break;
                                        }
                                        vm_ids.push(cand.vm_id);
                                    }
                                }
                            }
                        }

                        if vm_ids.is_empty() {
                            return Err(ProviderError::new(
                                ErrorKind::Permanent,
                                "克隆任务完成但未能识别新创建的虚拟机 ID",
                            ));
                        }
                        Ok(vm_ids)
                    }
                    .await;

                    match step_res {
                        Ok(ids) => {
                            break Ok(ids);
                        }
                        Err(err)
                            if (err.kind == ErrorKind::Transient
                                || is_hci_busy_retryable_error(&err))
                                && Instant::now() < busy_deadline =>
                        {
                            clone_attempt += 1;
                            for oid in &phase1_ids {
                                if let Ok(mut op) = self.repo.get_hci_clone_operation(oid).await {
                                    if op.status == "cloning" {
                                        op.provider_task_id.clear();
                                        op.new_vm_id.clear();
                                        let _ = self.repo.update_hci_clone_operation(op).await;
                                    }
                                }
                            }
                            info!(
                                batch_name = %batch_name,
                                attempt = clone_attempt,
                                error = %err,
                                "动态克隆遇到源虚拟机忙碌/锁定，稍后自动重试"
                            );
                            tokio::time::sleep(CLONE_BUSY_RETRY_INTERVAL).await;
                            continue;
                        }
                        Err(err) => break Err(anyhow!("{err}")),
                    }
                };

                match phase1_res {
                    Ok(vm_ids) => {
                        let task_stopped_now = match auto_task_id.as_deref() {
                            Some(tid) => self.is_task_stopped(tid).await,
                            None => false,
                        };
                        if task_stopped_now {
                            let now_cancel = Utc::now();
                            for (idx, oid) in phase1_ids.iter().enumerate() {
                                let vid_opt = vm_ids.get(idx).cloned();
                                if let Ok(mut op) = self.repo.get_hci_clone_operation(oid).await {
                                    if let Some(ref vid) = vid_opt {
                                        op.new_vm_id = vid.clone();
                                    }
                                    op.status = "cancelled".into();
                                    op.completed_at = Some(now_cancel);
                                    op.error_message =
                                        "任务在克隆阶段已停止，自动取消并彻底删除刚克隆出的虚拟机"
                                            .into();
                                    let _ = self.repo.update_hci_clone_operation(op.clone()).await;
                                    if let Some(vid) = vid_opt {
                                        aborted_phase1_targets.push(BatchDestroyTarget {
                                            cluster_id: cluster.id.clone(),
                                            vm_id: vid,
                                            vm_name: op.target_vm_name,
                                            template_id: op.template_id,
                                            machine_code: String::new(),
                                            mac_addresses: op.new_mac_addresses,
                                            vcpu: op.target_vcpu,
                                            memory_mb: op.target_memory_mb,
                                            trigger_task_id: op.trigger_task_id,
                                        });
                                    }
                                }
                            }
                            // 兼容 vm_ids 数量大于 phase1_ids 的罕见边界，同样纳入清理避免孤儿 VM
                            for extra_vid in vm_ids.iter().skip(phase1_ids.len()) {
                                aborted_phase1_targets.push(BatchDestroyTarget {
                                    cluster_id: cluster.id.clone(),
                                    vm_id: extra_vid.clone(),
                                    vm_name: leader.target_vm_name.clone(),
                                    template_id: leader.template_id.clone(),
                                    machine_code: String::new(),
                                    mac_addresses: Vec::new(),
                                    vcpu: leader.target_vcpu,
                                    memory_mb: leader.target_memory_mb,
                                    trigger_task_id: leader.trigger_task_id.clone(),
                                });
                            }
                        } else {
                            let mut unmatched = Vec::new();
                            for (idx, oid) in phase1_ids.iter().enumerate() {
                                if let Some(vid) = vm_ids.get(idx) {
                                    if let Ok(mut op) = self.repo.get_hci_clone_operation(oid).await
                                    {
                                        op.status = "configuring".into();
                                        op.new_vm_id = vid.clone();
                                        let _ = self.repo.update_hci_clone_operation(op).await;
                                    }
                                    phase2_items.push((oid.clone(), vid.clone()));
                                } else {
                                    unmatched.push(oid.clone());
                                }
                            }
                            if !unmatched.is_empty() {
                                self.fail_clone_operations(
                                    &unmatched,
                                    &format!(
                                        "批量克隆返回虚拟机数量不足（期望 {} 台，实际识别 {} 台）",
                                        batch_count,
                                        vm_ids.len()
                                    ),
                                )
                                .await;
                            }
                        }
                    }
                    Err(err) => {
                        if let Some(ref tid) = auto_task_id {
                            if self.is_task_stopped(tid).await {
                                self.cancel_clone_operations(
                                    &phase1_ids,
                                    "任务已停止，自动取消克隆任务",
                                )
                                .await;
                                return Ok(());
                            }
                        }
                        self.fail_clone_operations(&phase1_ids, &err.to_string())
                            .await;
                        return Err(err);
                    }
                }
            }
        } // 释放源模板机锁，后续批次可立刻开始阶段 1 克隆
        drop(_task_pre_clone_guard);

        // 阶段 1 存储克隆已完成且所有操作已退出 cloning 状态：立即唤醒编排器，无缝接棒下一批满额并发克隆
        if !phase2_items.is_empty() && aborted_phase1_targets.is_empty() {
            self.notify_hci();
        }

        // 若任务在阶段 1 克隆途中被取消/终止，释放模板机锁后立即批量彻底删除刚产出的克隆机（跳过阶段 2 开机）
        if !aborted_phase1_targets.is_empty() {
            let _ = self
                .destroy_targets_batch(
                    aborted_phase1_targets,
                    true,
                    "任务在克隆阶段已停止，自动彻底删除刚创建的克隆虚拟机",
                    "",
                    "task_abort",
                )
                .await;
            return Ok(());
        }

        // 阶段 2：全批克隆机并发联网校验、归组、采集 MAC、开机并等待 MAC 自动认领
        if !phase2_items.is_empty() {
            let futs = phase2_items.into_iter().map(|(oid, vid)| {
                let prov = Arc::clone(&provider);
                let gid = target_group_id.clone();
                let svc = Arc::clone(self);
                async move {
                    let r = svc
                        .finalize_single_cloned_vm(prov.as_ref(), &oid, &vid, gid.as_deref())
                        .await;
                    (oid, r)
                }
            });
            let results = join_all(futs).await;
            let mut aborted_phase2_targets = Vec::new();
            for (oid, res) in results {
                match res {
                    Ok(FinalizeOutcome::Ready) => {}
                    Ok(FinalizeOutcome::Cancelled(target)) => {
                        aborted_phase2_targets.push(target);
                    }
                    Err(err) => {
                        self.fail_clone_operations(&[oid], &err.to_string()).await;
                    }
                }
            }
            if !aborted_phase2_targets.is_empty() {
                let _ = self
                    .destroy_targets_batch(
                        aborted_phase2_targets,
                        true,
                        "任务在配置/开机阶段已停止，自动彻底删除克隆虚拟机",
                        "",
                        "task_abort",
                    )
                    .await;
            }
        }
        Ok(())
    }

    pub(super) async fn ensure_source_vm_stopped_before_clone(
        &self,
        cluster: &domain::HCICluster,
        provider: &dyn Provider,
        source_vm_id: &str,
        request_id: &str,
    ) -> Result<(), ProviderError> {
        let src_vm = provider.get_vm(source_vm_id).await?;
        let state = normalize_power_state(&src_vm.power_state);
        let machines = self.repo.list_machines().await.unwrap_or_default();
        let bound_machine = machines
            .into_iter()
            .find(|m| m.hci_cluster_id == cluster.id && m.hci_vm_id == source_vm_id);

        if state == domain::HCI_POWER_STOPPED {
            if let Some(m) = bound_machine {
                self.mark_bound_source_vm_stopped(m).await;
            }
            return Ok(());
        }

        if let Some(ref m) = bound_machine {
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
                return Err(ProviderError::new(
                    ErrorKind::Transient,
                    format!(
                        "源模板虚拟机「{}」当前正有活跃任务运行，暂缓关机克隆并将自动重试",
                        if src_vm.name.is_empty() {
                            source_vm_id
                        } else {
                            src_vm.name.as_str()
                        }
                    ),
                ));
            }
            let _ = self
                .repo
                .update_machine_hci_state(
                    &m.machine_code,
                    MachineHciStatePatch {
                        hci_power_state: Some(domain::HCI_POWER_STOPPING.into()),
                        hci_power_updated_at: Some(Some(Utc::now())),
                        ..Default::default()
                    },
                )
                .await;
        }

        info!(
            source_vm_id = %source_vm_id,
            state = %state,
            "源模板虚拟机当前非关机态，克隆前先执行优雅关机"
        );

        let graceful_timeout = Duration::from_secs(
            (cluster.graceful_shutdown_timeout_seconds.max(15) as u64)
                .min(SOURCE_VM_GRACEFUL_SHUTDOWN_TIMEOUT.as_secs()),
        );

        if state != domain::HCI_POWER_STOPPING {
            let stop_res = provider
                .shutdown(
                    source_vm_id,
                    &format!("{request_id}:src-stop"),
                    "动态克隆前先将源模板机优雅关机",
                )
                .await?;
            if !stop_res.provider_task_id.is_empty() {
                if let Err(err) =
                    poll_provider_task(provider, &stop_res.provider_task_id, graceful_timeout).await
                {
                    warn!(
                        source_vm_id = %source_vm_id,
                        task_id = %stop_res.provider_task_id,
                        error = %err,
                        "等待源模板机优雅关机异步任务未完成，继续核验电源态并按需升级强制断电"
                    );
                }
            }
            if stop_res.already_in_state
                || normalize_power_state(&stop_res.power_state) == domain::HCI_POWER_STOPPED
            {
                if let Ok(cur) = provider.get_vm(source_vm_id).await {
                    if normalize_power_state(&cur.power_state) == domain::HCI_POWER_STOPPED {
                        if let Some(m) = bound_machine {
                            self.mark_bound_source_vm_stopped(m).await;
                        }
                        return Ok(());
                    }
                }
            }
        }

        let mut stopped = wait_vm_stopped(provider, source_vm_id, graceful_timeout).await?;

        if !stopped {
            warn!(
                source_vm_id = %source_vm_id,
                "源模板虚拟机优雅关机超时，升级为强制断电后再克隆"
            );
            let force_res = provider
                .power_off(
                    source_vm_id,
                    &format!("{request_id}:src-force-off"),
                    "动态克隆前源模板机优雅关机超时，强制断电",
                )
                .await?;
            if !force_res.provider_task_id.is_empty() {
                let _ = poll_provider_task(
                    provider,
                    &force_res.provider_task_id,
                    SOURCE_VM_FORCE_POWER_OFF_TIMEOUT,
                )
                .await;
            }
            stopped =
                wait_vm_stopped(provider, source_vm_id, SOURCE_VM_FORCE_POWER_OFF_TIMEOUT).await?;
        }

        if !stopped {
            return Err(ProviderError::new(
                ErrorKind::Transient,
                format!("源模板虚拟机「{source_vm_id}」关机超时，暂缓克隆并将稍后自动重试"),
            ));
        }

        if let Some(m) = bound_machine {
            self.mark_bound_source_vm_stopped(m).await;
        }
        Ok(())
    }

    async fn mark_bound_source_vm_stopped(&self, m: domain::Machine) {
        let now = Utc::now();
        let _ = self
            .repo
            .update_machine_hci_state(
                &m.machine_code,
                MachineHciStatePatch {
                    hci_power_state: Some(domain::HCI_POWER_STOPPED.into()),
                    hci_idle_since: Some(None),
                    hci_stopped_since: Some(m.hci_stopped_since.or(Some(now))),
                    hci_power_updated_at: Some(Some(now)),
                    force_offline: true,
                    ..Default::default()
                },
            )
            .await;
    }

    pub(super) async fn finalize_single_cloned_vm(
        self: &Arc<Self>,
        provider: &dyn Provider,
        op_id: &str,
        new_vm_id: &str,
        target_group_id: Option<&str>,
    ) -> Result<FinalizeOutcome> {
        let initial_op = self.repo.get_hci_clone_operation(op_id).await.ok();
        let auto_task_id = initial_op
            .as_ref()
            .filter(|op| op.trigger_source == "auto_demand" && !op.trigger_task_id.is_empty())
            .map(|op| op.trigger_task_id.clone());

        let make_cancel_target = |op_opt: Option<domain::HCICloneOperation>, macs: Vec<String>| {
            let op = op_opt.unwrap_or_default();
            BatchDestroyTarget {
                cluster_id: op.cluster_id,
                vm_id: new_vm_id.to_string(),
                vm_name: op.target_vm_name,
                template_id: op.template_id,
                machine_code: String::new(),
                mac_addresses: if macs.is_empty() {
                    op.new_mac_addresses
                } else {
                    macs
                },
                vcpu: op.target_vcpu,
                memory_mb: op.target_memory_mb,
                trigger_task_id: op.trigger_task_id,
            }
        };

        if let Some(ref tid) = auto_task_id {
            if self.is_task_stopped(tid).await {
                self.cancel_clone_operations(
                    &[op_id.to_string()],
                    "任务已停止，跳过配置开机并彻底删除克隆虚拟机",
                )
                .await;
                let latest = self.repo.get_hci_clone_operation(op_id).await.ok();
                return Ok(FinalizeOutcome::Cancelled(make_cancel_target(
                    latest.or(initial_op),
                    Vec::new(),
                )));
            }
        }

        let vm_before = provider
            .get_vm(new_vm_id)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        let (_, initial_macs) = domain::normalize_mac_list("", &vm_before.mac_addresses);

        if let Ok(mut op) = self.repo.get_hci_clone_operation(op_id).await {
            if vm_before.vcpu > 0 {
                op.target_vcpu = vm_before.vcpu;
            }
            if vm_before.memory_mb > 0 {
                op.target_memory_mb = vm_before.memory_mb;
            }
            if !initial_macs.is_empty() {
                op.new_mac_addresses = initial_macs.clone();
            }
            let _ = self.repo.update_hci_clone_operation(op).await;
        }

        // 确保网卡连接 (connect=1, DHCP) 与归组，不改 CPU/内存
        if let Ok(resize_res) = provider
            .resize_vm(
                new_vm_id,
                ResizeVMRequest {
                    vcpu: None,
                    memory_mb: None,
                    sockets: None,
                    name: None,
                    group_id: target_group_id.map(str::to_string),
                    ensure_network_connected: true,
                    request_id: format!("{op_id}:network"),
                },
            )
            .await
        {
            if !resize_res.provider_task_id.is_empty() {
                let _ = poll_provider_task(
                    provider,
                    &resize_res.provider_task_id,
                    Duration::from_secs(180),
                )
                .await;
            }
        }

        if let Some(ref tid) = auto_task_id {
            if self.is_task_stopped(tid).await {
                self.cancel_clone_operations(
                    &[op_id.to_string()],
                    "任务已停止，跳过开机并彻底删除克隆虚拟机",
                )
                .await;
                let latest = self.repo.get_hci_clone_operation(op_id).await.ok();
                return Ok(FinalizeOutcome::Cancelled(make_cancel_target(
                    latest.or(initial_op),
                    initial_macs,
                )));
            }
        }

        let _ = provider
            .ensure_vm_group(new_vm_id, target_group_id, &format!("{op_id}:group"))
            .await;

        let vm_after = provider
            .get_vm(new_vm_id)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        let (_, after_macs) = domain::normalize_mac_list("", &vm_after.mac_addresses);
        let final_macs = if !after_macs.is_empty() {
            after_macs
        } else {
            initial_macs
        };

        if let Ok(mut op) = self.repo.get_hci_clone_operation(op_id).await {
            if op.status == "cancelled" {
                return Ok(FinalizeOutcome::Cancelled(make_cancel_target(
                    Some(op),
                    final_macs,
                )));
            }
            op.status = "booting".into();
            op.new_vm_id = new_vm_id.to_string();
            if vm_after.vcpu > 0 {
                op.target_vcpu = vm_after.vcpu;
            }
            if vm_after.memory_mb > 0 {
                op.target_memory_mb = vm_after.memory_mb;
            }
            op.new_mac_addresses = final_macs.clone();
            let _ = self.repo.update_hci_clone_operation(op).await;
        }

        if let Some(ref tid) = auto_task_id {
            if self.is_task_stopped(tid).await {
                self.cancel_clone_operations(
                    &[op_id.to_string()],
                    "任务已停止，取消开机并彻底删除克隆虚拟机",
                )
                .await;
                let latest = self.repo.get_hci_clone_operation(op_id).await.ok();
                return Ok(FinalizeOutcome::Cancelled(make_cancel_target(
                    latest.or(initial_op),
                    final_macs,
                )));
            }
        }

        let power_res = provider
            .power_on(new_vm_id, &format!("{op_id}:start"))
            .await
            .map_err(|e| anyhow!("{e}"))?;

        if let Some(ref tid) = auto_task_id {
            if self.is_task_stopped(tid).await {
                self.cancel_clone_operations(
                    &[op_id.to_string()],
                    "任务已停止，自动断电并彻底删除刚开机的克隆虚拟机",
                )
                .await;
                let latest = self.repo.get_hci_clone_operation(op_id).await.ok();
                return Ok(FinalizeOutcome::Cancelled(make_cancel_target(
                    latest.or(initial_op),
                    final_macs,
                )));
            }
        }

        if let Ok(mut op) = self.repo.get_hci_clone_operation(op_id).await {
            if !matches!(op.status.as_str(), "succeeded" | "failed" | "cancelled") {
                if !power_res.provider_task_id.is_empty() {
                    op.provider_task_id = power_res.provider_task_id;
                }
                op.status = "waiting_claim".into();
                op.new_mac_addresses = final_macs.clone();
                let _ = self.repo.update_hci_clone_operation(op).await;
            } else if op.status == "cancelled" {
                return Ok(FinalizeOutcome::Cancelled(make_cancel_target(
                    Some(op),
                    final_macs,
                )));
            }
        }

        // 若开机期间 Agent 已率先注册但当时 MAC 尚未落库，兜底尝试认领一次
        if !final_macs.is_empty() {
            let machines = self.repo.list_machines().await.unwrap_or_default();
            for cand in machines {
                if !cand.is_hci_managed()
                    && self
                        .claim_cloned_machine(&cand.machine_code)
                        .await
                        .unwrap_or(false)
                {
                    break;
                }
            }
        }
        Ok(FinalizeOutcome::Ready)
    }

    pub(super) async fn fail_clone_operations(&self, op_ids: &[String], error: &str) {
        let now = Utc::now();
        let err_msg: String = error.chars().take(4000).collect();
        let mut changed = false;
        for oid in op_ids {
            if let Ok(mut op) = self.repo.get_hci_clone_operation(oid).await {
                if !matches!(
                    op.status.as_str(),
                    "succeeded" | "failed" | "cancelled" | "waiting_claim"
                ) {
                    op.status = "failed".into();
                    op.completed_at = Some(now);
                    op.error_message = err_msg.clone();
                    let _ = self.repo.update_hci_clone_operation(op).await;
                    changed = true;
                }
            }
        }
        if changed {
            self.notify_hci();
        }
    }
}
