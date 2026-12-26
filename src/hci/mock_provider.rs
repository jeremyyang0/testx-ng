use async_trait::async_trait;
use chrono::Utc;
use md5::{Digest as Md5Digest, Md5};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use crate::domain;
use crate::hci::{
    option_bool, option_string, CloneVMRequest, CloneVMResult, ClusterConfig, ClusterHealth,
    ConsoleSession, DeleteVMResult, ErrorKind, PowerActionResult, Provider, ProviderError,
    ProviderResult, ProviderTaskStatus, ResizeVMRequest, ResizeVMResult, ServerGroup, VMInfo,
    VMSnapshotInfo,
};

struct MockClusterState {
    total_vcpu: i32,
    total_memory_mb: i32,
    max_host_vcpu: i32,
    max_host_mem_mb: i32,
    clone_seq: u32,
    vms: HashMap<String, VMInfo>,
    snapshots: HashMap<String, Vec<VMSnapshotInfo>>,
    groups: Vec<ServerGroup>,
    deleted_force_flags: HashMap<String, bool>,
    batch_power_off_calls: Vec<Vec<String>>,
    operation_timeline: Vec<String>,
}

fn mock_clusters() -> &'static Mutex<HashMap<String, Arc<RwLock<MockClusterState>>>> {
    static MAP: OnceLock<Mutex<HashMap<String, Arc<RwLock<MockClusterState>>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn reset_mock_clusters() {
    mock_clusters().lock().unwrap().clear();
}

fn get_or_create_mock_state(key: &str) -> Arc<RwLock<MockClusterState>> {
    let mut guard = mock_clusters().lock().unwrap();
    if let Some(st) = guard.get(key) {
        return st.clone();
    }
    let mut vms = HashMap::new();
    let mut snapshots = HashMap::new();
    let presets = [
        (
            "vm-win10-01",
            "win10-pool-01",
            domain::HCI_POWER_RUNNING,
            "10.10.1.11",
            "52:54:00:10:01:01",
            "Win10",
            "hci-host-01",
        ),
        (
            "vm-win10-02",
            "win10-pool-02",
            domain::HCI_POWER_RUNNING,
            "10.10.1.12",
            "52:54:00:10:01:02",
            "Win10",
            "hci-host-01",
        ),
        (
            "vm-win10-03",
            "win10-pool-03",
            domain::HCI_POWER_RUNNING,
            "10.10.1.13",
            "52:54:00:10:01:03",
            "Win10",
            "hci-host-02",
        ),
        (
            "vm-win10-04",
            "win10-pool-04",
            domain::HCI_POWER_RUNNING,
            "10.10.1.14",
            "52:54:00:10:01:04",
            "Win10",
            "hci-host-02",
        ),
        (
            "vm-kylin-01",
            "kylin-x86-pool-01",
            domain::HCI_POWER_STOPPED,
            "10.10.2.11",
            "52:54:00:20:02:01",
            "麒麟(x86)",
            "hci-host-01",
        ),
        (
            "vm-kylin-02",
            "kylin-x86-pool-02",
            domain::HCI_POWER_STOPPED,
            "10.10.2.12",
            "52:54:00:20:02:02",
            "麒麟(x86)",
            "hci-host-01",
        ),
        (
            "vm-kylin-03",
            "kylin-x86-pool-03",
            domain::HCI_POWER_STOPPED,
            "10.10.2.13",
            "52:54:00:20:02:03",
            "麒麟(x86)",
            "hci-host-02",
        ),
        (
            "vm-kylin-04",
            "kylin-x86-pool-04",
            domain::HCI_POWER_STOPPED,
            "10.10.2.14",
            "52:54:00:20:02:04",
            "麒麟(x86)",
            "hci-host-02",
        ),
    ];
    for (id, name, state, ip, mac, os, host) in presets {
        vms.insert(
            id.to_string(),
            VMInfo {
                vm_id: id.into(),
                name: name.into(),
                power_state: state.into(),
                vcpu: 4,
                memory_mb: 8192,
                ip_addresses: vec![ip.into()],
                mac_addresses: vec![mac.into()],
                hostname: name.into(),
                os_family: os.into(),
                host_name: host.into(),
                group_id: "grp-autotest".into(),
                group_name: "自动化测试".into(),
                tags: BTreeMap::new(),
            },
        );
        snapshots.insert(
            id.to_string(),
            vec![VMSnapshotInfo {
                snapshot_id: format!("snap-{id}-base"),
                name: "基础干净快照".into(),
                description: "预装 PZAgent 的基线快照".into(),
                created_at: Utc::now().to_rfc3339(),
                snapshot_type: "normal".into(),
                status: "active".into(),
                is_latest: true,
                is_protected: false,
            }],
        );
    }
    let st = Arc::new(RwLock::new(MockClusterState {
        total_vcpu: 24,
        total_memory_mb: 65536,
        max_host_vcpu: 32,
        max_host_mem_mb: 131072,
        clone_seq: 0,
        vms,
        snapshots,
        groups: vec![
            ServerGroup {
                id: "grp-root".into(),
                name: "默认根分组".into(),
                parent_id: String::new(),
                path: "/默认根分组".into(),
                az_id: "az-mock-1".into(),
                vm_count: 8,
            },
            ServerGroup {
                id: "grp-autotest".into(),
                name: "自动化测试".into(),
                parent_id: "grp-root".into(),
                path: "/默认根分组/自动化测试".into(),
                az_id: "az-mock-1".into(),
                vm_count: 8,
            },
        ],
        deleted_force_flags: HashMap::new(),
        batch_power_off_calls: Vec::new(),
        operation_timeline: Vec::new(),
    }));
    guard.insert(key.to_string(), st.clone());
    st
}

