use async_trait::async_trait;
use chrono::{DateTime, Datelike, Duration as ChronoDuration, TimeZone, Utc};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::RwLock;
use std::time::Duration;
use uuid::Uuid;

use crate::domain;
use crate::store::{
    AiLeaseAcquireResult, AiLeaseReleaseResult, MachineAiLeaseAcquire, MachineAiLeaseRelease,
    MachineAiLeaseRollback, MachineExecutionPatch, MachineHciStatePatch, MachineMetadataPatch,
    Store, StoreError, StoreResult,
};

#[derive(Clone)]
struct StoredShard {
    meta: domain::ShardMeta,
    payload: Vec<u8>,
}

#[derive(Default)]
struct MemState {
    frameworks: HashMap<String, domain::Framework>,
    projects: HashMap<String, domain::Project>,
    machines: HashMap<String, domain::Machine>,
    tasks: HashMap<String, domain::Task>,
    cases: HashMap<String, HashMap<String, domain::CaseResult>>,
    case_order: HashMap<String, Vec<String>>,
    allocations: HashMap<String, domain::Allocation>,
    shards: HashMap<String, HashMap<String, StoredShard>>,
    tokens: HashMap<String, domain::RunToken>,
    log_max_seq: HashMap<String, i64>,
    log_next_id: i64,
    log_dedup: HashSet<(String, i64, i64)>,
    logs_by_task: HashMap<String, Vec<domain::LogBatch>>,
    git_credentials: HashMap<String, domain::GitCredential>,
    webhooks: HashMap<String, domain::NotificationWebhook>,
    templates: HashMap<String, domain::TaskTemplate>,
    failure_analyses: HashMap<String, domain::FailureAnalysis>,
    rbac_users: HashMap<String, domain::User>,
    rbac_roles: HashMap<String, domain::Role>,
    rbac_apis: HashMap<String, domain::APIRoute>,
    casbin_rules: Vec<domain::CasbinRule>,
    favorites: HashMap<String, HashMap<String, DateTime<Utc>>>,
    hci_clusters: HashMap<String, domain::HCICluster>,
    hci_power_ops: HashMap<String, domain::HCIPowerOperation>,
    hci_vm_templates: HashMap<String, domain::HCIVmTemplate>,
    hci_clone_ops: HashMap<String, domain::HCICloneOperation>,
    system_alerts: HashMap<String, domain::SystemAlert>,
    agent_releases: HashMap<String, domain::AgentRelease>,
    agent_release_artifacts: HashMap<String, domain::AgentReleaseArtifact>,
    command_action_audits: HashMap<String, domain::CommandActionAudit>,
}

/// 线程安全内存仓储（用于无 DB 快速启动与离线单测/API 测试）。
#[derive(Default)]
pub struct MemoryStore {
    state: RwLock<MemState>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

fn key_lower(v: &str) -> String {
    v.trim().to_ascii_lowercase()
}

fn casbin_rule_matches_filter(
    rule: &domain::CasbinRule,
    ptype: &str,
    field_index: usize,
    field_values: &[String],
) -> bool {
    if rule.ptype != ptype {
        return false;
    }
    let vals = [&rule.v0, &rule.v1, &rule.v2, &rule.v3, &rule.v4, &rule.v5];
    for (i, fv) in field_values.iter().enumerate() {
        let idx = field_index + i;
        if idx >= vals.len() {
            continue;
        }
        if !fv.is_empty() && vals[idx] != fv {
            return false;
        }
    }
    true
}

#[async_trait]
impl Store for MemoryStore {
    // --- Frameworks ---

    async fn create_framework(&self, mut fw: domain::Framework) -> StoreResult<domain::Framework> {
        let mut st = self.state.write().unwrap();
        let k = key_lower(&fw.name);
        if st.frameworks.contains_key(&k) {
            return Err(StoreError::Conflict);
        }
        let now = Utc::now();
        fw.name = k.clone();
        fw.created_at = now;
        fw.updated_at = now;
        st.frameworks.insert(k, fw.clone());
        Ok(fw)
    }

    async fn update_framework(&self, mut fw: domain::Framework) -> StoreResult<domain::Framework> {
        let mut st = self.state.write().unwrap();
        let k = key_lower(&fw.name);
        let existing = st.frameworks.get(&k).ok_or(StoreError::NotFound)?;
        fw.name = k.clone();
        fw.created_at = existing.created_at;
        fw.updated_at = Utc::now();
        st.frameworks.insert(k, fw.clone());
        Ok(fw)
    }

    async fn get_framework(&self, name: &str) -> StoreResult<domain::Framework> {
        let st = self.state.read().unwrap();
        st.frameworks
            .get(&key_lower(name))
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn list_frameworks(&self) -> StoreResult<Vec<domain::Framework>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st.frameworks.values().cloned().collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    async fn delete_framework(&self, name: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        st.frameworks
            .remove(&key_lower(name))
            .map(|_| ())
            .ok_or(StoreError::NotFound)
    }

    // --- Projects ---

    async fn create_project(&self, mut proj: domain::Project) -> StoreResult<domain::Project> {
        let mut st = self.state.write().unwrap();
        if st
            .projects
            .values()
            .any(|p| p.name.eq_ignore_ascii_case(&proj.name))
        {
            return Err(StoreError::Conflict);
        }
        let now = Utc::now();
        proj.created_at = now;
        proj.updated_at = now;
        st.projects.insert(proj.id.clone(), proj.clone());
        Ok(proj)
    }

    async fn update_project(&self, proj: domain::Project) -> StoreResult<domain::Project> {
        self.update_project_fields(proj, true).await
    }

    async fn update_project_fields(
        &self,
        mut proj: domain::Project,
        sync_machine_codes: bool,
    ) -> StoreResult<domain::Project> {
        let mut st = self.state.write().unwrap();
        let existing = st.projects.get(&proj.id).ok_or(StoreError::NotFound)?;
        let created_at = existing.created_at;
        let existing_codes = existing.machine_codes.clone();
        if st
            .projects
            .iter()
            .any(|(id, p)| id != &proj.id && p.name.eq_ignore_ascii_case(&proj.name))
        {
            return Err(StoreError::Conflict);
        }
        if !sync_machine_codes {
            proj.machine_codes = existing_codes;
        } else {
            let mut clean = Vec::new();
            let mut seen = HashSet::new();
            for raw in &proj.machine_codes {
                let c = raw.trim();
                if !c.is_empty() && seen.insert(c.to_string()) {
                    clean.push(c.to_string());
                }
            }
            proj.machine_codes = clean;
        }
        proj.created_at = created_at;
        proj.updated_at = Utc::now();
        st.projects.insert(proj.id.clone(), proj.clone());
        Ok(proj)
    }

    async fn delete_project(&self, id: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        st.projects
            .remove(id)
            .map(|_| ())
            .ok_or(StoreError::NotFound)
    }

    async fn get_project(&self, id: &str) -> StoreResult<domain::Project> {
        let st = self.state.read().unwrap();
        st.projects.get(id).cloned().ok_or(StoreError::NotFound)
    }

    async fn list_projects(&self) -> StoreResult<Vec<domain::Project>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st.projects.values().cloned().collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    // --- Machines & Favorites ---

    async fn upsert_machine(&self, mut m: domain::Machine) -> StoreResult<domain::Machine> {
        let mut st = self.state.write().unwrap();
        if let Some(prev) = st.machines.get(&m.machine_code) {
            if prev.last_heartbeat_at > m.last_heartbeat_at {
                m.last_heartbeat_at = prev.last_heartbeat_at;
            }
            if prev.agent_sync_version > m.agent_sync_version {
                m.agent_sync_version = prev.agent_sync_version;
            }
        }
        m.updated_at = Utc::now();
        m.hci_power_policy = m.effective_hci_power_policy().to_string();
        if m.hci_power_state.trim().is_empty() {
            m.hci_power_state = domain::HCI_POWER_UNKNOWN.to_string();
        }
        st.machines.insert(m.machine_code.clone(), m.clone());
        Ok(m)
    }

    async fn upsert_machine_agent_heartbeat(
        &self,
        mut m: domain::Machine,
        is_register: bool,
    ) -> StoreResult<domain::Machine> {
        let mut st = self.state.write().unwrap();
        if let Some(prev) = st.machines.get(&m.machine_code) {
            let mut next = prev.clone();
            if !prev.hci_name_locked && prev.name.trim().is_empty() && !m.name.trim().is_empty() {
                next.name = m.name.clone();
            }
            next.hostname = m.hostname.clone();
            if is_register {
                next.os_type = m.os_type.clone();
                next.os_raw = m.os_raw.clone();
                next.arch = m.arch.clone();
                next.agent_version = m.agent_version.clone();
            }
            next.advertise_host = m.advertise_host.clone();
            next.api_port = m.api_port;
            if !m.mac_address.trim().is_empty() || !m.mac_addresses.is_empty() {
                next.mac_address = m.mac_address.clone();
                next.mac_addresses = m.mac_addresses.clone();
            }
            next.protocol_version = m.protocol_version;
            let same_running_instance =
                !prev.agent_instance_id.is_empty() && prev.agent_instance_id == m.agent_instance_id;
            next.agent_instance_id = m.agent_instance_id.clone();
            if m.agent_sync_version > next.agent_sync_version {
                next.agent_sync_version = m.agent_sync_version;
            }
            next.agent_status = "online".to_string();
            next.screen_available = m.screen_available;
            next.screen_reason = m.screen_reason.clone();
            next.resources = m.resources.clone();
            next.resource_history = m.resource_history.clone();
            if m.last_heartbeat_at > next.last_heartbeat_at {
                next.last_heartbeat_at = m.last_heartbeat_at;
            }
            let incoming_exec = m.execution_status.trim();
            if prev.execution_status == "deleting" {
                next.execution_status = "deleting".to_string();
                next.current_execution_id.clear();
                next.current_task_id.clear();
            } else if !prev.ai_diag_session_id.trim().is_empty() {
                next.execution_status = "maintenance".to_string();
                next.current_execution_id = m.current_execution_id.clone();
                next.current_task_id = m.current_task_id.clone();
            } else if is_register && same_running_instance && incoming_exec.is_empty() {
                // 同一存活实例自愈重注册，保留执行状态
            } else {
                next.execution_status = if incoming_exec.is_empty() {
                    "idle".to_string()
                } else {
                    incoming_exec.to_string()
                };
                next.current_execution_id = m.current_execution_id.clone();
                next.current_task_id = m.current_task_id.clone();
            }

            if next.is_hci_managed() {
                if is_register || next.hci_power_state != domain::HCI_POWER_STOPPING {
                    next.hci_power_state = domain::HCI_POWER_RUNNING.to_string();
                    next.hci_power_updated_at = Some(m.last_heartbeat_at);
                    next.hci_stopped_since = None;
                }
                next.hci_boot_failures = 0;
                next.hci_backoff_until = None;
                if next.execution_status == "idle" {
                    if next.hci_idle_since.is_none() {
                        next.hci_idle_since = Some(m.last_heartbeat_at);
                    }
                } else {
                    next.hci_idle_since = None;
                }
            }
            next.updated_at = Utc::now();
            st.machines.insert(next.machine_code.clone(), next.clone());
            return Ok(next);
        }

        if m.execution_status.trim().is_empty() {
            m.execution_status = "idle".to_string();
        }
        m.agent_status = "online".to_string();
        m.updated_at = Utc::now();
        m.hci_power_policy = m.effective_hci_power_policy().to_string();
        if m.hci_power_state.trim().is_empty() {
            m.hci_power_state = domain::HCI_POWER_UNKNOWN.to_string();
        }
        st.machines.insert(m.machine_code.clone(), m.clone());
        Ok(m)
    }

    async fn update_machine_metadata(
        &self,
        machine_code: &str,
        patch: MachineMetadataPatch,
    ) -> StoreResult<domain::Machine> {
        let mut st = self.state.write().unwrap();
        let m = st
            .machines
            .get_mut(machine_code)
            .ok_or(StoreError::NotFound)?;
        if let Some(name) = patch.name {
            m.name = name;
        }
        if let Some(desc) = patch.description {
            m.description = desc;
        }
        if let Some(locked) = patch.hci_name_locked {
            m.hci_name_locked = locked;
        }
        if let Some(policy) = patch.hci_power_policy {
            m.hci_power_policy = policy;
        }
        m.updated_at = Utc::now();
        Ok(m.clone())
    }

    async fn update_machine_execution_state(
        &self,
        machine_code: &str,
        patch: MachineExecutionPatch,
    ) -> StoreResult<bool> {
        let mut st = self.state.write().unwrap();
        let m = st
            .machines
            .get_mut(machine_code)
            .ok_or(StoreError::NotFound)?;
        if let Some(cutoff) = patch.require_heartbeat_before {
            if m.last_heartbeat_at > cutoff {
                return Ok(false);
            }
        }
        if patch.reject_if_ai_leased && !m.ai_diag_session_id.trim().is_empty() {
            return Ok(false);
        }
        let is_deleting = m.execution_status == "deleting";
        let is_maint = m.execution_status == "maintenance";
        let has_ai = !m.ai_diag_session_id.trim().is_empty();
        if let Some(a) = patch.agent_status {
            m.agent_status = a;
        }
        if let Some(next_exec) = patch.execution_status {
            let blocked_del = patch.preserve_deleting && is_deleting && next_exec != "deleting";
            let blocked_maint = patch.preserve_maintenance && is_maint && next_exec != "deleting";
            let blocked_ai = patch.preserve_ai_diag && has_ai && next_exec != "deleting";
            if !blocked_del && !blocked_maint && !blocked_ai {
                m.execution_status = next_exec;
            }
        }
        if let Some(cid) = patch.current_execution_id {
            m.current_execution_id = cid;
        }
        if let Some(tid) = patch.current_task_id {
            m.current_task_id = tid;
        }
        if let Some(next_idle) = patch.hci_idle_since {
            if m.execution_status == "deleting" || m.execution_status == "maintenance" {
                m.hci_idle_since = None;
            } else if patch.only_if_idle_since_empty {
                if m.hci_idle_since.is_none() {
                    m.hci_idle_since = next_idle;
                }
            } else {
                m.hci_idle_since = next_idle;
            }
        }
        m.updated_at = Utc::now();
        Ok(true)
    }

    async fn acquire_ai_diagnostic_lease(
        &self,
        machine_code: &str,
        lease: MachineAiLeaseAcquire,
    ) -> StoreResult<AiLeaseAcquireResult> {
        let mut st = self.state.write().unwrap();
        let m = st
            .machines
            .get_mut(machine_code)
            .ok_or(StoreError::NotFound)?;
        if m.execution_status == "deleting" {
            return Ok(AiLeaseAcquireResult::Deleting);
        }
        if !m.ai_diag_session_id.trim().is_empty() && m.ai_diag_session_id != lease.session_id {
            return Ok(AiLeaseAcquireResult::OccupiedBy(
                m.ai_diag_session_id.clone(),
            ));
        }
        m.execution_status = "maintenance".to_string();
        m.hci_idle_since = None;
        m.ai_diag_session_id = lease.session_id;
        m.ai_diag_acquired_at = Some(lease.acquired_at);
        m.ai_diag_released_at = None;
        m.ai_diag_idle_ttl_minutes = lease.idle_ttl_minutes;
        m.hci_auto_destroy_at = None;
        m.updated_at = Utc::now();
        Ok(AiLeaseAcquireResult::Acquired(Box::new(m.clone())))
    }

    async fn rollback_ai_diagnostic_lease(
        &self,
        machine_code: &str,
        rb: MachineAiLeaseRollback,
    ) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        let m = st
            .machines
            .get_mut(machine_code)
            .ok_or(StoreError::NotFound)?;
        if !rb.expected_session_id.trim().is_empty()
            && !m.ai_diag_session_id.trim().is_empty()
            && m.ai_diag_session_id != rb.expected_session_id.trim()
        {
            return Ok(());
        }
        m.execution_status = if !rb.prev_execution_status.trim().is_empty() {
            rb.prev_execution_status
        } else if m.agent_status == "online" {
            "idle".to_string()
        } else {
            "unknown".to_string()
        };
        m.ai_diag_session_id = rb.prev_session_id;
        m.ai_diag_acquired_at = rb.prev_acquired_at;
        m.ai_diag_released_at = rb.prev_released_at;
        m.hci_auto_destroy_at = rb.prev_auto_destroy_at;
        m.updated_at = Utc::now();
        Ok(())
    }

