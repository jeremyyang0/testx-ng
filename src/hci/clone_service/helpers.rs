use anyhow::Result;
use std::collections::HashSet;
use std::time::{Duration, Instant};
use uuid::Uuid;

use crate::domain;
use crate::hci::{
    is_hci_busy_retryable_error, is_hci_busy_retryable_message, normalize_power_state, ErrorKind,
    Provider, ProviderError, ProviderTaskStatus,
};

use super::types::{CLONE_TASK_POLL_INTERVAL, SOURCE_VM_SHUTDOWN_POLL_INTERVAL};

pub(super) fn format_agent_base_url(host: &str, port: i32) -> String {
    let h = host.trim();
    if h.contains(':') && !h.starts_with('[') {
        format!("http://[{h}]:{port}")
    } else {
        format!("http://{h}:{port}")
    }
}

pub(super) fn truncate_tail_chars(s: &str, max_chars: usize) -> String {
    let total = s.chars().count();
    if total <= max_chars {
        return s.to_string();
    }
    let skip = total - max_chars;
    let tail: String = s.chars().skip(skip).collect();
    format!("...[已截断前部输出]...\n{tail}")
}

pub(super) fn find_source_vm_machine(
    machines: &[domain::Machine],
    cluster_id: &str,
    source_vm_id: &str,
    src_vm: &crate::hci::VMInfo,
) -> Option<domain::Machine> {
    if let Some(m) = machines
        .iter()
        .find(|m| m.hci_cluster_id == cluster_id && m.hci_vm_id == source_vm_id)
    {
        return Some(m.clone());
    }
    let (_, vm_macs) = domain::normalize_mac_list("", &src_vm.mac_addresses);
    if !vm_macs.is_empty() {
        if let Some(m) = machines.iter().find(|m| {
            (m.hci_vm_id.is_empty() || m.hci_vm_id == source_vm_id) && {
                let (_, m_macs) = domain::normalize_mac_list(&m.mac_address, &m.mac_addresses);
                !m_macs.is_empty() && domain::has_mac_intersection(&vm_macs, &m_macs)
            }
        }) {
            return Some(m.clone());
        }
    }
    if !src_vm.ip_addresses.is_empty() {
        if let Some(m) = machines.iter().find(|m| {
            (m.hci_vm_id.is_empty() || m.hci_vm_id == source_vm_id)
                && !m.advertise_host.trim().is_empty()
                && src_vm
                    .ip_addresses
                    .iter()
                    .any(|ip| ip.trim().eq_ignore_ascii_case(m.advertise_host.trim()))
        }) {
            return Some(m.clone());
        }
    }
    None
}

pub(super) async fn poll_provider_task(
    provider: &dyn Provider,
    task_id: &str,
    timeout: Duration,
) -> Result<Option<ProviderTaskStatus>, ProviderError> {
    if task_id.trim().is_empty() {
        return Ok(None);
    }
    let deadline = Instant::now() + timeout.max(Duration::from_secs(5));
    loop {
        let Some(status) = provider.get_task(task_id).await? else {
            return Ok(None);
        };
        if status.status == "succeeded" {
            return Ok(Some(status));
        }
        if status.status == "failed" {
            let err_msg = if status.message.is_empty() {
                format!("超融合异步任务失败: {task_id}")
            } else {
                status.message
            };
            if is_hci_busy_retryable_message(&err_msg) {
                return Err(ProviderError::new(ErrorKind::Transient, err_msg));
            }
            return Err(ProviderError::new(ErrorKind::Permanent, err_msg));
        }
        if Instant::now() >= deadline {
            return Err(ProviderError::new(
                ErrorKind::Permanent,
                format!("等待超融合异步任务超时 ({}s): {task_id}", timeout.as_secs()),
            ));
        }
        tokio::time::sleep(CLONE_TASK_POLL_INTERVAL).await;
    }
}