pub fn set_mock_vm(base_url: &str, vm: VMInfo) {
    let st = get_or_create_mock_state(base_url);
    st.write().unwrap().vms.insert(vm.vm_id.clone(), vm);
}

pub fn set_mock_vm_snapshots(base_url: &str, vm_id: &str, snaps: Vec<VMSnapshotInfo>) {
    let st = get_or_create_mock_state(base_url);
    st.write()
        .unwrap()
        .snapshots
        .insert(vm_id.to_string(), snaps);
}

pub fn delete_mock_vm(base_url: &str, vm_id: &str) {
    let st = get_or_create_mock_state(base_url);
    let mut guard = st.write().unwrap();
    guard.vms.remove(vm_id);
    guard.snapshots.remove(vm_id);
}

pub fn mock_last_delete_force(base_url: &str, vm_id: &str) -> Option<bool> {
    let st = get_or_create_mock_state(base_url);
    let guard = st.read().unwrap();
    guard.deleted_force_flags.get(vm_id).copied()
}

pub fn mock_batch_power_off_calls(base_url: &str) -> Vec<Vec<String>> {
    let st = get_or_create_mock_state(base_url);
    let guard = st.read().unwrap();
    guard.batch_power_off_calls.clone()
}

pub fn mock_operation_timeline(base_url: &str) -> Vec<String> {
    let st = get_or_create_mock_state(base_url);
    let guard = st.read().unwrap();
    guard.operation_timeline.clone()
}

pub fn clear_mock_operation_timeline(base_url: &str) {
    let st = get_or_create_mock_state(base_url);
    let mut guard = st.write().unwrap();
    guard.batch_power_off_calls.clear();
    guard.operation_timeline.clear();
}

