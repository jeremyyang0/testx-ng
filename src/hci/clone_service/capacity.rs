use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use crate::domain;

use super::types::*;
use super::CloneService;

impl CloneService {
    /// 计算集群的动态克隆与改配核数/内存上限（单宿主机硬件上限 + 集群当前可配余量）。
    pub async fn compute_cluster_clone_limits(
        &self,
        cluster: &domain::HCICluster,
        live_capacity: Option<&domain::HCICapacitySnapshot>,
        sync_remote: bool,
    ) -> Result<CloneLimits> {
        self.compute_cluster_clone_limits_inner(
            cluster,
            live_capacity,
            sync_remote,
            Duration::ZERO,
            None,
        )
        .await
    }

    pub(super) async fn compute_cluster_clone_limits_inner(
        &self,
        cluster: &domain::HCICluster,
        live_capacity: Option<&domain::HCICapacitySnapshot>,
        sync_remote: bool,
        remote_cache_ttl: Duration,
        exclude_op_ids: Option<&HashSet<String>>,
    ) -> Result<CloneLimits> {
        let cap = if let Some(c) = live_capacity {
            Some(c.clone())
        } else if sync_remote {
            Some(
                self.fetch_capacity_with_cache(cluster, remote_cache_ttl)
                    .await?,
            )
        } else if let Some((_, cached)) = self
            .capacity_cache
            .read()
            .unwrap()
            .get(&cluster.id)
            .cloned()
        {
            Some(cached)
        } else {
            cluster.last_capacity_snapshot.clone()
        };

        let total_vcpu = cap.as_ref().map(|c| c.total_vcpu).unwrap_or(0);
        let allocated_vcpu = cap.as_ref().map(|c| c.allocated_vcpu).unwrap_or(0);
        let avail_vcpu = cap.as_ref().map(|c| c.available_vcpu).unwrap_or(0);
        let total_mem = cap.as_ref().map(|c| c.total_memory_mb).unwrap_or(0);
        let allocated_mem = cap.as_ref().map(|c| c.allocated_memory_mb).unwrap_or(0);
        let allocatable_mem = cap
            .as_ref()
            .map(|c| {
                if c.allocatable_memory_mb > 0 {
                    c.allocatable_memory_mb
                } else {
                    c.total_memory_mb
                }
            })
            .unwrap_or(0);
        let avail_mem = cap.as_ref().map(|c| c.available_memory_mb).unwrap_or(0);

        let raw_host_vcpu = cap.as_ref().map(|c| c.max_host_vcpu).unwrap_or(0);
        let raw_host_mem = cap.as_ref().map(|c| c.max_host_memory_mb).unwrap_or(0);
        let single_vm_max_vcpu = if raw_host_vcpu > 0 {
            raw_host_vcpu
        } else if total_vcpu > 0 {
            total_vcpu
        } else {
            64
        };
        let single_vm_max_memory_mb = if raw_host_mem > 0 {
            raw_host_mem
        } else if total_mem > 0 {
            total_mem
        } else {
            262_144
        };

        let machines = self.repo.list_machines().await.unwrap_or_default();
        let mut managed_used_vcpu = 0i32;
        let mut managed_used_mem = 0i32;
        for m in &machines {
            if m.hci_cluster_id == cluster.id
                && matches!(
                    m.hci_power_state.as_str(),
                    domain::HCI_POWER_RUNNING | domain::HCI_POWER_STARTING
                )
            {
                managed_used_vcpu += if m.hci_vcpu > 0 { m.hci_vcpu } else { 4 };
                managed_used_mem += if m.hci_memory_mb > 0 {
                    m.hci_memory_mb
                } else {
                    8192
                };
            }
        }

        let active_ops: Vec<domain::HCICloneOperation> = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|op| {
                op.cluster_id == cluster.id
                    && op.action == "clone"
                    && !exclude_op_ids.is_some_and(|ex| ex.contains(&op.id))
            })
            .collect();
        let in_flight_clone_vcpu: i32 = active_ops
            .iter()
            .map(|op| {
                if op.target_vcpu > 0 {
                    op.target_vcpu
                } else {
                    4
                }
            })
            .sum();
        let in_flight_clone_mem: i32 = active_ops
            .iter()
            .map(|op| {
                if op.target_memory_mb > 0 {
                    op.target_memory_mb
                } else {
                    8192
                }
            })
            .sum();
        // 已完成开机进入 waiting_claim 的克隆机已体现在超融合实盘 avail_vcpu/avail_mem 中，不再二次扣减物理余量
        let unbooted_in_flight_vcpu: i32 = active_ops
            .iter()
            .filter(|op| op.status != "waiting_claim")
            .map(|op| {
                if op.target_vcpu > 0 {
                    op.target_vcpu
                } else {
                    4
                }
            })
            .sum();
        let unbooted_in_flight_mem: i32 = active_ops
            .iter()
            .filter(|op| op.status != "waiting_claim")
            .map(|op| {
                if op.target_memory_mb > 0 {
                    op.target_memory_mb
                } else {
                    8192
                }
            })
            .sum();

        let mut cluster_free_vcpu =
            (avail_vcpu - cluster.min_free_vcpu_reserve.max(0) - unbooted_in_flight_vcpu).max(0);
        let mut cluster_free_mem =
            (avail_mem - cluster.min_free_memory_mb_reserve.max(0) - unbooted_in_flight_mem).max(0);