    async fn release_ai_diagnostic_lease(
        &self,
        machine_code: &str,
        rel: MachineAiLeaseRelease,
    ) -> StoreResult<AiLeaseReleaseResult> {
        let mut st = self.state.write().unwrap();
        let m = st
            .machines
            .get_mut(machine_code)
            .ok_or(StoreError::NotFound)?;
        if m.execution_status == "deleting" {
            return Ok(AiLeaseReleaseResult::Deleting);
        }
        let sid = rel.session_id.trim();
        if !sid.is_empty() && !m.ai_diag_session_id.trim().is_empty() && m.ai_diag_session_id != sid
        {
            return Ok(AiLeaseReleaseResult::OccupiedBy(
                m.ai_diag_session_id.clone(),
            ));
        }
        m.ai_diag_session_id.clear();
        m.ai_diag_acquired_at = None;
        m.ai_diag_released_at = Some(rel.released_at);
        let notify_pool = if m.hci_is_cloned {
            let base_ttl = rel
                .idle_ttl_override
                .filter(|&v| v > 0)
                .or_else(|| (m.ai_diag_idle_ttl_minutes > 0).then_some(m.ai_diag_idle_ttl_minutes))
                .unwrap_or(rel.default_ttl)
                .clamp(rel.min_ttl, rel.max_ttl);
            m.ai_diag_idle_ttl_minutes = base_ttl;
            m.execution_status = "maintenance".to_string();
            m.hci_idle_since = None;
            m.hci_auto_destroy_at =
                Some(rel.released_at + ChronoDuration::minutes(base_ttl as i64));
            false
        } else {
            m.hci_auto_destroy_at = None;
            if m.agent_status == "online" {
                m.execution_status = "idle".to_string();
                if m.hci_idle_since.is_none() {
                    m.hci_idle_since = Some(rel.released_at);
                }
                true
            } else {
                m.execution_status = "unknown".to_string();
                false
            }
        };
        m.updated_at = Utc::now();
        Ok(AiLeaseReleaseResult::Released {
            machine: Box::new(m.clone()),
            notify_pool,
        })
    }

    async fn update_machine_console_activity(
        &self,
        machine_code: &str,
        active_until: Option<DateTime<Utc>>,
    ) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        let m = st
            .machines
            .get_mut(machine_code)
            .ok_or(StoreError::NotFound)?;
        m.hci_console_active_until = active_until;
        m.updated_at = Utc::now();
        Ok(())
    }

    async fn update_machine_hci_state(
        &self,
        machine_code: &str,
        patch: MachineHciStatePatch,
    ) -> StoreResult<domain::Machine> {
        let mut st = self.state.write().unwrap();
        let m = st
            .machines
            .get_mut(machine_code)
            .ok_or(StoreError::NotFound)?;
        if let Some(v) = patch.hci_cluster_id {
            m.hci_cluster_id = v;
        }
        if let Some(v) = patch.hci_vm_id {
            m.hci_vm_id = v;
        }
        if let Some(v) = patch.hci_vm_name {
            m.hci_vm_name = v;
        }
        if let Some(v) = patch.hci_power_policy {
            m.hci_power_policy = v;
        }
        if let Some(v) = patch.hci_power_state {
            m.hci_power_state = v;
        }
        if let Some(v) = patch.hci_vcpu {
            m.hci_vcpu = v;
        }
        if let Some(v) = patch.hci_memory_mb {
            m.hci_memory_mb = v;
        }
        if let Some(v) = patch.hci_power_updated_at {
            m.hci_power_updated_at = v;
        }
        if let Some(v) = patch.hci_last_boot_at {
            m.hci_last_boot_at = v;
        }
        if let Some(v) = patch.hci_idle_since {
            m.hci_idle_since = v;
        }
        if let Some(v) = patch.hci_stopped_since {
            m.hci_stopped_since = v;
        }
        if let Some(v) = patch.hci_boot_failures {
            m.hci_boot_failures = v;
        }
        if let Some(v) = patch.hci_backoff_until {
            m.hci_backoff_until = v;
        }
        if let Some(v) = patch.hci_last_error {
            m.hci_last_error = v;
        }
        if let Some(v) = patch.hci_template_id {
            m.hci_template_id = v;
        }
        if let Some(v) = patch.hci_is_cloned {
            m.hci_is_cloned = v;
        }
        if let Some(v) = patch.name {
            m.name = v;
        }
        if let Some(v) = patch.os_type {
            m.os_type = v;
        }
        if let Some(v) = patch.hci_name_locked {
            m.hci_name_locked = v;
        }
        if let Some(v) = patch.hci_clone_purpose {
            m.hci_clone_purpose = v;
        }
        if let Some(v) = patch.hci_auto_destroy_at {
            m.hci_auto_destroy_at = v;
        }
        if let Some(v) = patch.ai_diag_session_id {
            m.ai_diag_session_id = v;
        }
        if let Some(v) = patch.ai_diag_acquired_at {
            m.ai_diag_acquired_at = v;
        }
        if let Some(v) = patch.ai_diag_released_at {
            m.ai_diag_released_at = v;
        }
        if let Some(v) = patch.ai_diag_idle_ttl_minutes {
            m.ai_diag_idle_ttl_minutes = v;
        }
        if let Some(v) = patch.execution_status {
            if m.execution_status != "deleting" || v == "deleting" {
                m.execution_status = v;
            }
        }
        if patch.force_offline {
            m.agent_status = "offline".to_string();
            if m.execution_status != "deleting" && m.execution_status != "maintenance" {
                m.execution_status = "unknown".to_string();
            }
            m.current_execution_id.clear();
            m.current_task_id.clear();
        }
        m.hci_power_policy = m.effective_hci_power_policy().to_string();
        if m.hci_power_state.trim().is_empty() {
            m.hci_power_state = domain::HCI_POWER_UNKNOWN.to_string();
        }
        m.updated_at = Utc::now();
        Ok(m.clone())
    }

    async fn get_machine(&self, machine_code: &str) -> StoreResult<domain::Machine> {
        let st = self.state.read().unwrap();
        st.machines
            .get(machine_code)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn list_machines(&self) -> StoreResult<Vec<domain::Machine>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st.machines.values().cloned().collect();
        out.sort_by(|a, b| a.machine_code.cmp(&b.machine_code));
        Ok(out)
    }

    async fn delete_machine(&self, machine_code: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        if st.machines.remove(machine_code).is_none() {
            return Err(StoreError::NotFound);
        }
        st.favorites.retain(|_, favs| {
            favs.remove(machine_code);
            !favs.is_empty()
        });
        let now = Utc::now();
        for proj in st.projects.values_mut() {
            let before = proj.machine_codes.len();
            proj.machine_codes.retain(|c| c != machine_code);
            if proj.machine_codes.len() != before {
                proj.updated_at = now;
            }
        }
        Ok(())
    }