fn value_as_i32(v: Option<&Value>) -> Option<i32> {
    match v? {
        Value::Number(n) => n
            .as_i64()
            .map(|x| x as i32)
            .or_else(|| n.as_f64().map(|f| f as i32)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

pub struct MockProvider {
    key: String,
    name: String,
    options: BTreeMap<String, Value>,
    state: Arc<RwLock<MockClusterState>>,
}

impl MockProvider {
    pub fn new(cfg: ClusterConfig) -> Self {
        let key = if cfg.cluster.base_url.trim().is_empty() {
            format!("mock://{}", cfg.cluster.id)
        } else {
            cfg.cluster.base_url.trim().to_string()
        };
        let state = get_or_create_mock_state(&key);
        if !cfg.cluster.provider_options.is_empty() {
            let mut st = state.write().unwrap();
            if let Some(v) = value_as_i32(cfg.cluster.provider_options.get("mock_total_vcpu")) {
                if v > 0 {
                    st.total_vcpu = v;
                }
            }
            if let Some(v) = value_as_i32(cfg.cluster.provider_options.get("mock_total_memory_mb"))
            {
                if v > 0 {
                    st.total_memory_mb = v;
                }
            }
            if let Some(v) = value_as_i32(cfg.cluster.provider_options.get("mock_max_host_vcpu")) {
                if v > 0 {
                    st.max_host_vcpu = v;
                }
            }
            if let Some(v) =
                value_as_i32(cfg.cluster.provider_options.get("mock_max_host_memory_mb"))
            {
                if v > 0 {
                    st.max_host_mem_mb = v;
                }
            }
        }
        Self {
            key,
            name: cfg.cluster.name,
            options: cfg.cluster.provider_options,
            state,
        }
    }
}

#[async_trait]
impl Provider for MockProvider {
    async fn health(&self) -> ProviderResult<ClusterHealth> {
        Ok(ClusterHealth {
            status: "ok".into(),
            cluster_name: self.name.clone(),
            provider_version: "mock-1.0".into(),
            message: "Mock 超融合演练集群连通正常".into(),
            raw: BTreeMap::new(),
        })
    }

    async fn get_capacity(&self) -> ProviderResult<domain::HCICapacitySnapshot> {
        let st = self.state.read().unwrap();
        let mut alloc_vcpu = 0;
        let mut alloc_mem = 0;
        let mut running_count = 0;
        for vm in st.vms.values() {
            if vm.power_state == domain::HCI_POWER_RUNNING
                || vm.power_state == domain::HCI_POWER_STARTING
            {
                alloc_vcpu += vm.vcpu;
                alloc_mem += vm.memory_mb;
                running_count += 1;
            }
        }
        let avail_vcpu = (st.total_vcpu - alloc_vcpu).max(0);
        let avail_mem = (st.total_memory_mb - alloc_mem).max(0);
        let cpu_pct = if st.total_vcpu > 0 {
            ((alloc_vcpu as f64 / st.total_vcpu as f64 * 100.0 * 0.72) * 10.0).round() / 10.0
        } else {
            0.0
        };
        let mem_pct = if st.total_memory_mb > 0 {
            ((alloc_mem as f64 / st.total_memory_mb as f64 * 100.0 * 0.80) * 10.0).round() / 10.0
        } else {
            0.0
        };
        Ok(domain::HCICapacitySnapshot {
            total_vcpu: st.total_vcpu,
            allocated_vcpu: alloc_vcpu,
            available_vcpu: avail_vcpu,
            total_memory_mb: st.total_memory_mb,
            allocated_memory_mb: alloc_mem,
            available_memory_mb: avail_mem,
            cpu_usage_percent: Some(cpu_pct),
            memory_usage_percent: Some(mem_pct),
            running_vm_count: running_count,
            max_host_vcpu: st.max_host_vcpu,
            max_host_memory_mb: st.max_host_mem_mb,
            min_host_vcpu: st.max_host_vcpu,
            min_host_memory_mb: st.max_host_mem_mb,
            physical_cpu_cores: st.total_vcpu,
            logical_cpu_cores: st.total_vcpu,
            vcpu_capacity_source: "mock".into(),
            vcpu_usage_source: "live_running_servers".into(),
            host_count: 2,
            allocatable_memory_mb: st.total_memory_mb,
            sampled_at: Some(Utc::now()),
            ..Default::default()
        })
    }

    async fn list_groups(&self) -> ProviderResult<Vec<ServerGroup>> {
        Ok(self.state.read().unwrap().groups.clone())
    }

    async fn list_vms(&self) -> ProviderResult<Vec<VMInfo>> {
        let st = self.state.read().unwrap();
        let group_filter = option_string(&self.options, "group_id");
        let group_name_filter = option_string(&self.options, "group_name");
        let mut out: Vec<_> = st
            .vms
            .values()
            .filter(|vm| group_filter.is_empty() || vm.group_id == group_filter)
            .filter(|vm| {
                group_name_filter.is_empty()
                    || vm.group_name.eq_ignore_ascii_case(&group_name_filter)
            })
            .cloned()
            .collect();
        out.sort_by(|a, b| a.vm_id.cmp(&b.vm_id));
        Ok(out)
    }

    async fn get_vm(&self, vm_id: &str) -> ProviderResult<VMInfo> {
        self.state
            .read()
            .unwrap()
            .vms
            .get(vm_id)
            .cloned()
            .ok_or_else(|| {
                ProviderError::with_status(
                    ErrorKind::NotFound,
                    404,
                    format!("Mock VM 不存在: {vm_id}"),
                )
            })
    }

    async fn power_on(&self, vm_id: &str, request_id: &str) -> ProviderResult<PowerActionResult> {
        let mut st = self.state.write().unwrap();
        let vm = st.vms.get_mut(vm_id).ok_or_else(|| {
            ProviderError::with_status(ErrorKind::NotFound, 404, format!("Mock VM 不存在: {vm_id}"))
        })?;
        if vm.power_state == domain::HCI_POWER_RUNNING {
            return Ok(PowerActionResult {
                accepted: true,
                already_in_state: true,
                power_state: domain::HCI_POWER_RUNNING.into(),
                ..Default::default()
            });
        }
        vm.power_state = domain::HCI_POWER_RUNNING.into();
        Ok(PowerActionResult {
            accepted: true,
            power_state: domain::HCI_POWER_RUNNING.into(),
            provider_task_id: format!("mock-on-{request_id}"),
            ..Default::default()
        })
    }

    async fn shutdown(
        &self,
        vm_id: &str,
        request_id: &str,
        _reason: &str,
    ) -> ProviderResult<PowerActionResult> {
        let mut st = self.state.write().unwrap();
        let vm = st.vms.get_mut(vm_id).ok_or_else(|| {
            ProviderError::with_status(ErrorKind::NotFound, 404, format!("Mock VM 不存在: {vm_id}"))
        })?;
        if vm.power_state == domain::HCI_POWER_STOPPED {
            return Ok(PowerActionResult {
                accepted: true,
                already_in_state: true,
                power_state: domain::HCI_POWER_STOPPED.into(),
                ..Default::default()
            });
        }
        if option_bool(&self.options, "mock_hang_graceful_shutdown", false) {
            vm.power_state = domain::HCI_POWER_STOPPING.into();
            return Ok(PowerActionResult {
                accepted: true,
                power_state: domain::HCI_POWER_STOPPING.into(),
                provider_task_id: format!("mock-hang-off-{request_id}"),
                ..Default::default()
            });
        }
        vm.power_state = domain::HCI_POWER_STOPPED.into();
        Ok(PowerActionResult {
            accepted: true,
            power_state: domain::HCI_POWER_STOPPED.into(),
            provider_task_id: format!("mock-off-{request_id}"),
            ..Default::default()
        })
    }

    async fn power_off(
        &self,
        vm_id: &str,
        request_id: &str,
        _reason: &str,
    ) -> ProviderResult<PowerActionResult> {
        let mut st = self.state.write().unwrap();
        let vm = st.vms.get_mut(vm_id).ok_or_else(|| {
            ProviderError::with_status(ErrorKind::NotFound, 404, format!("Mock VM 不存在: {vm_id}"))
        })?;
        if vm.power_state == domain::HCI_POWER_STOPPED {
            return Ok(PowerActionResult {
                accepted: true,
                already_in_state: true,
                power_state: domain::HCI_POWER_STOPPED.into(),
                ..Default::default()
            });
        }
        vm.power_state = domain::HCI_POWER_STOPPED.into();
        Ok(PowerActionResult {
            accepted: true,
            power_state: domain::HCI_POWER_STOPPED.into(),
            provider_task_id: format!("mock-force-off-{request_id}"),
            ..Default::default()
        })
    }

    async fn reboot(
        &self,
        vm_id: &str,
        request_id: &str,
        _force: bool,
    ) -> ProviderResult<PowerActionResult> {
        let mut st = self.state.write().unwrap();
        let vm = st.vms.get_mut(vm_id).ok_or_else(|| {
            ProviderError::with_status(ErrorKind::NotFound, 404, format!("Mock VM 不存在: {vm_id}"))
        })?;
        vm.power_state = domain::HCI_POWER_RUNNING.into();
        Ok(PowerActionResult {
            accepted: true,
            power_state: domain::HCI_POWER_RUNNING.into(),
            provider_task_id: format!("mock-reboot-{request_id}"),
            ..Default::default()
        })
    }

    async fn get_task(&self, provider_task_id: &str) -> ProviderResult<Option<ProviderTaskStatus>> {
        if provider_task_id.starts_with("mock-hang-off-") {
            return Ok(Some(ProviderTaskStatus {
                task_id: provider_task_id.into(),
                status: "running".into(),
                progress: Some(50),
                message: "mock graceful hanging".into(),
                object_id: String::new(),
            }));
        }
        Ok(Some(ProviderTaskStatus {
            task_id: provider_task_id.into(),
            status: "succeeded".into(),
            progress: Some(100),
            message: String::new(),
            object_id: String::new(),
        }))
    }

    async fn list_snapshots(&self, vm_id: &str) -> ProviderResult<Vec<VMSnapshotInfo>> {
        let st = self.state.read().unwrap();
        if !st.vms.contains_key(vm_id) {
            return Err(ProviderError::with_status(
                ErrorKind::NotFound,
                404,
                format!("Mock VM 不存在: {vm_id}"),
            ));
        }
        Ok(st.snapshots.get(vm_id).cloned().unwrap_or_default())
    }

    async fn clone_vm(&self, req: CloneVMRequest) -> ProviderResult<CloneVMResult> {
        let resolved_count = req.count.clamp(1, 20) as usize;
        let mut st = self.state.write().unwrap();
        let src = st.vms.get(&req.source_vm_id).cloned().ok_or_else(|| {
            ProviderError::with_status(
                ErrorKind::NotFound,
                404,
                format!("模板虚拟机不存在: {}", req.source_vm_id),
            )
        })?;
        let mut vm_ids = Vec::with_capacity(resolved_count);
        let mut first_seq = 0u32;
        for idx in 0..resolved_count {
            st.clone_seq += 1;
            let seq = st.clone_seq;
            if first_seq == 0 {
                first_seq = seq;
            }
            let new_vm_id = format!("vm-clone-{seq:03}");
            let seed = format!("{}:{}:{}", self.key, new_vm_id, req.request_id);
            let digest = hex::encode(Md5::digest(seed.as_bytes()));
            let new_mac = format!(
                "fe:fc:fe:{}:{}:{}",
                &digest[0..2],
                &digest[2..4],
                &digest[4..6]
            );
            let mut tags = src.tags.clone();
            tags.insert("cloned_from".into(), req.source_vm_id.clone());
            tags.insert("clone_type".into(), req.clone_type.clone());
            let target_gid = req
                .group_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&src.group_id)
                .to_string();
            let vm_name = if resolved_count == 1 {
                req.name.clone()
            } else {
                format!("{}-{}", req.name, idx + 1)
            };
            let cloned = VMInfo {
                vm_id: new_vm_id.clone(),
                name: vm_name,
                power_state: if req.power_on {
                    domain::HCI_POWER_RUNNING.into()
                } else {
                    domain::HCI_POWER_STOPPED.into()
                },
                vcpu: src.vcpu,
                memory_mb: src.memory_mb,
                ip_addresses: Vec::new(),
                mac_addresses: vec![new_mac],
                hostname: src.hostname.clone(),
                os_family: src.os_family.clone(),
                host_name: src.host_name.clone(),
                group_id: target_gid,
                group_name: src.group_name.clone(),
                tags,
            };
            st.vms.insert(new_vm_id.clone(), cloned);
            vm_ids.push(new_vm_id);
        }
        Ok(CloneVMResult {
            accepted: true,
            vm_ids,
            provider_task_id: format!("mock-clone-{first_seq:03}"),
            message: String::new(),
        })
    }

    async fn resize_vm(&self, vm_id: &str, req: ResizeVMRequest) -> ProviderResult<ResizeVMResult> {
        let mut st = self.state.write().unwrap();
        let vm = st.vms.get_mut(vm_id).ok_or_else(|| {
            ProviderError::with_status(ErrorKind::NotFound, 404, format!("Mock VM 不存在: {vm_id}"))
        })?;
        if vm.power_state != domain::HCI_POWER_STOPPED
            && (req.vcpu.is_some() || req.memory_mb.is_some())
        {
            return Err(ProviderError::with_status(
                ErrorKind::Permanent,
                409,
                "虚拟机未关机，无法调整 CPU/内存规格",
            ));
        }
        if let Some(v) = req.vcpu {
            vm.vcpu = v.max(1);
        }
        if let Some(m) = req.memory_mb {
            vm.memory_mb = m.max(512);
        }
        if let Some(ref name) = req.name {
            if !name.trim().is_empty() {
                vm.name = name.trim().to_string();
            }
        }
        if let Some(ref gid) = req.group_id {
            if !gid.trim().is_empty() {
                vm.group_id = gid.trim().to_string();
            }
        }
        Ok(ResizeVMResult {
            accepted: true,
            vcpu: Some(vm.vcpu),
            memory_mb: Some(vm.memory_mb),
            provider_task_id: format!("mock-resize-{}", req.request_id),
            message: String::new(),
        })
    }

    async fn delete_vm(
        &self,
        vm_id: &str,
        force: bool,
        request_id: &str,
    ) -> ProviderResult<DeleteVMResult> {
        let mut st = self.state.write().unwrap();
        st.deleted_force_flags.insert(vm_id.to_string(), force);
        st.operation_timeline
            .push(format!("delete_vm:{vm_id}:force={force}"));
        if st.vms.remove(vm_id).is_none() {
            return Ok(DeleteVMResult {
                accepted: true,
                already_deleted: true,
                provider_task_id: String::new(),
                message: "虚拟机已不存在".into(),
            });
        }
        st.snapshots.remove(vm_id);
        Ok(DeleteVMResult {
            accepted: true,
            already_deleted: false,
            provider_task_id: format!("mock-delete-{request_id}"),
            message: String::new(),
        })
    }

    async fn batch_power_off(
        &self,
        vm_ids: &[String],
        _request_id: &str,
        _reason: &str,
    ) -> ProviderResult<()> {
        let mut st = self.state.write().unwrap();
        let clean: Vec<String> = vm_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if clean.is_empty() {
            return Ok(());
        }
        st.batch_power_off_calls.push(clean.clone());
        st.operation_timeline
            .push(format!("batch_power_off:{}", clean.join(",")));
        for vid in &clean {
            if let Some(vm) = st.vms.get_mut(vid) {
                vm.power_state = domain::HCI_POWER_STOPPED.into();
            }
        }
        Ok(())
    }

    async fn batch_soft_delete_vms(
        &self,
        vm_ids: &[String],
        _request_id: &str,
    ) -> ProviderResult<()> {
        let mut st = self.state.write().unwrap();
        let clean: Vec<String> = vm_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if clean.is_empty() {
            return Ok(());
        }
        st.operation_timeline
            .push(format!("batch_soft_delete:{}", clean.join(",")));
        for vid in &clean {
            st.deleted_force_flags.insert(vid.clone(), false);
            st.vms.remove(vid);
            st.snapshots.remove(vid);
        }
        Ok(())
    }

    async fn ensure_vm_group(
        &self,
        vm_id: &str,
        group_id: Option<&str>,
        _request_id: &str,
    ) -> bool {
        let Some(gid) = group_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        let mut st = self.state.write().unwrap();
        if let Some(vm) = st.vms.get_mut(vm_id) {
            vm.group_id = gid.to_string();
            return true;
        }
        false
    }

    async fn get_console(&self, vm_id: &str) -> ProviderResult<ConsoleSession> {
        let vm = self.get_vm(vm_id).await?;
        if vm.power_state != domain::HCI_POWER_RUNNING {
            return Err(ProviderError::with_status(
                ErrorKind::Permanent,
                409,
                "虚拟机未处于开机状态，无法打开控制台",
            ));
        }
        Ok(ConsoleSession {
            url: format!("mock-console://{}", vm.vm_id),
            protocol: "vnc".into(),
            console_type: "novnc".into(),
            expires_in: 3600,
            headers: BTreeMap::new(),
        })
    }
}
