use async_trait::async_trait;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use std::collections::{HashMap, HashSet};
use std::sync::RwLock;
use std::time::Duration;
use uuid::Uuid;

use crate::domain;
use crate::store::{Store, StoreError, StoreResult};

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

    async fn update_project(&self, mut proj: domain::Project) -> StoreResult<domain::Project> {
        let mut st = self.state.write().unwrap();
        let created_at = st
            .projects
            .get(&proj.id)
            .ok_or(StoreError::NotFound)?
            .created_at;
        if st
            .projects
            .iter()
            .any(|(id, p)| id != &proj.id && p.name.eq_ignore_ascii_case(&proj.name))
        {
            return Err(StoreError::Conflict);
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
        m.updated_at = Utc::now();
        m.hci_power_policy = m.effective_hci_power_policy().to_string();
        if m.hci_power_state.trim().is_empty() {
            m.hci_power_state = domain::HCI_POWER_UNKNOWN.to_string();
        }
        st.machines.insert(m.machine_code.clone(), m.clone());
        Ok(m)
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
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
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

    async fn get_hci_cluster(&self, id: &str) -> StoreResult<domain::HCICluster> {
        let st = self.state.read().unwrap();
        st.hci_clusters
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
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
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        out.truncate(limit);
        Ok(out)
    }

    async fn list_active_hci_power_operations(&self) -> StoreResult<Vec<domain::HCIPowerOperation>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st
            .hci_power_ops
            .values()
            .filter(|op| domain::is_active_hci_operation_status(&op.status))
            .cloned()
            .collect();
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        Ok(out)
    }

    // --- HCI Dynamic Clone Templates & Operations ---

    async fn create_hci_vm_template(
        &self,
        mut tpl: domain::HCIVmTemplate,
    ) -> StoreResult<domain::HCIVmTemplate> {
        let mut st = self.state.write().unwrap();
        if st.hci_vm_templates.values().any(|t| {
            t.cluster_id == tpl.cluster_id && t.name.eq_ignore_ascii_case(&tpl.name)
        }) {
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
        let limit = if limit == 0 || limit > 500 { 100 } else { limit };
        let mut out: Vec<_> = st
            .hci_clone_ops
            .values()
            .filter(|op| cluster_id.is_empty() || op.cluster_id == cluster_id)
            .cloned()
            .collect();
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        out.truncate(limit);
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
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at));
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
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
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

    async fn list_allocations_by_task(&self, task_id: &str) -> StoreResult<Vec<domain::Allocation>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st
            .allocations
            .values()
            .filter(|a| a.task_id == task_id)
            .cloned()
            .collect();
        out.sort_by(|a, b| a.allocated_at.cmp(&b.allocated_at));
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
        if !st.tasks.contains_key(&task.id) {
            return Err(StoreError::NotFound);
        }
        task.updated_at = Utc::now();
        st.tasks.insert(task.id.clone(), task);
        Ok(())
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
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(out)
    }

    async fn list_tasks_by_template(&self, template_id: &str) -> StoreResult<Vec<domain::Task>> {
        let st = self.state.read().unwrap();
        let mut out: Vec<_> = st
            .tasks
            .values()
            .filter(|t| t.template_id == template_id)
            .cloned()
            .collect();
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(out)
    }

    async fn register_cases(
        &self,
        task_id: &str,
        items: &[domain::CaseResult],
        is_final: bool,
    ) -> StoreResult<(usize, usize, String)> {
        let mut st = self.state.write().unwrap();
        if !st.tasks.contains_key(task_id) {
            return Err(StoreError::NotFound);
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
                        && c.lease_expires_at.map_or(false, |exp| now > exp)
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
            let adaptive = (pending_ids.len() + parallel - 1) / parallel;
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

        let (triggered, reason, message) = domain::evaluate_batch_watchdog(now, &batch_cases, watchdog);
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
    ) -> StoreResult<(domain::BatchSettleResult, Vec<domain::CaseResult>)> {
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
            c.completed_at = Some(now);
            c.lease_batch_id.clear();
            c.lease_allocation_id.clear();
            c.lease_claimed_at = None;
            c.lease_expires_at = None;
            c.updated_at = now;
            bucket.insert(c.case_id.clone(), c);
        }
        for mut c in requeue_pending.iter().cloned() {
            c.status = "pending".to_string();
            c.lease_batch_id.clear();
            c.lease_allocation_id.clear();
            c.lease_claimed_at = None;
            c.lease_expires_at = None;
            c.updated_at = now;
            bucket.insert(c.case_id.clone(), c);
        }

        let all: Vec<_> = bucket.values().cloned().collect();
        Ok((
            domain::BatchSettleResult {
                batch_id: batch_id.to_string(),
                errored_cases: blame_error.len() as i32,
                requeued_cases: requeue_pending.len() as i32,
                completed_cases: completed.len() as i32,
            },
            all,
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
    ) -> StoreResult<(usize, usize, Vec<domain::CaseResult>)> {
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
                    if item.started_at.is_none() {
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
        let all: Vec<_> = st
            .cases
            .get(task_id)
            .map(|b| b.values().cloned().collect())
            .unwrap_or_default();
        Ok((upserted, ignored, all))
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
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at));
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
        let mut st = self.state.write().unwrap();
        let max_seq = st.log_max_seq.entry(batch.session_id.clone()).or_insert(0);
        for item in &batch.items {
            if item.sequence > *max_seq {
                *max_seq = item.sequence;
            }
        }
        let ack = *max_seq;
        st.logs_by_task
            .entry(batch.task_id.clone())
            .or_default()
            .push(batch);
        Ok(ack)
    }

    async fn list_logs_by_task(&self, task_id: &str) -> StoreResult<Vec<domain::LogBatch>> {
        let st = self.state.read().unwrap();
        Ok(st.logs_by_task.get(task_id).cloned().unwrap_or_default())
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
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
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
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(out)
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
        if st.rbac_roles.values().any(|r| {
            r.code.eq_ignore_ascii_case(&code) || r.name.eq_ignore_ascii_case(&name)
        }) {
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
        st.casbin_rules
            .retain(|existing| !casbin_rule_matches_filter(existing, ptype, field_index, field_values));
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
}