    async fn set_machine_projects(
        &self,
        machine_code: &str,
        project_ids: &[String],
    ) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        if !st.machines.contains_key(machine_code) {
            return Err(StoreError::NotFound);
        }
        let want: HashSet<String> = project_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let now = Utc::now();
        for (pid, proj) in st.projects.iter_mut() {
            let has = proj.machine_codes.iter().any(|c| c == machine_code);
            if want.contains(pid) && !has {
                proj.machine_codes.push(machine_code.to_string());
                proj.updated_at = now;
            } else if !want.contains(pid) && has {
                proj.machine_codes.retain(|c| c != machine_code);
                proj.updated_at = now;
            }
        }
        Ok(())
    }

    async fn add_machine_projects(
        &self,
        machine_code: &str,
        project_ids: &[String],
    ) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        if !st.machines.contains_key(machine_code) {
            return Err(StoreError::NotFound);
        }
        let now = Utc::now();
        for raw in project_ids {
            let pid = raw.trim();
            if pid.is_empty() {
                continue;
            }
            if let Some(proj) = st.projects.get_mut(pid) {
                if !proj.machine_codes.iter().any(|c| c == machine_code) {
                    proj.machine_codes.push(machine_code.to_string());
                    proj.updated_at = now;
                }
            }
        }
        Ok(())
    }

    async fn remove_machine_projects(
        &self,
        machine_code: &str,
        project_ids: &[String],
    ) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        if !st.machines.contains_key(machine_code) {
            return Err(StoreError::NotFound);
        }
        let now = Utc::now();
        for raw in project_ids {
            let pid = raw.trim();
            if pid.is_empty() {
                continue;
            }
            if let Some(proj) = st.projects.get_mut(pid) {
                let before = proj.machine_codes.len();
                proj.machine_codes.retain(|c| c != machine_code);
                if proj.machine_codes.len() != before {
                    proj.updated_at = now;
                }
            }
        }
        Ok(())
    }

    async fn list_machine_project_map(&self) -> StoreResult<HashMap<String, Vec<String>>> {
        let st = self.state.read().unwrap();
        let mut out: HashMap<String, Vec<String>> = HashMap::new();
        for (pid, proj) in &st.projects {
            for raw in &proj.machine_codes {
                let code = raw.trim();
                if code.is_empty() {
                    continue;
                }
                out.entry(code.to_string()).or_default().push(pid.clone());
            }
        }
        for ids in out.values_mut() {
            ids.sort();
            ids.dedup();
        }
        Ok(out)
    }

    async fn list_tasks_by_machine(
        &self,
        machine_code: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::Task>> {
        let st = self.state.read().unwrap();
        let limit = if limit == 0 || limit > 200 { 30 } else { limit };
        let task_ids: HashSet<&str> = st
            .allocations
            .values()
            .filter(|a| a.machine_code == machine_code)
            .map(|a| a.task_id.as_str())
            .collect();
        let mut out: Vec<_> = task_ids
            .into_iter()
            .filter_map(|tid| st.tasks.get(tid).cloned())
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        out.truncate(limit);
        Ok(out)
    }

    async fn list_favorite_machine_codes(&self, user_id: &str) -> StoreResult<Vec<String>> {
        let st = self.state.read().unwrap();
        let Some(favs) = st.favorites.get(user_id) else {
            return Ok(Vec::new());
        };
        let mut entries: Vec<_> = favs.iter().collect();
        entries.sort_by(|a, b| b.1.cmp(a.1));
        Ok(entries.into_iter().map(|(k, _)| k.clone()).collect())
    }

    async fn add_favorite_machine(&self, user_id: &str, machine_code: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        if !st.machines.contains_key(machine_code) {
            return Err(StoreError::NotFound);
        }
        st.favorites
            .entry(user_id.to_string())
            .or_default()
            .entry(machine_code.to_string())
            .or_insert_with(Utc::now);
        Ok(())
    }

    async fn remove_favorite_machine(&self, user_id: &str, machine_code: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        if let Some(favs) = st.favorites.get_mut(user_id) {
            favs.remove(machine_code);
        }
        Ok(())
    }

    // --- HCI Clusters & Power Operations ---

    async fn create_hci_cluster(
        &self,
        mut c: domain::HCICluster,
    ) -> StoreResult<domain::HCICluster> {
        let mut st = self.state.write().unwrap();
        if st
            .hci_clusters
            .values()
            .any(|existing| existing.name.eq_ignore_ascii_case(&c.name))
        {
            return Err(StoreError::Conflict);
        }
        let now = Utc::now();
        c.has_auth_secret = !c.auth_secret_ciphertext.is_empty();
        c.created_at = now;
        c.updated_at = now;
        st.hci_clusters.insert(c.id.clone(), c.clone());
        Ok(c)
    }

    async fn update_hci_cluster(
        &self,
        mut c: domain::HCICluster,
    ) -> StoreResult<domain::HCICluster> {
        let mut st = self.state.write().unwrap();
        let created_at = st
            .hci_clusters
            .get(&c.id)
            .ok_or(StoreError::NotFound)?
            .created_at;
        if st
            .hci_clusters
            .iter()
            .any(|(id, other)| id != &c.id && other.name.eq_ignore_ascii_case(&c.name))
        {
            return Err(StoreError::Conflict);
        }
        c.has_auth_secret = !c.auth_secret_ciphertext.is_empty();
        c.created_at = created_at;
        c.updated_at = Utc::now();
        st.hci_clusters.insert(c.id.clone(), c.clone());
        Ok(c)
    }

    async fn update_hci_cluster_sync_state(
        &self,
        id: &str,
        capacity_snapshot: Option<domain::HCICapacitySnapshot>,
        update_capacity: bool,
        last_synced_at: Option<chrono::DateTime<chrono::Utc>>,
        last_error: String,
    ) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        let entry = st.hci_clusters.get_mut(id).ok_or(StoreError::NotFound)?;
        if update_capacity {
            entry.last_capacity_snapshot = capacity_snapshot;
        }
        if let Some(ts) = last_synced_at {
            entry.last_synced_at = Some(ts);
        }
        entry.last_error = last_error;
        entry.updated_at = Utc::now();
        Ok(())
    }

    async fn get_hci_cluster(&self, id: &str) -> StoreResult<domain::HCICluster> {
        let st = self.state.read().unwrap();
        st.hci_clusters.get(id).cloned().ok_or(StoreError::NotFound)
    }

    async fn list_hci_clusters(&self) -> StoreResult<Vec<domain::HCICluster>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st.hci_clusters.values().cloned().collect();
        out.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(out)
    }

    async fn delete_hci_cluster(&self, id: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        if st.hci_clusters.remove(id).is_none() {
            return Err(StoreError::NotFound);
        }
        st.hci_power_ops.retain(|_, op| op.cluster_id != id);
        st.hci_vm_templates.retain(|_, t| t.cluster_id != id);
        st.hci_clone_ops.retain(|_, op| op.cluster_id != id);
        for m in st.machines.values_mut() {
            if m.hci_cluster_id == id {
                m.hci_cluster_id.clear();
                m.hci_vm_id.clear();
                m.hci_vm_name.clear();
                m.hci_power_policy = domain::HCI_POLICY_UNMANAGED.to_string();
                m.hci_power_state = domain::HCI_POWER_UNKNOWN.to_string();
            }
        }
        Ok(())
    }

    async fn create_hci_power_operation(
        &self,
        mut op: domain::HCIPowerOperation,
    ) -> StoreResult<domain::HCIPowerOperation> {
        let mut st = self.state.write().unwrap();
        if domain::is_active_hci_operation_status(&op.status)
            && st.hci_power_ops.values().any(|existing| {
                existing.machine_code == op.machine_code
                    && domain::is_active_hci_operation_status(&existing.status)
            })
        {
            return Err(StoreError::Conflict);
        }
        let now = Utc::now();
        op.created_at = now;
        op.updated_at = now;
        st.hci_power_ops.insert(op.id.clone(), op.clone());
        Ok(op)
    }

    async fn update_hci_power_operation(
        &self,
        mut op: domain::HCIPowerOperation,
    ) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        let created_at = st
            .hci_power_ops
            .get(&op.id)
            .ok_or(StoreError::NotFound)?
            .created_at;
        op.created_at = created_at;
        op.updated_at = Utc::now();
        st.hci_power_ops.insert(op.id.clone(), op);
        Ok(())
    }

    async fn get_hci_power_operation(&self, id: &str) -> StoreResult<domain::HCIPowerOperation> {
        let st = self.state.read().unwrap();
        st.hci_power_ops
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn list_hci_power_operations(
        &self,
        cluster_id: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::HCIPowerOperation>> {
        let st = self.state.read().unwrap();
        let limit = if limit == 0 || limit > 200 { 50 } else { limit };
        let mut out: Vec<_> = st
            .hci_power_ops
            .values()
            .filter(|op| cluster_id.is_empty() || op.cluster_id == cluster_id)
            .cloned()
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        out.truncate(limit);
        Ok(out)
    }

    async fn list_active_hci_power_operations(
        &self,
    ) -> StoreResult<Vec<domain::HCIPowerOperation>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st
            .hci_power_ops
            .values()
            .filter(|op| domain::is_active_hci_operation_status(&op.status))
            .cloned()
            .collect();
        out.sort_by_key(|a| a.created_at);
        Ok(out)
    }

    // --- HCI Dynamic Clone Templates & Operations ---

    async fn create_hci_vm_template(
        &self,
        mut tpl: domain::HCIVmTemplate,
    ) -> StoreResult<domain::HCIVmTemplate> {
        let mut st = self.state.write().unwrap();
        if st
            .hci_vm_templates
            .values()
            .any(|t| t.cluster_id == tpl.cluster_id && t.name.eq_ignore_ascii_case(&tpl.name))
        {
            return Err(StoreError::Conflict);
        }
        let now = Utc::now();
        tpl.created_at = now;
        tpl.updated_at = now;
        st.hci_vm_templates.insert(tpl.id.clone(), tpl.clone());
        Ok(tpl)
    }

    async fn update_hci_vm_template(
        &self,
        mut tpl: domain::HCIVmTemplate,
    ) -> StoreResult<domain::HCIVmTemplate> {
        let mut st = self.state.write().unwrap();
        let created_at = st
            .hci_vm_templates
            .get(&tpl.id)
            .ok_or(StoreError::NotFound)?
            .created_at;
        if st.hci_vm_templates.iter().any(|(id, other)| {
            id != &tpl.id
                && other.cluster_id == tpl.cluster_id
                && other.name.eq_ignore_ascii_case(&tpl.name)
        }) {
            return Err(StoreError::Conflict);
        }
        tpl.created_at = created_at;
        tpl.updated_at = Utc::now();
        st.hci_vm_templates.insert(tpl.id.clone(), tpl.clone());
        Ok(tpl)
    }

    async fn get_hci_vm_template(&self, id: &str) -> StoreResult<domain::HCIVmTemplate> {
        let st = self.state.read().unwrap();
        st.hci_vm_templates
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn list_hci_vm_templates(
        &self,
        cluster_id: &str,
    ) -> StoreResult<Vec<domain::HCIVmTemplate>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st
            .hci_vm_templates
            .values()
            .filter(|t| cluster_id.is_empty() || t.cluster_id == cluster_id)
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(out)
    }

    async fn delete_hci_vm_template(&self, id: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        if st.hci_vm_templates.remove(id).is_none() {
            return Err(StoreError::NotFound);
        }
        for m in st.machines.values_mut() {
            if m.hci_template_id == id {
                m.hci_template_id.clear();
            }
        }
        for op in st.hci_clone_ops.values_mut() {
            if op.template_id == id {
                op.template_id.clear();
            }
        }
        Ok(())
    }

    async fn create_hci_clone_operation(
        &self,
        mut op: domain::HCICloneOperation,
    ) -> StoreResult<domain::HCICloneOperation> {
        let mut st = self.state.write().unwrap();
        let now = Utc::now();
        op.created_at = now;
        op.updated_at = now;
        st.hci_clone_ops.insert(op.id.clone(), op.clone());
        Ok(op)
    }

    async fn update_hci_clone_operation(
        &self,
        mut op: domain::HCICloneOperation,
    ) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        let created_at = st
            .hci_clone_ops
            .get(&op.id)
            .ok_or(StoreError::NotFound)?
            .created_at;
        op.created_at = created_at;
        op.updated_at = Utc::now();
        st.hci_clone_ops.insert(op.id.clone(), op);
        Ok(())
    }

    async fn get_hci_clone_operation(&self, id: &str) -> StoreResult<domain::HCICloneOperation> {
        let st = self.state.read().unwrap();
        st.hci_clone_ops
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn list_hci_clone_operations(
        &self,
        cluster_id: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::HCICloneOperation>> {
        let st = self.state.read().unwrap();
        let limit = if limit == 0 || limit > 500 {
            100
        } else {
            limit
        };
        let mut out: Vec<_> = st
            .hci_clone_ops
            .values()
            .filter(|op| cluster_id.is_empty() || op.cluster_id == cluster_id)
            .cloned()
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        out.truncate(limit);
        Ok(out)
    }

    async fn list_hci_clone_operations_by_task(
        &self,
        task_id: &str,
    ) -> StoreResult<Vec<domain::HCICloneOperation>> {
        let tid = task_id.trim();
        if tid.is_empty() {
            return Ok(Vec::new());
        }
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st
            .hci_clone_ops
            .values()
            .filter(|op| op.trigger_task_id == tid)
            .cloned()
            .collect();
        out.sort_by_key(|a| a.created_at);
        Ok(out)
    }

    async fn list_active_hci_clone_operations(
        &self,
    ) -> StoreResult<Vec<domain::HCICloneOperation>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st
            .hci_clone_ops
            .values()
            .filter(|op| domain::is_active_hci_clone_status(&op.status))
            .cloned()
            .collect();
        out.sort_by_key(|a| a.created_at);
        Ok(out)
    }

    // --- System Alerts ---

    async fn upsert_system_alert(
        &self,
        mut alert: domain::SystemAlert,
    ) -> StoreResult<domain::SystemAlert> {
        let mut st = self.state.write().unwrap();
        let now = Utc::now();
        if !alert.fingerprint.is_empty() && alert.status == domain::ALERT_STATUS_OPEN {
            if let Some(existing) = st.system_alerts.values_mut().find(|a| {
                a.fingerprint == alert.fingerprint && a.status == domain::ALERT_STATUS_OPEN
            }) {
                existing.level = alert.level;
                existing.source = alert.source;
                existing.title = alert.title;
                existing.message = alert.message;
                existing.payload = alert.payload;
                existing.updated_at = now;
                return Ok(existing.clone());
            }
        }
        alert.created_at = now;
        alert.updated_at = now;
        st.system_alerts.insert(alert.id.clone(), alert.clone());
        Ok(alert)
    }

    async fn get_system_alert(&self, id: &str) -> StoreResult<domain::SystemAlert> {
        let st = self.state.read().unwrap();
        st.system_alerts
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn list_system_alerts(
        &self,
        status: &str,
        source: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::SystemAlert>> {
        let st = self.state.read().unwrap();
        let limit = if limit == 0 || limit > 200 { 50 } else { limit };
        let mut out: Vec<_> = st
            .system_alerts
            .values()
            .filter(|a| status.is_empty() || a.status == status)
            .filter(|a| source.is_empty() || a.source == source)
            .cloned()
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        out.truncate(limit);
        Ok(out)
    }

    async fn resolve_system_alert(
        &self,
        id: &str,
        resolved_by: &str,
    ) -> StoreResult<domain::SystemAlert> {
        let mut st = self.state.write().unwrap();
        let a = st.system_alerts.get_mut(id).ok_or(StoreError::NotFound)?;
        let now = Utc::now();
        a.status = domain::ALERT_STATUS_RESOLVED.to_string();
        a.resolved_at = Some(now);
        a.resolved_by = resolved_by.to_string();
        a.updated_at = now;
        Ok(a.clone())
    }

    async fn resolve_system_alerts_batch(
        &self,
        ids: &[String],
        resolved_by: &str,
    ) -> StoreResult<usize> {
        let mut st = self.state.write().unwrap();
        let id_set: HashSet<&str> = ids.iter().map(|s| s.as_str()).collect();
        let now = Utc::now();
        let mut count = 0;
        for (id, a) in st.system_alerts.iter_mut() {
            if a.status != domain::ALERT_STATUS_OPEN {
                continue;
            }
            if !id_set.is_empty() && !id_set.contains(id.as_str()) {
                continue;
            }
            a.status = domain::ALERT_STATUS_RESOLVED.to_string();
            a.resolved_at = Some(now);
            a.resolved_by = resolved_by.to_string();
            a.updated_at = now;
            count += 1;
        }
        Ok(count)
    }

    async fn count_open_system_alerts(&self) -> StoreResult<usize> {
        let st = self.state.read().unwrap();
        Ok(st
            .system_alerts
            .values()
            .filter(|a| a.status == domain::ALERT_STATUS_OPEN)
            .count())
    }

    // --- Allocations ---

    async fn create_allocation(
        &self,
        alloc: domain::Allocation,
    ) -> StoreResult<domain::Allocation> {
        let mut st = self.state.write().unwrap();
        let is_active = matches!(
            alloc.status.as_str(),
            "allocated" | "preparing" | "running" | "releasing"
        );
        if is_active {
            if let Some(task) = st.tasks.get(&alloc.task_id) {
                if domain::is_terminal_task_status(&task.status) {
                    return Err(StoreError::Conflict);
                }
            }
            if st.allocations.values().any(|a| {
                a.machine_code == alloc.machine_code
                    && matches!(
                        a.status.as_str(),
                        "allocated" | "preparing" | "running" | "releasing"
                    )
            }) {
                return Err(StoreError::Conflict);
            }
        }
        st.allocations.insert(alloc.id.clone(), alloc.clone());
        Ok(alloc)
    }

    async fn get_allocation(&self, id: &str) -> StoreResult<domain::Allocation> {
        let st = self.state.read().unwrap();
        st.allocations.get(id).cloned().ok_or(StoreError::NotFound)
    }

    async fn update_allocation(&self, alloc: domain::Allocation) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        if !st.allocations.contains_key(&alloc.id) {
            return Err(StoreError::NotFound);
        }
        st.allocations.insert(alloc.id.clone(), alloc);
        Ok(())
    }

    async fn list_allocations_by_task(
        &self,
        task_id: &str,
    ) -> StoreResult<Vec<domain::Allocation>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st
            .allocations
            .values()
            .filter(|a| a.task_id == task_id)
            .cloned()
            .collect();
        out.sort_by_key(|a| a.allocated_at);
        Ok(out)
    }

    async fn list_allocations_by_tasks(
        &self,
        task_ids: &[String],
    ) -> StoreResult<Vec<domain::Allocation>> {
        if task_ids.is_empty() {
            return Ok(Vec::new());
        }
        let id_set: HashSet<&str> = task_ids.iter().map(String::as_str).collect();
        let st = self.state.read().unwrap();
        let mut out: Vec<domain::Allocation> = st
            .allocations
            .values()
            .filter(|a| id_set.contains(a.task_id.as_str()))
            .cloned()
            .collect();
        out.sort_by_key(|a| a.allocated_at);
        Ok(out)
    }

    async fn list_active_allocations(&self) -> StoreResult<Vec<domain::Allocation>> {
        let st = self.state.read().unwrap();
        Ok(st
            .allocations
            .values()
            .filter(|a| {
                matches!(
                    a.status.as_str(),
                    "allocated" | "preparing" | "running" | "releasing"
                )
            })
            .cloned()
            .collect())
    }

    // --- Tasks, Cases & xrun Queue ---

    async fn create_task(&self, mut task: domain::Task) -> StoreResult<domain::Task> {
        let mut st = self.state.write().unwrap();
        let now = Utc::now();
        task.created_at = now;
        task.updated_at = now;
        st.tasks.insert(task.id.clone(), task.clone());
        Ok(task)
    }

    async fn get_task(&self, id: &str) -> StoreResult<domain::Task> {
        let st = self.state.read().unwrap();
        st.tasks.get(id).cloned().ok_or(StoreError::NotFound)
    }

    async fn update_task(&self, mut task: domain::Task) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        let Some(existing) = st.tasks.get(&task.id) else {
            return Err(StoreError::NotFound);
        };
        if !domain::can_transition_task_status(&existing.status, &task.status) {
            return Err(StoreError::Conflict);
        }
        // 保留原子更新的模板机预执行状态、已锁定的 git_commit、已上传的报告链接与单调时间戳
        task.template_pre_clone_status = existing.template_pre_clone_status.clone();
        task.template_pre_clone_done = existing.template_pre_clone_done;
        task.template_pre_clone_executed_at = existing.template_pre_clone_executed_at;
        task.template_pre_clone_output = existing.template_pre_clone_output.clone();
        if !existing.git_commit.is_empty() {
            task.git_commit = existing.git_commit.clone();
        }
        if task.result_url.trim().is_empty() && !existing.result_url.is_empty() {
            task.result_url = existing.result_url.clone();
        }
        task.framework_finalized = existing.framework_finalized || task.framework_finalized;
        task.started_at = existing.started_at.or(task.started_at);
        task.completed_at = existing.completed_at.or(task.completed_at);
        task.updated_at = Utc::now();
        st.tasks.insert(task.id.clone(), task);
        Ok(())
    }

    async fn update_task_result_url(&self, task_id: &str, result_url: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        let task = st.tasks.get_mut(task_id).ok_or(StoreError::NotFound)?;
        task.result_url = result_url.trim().to_string();
        task.updated_at = Utc::now();
        Ok(())
    }

    async fn update_task_case_progress(
        &self,
        task_id: &str,
        summary: &domain::TaskCaseSummary,
        promote_to_running: bool,
    ) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        let task = st.tasks.get_mut(task_id).ok_or(StoreError::NotFound)?;
        if domain::is_terminal_task_status(&task.status) {
            return Err(StoreError::Conflict);
        }
        task.total_cases = summary.total;
        task.passed_cases = summary.passed;
        task.failed_cases = summary.failed;
        task.error_cases = summary.errored;
        task.skipped_cases = summary.skipped;
        task.progress = summary.progress();
        if promote_to_running
            && matches!(task.status.as_str(), "queued" | "preparing" | "collecting")
        {
            task.status = "running".to_string();
            if task.started_at.is_none() {
                task.started_at = Some(Utc::now());
            }
        }
        task.updated_at = Utc::now();
        Ok(())
    }

    async fn update_task_coordinator_info(
        &self,
        task_id: &str,
        info: &domain::CoordinatorInfo,
    ) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        let task = st.tasks.get_mut(task_id).ok_or(StoreError::NotFound)?;
        if domain::is_terminal_task_status(&task.status) {
            return Err(StoreError::Conflict);
        }
        task.coordinator_info = info.clone();
        task.updated_at = Utc::now();
        Ok(())
    }

    async fn update_task_template_pre_clone(
        &self,
        task_id: &str,
        status: &str,
        done: bool,
        executed_at: Option<DateTime<Utc>>,
        output: &str,
    ) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        let Some(existing) = st.tasks.get_mut(task_id) else {
            return Err(StoreError::NotFound);
        };
        existing.template_pre_clone_status = status.to_string();
        existing.template_pre_clone_done = existing.template_pre_clone_done || done;
        if let Some(ts) = executed_at {
            existing.template_pre_clone_executed_at = Some(ts);
        }
        existing.template_pre_clone_output = output.to_string();
        existing.updated_at = Utc::now();
        Ok(())
    }

    async fn update_task_git_commit(&self, task_id: &str, git_commit: &str) -> StoreResult<bool> {
        let norm = domain::normalize_git_commit(git_commit);
        if norm.is_empty() {
            return Ok(false);
        }
        let mut st = self.state.write().unwrap();
        let Some(existing) = st.tasks.get_mut(task_id) else {
            return Err(StoreError::NotFound);
        };
        if !existing.git_commit.is_empty() {
            return Ok(false);
        }
        existing.git_commit = norm;
        existing.updated_at = Utc::now();
        Ok(true)
    }

    async fn delete_task(&self, id: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        if st.tasks.remove(id).is_none() {
            return Err(StoreError::NotFound);
        }
        st.cases.remove(id);
        st.case_order.remove(id);
        st.shards.remove(id);
        st.logs_by_task.remove(id);
        st.failure_analyses.remove(id);
        st.allocations.retain(|_, a| a.task_id != id);
        st.tokens.retain(|_, t| t.task_id != id);
        Ok(())
    }

    async fn list_tasks(&self) -> StoreResult<Vec<domain::Task>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st.tasks.values().cloned().collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        Ok(out)
    }

    async fn list_active_tasks(&self) -> StoreResult<Vec<domain::Task>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st
            .tasks
            .values()
            .filter(|t| !domain::is_terminal_task_status(&t.status))
            .cloned()
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        Ok(out)
    }

    async fn list_tasks_page(
        &self,
        query: &domain::TaskPageQuery,
    ) -> StoreResult<domain::TaskPageResult> {
        let st = self.state.read().unwrap();
        let page = query.page.max(1);
        let page_size = query.page_size.clamp(1, 200);
        let pid = query.project_id.trim();
        let tid = query.template_id.trim();
        let status_f = query.status.trim();
        let fs = query.failure_status.trim();
        let kw = query.keyword.trim().to_ascii_lowercase();

        let active_count = st
            .tasks
            .values()
            .filter(|t| !domain::is_terminal_task_status(&t.status))
            .count();

        let mut filtered: Vec<domain::Task> = st
            .tasks
            .values()
            .filter(|t| {
                if !pid.is_empty() && pid != "__all__" && t.project_id != pid {
                    return false;
                }
                if !tid.is_empty() && tid != "__all__" && t.template_id != tid {
                    return false;
                }
                if !status_f.is_empty() && status_f != "__all__" && t.status != status_f {
                    return false;
                }
                if !kw.is_empty()
                    && !t.name.to_ascii_lowercase().contains(&kw)
                    && !t.framework_name.to_ascii_lowercase().contains(&kw)
                {
                    return false;
                }
                if fs == "pending_handle" {
                    let req = st
                        .projects
                        .get(&t.project_id)
                        .map(|p| p.require_failure_handling)
                        .unwrap_or(true);
                    if !req || !domain::task_needs_failure_triage(t) {
                        return false;
                    }
                    if let Some(fa) = st.failure_analyses.get(&t.id) {
                        if matches!(fa.status.as_str(), "resolved" | "ignored") {
                            return false;
                        }
                    }
                } else if fs == "handled" {
                    if !domain::task_needs_failure_triage(t) {
                        return false;
                    }
                    let handled = st
                        .failure_analyses
                        .get(&t.id)
                        .is_some_and(|fa| matches!(fa.status.as_str(), "resolved" | "ignored"));
                    if !handled {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();

        filtered.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        let total = filtered.len();
        let start = (page - 1).saturating_mul(page_size);
        let mut items: Vec<domain::Task> = if start >= total {
            Vec::new()
        } else {
            filtered[start..(start + page_size).min(total)].to_vec()
        };
        if query.compact {
            for t in &mut items {
                t.description.clear();
                t.params.clear();
                t.extra_cli_args.clear();
                t.template_pre_clone_script.clear();
                t.template_pre_clone_shell.clear();
                t.template_pre_clone_output.clear();
                t.setup_script.clear();
                t.setup_shell.clear();
                t.setup_env.clear();
                t.teardown_script.clear();
                t.teardown_shell.clear();
                t.teardown_env.clear();
                t.retry_targets.clear();
                t.coordinator_info = Default::default();
            }
        }
        let mut failure_analyses = HashMap::new();
        for t in &items {
            if let Some(fa) = st.failure_analyses.get(&t.id) {
                failure_analyses.insert(t.id.clone(), fa.clone());
            }
        }
        Ok(domain::TaskPageResult {
            items,
            total,
            page,
            page_size,
            active_count,
            failure_analyses,
        })
    }

    async fn list_tasks_by_template(&self, template_id: &str) -> StoreResult<Vec<domain::Task>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st
            .tasks
            .values()
            .filter(|t| t.template_id == template_id)
            .cloned()
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        Ok(out)
    }

    async fn register_cases(
        &self,
        task_id: &str,
        items: &[domain::CaseResult],
        is_final: bool,
    ) -> StoreResult<(usize, usize, String)> {
        let mut st = self.state.write().unwrap();
        let Some(existing_task) = st.tasks.get(task_id) else {
            return Err(StoreError::NotFound);
        };
        if domain::is_terminal_task_status(&existing_task.status) {
            return Err(StoreError::Conflict);
        }
        let now = Utc::now();
        let mut registered = 0;
        let mut new_ids = Vec::new();
        {
            let bucket = st.cases.entry(task_id.to_string()).or_default();
            for item in items {
                if bucket.contains_key(&item.case_id) {
                    continue;
                }
                let mut c = item.clone();
                c.task_id = task_id.to_string();
                c.status = "pending".to_string();
                c.updated_at = now;
                new_ids.push(c.case_id.clone());
                bucket.insert(c.case_id.clone(), c);
                registered += 1;
            }
        }
        st.case_order
            .entry(task_id.to_string())
            .or_default()
            .extend(new_ids);
        let total = st.cases.get(task_id).map(|b| b.len()).unwrap_or(0);
        let task = st.tasks.get_mut(task_id).unwrap();
        task.total_cases = total as i32;
        if is_final {
            task.queue_state = if total == 0 { "empty" } else { "ready" }.to_string();
        } else if task.queue_state.is_empty() || task.queue_state == "none" {
            task.queue_state = "collecting".to_string();
        }
        task.updated_at = now;
        Ok((registered, total, task.queue_state.clone()))
    }

    async fn claim_batch(
        &self,
        task_id: &str,
        allocation_id: &str,
        machine_code: &str,
        max_batch_size: usize,
        lease_ttl: Duration,
    ) -> StoreResult<domain::BatchClaimResult> {
        let mut st = self.state.write().unwrap();
        let (task_status, queue_state, parallelism) = {
            let task = st.tasks.get(task_id).ok_or(StoreError::NotFound)?;
            (
                task.status.clone(),
                task.queue_state.clone(),
                task.parallelism,
            )
        };
        if queue_state == "collecting" {
            return Ok(domain::BatchClaimResult {
                task_id: task_id.to_string(),
                state: "collecting".to_string(),
                retry_after_ms: 1000,
                ..Default::default()
            });
        }
        if queue_state == "empty" || domain::is_terminal_task_status(&task_status) {
            return Ok(domain::BatchClaimResult {
                task_id: task_id.to_string(),
                state: "exhausted".to_string(),
                ..Default::default()
            });
        }

        let now = Utc::now();
        let order = st.case_order.get(task_id).cloned().unwrap_or_default();
        let mut pending_ids = Vec::new();
        if let Some(bucket) = st.cases.get_mut(task_id) {
            for cid in &order {
                if let Some(c) = bucket.get_mut(cid) {
                    if !c.lease_batch_id.is_empty()
                        && c.lease_expires_at.is_some_and(|exp| now > exp)
                        && domain::case_status_rank(&c.status) < 2
                    {
                        c.status = "pending".to_string();
                        c.lease_batch_id.clear();
                        c.lease_allocation_id.clear();
                        c.lease_claimed_at = None;
                        c.lease_expires_at = None;
                        c.updated_at = now;
                    }
                    if c.status == "pending" && c.lease_batch_id.is_empty() {
                        pending_ids.push(cid.clone());
                    }
                }
            }
        }

        if pending_ids.is_empty() {
            return Ok(domain::BatchClaimResult {
                task_id: task_id.to_string(),
                state: "exhausted".to_string(),
                remaining_pending: 0,
                ..Default::default()
            });
        }

        let mut limit = if max_batch_size == 0 {
            10
        } else {
            max_batch_size
        };
        let parallel = parallelism.max(1) as usize;
        if parallel > 1 && pending_ids.len() < limit * parallel {
            let adaptive = pending_ids.len().div_ceil(parallel);
            if adaptive < limit {
                limit = adaptive;
            }
        }
        limit = limit.max(1).min(pending_ids.len());

        let batch_id = Uuid::new_v4().to_string();
        let expires_at =
            now + ChronoDuration::from_std(lease_ttl).unwrap_or(ChronoDuration::seconds(600));
        let mut claimed = Vec::with_capacity(limit);
        if let Some(bucket) = st.cases.get_mut(task_id) {
            for cid in pending_ids.iter().take(limit) {
                if let Some(c) = bucket.get_mut(cid) {
                    c.lease_batch_id = batch_id.clone();
                    c.lease_allocation_id = allocation_id.to_string();
                    c.lease_claimed_at = Some(now);
                    c.lease_expires_at = Some(expires_at);
                    c.attempt += 1;
                    c.machine_code = machine_code.to_string();
                    c.updated_at = now;
                    claimed.push(domain::ClaimedCaseItem {
                        case_id: c.case_id.clone(),
                        case_key: c.case_key.clone(),
                        display_name: c.display_name.clone(),
                        attempt: c.attempt,
                    });
                }
            }
        }

        if let Some(task) = st.tasks.get_mut(task_id) {
            if matches!(task.status.as_str(), "queued" | "preparing" | "collecting") {
                task.status = "running".to_string();
                if task.started_at.is_none() {
                    task.started_at = Some(now);
                }
                task.updated_at = now;
            }
        }

        Ok(domain::BatchClaimResult {
            task_id: task_id.to_string(),
            state: "claimed".to_string(),
            batch_id,
            lease_expires_at: Some(expires_at),
            remaining_pending: (pending_ids.len() - claimed.len()) as i32,
            cases: claimed,
            retry_after_ms: 0,
        })
    }

    async fn heartbeat_batch(
        &self,
        task_id: &str,
        batch_id: &str,
        allocation_id: &str,
        extend_ttl: Duration,
        watchdog: domain::BatchWatchdogLimits,
    ) -> StoreResult<domain::BatchHeartbeatResult> {
        let mut st = self.state.write().unwrap();
        let task = st.tasks.get(task_id).ok_or(StoreError::NotFound)?;
        if domain::is_terminal_task_status(&task.status) {
            return Ok(domain::BatchHeartbeatResult {
                batch_id: batch_id.to_string(),
                revoked: true,
                revoke_reason: "task_terminal".to_string(),
                ..Default::default()
            });
        }

        let order = st.case_order.get(task_id).cloned().unwrap_or_default();
        let now = Utc::now();
        let mut batch_cases = Vec::new();
        if let Some(bucket) = st.cases.get(task_id) {
            for cid in &order {
                if let Some(c) = bucket.get(cid) {
                    if c.lease_batch_id != batch_id {
                        continue;
                    }
                    if !allocation_id.is_empty() && c.lease_allocation_id != allocation_id {
                        return Ok(domain::BatchHeartbeatResult {
                            batch_id: batch_id.to_string(),
                            revoked: true,
                            revoke_reason: "allocation_mismatch".to_string(),
                            ..Default::default()
                        });
                    }
                    batch_cases.push(c.clone());
                }
            }
        }
        if batch_cases.is_empty() {
            return Ok(domain::BatchHeartbeatResult {
                batch_id: batch_id.to_string(),
                revoked: true,
                revoke_reason: "batch_not_found".to_string(),
                ..Default::default()
            });
        }

        let (triggered, reason, message) =
            domain::evaluate_batch_watchdog(now, &batch_cases, watchdog);
        if triggered {
            return Ok(domain::BatchHeartbeatResult {
                batch_id: batch_id.to_string(),
                revoked: true,
                revoke_reason: reason,
                revoke_message: message,
                ..Default::default()
            });
        }

        let next_expiry =
            now + ChronoDuration::from_std(extend_ttl).unwrap_or(ChronoDuration::seconds(600));
        if let Some(bucket) = st.cases.get_mut(task_id) {
            for c in &batch_cases {
                if domain::case_status_rank(&c.status) < 2 {
                    if let Some(stored) = bucket.get_mut(&c.case_id) {
                        stored.lease_expires_at = Some(next_expiry);
                    }
                }
            }
        }
        Ok(domain::BatchHeartbeatResult {
            batch_id: batch_id.to_string(),
            lease_expires_at: Some(next_expiry),
            revoked: false,
            ..Default::default()
        })
    }

    async fn settle_batch(
        &self,
        task_id: &str,
        batch_id: &str,
        input: &domain::BatchSettleInput,
    ) -> StoreResult<(domain::BatchSettleResult, domain::TaskCaseSummary)> {
        let mut st = self.state.write().unwrap();
        if !st.tasks.contains_key(task_id) {
            return Err(StoreError::NotFound);
        }
        let order = st.case_order.get(task_id).cloned().unwrap_or_default();
        let now = Utc::now();

        let batch_cases: Vec<domain::CaseResult> = st
            .cases
            .get(task_id)
            .map(|bucket| {
                order
                    .iter()
                    .filter_map(|cid| bucket.get(cid))
                    .filter(|c| c.lease_batch_id == batch_id)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        let (completed, blame_error, requeue_pending) =
            domain::split_batch_for_settle(&batch_cases, &input.error_type);

        let err_type = if input.error_type.trim().is_empty() {
            "worker_process_failed"
        } else {
            input.error_type.trim()
        };
        let err_msg = if input.error_message.trim().is_empty() {
            if input.exit_code.is_some() {
                "批次进程异常退出"
            } else {
                "批次进程异常中断"
            }
        } else {
            input.error_message.trim()
        };

        let bucket = st.cases.entry(task_id.to_string()).or_default();
        for mut c in completed.iter().cloned() {
            c.lease_batch_id.clear();
            c.lease_allocation_id.clear();
            c.lease_claimed_at = None;
            c.lease_expires_at = None;
            bucket.insert(c.case_id.clone(), c);
        }
        for mut c in blame_error.iter().cloned() {
            c.status = "error".to_string();
            c.error_type = err_type.to_string();
            c.error_message = err_msg.to_string();
            if c.started_at.is_none() {
                c.started_at = c.lease_claimed_at;
            }
            c.completed_at = Some(now);
            c.normalize_execution_time();
            c.lease_batch_id.clear();
            c.lease_allocation_id.clear();
            c.lease_claimed_at = None;
            c.lease_expires_at = None;
            c.updated_at = now;
            bucket.insert(c.case_id.clone(), c);
        }
        for mut c in requeue_pending.iter().cloned() {
            c.status = "pending".to_string();
            c.started_at = None;
            c.completed_at = None;
            c.execution_time = None;
            c.lease_batch_id.clear();
            c.lease_allocation_id.clear();
            c.lease_claimed_at = None;
            c.lease_expires_at = None;
            c.updated_at = now;
            bucket.insert(c.case_id.clone(), c);
        }

        let summary = summarize_case_iter(bucket.values());
        Ok((
            domain::BatchSettleResult {
                batch_id: batch_id.to_string(),
                errored_cases: blame_error.len() as i32,
                requeued_cases: requeue_pending.len() as i32,
                completed_cases: completed.len() as i32,
            },
            summary,
        ))
    }

    async fn release_batch(
        &self,
        task_id: &str,
        batch_id: &str,
        only_unfinished: bool,
    ) -> StoreResult<usize> {
        let mut st = self.state.write().unwrap();
        if !st.tasks.contains_key(task_id) {
            return Err(StoreError::NotFound);
        }
        let now = Utc::now();
        let mut requeued = 0;
        if let Some(bucket) = st.cases.get_mut(task_id) {
            for c in bucket.values_mut() {
                if c.lease_batch_id != batch_id {
                    continue;
                }
                if only_unfinished && domain::case_status_rank(&c.status) >= 2 {
                    continue;
                }
                c.status = "pending".to_string();
                c.started_at = None;
                c.completed_at = None;
                c.execution_time = None;
                c.lease_batch_id.clear();
                c.lease_allocation_id.clear();
                c.lease_expires_at = None;
                c.updated_at = now;
                requeued += 1;
            }
        }
        Ok(requeued)
    }

    async fn release_allocation_batches(
        &self,
        task_id: &str,
        allocation_id: &str,
    ) -> StoreResult<usize> {
        let mut st = self.state.write().unwrap();
        if !st.tasks.contains_key(task_id) {
            return Err(StoreError::NotFound);
        }
        let now = Utc::now();
        let mut requeued = 0;
        if let Some(bucket) = st.cases.get_mut(task_id) {
            for c in bucket.values_mut() {
                if c.lease_allocation_id != allocation_id {
                    continue;
                }
                if domain::case_status_rank(&c.status) >= 2 {
                    continue;
                }
                c.status = "pending".to_string();
                c.started_at = None;
                c.completed_at = None;
                c.execution_time = None;
                c.lease_batch_id.clear();
                c.lease_allocation_id.clear();
                c.lease_expires_at = None;
                c.updated_at = now;
                requeued += 1;
            }
        }
        Ok(requeued)
    }

    async fn batch_upsert_cases(
        &self,
        task_id: &str,
        items: &[domain::CaseResult],
    ) -> StoreResult<(usize, usize, domain::TaskCaseSummary)> {
        let mut st = self.state.write().unwrap();
        if !st.tasks.contains_key(task_id) {
            return Err(StoreError::NotFound);
        }
        let now = Utc::now();
        let mut upserted = 0;
        let mut ignored = 0;
        let mut new_ids = Vec::new();
        {
            let bucket = st.cases.entry(task_id.to_string()).or_default();
            for raw in items {
                let mut item = raw.clone();
                if let Some(existing) = bucket.get(&item.case_id) {
                    if !domain::can_transition_case_status(&existing.status, &item.status) {
                        ignored += 1;
                        continue;
                    }
                    if item.attempt == 0 {
                        item.attempt = existing.attempt;
                    }
                    if item.lease_batch_id.is_empty() {
                        item.lease_batch_id = existing.lease_batch_id.clone();
                    }
                    if item.lease_allocation_id.is_empty() {
                        item.lease_allocation_id = existing.lease_allocation_id.clone();
                    }
                    if item.lease_claimed_at.is_none() {
                        item.lease_claimed_at = existing.lease_claimed_at;
                    }
                    if item.lease_expires_at.is_none() {
                        item.lease_expires_at = existing.lease_expires_at;
                    }
                    if item.display_name.is_empty() {
                        item.display_name = existing.display_name.clone();
                    }
                    if item.execution_time.is_none() {
                        item.execution_time = existing.execution_time;
                    }
                    if existing.started_at.is_some() {
                        item.started_at = existing.started_at;
                    }
                    if item.completed_at.is_none() {
                        item.completed_at = existing.completed_at;
                    }
                    if item.error_message.is_empty() {
                        item.error_message = existing.error_message.clone();
                    }
                    if item.error_type.is_empty() {
                        item.error_type = existing.error_type.clone();
                    }
                    if item.stack_trace.is_empty() {
                        item.stack_trace = existing.stack_trace.clone();
                    }
                    if item.output.is_empty() {
                        item.output = existing.output.clone();
                    }
                    if item.machine_code.is_empty() {
                        item.machine_code = existing.machine_code.clone();
                    }
                } else {
                    new_ids.push(item.case_id.clone());
                }
                if domain::case_status_rank(&item.status) >= 2 {
                    item.lease_expires_at = None;
                }
                item.normalize_execution_time();
                item.task_id = task_id.to_string();
                item.updated_at = now;
                bucket.insert(item.case_id.clone(), item);
                upserted += 1;
            }
        }
        st.case_order
            .entry(task_id.to_string())
            .or_default()
            .extend(new_ids);
        let summary = st
            .cases
            .get(task_id)
            .map(|b| summarize_case_iter(b.values()))
            .unwrap_or_default();
        Ok((upserted, ignored, summary))
    }

    async fn summarize_task_cases(&self, task_id: &str) -> StoreResult<domain::TaskCaseSummary> {
        let st = self.state.read().unwrap();
        Ok(st
            .cases
            .get(task_id)
            .map(|b| summarize_case_iter(b.values()))
            .unwrap_or_default())
    }

    async fn list_cases_by_task(&self, task_id: &str) -> StoreResult<Vec<domain::CaseResult>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st
            .cases
            .get(task_id)
            .map(|b| b.values().cloned().collect())
            .unwrap_or_default();
        out.sort_by(|a, b| a.case_key.cmp(&b.case_key));
        Ok(out)
    }

    async fn list_cases_by_task_page(
        &self,
        task_id: &str,
        query: &domain::CasePageQuery,
    ) -> StoreResult<domain::CasePageResult> {
        let st = self.state.read().unwrap();
        let page = query.page.max(1);
        let page_size = query.page_size.clamp(1, 200);
        let mc = query.machine_code.trim();
        let status_f = query.status.trim();
        let kw = query.keyword.trim().to_ascii_lowercase();

        let order = st.case_order.get(task_id);
        let bucket = st.cases.get(task_id);
        let mut all: Vec<domain::CaseResult> = match (order, bucket) {
            (Some(ord), Some(b)) => ord.iter().filter_map(|cid| b.get(cid).cloned()).collect(),
            (None, Some(b)) => {
                let mut v: Vec<_> = b.values().cloned().collect();
                v.sort_by(|a, b| a.case_key.cmp(&b.case_key));
                v
            }
            _ => Vec::new(),
        };

        let mut machine_set = BTreeSet::new();
        for c in &all {
            if !c.machine_code.is_empty() {
                machine_set.insert(c.machine_code.clone());
            }
        }
        all.retain(|c| {
            if !mc.is_empty() && mc != "__all__" && c.machine_code != mc {
                return false;
            }
            if !status_f.is_empty() && status_f != "__all__" && c.status != status_f {
                return false;
            }
            if !kw.is_empty() {
                let hay =
                    format!("{} {} {}", c.case_key, c.display_name, c.case_id).to_ascii_lowercase();
                if !hay.contains(&kw) {
                    return false;
                }
            }
            true
        });

        let total = all.len();
        let start = (page - 1).saturating_mul(page_size);
        let items = if start >= total {
            Vec::new()
        } else {
            all[start..(start + page_size).min(total)].to_vec()
        };
        Ok(domain::CasePageResult {
            items,
            total,
            page,
            page_size,
            machine_codes: machine_set.into_iter().collect(),
        })
    }

    // --- Shards ---

    async fn save_shard(
        &self,
        mut meta: domain::ShardMeta,
        payload: &[u8],
    ) -> StoreResult<domain::ShardMeta> {
        let mut st = self.state.write().unwrap();
        if !st.tasks.contains_key(&meta.task_id) {
            return Err(StoreError::NotFound);
        }
        meta.size_bytes = payload.len() as i64;
        meta.created_at = Utc::now();
        let bucket = st.shards.entry(meta.task_id.clone()).or_default();
        bucket.insert(
            meta.shard_id.clone(),
            StoredShard {
                meta: meta.clone(),
                payload: payload.to_vec(),
            },
        );
        Ok(meta)
    }

    async fn list_shards(&self, task_id: &str, kind: &str) -> StoreResult<Vec<domain::ShardMeta>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st
            .shards
            .get(task_id)
            .map(|b| {
                b.values()
                    .filter(|item| kind.is_empty() || item.meta.kind.eq_ignore_ascii_case(kind))
                    .map(|item| item.meta.clone())
                    .collect()
            })
            .unwrap_or_default();
        out.sort_by_key(|a| a.created_at);
        Ok(out)
    }

    async fn get_shard(
        &self,
        task_id: &str,
        shard_id: &str,
    ) -> StoreResult<(domain::ShardMeta, Vec<u8>)> {
        let st = self.state.read().unwrap();
        let item = st
            .shards
            .get(task_id)
            .and_then(|b| b.get(shard_id))
            .ok_or(StoreError::NotFound)?;
        Ok((item.meta.clone(), item.payload.clone()))
    }

    // --- Run Tokens ---

    async fn create_run_token(&self, tok: domain::RunToken) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        st.tokens.insert(tok.token_hash.clone(), tok);
        Ok(())
    }

    async fn get_run_token_by_hash(&self, token_hash: &str) -> StoreResult<domain::RunToken> {
        let st = self.state.read().unwrap();
        st.tokens
            .get(token_hash)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn revoke_run_tokens_by_task(&self, task_id: &str, reason: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        let now = Utc::now();
        for tok in st.tokens.values_mut() {
            if tok.task_id == task_id && tok.revoked_at.is_none() {
                tok.revoked_at = Some(now);
                tok.revoke_reason = reason.to_string();
            }
        }
        Ok(())
    }

    async fn revoke_run_tokens_by_allocation(
        &self,
        allocation_id: &str,
        reason: &str,
    ) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        let now = Utc::now();
        for tok in st.tokens.values_mut() {
            if tok.allocation_id == allocation_id && tok.revoked_at.is_none() {
                tok.revoked_at = Some(now);
                tok.revoke_reason = reason.to_string();
            }
        }
        Ok(())
    }

    // --- Logs ---

    async fn append_log_batch(&self, batch: domain::LogBatch) -> StoreResult<i64> {
        let (ack, _) = self.append_log_batch_returning(batch).await?;
        Ok(ack)
    }

    async fn append_log_batch_returning(
        &self,
        mut batch: domain::LogBatch,
    ) -> StoreResult<(i64, Option<domain::LogBatch>)> {
        if batch.items.is_empty() {
            return Ok((0, None));
        }
        let mut st = self.state.write().unwrap();
        let start_seq = batch.items.first().map(|i| i.sequence).unwrap_or(0);
        let end_seq = batch.items.last().map(|i| i.sequence).unwrap_or(0);
        let max_seq = st.log_max_seq.entry(batch.session_id.clone()).or_insert(0);
        for item in &batch.items {
            if item.sequence > *max_seq {
                *max_seq = item.sequence;
            }
        }
        let ack = *max_seq;
        if !batch.session_id.is_empty()
            && !st
                .log_dedup
                .insert((batch.session_id.clone(), start_seq, end_seq))
        {
            return Ok((ack, None));
        }
        st.log_next_id += 1;
        batch.id = st.log_next_id;
        st.logs_by_task
            .entry(batch.task_id.clone())
            .or_default()
            .push(batch.clone());
        Ok((ack, Some(batch)))
    }

    async fn list_logs_by_task(&self, task_id: &str) -> StoreResult<Vec<domain::LogBatch>> {
        let st = self.state.read().unwrap();
        Ok(st.logs_by_task.get(task_id).cloned().unwrap_or_default())
    }

    async fn query_logs_by_task(
        &self,
        task_id: &str,
        query: &domain::LogQuery,
    ) -> StoreResult<domain::LogPageResult> {
        let st = self.state.read().unwrap();
        let all = st.logs_by_task.get(task_id).cloned().unwrap_or_default();
        let mut machine_set = BTreeSet::new();
        for b in &all {
            if !b.machine_code.is_empty() {
                machine_set.insert(b.machine_code.clone());
            }
        }
        let mc = query.machine_code.trim();
        let filtered: Vec<domain::LogBatch> = if !mc.is_empty() && mc != "__all__" {
            all.into_iter().filter(|b| b.machine_code == mc).collect()
        } else {
            all
        };
        let total_batches = filtered.len();
        let mut has_more_before = false;
        let items: Vec<domain::LogBatch> = if let Some(after_id) = query.after_id {
            let lim = query.limit.unwrap_or(500).clamp(1, 2000);
            filtered
                .into_iter()
                .filter(|b| b.id > after_id)
                .take(lim)
                .collect()
        } else if let Some(before_id) = query.before_id {
            let lim = query.limit.unwrap_or(200).clamp(1, 2000);
            let earlier: Vec<_> = filtered.into_iter().filter(|b| b.id < before_id).collect();
            if earlier.len() > lim {
                has_more_before = true;
                earlier[earlier.len() - lim..].to_vec()
            } else {
                earlier
            }
        } else if let Some(tail) = query.tail {
            let lim = tail.clamp(1, 2000);
            if filtered.len() > lim {
                has_more_before = true;
                filtered[filtered.len() - lim..].to_vec()
            } else {
                filtered
            }
        } else if let Some(lim) = query.limit {
            filtered.into_iter().take(lim.clamp(1, 5000)).collect()
        } else {
            filtered
        };
        let first_id = items.first().map(|b| b.id);
        let last_id = items.last().map(|b| b.id);
        Ok(domain::LogPageResult {
            items,
            total_batches,
            first_id,
            last_id,
            has_more_before,
            machine_codes: machine_set.into_iter().collect(),
        })
    }

    async fn prune_expired_log_batches(
        &self,
        before: chrono::DateTime<chrono::Utc>,
    ) -> StoreResult<u64> {
        let mut st = self.state.write().unwrap();
        let mut removed = 0u64;
        for batches in st.logs_by_task.values_mut() {
            let before_len = batches.len();
            batches.retain(|b| {
                b.items
                    .last()
                    .map(|i| i.timestamp >= before)
                    .unwrap_or(true)
            });
            removed += (before_len - batches.len()) as u64;
        }
        st.logs_by_task.retain(|_, v| !v.is_empty());
        Ok(removed)
    }

    // --- Git Credentials ---

    async fn create_git_credential(
        &self,
        mut cred: domain::GitCredential,
    ) -> StoreResult<domain::GitCredential> {
        let mut st = self.state.write().unwrap();
        if st
            .git_credentials
            .values()
            .any(|c| c.name.eq_ignore_ascii_case(&cred.name))
        {
            return Err(StoreError::Conflict);
        }
        let now = Utc::now();
        cred.has_secret = !cred.secret_ciphertext.is_empty();
        cred.created_at = now;
        cred.updated_at = now;
        st.git_credentials.insert(cred.id.clone(), cred.clone());
        Ok(cred)
    }

    async fn get_git_credential(&self, id: &str) -> StoreResult<domain::GitCredential> {
        let st = self.state.read().unwrap();
        st.git_credentials
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn list_git_credentials(&self) -> StoreResult<Vec<domain::GitCredential>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st.git_credentials.values().cloned().collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    async fn delete_git_credential(&self, id: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        st.git_credentials
            .remove(id)
            .map(|_| ())
            .ok_or(StoreError::NotFound)
    }

    // --- Notification Webhooks ---

    async fn create_webhook(
        &self,
        mut hook: domain::NotificationWebhook,
    ) -> StoreResult<domain::NotificationWebhook> {
        let mut st = self.state.write().unwrap();
        let now = Utc::now();
        hook.created_at = now;
        hook.updated_at = now;
        st.webhooks.insert(hook.id.clone(), hook.clone());
        Ok(hook)
    }

    async fn update_webhook(
        &self,
        mut hook: domain::NotificationWebhook,
    ) -> StoreResult<domain::NotificationWebhook> {
        let mut st = self.state.write().unwrap();
        let created_at = st
            .webhooks
            .get(&hook.id)
            .ok_or(StoreError::NotFound)?
            .created_at;
        hook.created_at = created_at;
        hook.updated_at = Utc::now();
        st.webhooks.insert(hook.id.clone(), hook.clone());
        Ok(hook)
    }

    async fn get_webhook(&self, id: &str) -> StoreResult<domain::NotificationWebhook> {
        let st = self.state.read().unwrap();
        st.webhooks.get(id).cloned().ok_or(StoreError::NotFound)
    }

    async fn list_webhooks(&self) -> StoreResult<Vec<domain::NotificationWebhook>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st.webhooks.values().cloned().collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        Ok(out)
    }

    async fn delete_webhook(&self, id: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        st.webhooks
            .remove(id)
            .map(|_| ())
            .ok_or(StoreError::NotFound)
    }

    // --- Task Templates ---

    async fn create_template(
        &self,
        mut tpl: domain::TaskTemplate,
    ) -> StoreResult<domain::TaskTemplate> {
        let mut st = self.state.write().unwrap();
        if st
            .templates
            .values()
            .any(|t| t.name.eq_ignore_ascii_case(&tpl.name))
        {
            return Err(StoreError::Conflict);
        }
        let now = Utc::now();
        tpl.created_at = now;
        tpl.updated_at = now;
        st.templates.insert(tpl.id.clone(), tpl.clone());
        Ok(tpl)
    }

    async fn update_template(
        &self,
        mut tpl: domain::TaskTemplate,
    ) -> StoreResult<domain::TaskTemplate> {
        let mut st = self.state.write().unwrap();
        let created_at = st
            .templates
            .get(&tpl.id)
            .ok_or(StoreError::NotFound)?
            .created_at;
        if st
            .templates
            .iter()
            .any(|(id, t)| id != &tpl.id && t.name.eq_ignore_ascii_case(&tpl.name))
        {
            return Err(StoreError::Conflict);
        }
        tpl.created_at = created_at;
        tpl.updated_at = Utc::now();
        st.templates.insert(tpl.id.clone(), tpl.clone());
        Ok(tpl)
    }

    async fn get_template(&self, id: &str) -> StoreResult<domain::TaskTemplate> {
        let st = self.state.read().unwrap();
        st.templates.get(id).cloned().ok_or(StoreError::NotFound)
    }

    async fn list_templates(&self) -> StoreResult<Vec<domain::TaskTemplate>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st.templates.values().cloned().collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    async fn delete_template(&self, id: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        st.templates
            .remove(id)
            .map(|_| ())
            .ok_or(StoreError::NotFound)
    }

    // --- Failure Analysis ---

    async fn upsert_failure_analysis(
        &self,
        mut fa: domain::FailureAnalysis,
    ) -> StoreResult<domain::FailureAnalysis> {
        let mut st = self.state.write().unwrap();
        let now = Utc::now();
        fa.created_at = st
            .failure_analyses
            .get(&fa.task_id)
            .map(|e| e.created_at)
            .unwrap_or(now);
        fa.updated_at = now;
        st.failure_analyses.insert(fa.task_id.clone(), fa.clone());
        Ok(fa)
    }

    async fn get_failure_analysis(&self, task_id: &str) -> StoreResult<domain::FailureAnalysis> {
        let st = self.state.read().unwrap();
        st.failure_analyses
            .get(task_id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn list_failure_analyses(&self) -> StoreResult<Vec<domain::FailureAnalysis>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st.failure_analyses.values().cloned().collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        Ok(out)
    }

    async fn compute_analytics_overview(
        &self,
        days: i32,
        project_id: &str,
    ) -> StoreResult<domain::AnalyticsOverview> {
        let st = self.state.read().unwrap();
        let days = if days <= 0 {
            14
        } else if days > 90 {
            90
        } else {
            days
        };
        let now = Utc::now();
        let today_start = Utc
            .with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
            .single()
            .unwrap_or(now);
        let start_day = today_start - ChronoDuration::days((days - 1) as i64);

        let mut trend_map: HashMap<String, domain::DailyTrendPoint> = HashMap::new();
        let mut ordered_dates = Vec::with_capacity(days as usize);
        for i in 0..days {
            let d = (start_day + ChronoDuration::days(i as i64))
                .format("%Y-%m-%d")
                .to_string();
            trend_map.insert(
                d.clone(),
                domain::DailyTrendPoint {
                    date: d.clone(),
                    ..Default::default()
                },
            );
            ordered_dates.push(d);
        }

        let mut fw_map: HashMap<String, domain::FrameworkUsageStat> = HashMap::new();
        let project_id = project_id.trim();
        let mut overview = domain::AnalyticsOverview {
            window_days: days,
            ..Default::default()
        };
        let mut window_tasks: Vec<&domain::Task> = Vec::new();

        for task in st.tasks.values() {
            if !project_id.is_empty() && task.project_id != project_id {
                continue;
            }
            if task.created_at < start_day {
                continue;
            }
            overview.total_tasks += 1;
            let date_key = task.created_at.format("%Y-%m-%d").to_string();
            let fw = fw_map
                .entry(task.framework_name.clone())
                .or_insert_with(|| domain::FrameworkUsageStat {
                    framework_name: task.framework_name.clone(),
                    ..Default::default()
                });
            fw.total_tasks += 1;

            if domain::is_terminal_task_status(&task.status) && task.status != "cancelled" {
                overview.completed_tasks += 1;
                overview.total_cases += task.total_cases as i64;
                overview.passed_cases += task.passed_cases as i64;
                overview.failed_cases += (task.failed_cases + task.error_cases) as i64;
                overview.skipped_cases += task.skipped_cases as i64;

                fw.total_cases += task.total_cases as i64;
                fw.passed_cases += task.passed_cases as i64;
                fw.failed_cases += (task.failed_cases + task.error_cases) as i64;
                fw.skipped_cases += task.skipped_cases as i64;

                if let Some(day_pt) = trend_map.get_mut(&date_key) {
                    day_pt.total += 1;
                    day_pt.case_total += task.total_cases;
                    day_pt.case_passed += task.passed_cases;
                    day_pt.case_failed += task.failed_cases + task.error_cases;
                    day_pt.case_skipped += task.skipped_cases;
                }
                let exec_failed =
                    domain::is_task_execution_failed(&task.status, &task.result, task.total_cases);
                if !exec_failed && task.status == "completed" {
                    overview.passed_tasks += 1;
                    fw.passed_tasks += 1;
                    if let Some(day_pt) = trend_map.get_mut(&date_key) {
                        day_pt.passed += 1;
                    }
                } else if task.status == "error"
                    || task.status == "timeout"
                    || (task.total_cases <= 0 && task.result == "error")
                {
                    overview.failed_tasks += 1;
                    if let Some(day_pt) = trend_map.get_mut(&date_key) {
                        day_pt.errored += 1;
                    }
                } else {
                    overview.failed_tasks += 1;
                    if let Some(day_pt) = trend_map.get_mut(&date_key) {
                        day_pt.failed += 1;
                    }
                }
                if domain::task_needs_failure_triage(task) {
                    match st.failure_analyses.get(&task.id) {
                        None => overview.pending_failures += 1,
                        Some(fa) if fa.status == "pending" || fa.status == "in_progress" => {
                            overview.pending_failures += 1;
                        }
                        _ => {}
                    }
                }
            }
            window_tasks.push(task);
        }

        let round1 = |v: f64| (v * 10.0).round() / 10.0;
        let eligible_cases = (overview.total_cases - overview.skipped_cases).max(0);
        overview.case_pass_rate = domain::compute_case_pass_rate(
            overview.total_cases,
            overview.passed_cases,
            overview.skipped_cases,
        );
        if eligible_cases > 0 {
            overview.task_pass_rate = overview.case_pass_rate;
        } else if overview.completed_tasks > 0 {
            overview.task_pass_rate =
                round1(overview.passed_tasks as f64 * 100.0 / overview.completed_tasks as f64);
        }

        window_tasks.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        window_tasks.truncate(120);

        struct CaseAgg {
            display_name: String,
            total: i32,
            passed: i32,
            failed: i32,
            last_failed_at: Option<DateTime<Utc>>,
            last_task_id: String,
        }
        let mut case_stats: HashMap<String, CaseAgg> = HashMap::new();
        for task in window_tasks {
            if !task.framework_snapshot.capabilities.case_results {
                continue;
            }
            let Some(bucket) = st.cases.get(&task.id) else {
                continue;
            };
            for c in bucket.values() {
                if c.status != "passed" && c.status != "failed" && c.status != "error" {
                    continue;
                }
                let agg = case_stats
                    .entry(c.case_key.clone())
                    .or_insert_with(|| CaseAgg {
                        display_name: c.display_name.clone(),
                        total: 0,
                        passed: 0,
                        failed: 0,
                        last_failed_at: None,
                        last_task_id: String::new(),
                    });
                if agg.display_name.is_empty() && !c.display_name.is_empty() {
                    agg.display_name = c.display_name.clone();
                }
                agg.total += 1;
                if c.status == "passed" {
                    agg.passed += 1;
                } else {
                    agg.failed += 1;
                    let ts = c.completed_at.unwrap_or(task.created_at);
                    if agg.last_failed_at.is_none_or(|prev| ts > prev) {
                        agg.last_failed_at = Some(ts);
                        agg.last_task_id = task.id.clone();
                    }
                }
            }
        }

        overview.daily_trends = ordered_dates
            .into_iter()
            .filter_map(|d| trend_map.remove(&d))
            .map(|mut pt| {
                let day_eligible = (pt.case_total as i64 - pt.case_skipped as i64).max(0);
                pt.case_pass_rate = domain::compute_case_pass_rate(
                    pt.case_total as i64,
                    pt.case_passed as i64,
                    pt.case_skipped as i64,
                );
                if day_eligible > 0 {
                    pt.pass_rate = pt.case_pass_rate;
                } else if pt.total > 0 {
                    pt.pass_rate = round1(pt.passed as f64 * 100.0 / pt.total as f64);
                }
                pt
            })
            .collect();

        let mut fw_list: Vec<domain::FrameworkUsageStat> = fw_map
            .into_values()
            .map(|mut item| {
                let fw_eligible = (item.total_cases - item.skipped_cases).max(0);
                item.case_pass_rate = domain::compute_case_pass_rate(
                    item.total_cases,
                    item.passed_cases,
                    item.skipped_cases,
                );
                if fw_eligible > 0 {
                    item.pass_rate = item.case_pass_rate;
                } else if item.total_tasks > 0 {
                    item.pass_rate =
                        round1(item.passed_tasks as f64 * 100.0 / item.total_tasks as f64);
                }
                item
            })
            .collect();
        fw_list.sort_by_key(|a| std::cmp::Reverse(a.total_tasks));
        overview.framework_breakdown = fw_list;

        let mut flaky: Vec<domain::FlakyCaseStat> = case_stats
            .into_iter()
            .filter(|(_, agg)| agg.passed > 0 && agg.failed > 0)
            .map(|(key, agg)| domain::FlakyCaseStat {
                case_key: key,
                display_name: agg.display_name,
                total_runs: agg.total,
                passed_runs: agg.passed,
                failed_runs: agg.failed,
                failure_rate: round1(agg.failed as f64 * 100.0 / agg.total as f64),
                last_failed_at: agg.last_failed_at,
                last_task_id: agg.last_task_id,
            })
            .collect();
        flaky.sort_by(|a, b| {
            b.failed_runs.cmp(&a.failed_runs).then_with(|| {
                b.failure_rate
                    .partial_cmp(&a.failure_rate)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        });
        flaky.truncate(20);
        overview.flaky_cases = flaky;

        Ok(overview)
    }

    // --- RBAC Users ---

    async fn create_user(&self, mut user: domain::User) -> StoreResult<domain::User> {
        let mut st = self.state.write().unwrap();
        let uname = user.username.trim().to_string();
        if st
            .rbac_users
            .values()
            .any(|u| u.username.eq_ignore_ascii_case(&uname))
        {
            return Err(StoreError::Conflict);
        }
        let now = Utc::now();
        if user.id.trim().is_empty() {
            user.id = Uuid::new_v4().to_string();
        }
        user.username = uname;
        user.created_at = now;
        user.updated_at = now;
        st.rbac_users.insert(user.id.clone(), user.clone());
        Ok(user)
    }

    async fn update_user(&self, mut user: domain::User) -> StoreResult<domain::User> {
        let mut st = self.state.write().unwrap();
        let created_at = st
            .rbac_users
            .get(&user.id)
            .ok_or(StoreError::NotFound)?
            .created_at;
        let uname = user.username.trim().to_string();
        if st
            .rbac_users
            .iter()
            .any(|(id, u)| id != &user.id && u.username.eq_ignore_ascii_case(&uname))
        {
            return Err(StoreError::Conflict);
        }
        user.username = uname;
        user.created_at = created_at;
        user.updated_at = Utc::now();
        st.rbac_users.insert(user.id.clone(), user.clone());
        Ok(user)
    }

    async fn get_user(&self, id: &str) -> StoreResult<domain::User> {
        let st = self.state.read().unwrap();
        st.rbac_users.get(id).cloned().ok_or(StoreError::NotFound)
    }

    async fn get_user_by_username(&self, username: &str) -> StoreResult<domain::User> {
        let st = self.state.read().unwrap();
        let target = username.trim();
        st.rbac_users
            .values()
            .find(|u| u.username.eq_ignore_ascii_case(target))
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn list_users(&self) -> StoreResult<Vec<domain::User>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st.rbac_users.values().cloned().collect();
        out.sort_by(|a, b| {
            b.is_superuser
                .cmp(&a.is_superuser)
                .then_with(|| a.created_at.cmp(&b.created_at))
        });
        Ok(out)
    }

    async fn delete_user(&self, id: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        st.rbac_users
            .remove(id)
            .map(|_| ())
            .ok_or(StoreError::NotFound)
    }

    // --- RBAC Roles ---

    async fn create_role(&self, mut role: domain::Role) -> StoreResult<domain::Role> {
        let mut st = self.state.write().unwrap();
        let code = role.code.trim().to_ascii_lowercase();
        let name = role.name.trim().to_string();
        if st
            .rbac_roles
            .values()
            .any(|r| r.code.eq_ignore_ascii_case(&code) || r.name.eq_ignore_ascii_case(&name))
        {
            return Err(StoreError::Conflict);
        }
        let now = Utc::now();
        if role.id.trim().is_empty() {
            role.id = Uuid::new_v4().to_string();
        }
        role.code = code;
        role.name = name;
        role.created_at = now;
        role.updated_at = now;
        st.rbac_roles.insert(role.id.clone(), role.clone());
        Ok(role)
    }

    async fn update_role(&self, mut role: domain::Role) -> StoreResult<domain::Role> {
        let mut st = self.state.write().unwrap();
        let created_at = st
            .rbac_roles
            .get(&role.id)
            .ok_or(StoreError::NotFound)?
            .created_at;
        let code = role.code.trim().to_ascii_lowercase();
        let name = role.name.trim().to_string();
        if st.rbac_roles.iter().any(|(id, r)| {
            id != &role.id
                && (r.code.eq_ignore_ascii_case(&code) || r.name.eq_ignore_ascii_case(&name))
        }) {
            return Err(StoreError::Conflict);
        }
        role.code = code;
        role.name = name;
        role.created_at = created_at;
        role.updated_at = Utc::now();
        st.rbac_roles.insert(role.id.clone(), role.clone());
        Ok(role)
    }

    async fn get_role(&self, id: &str) -> StoreResult<domain::Role> {
        let st = self.state.read().unwrap();
        st.rbac_roles.get(id).cloned().ok_or(StoreError::NotFound)
    }

    async fn get_role_by_code(&self, code: &str) -> StoreResult<domain::Role> {
        let st = self.state.read().unwrap();
        let target = code.trim();
        st.rbac_roles
            .values()
            .find(|r| r.code.eq_ignore_ascii_case(target))
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn list_roles(&self) -> StoreResult<Vec<domain::Role>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st.rbac_roles.values().cloned().collect();
        out.sort_by(|a, b| {
            b.is_builtin
                .cmp(&a.is_builtin)
                .then_with(|| a.created_at.cmp(&b.created_at))
        });
        Ok(out)
    }

    async fn delete_role(&self, id: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        st.rbac_roles
            .remove(id)
            .map(|_| ())
            .ok_or(StoreError::NotFound)
    }

    // --- API Catalog ---

    async fn sync_api_routes(&self, routes: &[domain::APIRoute]) -> StoreResult<usize> {
        let mut st = self.state.write().unwrap();
        let now = Utc::now();
        let mut next = HashMap::with_capacity(routes.len());
        for raw in routes {
            let mut r = raw.clone();
            let key = r.api_key();
            if let Some(existing) = st.rbac_apis.get(&key) {
                r.id = existing.id.clone();
            } else if r.id.trim().is_empty() {
                r.id = Uuid::new_v4().to_string();
            }
            r.method = r.method.trim().to_ascii_uppercase();
            r.path = r.path.trim().to_string();
            r.updated_at = now;
            next.insert(key, r);
        }
        let len = next.len();
        st.rbac_apis = next;
        Ok(len)
    }

    async fn list_api_routes(&self) -> StoreResult<Vec<domain::APIRoute>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st.rbac_apis.values().cloned().collect();
        out.sort_by(|a, b| {
            a.tags
                .cmp(&b.tags)
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.method.cmp(&b.method))
        });
        Ok(out)
    }

    // --- Casbin Rules ---

    async fn load_casbin_rules(&self) -> StoreResult<Vec<domain::CasbinRule>> {
        let st = self.state.read().unwrap();
        Ok(st.casbin_rules.clone())
    }

    async fn save_casbin_rules(&self, rules: &[domain::CasbinRule]) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        st.casbin_rules = rules.to_vec();
        Ok(())
    }

    async fn add_casbin_rule(&self, rule: domain::CasbinRule) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        if !st.casbin_rules.contains(&rule) {
            st.casbin_rules.push(rule);
        }
        Ok(())
    }

    async fn remove_casbin_rule(&self, rule: domain::CasbinRule) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        st.casbin_rules.retain(|existing| existing != &rule);
        Ok(())
    }

    async fn remove_filtered_casbin_rules(
        &self,
        ptype: &str,
        field_index: usize,
        field_values: &[String],
    ) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        st.casbin_rules.retain(|existing| {
            !casbin_rule_matches_filter(existing, ptype, field_index, field_values)
        });
        Ok(())
    }

    // --- PZAgent Releases & Artifacts ---

    async fn list_agent_releases(&self) -> StoreResult<Vec<domain::AgentRelease>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<domain::AgentRelease> = st
            .agent_releases
            .values()
            .cloned()
            .map(|mut rel| {
                let mut arts: Vec<domain::AgentReleaseArtifact> = st
                    .agent_release_artifacts
                    .values()
                    .filter(|a| a.version == rel.version)
                    .cloned()
                    .collect();
                arts.sort_by(|a, b| a.os.cmp(&b.os).then_with(|| a.arch.cmp(&b.arch)));
                rel.artifacts = arts;
                rel
            })
            .collect();
        out.sort_by(|a, b| domain::compare_semver(&b.version, &a.version));
        Ok(out)
    }

    async fn get_agent_release(&self, version: &str) -> StoreResult<domain::AgentRelease> {
        let st = self.state.read().unwrap();
        let mut rel = st
            .agent_releases
            .get(version)
            .cloned()
            .ok_or(StoreError::NotFound)?;
        let mut arts: Vec<domain::AgentReleaseArtifact> = st
            .agent_release_artifacts
            .values()
            .filter(|a| a.version == rel.version)
            .cloned()
            .collect();
        arts.sort_by(|a, b| a.os.cmp(&b.os).then_with(|| a.arch.cmp(&b.arch)));
        rel.artifacts = arts;
        Ok(rel)
    }

    async fn get_active_agent_release(&self) -> StoreResult<Option<domain::AgentRelease>> {
        let st = self.state.read().unwrap();
        let Some(mut rel) = st.agent_releases.values().find(|r| r.is_active).cloned() else {
            return Ok(None);
        };
        let mut arts: Vec<domain::AgentReleaseArtifact> = st
            .agent_release_artifacts
            .values()
            .filter(|a| a.version == rel.version)
            .cloned()
            .collect();
        arts.sort_by(|a, b| a.os.cmp(&b.os).then_with(|| a.arch.cmp(&b.arch)));
        rel.artifacts = arts;
        Ok(Some(rel))
    }

    async fn upsert_agent_release(
        &self,
        mut release: domain::AgentRelease,
    ) -> StoreResult<domain::AgentRelease> {
        let mut st = self.state.write().unwrap();
        let now = Utc::now();
        if let Some(existing) = st.agent_releases.get(&release.version) {
            release.created_at = existing.created_at;
            if release.published_by.is_empty() {
                release.published_by = existing.published_by.clone();
            }
        } else if release.created_at == DateTime::<Utc>::default() {
            release.created_at = now;
        }
        release.updated_at = now;
        if release.is_active {
            for r in st.agent_releases.values_mut() {
                r.is_active = false;
            }
        }
        let ver = release.version.clone();
        release.artifacts.clear();
        st.agent_releases.insert(ver.clone(), release);
        let mut out = st.agent_releases.get(&ver).cloned().unwrap();
        let mut arts: Vec<_> = st
            .agent_release_artifacts
            .values()
            .filter(|a| a.version == ver)
            .cloned()
            .collect();
        arts.sort_by(|a, b| a.os.cmp(&b.os).then_with(|| a.arch.cmp(&b.arch)));
        out.artifacts = arts;
        Ok(out)
    }

    async fn set_active_agent_release(&self, version: &str) -> StoreResult<domain::AgentRelease> {
        let mut st = self.state.write().unwrap();
        if !st.agent_releases.contains_key(version) {
            return Err(StoreError::NotFound);
        }
        let now = Utc::now();
        for (v, r) in st.agent_releases.iter_mut() {
            r.is_active = v == version;
            if r.is_active {
                r.updated_at = now;
            }
        }
        let mut out = st.agent_releases.get(version).cloned().unwrap();
        let mut arts: Vec<_> = st
            .agent_release_artifacts
            .values()
            .filter(|a| a.version == version)
            .cloned()
            .collect();
        arts.sort_by(|a, b| a.os.cmp(&b.os).then_with(|| a.arch.cmp(&b.arch)));
        out.artifacts = arts;
        Ok(out)
    }

    async fn delete_agent_release(&self, version: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        if st.agent_releases.remove(version).is_none() {
            return Err(StoreError::NotFound);
        }
        st.agent_release_artifacts
            .retain(|_, a| a.version != version);
        Ok(())
    }

    async fn upsert_agent_release_artifact(
        &self,
        mut artifact: domain::AgentReleaseArtifact,
    ) -> StoreResult<domain::AgentReleaseArtifact> {
        let mut st = self.state.write().unwrap();
        if !st.agent_releases.contains_key(&artifact.version) {
            return Err(StoreError::NotFound);
        }
        let id = format!("{}:{}:{}", artifact.version, artifact.os, artifact.arch);
        artifact.id = id.clone();
        if let Some(existing) = st.agent_release_artifacts.get(&id) {
            if artifact.download_count == 0 {
                artifact.download_count = existing.download_count;
            }
        }
        if artifact.uploaded_at == DateTime::<Utc>::default() {
            artifact.uploaded_at = Utc::now();
        }
        st.agent_release_artifacts.insert(id, artifact.clone());
        Ok(artifact)
    }

    async fn get_agent_release_artifact(
        &self,
        version: &str,
        os: &str,
        arch: &str,
    ) -> StoreResult<domain::AgentReleaseArtifact> {
        let st = self.state.read().unwrap();
        let id = format!("{version}:{os}:{arch}");
        st.agent_release_artifacts
            .get(&id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn delete_agent_release_artifact(
        &self,
        version: &str,
        os: &str,
        arch: &str,
    ) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        let id = format!("{version}:{os}:{arch}");
        st.agent_release_artifacts
            .remove(&id)
            .map(|_| ())
            .ok_or(StoreError::NotFound)
    }

    async fn increment_agent_release_download(&self, id: &str) -> StoreResult<()> {
        let mut st = self.state.write().unwrap();
        if let Some(art) = st.agent_release_artifacts.get_mut(id) {
            art.download_count += 1;
        }
        Ok(())
    }

    async fn create_command_action_audit(
        &self,
        mut audit: domain::CommandActionAudit,
    ) -> StoreResult<domain::CommandActionAudit> {
        let mut st = self.state.write().unwrap();
        let now = Utc::now();
        if audit.id.trim().is_empty() {
            audit.id = Uuid::new_v4().to_string();
        }
        audit.created_at = now;
        audit.updated_at = now;
        st.command_action_audits
            .insert(audit.id.clone(), audit.clone());
        Ok(audit)
    }

    async fn get_command_action_audit(&self, id: &str) -> StoreResult<domain::CommandActionAudit> {
        let st = self.state.read().unwrap();
        st.command_action_audits
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn claim_command_action_audit(
        &self,
        id: &str,
        allowed_statuses: &[&str],
    ) -> StoreResult<domain::CommandActionAudit> {
        let mut st = self.state.write().unwrap();
        let item = st
            .command_action_audits
            .get_mut(id)
            .ok_or(StoreError::NotFound)?;
        if !allowed_statuses.iter().any(|s| *s == item.status) {
            return Err(StoreError::Conflict);
        }
        item.status = "executing".to_string();
        item.updated_at = Utc::now();
        Ok(item.clone())
    }

    async fn update_command_action_audit(
        &self,
        mut audit: domain::CommandActionAudit,
    ) -> StoreResult<domain::CommandActionAudit> {
        let mut st = self.state.write().unwrap();
        let existing = st
            .command_action_audits
            .get(&audit.id)
            .ok_or(StoreError::NotFound)?;
        audit.created_at = existing.created_at;
        audit.updated_at = Utc::now();
        st.command_action_audits
            .insert(audit.id.clone(), audit.clone());
        Ok(audit)
    }

    async fn list_command_action_audits(
        &self,
        session_id: &str,
        user_id: &str,
        limit: i64,
        approval_only: bool,
    ) -> StoreResult<Vec<domain::CommandActionAudit>> {
        let st = self.state.read().unwrap();
        let lim = limit.clamp(1, 200) as usize;
        let mut items: Vec<domain::CommandActionAudit> = st
            .command_action_audits
            .values()
            .filter(|a| {
                let is_direct = a.request_data.as_object().is_some_and(|obj| {
                    obj.get("direct").and_then(serde_json::Value::as_bool) == Some(true)
                        || matches!(
                            obj.get("entry_point").and_then(serde_json::Value::as_str),
                            Some("submit" | "execute")
                        )
                });
                (session_id.is_empty() || a.session_id == session_id)
                    && (user_id.is_empty() || a.user_id == user_id)
                    && (!approval_only || !is_direct)
            })
            .cloned()
            .collect();
        items.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        items.truncate(lim);
        Ok(items)
    }
}

fn summarize_case_iter<'a, I>(iter: I) -> domain::TaskCaseSummary
where
    I: IntoIterator<Item = &'a domain::CaseResult>,
{
    let mut s = domain::TaskCaseSummary::default();
    for c in iter {
        s.total += 1;
        match c.status.as_str() {
            "passed" => {
                s.passed += 1;
                s.terminal += 1;
            }
            "failed" => {
                s.failed += 1;
                s.terminal += 1;
            }
            "error" => {
                s.errored += 1;
                s.terminal += 1;
            }
            "skipped" => {
                s.skipped += 1;
                s.terminal += 1;
            }
            "cancelled" => {
                s.terminal += 1;
            }
            "pending" if c.lease_batch_id.is_empty() => {
                s.unclaimed_pending += 1;
            }
            _ => {}
        }
    }
    s
}
