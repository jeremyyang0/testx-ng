use anyhow::{anyhow, Result};
use chrono::Utc;
use std::time::Duration;
use uuid::Uuid;

use crate::domain;
use crate::hci::ResizeVMRequest;
use crate::store::MachineHciStatePatch;

use super::helpers::*;
use super::CloneService;

impl CloneService {
    /// 关机状态下调整已绑定超融合虚拟机的 CPU 核数与内存大小。
    pub async fn request_machine_resize(
        &self,
        machine_code: &str,
        vcpu: i32,
        memory_mb: i32,
        reason: &str,
        user_id: &str,
    ) -> Result<(domain::Machine, domain::HCICloneOperation)> {
        let target_vcpu = vcpu.max(1);
        let target_mem = memory_mb.max(512);

        let machine = self.repo.get_machine(machine_code).await?;
        if !machine.is_hci_managed() {
            return Err(anyhow!("该机器尚未绑定超融合虚拟机，无法调整核数与内存"));
        }
        if machine.hci_power_state != domain::HCI_POWER_STOPPED {
            return Err(anyhow!("请先将虚拟机安全关机后再调整核数与内存"));
        }
        let active_allocs = self
            .repo
            .list_active_allocations()
            .await
            .unwrap_or_default();
        if active_allocs
            .iter()
            .any(|a| a.machine_code == machine.machine_code)
            || !machine.current_task_id.is_empty()
            || !machine.current_execution_id.is_empty()
        {
            return Err(anyhow!("该机器当前有活跃任务或租约，禁止调整规格"));
        }
        let active_power = self
            .repo
            .list_active_hci_power_operations()
            .await
            .unwrap_or_default();
        if active_power
            .iter()
            .any(|p| p.machine_code == machine.machine_code)
        {
            return Err(anyhow!("该机器当前有进行中的电源操作，请稍候再调整规格"));
        }

        let cluster = self.repo.get_hci_cluster(&machine.hci_cluster_id).await?;
        if !cluster.enabled {
            return Err(anyhow!("关联的超融合集群已停用"));
        }
        let limits = self
            .compute_cluster_clone_limits(&cluster, None, true)
            .await?;
        if target_vcpu > limits.single_vm_max_vcpu {
            return Err(anyhow!(
                "目标 vCPU ({} 核) 超过超融合单宿主机可配核数上限 ({} 核)",
                target_vcpu,
                limits.single_vm_max_vcpu
            ));
        }
        if target_mem > limits.single_vm_max_memory_mb {
            return Err(anyhow!(
                "目标内存 ({} MB) 超过超融合单宿主机可配内存上限 ({} MB)",
                target_mem,
                limits.single_vm_max_memory_mb
            ));
        }
        if limits.total_vcpu > 0 && target_vcpu > limits.total_vcpu {
            return Err(anyhow!(
                "目标 vCPU ({} 核) 超过集群总可分配核数 ({} 核)",
                target_vcpu,
                limits.total_vcpu
            ));
        }

        if !machine.hci_template_id.is_empty() {
            if let Ok(tpl) = self
                .repo
                .get_hci_vm_template(&machine.hci_template_id)
                .await
            {
                if target_vcpu < tpl.min_vcpu || target_vcpu > tpl.max_vcpu {
                    return Err(anyhow!(
                        "目标 vCPU ({}) 超出所属模板允许范围 [{}, {}]",
                        target_vcpu,
                        tpl.min_vcpu,
                        tpl.max_vcpu
                    ));
                }
                if target_mem < tpl.min_memory_mb || target_mem > tpl.max_memory_mb {
                    return Err(anyhow!(
                        "目标内存 ({}MB) 超出所属模板允许范围 [{}MB, {}MB]",
                        target_mem,
                        tpl.min_memory_mb,
                        tpl.max_memory_mb
                    ));
                }
            }
        }

        let provider = self.build_provider(&cluster)?;
        let now = Utc::now();
        let op_id = Uuid::new_v4().to_string();
        let mut op = self
            .repo
            .create_hci_clone_operation(domain::HCICloneOperation {
                id: op_id.clone(),
                cluster_id: cluster.id.clone(),
                template_id: machine.hci_template_id.clone(),
                action: "resize".into(),
                status: "configuring".into(),
                trigger_source: "manual".into(),
                source_vm_id: machine.hci_vm_id.clone(),
                target_vm_name: if !machine.hci_vm_name.is_empty() {
                    machine.hci_vm_name.clone()
                } else {
                    machine.display_name().to_string()
                },
                target_vcpu,
                target_memory_mb: target_mem,
                new_vm_id: machine.hci_vm_id.clone(),
                claimed_machine_code: machine.machine_code.clone(),
                requested_by_user_id: user_id.to_string(),
                reason: if !reason.trim().is_empty() {
                    reason.trim().to_string()
                } else {
                    format!("关机态调整规格为 {target_vcpu}C / {target_mem}MB")
                },
                started_at: Some(now),
                ..Default::default()
            })
            .await?;

        let resize_res = provider
            .resize_vm(
                &machine.hci_vm_id,
                ResizeVMRequest {
                    vcpu: Some(target_vcpu),
                    memory_mb: Some(target_mem),
                    sockets: None,
                    name: None,
                    group_id: None,
                    ensure_network_connected: false,
                    request_id: op_id.clone(),
                },
            )
            .await;

        let res = match resize_res {
            Ok(r) => {
                if !r.provider_task_id.is_empty() {
                    if let Err(err) = poll_provider_task(
                        provider.as_ref(),
                        &r.provider_task_id,
                        Duration::from_secs(180),
                    )
                    .await
                    {
                        op.status = "failed".into();
                        op.completed_at = Some(Utc::now());
                        op.error_message = err.to_string();
                        let _ = self.repo.update_hci_clone_operation(op).await;
                        return Err(anyhow!("{err}"));
                    }
                }
                r
            }
            Err(err) => {
                op.status = "failed".into();
                op.completed_at = Some(Utc::now());
                op.error_message = err.to_string();
                let _ = self.repo.update_hci_clone_operation(op).await;
                return Err(anyhow!("{err}"));
            }
        };

        let done_at = Utc::now();
        let updated_machine = self
            .repo
            .update_machine_hci_state(
                &machine.machine_code,
                MachineHciStatePatch {
                    hci_vcpu: Some(target_vcpu),
                    hci_memory_mb: Some(target_mem),
                    hci_power_updated_at: Some(Some(done_at)),
                    hci_last_error: Some(String::new()),
                    ..Default::default()
                },
            )
            .await?;

        op.status = "succeeded".into();
        op.completed_at = Some(done_at);
        op.provider_task_id = res.provider_task_id;
        op.error_message.clear();
        self.repo.update_hci_clone_operation(op.clone()).await?;
        Ok((updated_machine, op))
    }
}