        if let Some(budget) = cluster.max_vcpu_budget {
            if budget > 0 {
                let budget_free = (budget - managed_used_vcpu - in_flight_clone_vcpu).max(0);
                cluster_free_vcpu = cluster_free_vcpu.min(budget_free);
            }
        }
        if let Some(budget) = cluster.max_memory_mb_budget {
            if budget > 0 {
                let budget_free = (budget - managed_used_mem - in_flight_clone_mem).max(0);
                cluster_free_mem = cluster_free_mem.min(budget_free);
            }
        }

        let effective_max_vcpu = if total_vcpu > 0 {
            single_vm_max_vcpu.min(cluster_free_vcpu)
        } else {
            single_vm_max_vcpu
        };
        let effective_max_mem = if total_mem > 0 {
            single_vm_max_memory_mb.min(cluster_free_mem)
        } else {
            single_vm_max_memory_mb
        };

        let cpu_usage_pct = cap.as_ref().and_then(|c| c.cpu_usage_percent);
        let mem_usage_pct = cap.as_ref().and_then(|c| c.memory_usage_percent);
        let max_cpu_pct = if cluster.max_cpu_usage_percent > 0.0 {
            Some(cluster.max_cpu_usage_percent)
        } else {
            None
        };
        let cpu_usage_blocked = match (cpu_usage_pct, max_cpu_pct) {
            (Some(pct), Some(limit)) => pct >= limit,
            _ => false,
        };

        Ok(CloneLimits {
            cluster_id: cluster.id.clone(),
            total_vcpu,
            allocated_vcpu,
            available_vcpu: avail_vcpu,
            total_memory_mb: total_mem,
            allocated_memory_mb: allocated_mem,
            allocatable_memory_mb: allocatable_mem,
            available_memory_mb: avail_mem,
            cpu_usage_percent: cpu_usage_pct,
            memory_usage_percent: mem_usage_pct,
            max_cpu_usage_percent: max_cpu_pct,
            cpu_usage_blocked,
            realtime_available_vcpu: cap.as_ref().and_then(|c| c.realtime_available_vcpu),
            vcpu_capacity_source: cap
                .as_ref()
                .map(|c| c.vcpu_capacity_source.clone())
                .unwrap_or_default(),
            physical_cpu_cores: cap.as_ref().map(|c| c.physical_cpu_cores).unwrap_or(0),
            logical_cpu_cores: cap.as_ref().map(|c| c.logical_cpu_cores).unwrap_or(0),
            single_vm_max_vcpu: single_vm_max_vcpu.max(1),
            single_vm_max_memory_mb: single_vm_max_memory_mb.max(512),
            cluster_free_vcpu: cluster_free_vcpu.max(0),
            cluster_free_memory_mb: cluster_free_mem.max(0),
            effective_max_vcpu: effective_max_vcpu.max(0),
            effective_max_memory_mb: effective_max_mem.max(0),
            in_flight_clone_count: active_ops.len(),
            in_flight_clone_vcpu,
            in_flight_clone_memory_mb: in_flight_clone_mem,
            has_capacity_snapshot: total_vcpu > 0 || total_mem > 0,
        })
    }

    /// 查询集群下的动态克隆模板清单并附带实时克隆计数与剩余配额统计。
    pub async fn list_cluster_templates_with_stats(
        &self,
        cluster_id: &str,
    ) -> Result<Vec<TemplateWithStats>> {
        let templates = self.repo.list_hci_vm_templates(cluster_id).await?;
        if templates.is_empty() {
            return Ok(Vec::new());
        }
        let machines = self.repo.list_machines().await.unwrap_or_default();
        let active_ops = self
            .repo
            .list_active_hci_clone_operations()
            .await
            .unwrap_or_default();
        let projects = self.repo.list_projects().await.unwrap_or_default();
        let proj_names: HashMap<String, String> =
            projects.into_iter().map(|p| (p.id, p.name)).collect();

        let mut out = Vec::with_capacity(templates.len());
        for tpl in templates {
            let tpl_machines: Vec<&domain::Machine> = machines
                .iter()
                .filter(|m| {
                    m.hci_is_cloned
                        && m.hci_template_id == tpl.id
                        && m.hci_clone_purpose != HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
                })
                .collect();
            let tpl_active_ops = active_ops
                .iter()
                .filter(|op| {
                    op.template_id == tpl.id
                        && op.action == "clone"
                        && op.trigger_source != HCI_CLONE_PURPOSE_AI_DIAGNOSTIC
                })
                .count();
            let cloned_running = tpl_machines
                .iter()
                .filter(|m| {
                    matches!(
                        m.hci_power_state.as_str(),
                        domain::HCI_POWER_RUNNING | domain::HCI_POWER_STARTING
                    )
                })
                .count();
            let cloned_stopped = tpl_machines
                .iter()
                .filter(|m| m.hci_power_state == domain::HCI_POWER_STOPPED)
                .count();
            let cloned_total = tpl_machines.len();
            let used_total = cloned_total + tpl_active_ops;
            let max_vms = tpl.max_cloned_vms.max(1) as usize;
            let remaining_quota = max_vms.saturating_sub(used_total);
            let p_names: Vec<String> = tpl
                .project_ids
                .iter()
                .filter_map(|pid| proj_names.get(pid).cloned())
                .collect();

            out.push(TemplateWithStats {
                template: tpl,
                project_names: p_names,
                cloned_total,
                cloned_running,
                cloned_stopped,
                active_cloning: tpl_active_ops,
                remaining_quota,
            });
        }
        Ok(out)
    }
}