pub(super) async fn wait_vm_stopped(
    provider: &dyn Provider,
    vm_id: &str,
    timeout: Duration,
) -> Result<bool, ProviderError> {
    let deadline = Instant::now() + timeout.max(Duration::from_millis(50));
    loop {
        let cur = provider.get_vm(vm_id).await?;
        if normalize_power_state(&cur.power_state) == domain::HCI_POWER_STOPPED {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep(SOURCE_VM_SHUTDOWN_POLL_INTERVAL).await;
    }
}

/// 批量等待一组 VM 进入停机态（或已不存在）；超过 20s 仍未停机的个体补发一次单机强断电兜底。
pub(super) async fn wait_vms_stopped_batch(
    provider: &dyn Provider,
    vm_ids: &[String],
    timeout: Duration,
    request_id: &str,
) {
    if vm_ids.is_empty() {
        return;
    }
    let started = Instant::now();
    let deadline = started + timeout.max(Duration::from_secs(5));
    let mut remaining: HashSet<String> = vm_ids.iter().cloned().collect();
    let mut retried_single = false;

    loop {
        if remaining.is_empty() {
            return;
        }
        let query_ids: Vec<String> = remaining.iter().cloned().collect();
        if let Ok(live) = provider.batch_get_vms(&query_ids).await {
            remaining.retain(|vid| match live.get(vid) {
                None => false, // 已不存在视为无需再等关机
                Some(vm) => normalize_power_state(&vm.power_state) != domain::HCI_POWER_STOPPED,
            });
        }
        if remaining.is_empty() || Instant::now() >= deadline {
            return;
        }
        if !retried_single && started.elapsed() >= Duration::from_secs(20) {
            retried_single = true;
            let stragglers: Vec<String> = remaining.iter().cloned().collect();
            for (idx, vid) in stragglers.into_iter().enumerate() {
                let _ = provider
                    .power_off(
                        &vid,
                        &format!("{request_id}:straggler:{idx}"),
                        "批量销毁等待关机超时，单机补发强断电",
                    )
                    .await;
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// 带短暂忙碌重试的 VM 删除（处理断电后超融合网关瞬间返回 423/正在关机锁冲突的窗口期）。
pub(super) async fn delete_vm_with_busy_retry(
    provider: &dyn Provider,
    vm_id: &str,
    force: bool,
    request_id: &str,
) -> Result<crate::hci::DeleteVMResult, ProviderError> {
    let mut last_err: Option<ProviderError> = None;
    for attempt in 0..4u32 {
        let req = if attempt == 0 {
            request_id.to_string()
        } else {
            format!("{request_id}:dr{attempt}")
        };
        match provider.delete_vm(vm_id, force, &req).await {
            Ok(res) => return Ok(res),
            Err(err) if err.is_not_found() => {
                return Ok(crate::hci::DeleteVMResult {
                    accepted: true,
                    already_deleted: true,
                    provider_task_id: String::new(),
                    message: "虚拟机已不存在".into(),
                });
            }
            Err(err)
                if (err.is_transient() || is_hci_busy_retryable_error(&err)) && attempt < 3 =>
            {
                last_err = Some(err);
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            Err(err) => return Err(err),
        }
    }
    Err(last_err.unwrap_or_else(|| {
        ProviderError::new(ErrorKind::Transient, format!("删除虚拟机 {vm_id} 重试失败"))
    }))
}

pub(super) fn sanitize_name_prefix(prefix: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in prefix.trim().chars() {
        let ok = ch.is_ascii_alphanumeric()
            || matches!(ch, '.' | '_' | '-')
            || ('\u{4e00}'..='\u{9fff}').contains(&ch);
        if ok {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    let base = if trimmed.is_empty() {
        "auto-vm"
    } else {
        trimmed
    };
    base.chars().take(48).collect()
}

pub(super) fn next_clone_vm_names(
    prefix: &str,
    count: usize,
    existing: &HashSet<String>,
) -> Vec<String> {
    let safe = sanitize_name_prefix(prefix);
    let mut lower_existing: HashSet<String> = existing
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let mut names = Vec::with_capacity(count);
    let mut seq = 1usize;
    while names.len() < count {
        let cand = if seq <= 9999 {
            format!("{safe}-{seq:03}")
        } else {
            format!("{safe}-{}", &Uuid::new_v4().simple().to_string()[..6])
        };
        if lower_existing.insert(cand.to_ascii_lowercase()) {
            names.push(cand);
        }
        seq += 1;
    }
    names
}
