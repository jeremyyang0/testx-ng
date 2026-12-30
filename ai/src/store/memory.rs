use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::RwLock;
use uuid::Uuid;

use crate::domain::*;
use crate::store::{
    AiStore, SessionMetadataPatch, SessionPromptStartUpdate, StoreError, StoreResult,
};

#[derive(Default)]
struct Inner {
    models: HashMap<String, AiModelRecord>,
    agent_cfg: Option<WorkspaceAgentConfig>,
    projects: HashMap<String, WorkspaceProject>,
    sessions: HashMap<String, AiSessionRecord>,
    mutations: HashMap<String, Vec<(i64, Value)>>,
    global_skills: HashMap<String, SkillRecord>,
    user_skills: HashMap<String, SkillRecord>,
    global_mcp: HashMap<String, McpServerRecord>,
    user_mcp: HashMap<String, McpServerRecord>,
    user_prefs: HashMap<String, UserWorkspacePrefs>,
    attachments: HashMap<String, AttachmentRecord>,
    usage: Vec<UsageLedgerEntry>,
    next_usage_id: i64,
}

#[derive(Default)]
pub struct MemoryAiStore {
    inner: RwLock<Inner>,
}

impl MemoryAiStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl AiStore for MemoryAiStore {
    async fn list_models(&self) -> StoreResult<Vec<AiModelRecord>> {
        let g = self.inner.read().unwrap();
        let mut out: Vec<_> = g.models.values().cloned().collect();
        out.sort_by(|a, b| {
            b.is_default
                .cmp(&a.is_default)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(out)
    }

    async fn get_model(&self, id: &str) -> StoreResult<AiModelRecord> {
        self.inner
            .read()
            .unwrap()
            .models
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn get_model_by_name(&self, name: &str) -> StoreResult<AiModelRecord> {
        let needle = name.trim();
        self.inner
            .read()
            .unwrap()
            .models
            .values()
            .find(|m| m.name.eq_ignore_ascii_case(needle) || m.id == needle)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn upsert_model(&self, mut model: AiModelRecord) -> StoreResult<AiModelRecord> {
        let mut g = self.inner.write().unwrap();
        if model.id.is_empty() {
            model.id = Uuid::new_v4().to_string();
        }
        if g.models
            .values()
            .any(|m| m.id != model.id && m.name.eq_ignore_ascii_case(&model.name))
        {
            return Err(StoreError::Conflict(format!(
                "模型名称已存在: {}",
                model.name
            )));
        }
        if model.is_default {
            for existing in g.models.values_mut() {
                if existing.model_type == model.model_type && existing.id != model.id {
                    existing.is_default = false;
                }
            }
        }
        let now = Utc::now();
        if model.created_at.timestamp() == 0 {
            model.created_at = now;
        }
        model.updated_at = now;
        g.models.insert(model.id.clone(), model.clone());
        Ok(model)
    }

    async fn delete_model(&self, id: &str) -> StoreResult<()> {
        let mut g = self.inner.write().unwrap();
        g.models.remove(id).ok_or(StoreError::NotFound)?;
        Ok(())
    }

    async fn get_agent_config(&self) -> StoreResult<WorkspaceAgentConfig> {
        let g = self.inner.read().unwrap();
        Ok(g.agent_cfg.clone().unwrap_or_default())
    }

    async fn save_agent_config(
        &self,
        mut cfg: WorkspaceAgentConfig,
    ) -> StoreResult<WorkspaceAgentConfig> {
        cfg.key = "default".to_string();
        cfg.updated_at = Utc::now();
        self.inner.write().unwrap().agent_cfg = Some(cfg.clone());
        Ok(cfg)
    }

    async fn list_projects(&self, user_id: &str) -> StoreResult<Vec<WorkspaceProject>> {
        let g = self.inner.read().unwrap();
        let mut out: Vec<_> = g
            .projects
            .values()
            .filter(|p| p.user_id == user_id)
            .cloned()
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        Ok(out)
    }

    async fn get_project(&self, id: &str) -> StoreResult<WorkspaceProject> {
        self.inner
            .read()
            .unwrap()
            .projects
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn upsert_project(&self, mut project: WorkspaceProject) -> StoreResult<WorkspaceProject> {
        let mut g = self.inner.write().unwrap();
        if project.id.is_empty() {
            project.id = Uuid::new_v4().to_string();
        }
        let now = Utc::now();
        if project.created_at.timestamp() == 0 {
            project.created_at = now;
        }
        project.updated_at = now;
        g.projects.insert(project.id.clone(), project.clone());
        Ok(project)
    }

    async fn delete_project(&self, id: &str) -> StoreResult<()> {
        let mut g = self.inner.write().unwrap();
        g.projects.remove(id).ok_or(StoreError::NotFound)?;
        for s in g.sessions.values_mut() {
            if s.project_id.as_deref() == Some(id) {
                s.project_id = None;
            }
        }
        Ok(())
    }

    async fn list_sessions(
        &self,
        user_id: &str,
        include_archived: bool,
    ) -> StoreResult<Vec<AiSessionRecord>> {
        let g = self.inner.read().unwrap();
        let mut out: Vec<_> = g
            .sessions
            .values()
            .filter(|s| s.user_id == user_id && (include_archived || !s.is_archived))
            .cloned()
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        Ok(out)
    }

    async fn get_session(&self, id: &str) -> StoreResult<AiSessionRecord> {
        self.inner
            .read()
            .unwrap()
            .sessions
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn get_session_by_share_token(&self, token: &str) -> StoreResult<AiSessionRecord> {
        let tok = token.trim();
        if tok.is_empty() {
            return Err(StoreError::NotFound);
        }
        self.inner
            .read()
            .unwrap()
            .sessions
            .values()
            .find(|s| s.share_token.as_deref() == Some(tok))
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn upsert_session(&self, mut session: AiSessionRecord) -> StoreResult<AiSessionRecord> {
        let mut g = self.inner.write().unwrap();
        if session.id.is_empty() {
            session.id = Uuid::new_v4().to_string();
        }
        let now = Utc::now();
        if let Some(prev) = g.sessions.get(&session.id) {
            if prev.last_seq > session.last_seq {
                session.last_seq = prev.last_seq;
            }
            if session.created_at.timestamp() == 0 {
                session.created_at = prev.created_at;
            }
        } else if session.created_at.timestamp() == 0 {
            session.created_at = now;
        }
        session.target_machine_code = session
            .target_machine_code
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        session.target_work_dir = if session.target_machine_code.is_some() {
            session
                .target_work_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        };
        session.updated_at = now;
        g.sessions.insert(session.id.clone(), session.clone());
        Ok(session)
    }

    async fn patch_session(
        &self,
        id: &str,
        patch: SessionMetadataPatch,
    ) -> StoreResult<AiSessionRecord> {
        let mut g = self.inner.write().unwrap();
        let sess = g.sessions.get_mut(id).ok_or(StoreError::NotFound)?;
        if let Some(t) = patch.title {
            if !t.trim().is_empty() {
                sess.title = t.trim().to_string();
            }
        }
        if let Some(pid) = patch.project_id {
            sess.project_id = pid;
        }
        if let Some(mid) = patch.model_id {
            sess.model_id = mid;
        }
        if let Some(tl) = patch.thinking_level {
            if !tl.trim().is_empty() {
                sess.thinking_level = tl;
            }
        }
        if let Some(pm) = patch.permission_mode {
            if !pm.trim().is_empty() {
                sess.permission_mode = normalize_permission_mode(&pm);
            }
        }
        if let Some(tmc) = patch.target_machine_code {
            let next_code = tmc
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if next_code != sess.target_machine_code {
                sess.target_work_dir = None;
            }
            sess.target_machine_code = next_code;
        }
        if let Some(twd) = patch.target_work_dir {
            sess.target_work_dir = if sess.target_machine_code.is_some() {
                twd.as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            } else {
                None
            };
        }
        if sess.target_machine_code.is_none() {
            sess.target_work_dir = None;
        }
        if let Some(ar) = patch.is_archived {
            sess.is_archived = ar;
        }
        sess.updated_at = Utc::now();
        Ok(sess.clone())
    }

    async fn set_session_share(
        &self,
        id: &str,
        share_token: Option<String>,
        shared_at: Option<DateTime<Utc>>,
    ) -> StoreResult<AiSessionRecord> {
        let mut g = self.inner.write().unwrap();
        let sess = g.sessions.get_mut(id).ok_or(StoreError::NotFound)?;
        sess.share_token = share_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        sess.shared_at = shared_at;
        sess.updated_at = Utc::now();
        Ok(sess.clone())
    }

    async fn apply_prompt_session_update(
        &self,
        id: &str,
        update: SessionPromptStartUpdate,
    ) -> StoreResult<AiSessionRecord> {
        let mut g = self.inner.write().unwrap();
        let sess = g.sessions.get_mut(id).ok_or(StoreError::NotFound)?;
        if let Some(auto_t) = update
            .auto_title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if sess.title.trim().is_empty() || sess.title == "新对话" {
                sess.title = auto_t.to_string();
            }
        }
        if sess.message_count == 0 {
            if let Some(tmc) = update.target_machine_code {
                let next_code = tmc
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                if next_code != sess.target_machine_code {
                    sess.target_work_dir = None;
                }
                sess.target_machine_code = next_code;
            }
            if let Some(twd) = update.target_work_dir {
                sess.target_work_dir = if sess.target_machine_code.is_some() {
                    twd.as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                } else {
                    None
                };
            }
            if sess.target_machine_code.is_none() {
                sess.target_work_dir = None;
            }
        }
        sess.model_id = update.model_id;
        sess.thinking_level = update.thinking_level;
        sess.permission_mode = normalize_permission_mode(&update.permission_mode);
        sess.message_count += 1;
        sess.updated_at = Utc::now();
        Ok(sess.clone())
    }

    async fn increment_session_message_count(&self, id: &str, delta: i32) -> StoreResult<bool> {
        let mut g = self.inner.write().unwrap();
        let Some(sess) = g.sessions.get_mut(id) else {
            return Ok(false);
        };
        sess.message_count = (sess.message_count + delta).max(0);
        sess.updated_at = Utc::now();
        Ok(true)
    }

    async fn delete_session(&self, id: &str) -> StoreResult<()> {
        let mut g = self.inner.write().unwrap();
        g.sessions.remove(id).ok_or(StoreError::NotFound)?;
        g.mutations.remove(id);
        Ok(())
    }

    async fn append_session_mutations(
        &self,
        session_id: &str,
        mutations: &[Value],
    ) -> StoreResult<i64> {
        let mut g = self.inner.write().unwrap();
        let vec = g.mutations.entry(session_id.to_string()).or_default();
        let mut seq = vec.last().map(|(s, _)| *s).unwrap_or(0);
        for m in mutations {
            seq += 1;
            vec.push((seq, m.clone()));
        }
        if let Some(s) = g.sessions.get_mut(session_id) {
            s.last_seq = seq;
            s.updated_at = Utc::now();
        }
        Ok(seq)
    }

    async fn load_session_mutations(&self, session_id: &str) -> StoreResult<Vec<(i64, Value)>> {
        let g = self.inner.read().unwrap();
        Ok(g.mutations.get(session_id).cloned().unwrap_or_default())
    }

    async fn replace_session_mutations(
        &self,
        session_id: &str,
        mutations: &[Value],
    ) -> StoreResult<i64> {
        let mut g = self.inner.write().unwrap();
        let Some(prev_last_seq) = g.sessions.get(session_id).map(|s| s.last_seq) else {
            return Err(StoreError::NotFound);
        };
        let mut seq = 0i64;
        let mut list = Vec::with_capacity(mutations.len());
        for m in mutations {
            seq += 1;
            list.push((seq, m.clone()));
        }
        g.mutations.insert(session_id.to_string(), list);
        let next_last_seq = (prev_last_seq + 1).max(seq);
        if let Some(s) = g.sessions.get_mut(session_id) {
            s.last_seq = next_last_seq;
            s.updated_at = Utc::now();
        }
        Ok(next_last_seq)
    }

    async fn list_global_skills(&self) -> StoreResult<Vec<SkillRecord>> {
        let g = self.inner.read().unwrap();
        let mut out: Vec<_> = g.global_skills.values().cloned().collect();
        out.sort_by(|a, b| {
            b.is_builtin
                .cmp(&a.is_builtin)
                .then_with(|| a.slug.cmp(&b.slug))
        });
        Ok(out)
    }

    async fn get_global_skill(&self, id: &str) -> StoreResult<SkillRecord> {
        self.inner
            .read()
            .unwrap()
            .global_skills
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn upsert_global_skill(&self, mut skill: SkillRecord) -> StoreResult<SkillRecord> {
        let mut g = self.inner.write().unwrap();
        if skill.id.is_empty() {
            skill.id = Uuid::new_v4().to_string();
        }
        skill.scope = "global".to_string();
        skill.user_id = None;
        let now = Utc::now();
        if skill.created_at.timestamp() == 0 {
            skill.created_at = now;
        }
        skill.updated_at = now;
        g.global_skills.insert(skill.id.clone(), skill.clone());
        Ok(skill)
    }

    async fn delete_global_skill(&self, id: &str) -> StoreResult<()> {
        let mut g = self.inner.write().unwrap();
        g.global_skills.remove(id).ok_or(StoreError::NotFound)?;
        Ok(())
    }

    async fn list_user_skills(&self, user_id: &str) -> StoreResult<Vec<SkillRecord>> {
        let g = self.inner.read().unwrap();
        let mut out: Vec<_> = g
            .user_skills
            .values()
            .filter(|s| s.user_id.as_deref() == Some(user_id))
            .cloned()
            .collect();
        out.sort_by(|a, b| a.slug.cmp(&b.slug));
        Ok(out)
    }

    async fn get_user_skill(&self, id: &str) -> StoreResult<SkillRecord> {
        self.inner
            .read()
            .unwrap()
            .user_skills
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn upsert_user_skill(&self, mut skill: SkillRecord) -> StoreResult<SkillRecord> {
        let mut g = self.inner.write().unwrap();
        if skill.id.is_empty() {
            skill.id = Uuid::new_v4().to_string();
        }
        skill.scope = "user".to_string();
        let now = Utc::now();
        if skill.created_at.timestamp() == 0 {
            skill.created_at = now;
        }
        skill.updated_at = now;
        g.user_skills.insert(skill.id.clone(), skill.clone());
        Ok(skill)
    }

    async fn delete_user_skill(&self, id: &str) -> StoreResult<()> {
        let mut g = self.inner.write().unwrap();
        g.user_skills.remove(id).ok_or(StoreError::NotFound)?;
        Ok(())
    }

    async fn list_global_mcp_servers(&self) -> StoreResult<Vec<McpServerRecord>> {
        let g = self.inner.read().unwrap();
        let mut out: Vec<_> = g.global_mcp.values().cloned().collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    async fn get_global_mcp_server(&self, id: &str) -> StoreResult<McpServerRecord> {
        self.inner
            .read()
            .unwrap()
            .global_mcp
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn upsert_global_mcp_server(
        &self,
        mut srv: McpServerRecord,
    ) -> StoreResult<McpServerRecord> {
        let mut g = self.inner.write().unwrap();
        if srv.id.is_empty() {
            srv.id = Uuid::new_v4().to_string();
        }
        srv.scope = "global".to_string();
        srv.user_id = None;
        let now = Utc::now();
        if srv.created_at.timestamp() == 0 {
            srv.created_at = now;
        }
        srv.updated_at = now;
        g.global_mcp.insert(srv.id.clone(), srv.clone());
        Ok(srv)
    }

    async fn delete_global_mcp_server(&self, id: &str) -> StoreResult<()> {
        let mut g = self.inner.write().unwrap();
        g.global_mcp.remove(id).ok_or(StoreError::NotFound)?;
        Ok(())
    }

    async fn list_user_mcp_servers(&self, user_id: &str) -> StoreResult<Vec<McpServerRecord>> {
        let g = self.inner.read().unwrap();
        let mut out: Vec<_> = g
            .user_mcp
            .values()
            .filter(|m| m.user_id.as_deref() == Some(user_id))
            .cloned()
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    async fn get_user_mcp_server(&self, id: &str) -> StoreResult<McpServerRecord> {
        self.inner
            .read()
            .unwrap()
            .user_mcp
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn upsert_user_mcp_server(
        &self,
        mut srv: McpServerRecord,
    ) -> StoreResult<McpServerRecord> {
        let mut g = self.inner.write().unwrap();
        if srv.id.is_empty() {
            srv.id = Uuid::new_v4().to_string();
        }
        srv.scope = "user".to_string();
        let now = Utc::now();
        if srv.created_at.timestamp() == 0 {
            srv.created_at = now;
        }
        srv.updated_at = now;
        g.user_mcp.insert(srv.id.clone(), srv.clone());
        Ok(srv)
    }

    async fn delete_user_mcp_server(&self, id: &str) -> StoreResult<()> {
        let mut g = self.inner.write().unwrap();
        g.user_mcp.remove(id).ok_or(StoreError::NotFound)?;
        Ok(())
    }

    async fn get_user_prefs(&self, user_id: &str) -> StoreResult<UserWorkspacePrefs> {
        let g = self.inner.read().unwrap();
        Ok(g.user_prefs
            .get(user_id)
            .cloned()
            .unwrap_or_else(|| UserWorkspacePrefs {
                user_id: user_id.to_string(),
                updated_at: Utc::now(),
                ..Default::default()
            }))
    }

    async fn save_user_prefs(
        &self,
        mut prefs: UserWorkspacePrefs,
    ) -> StoreResult<UserWorkspacePrefs> {
        prefs.updated_at = Utc::now();
        self.inner
            .write()
            .unwrap()
            .user_prefs
            .insert(prefs.user_id.clone(), prefs.clone());
        Ok(prefs)
    }

    async fn create_attachment(&self, mut rec: AttachmentRecord) -> StoreResult<AttachmentRecord> {
        if rec.id.is_empty() {
            rec.id = Uuid::new_v4().to_string();
        }
        if rec.created_at.timestamp() == 0 {
            rec.created_at = Utc::now();
        }
        self.inner
            .write()
            .unwrap()
            .attachments
            .insert(rec.id.clone(), rec.clone());
        Ok(rec)
    }

    async fn get_attachment(&self, id: &str) -> StoreResult<AttachmentRecord> {
        self.inner
            .read()
            .unwrap()
            .attachments
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn list_attachments(
        &self,
        user_id: &str,
        session_id: &str,
    ) -> StoreResult<Vec<AttachmentRecord>> {
        let g = self.inner.read().unwrap();
        let mut out: Vec<_> = g
            .attachments
            .values()
            .filter(|a| {
                a.user_id == user_id && (session_id.is_empty() || a.session_id == session_id)
            })
            .cloned()
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        Ok(out)
    }

    async fn delete_attachment(&self, id: &str) -> StoreResult<()> {
        self.inner
            .write()
            .unwrap()
            .attachments
            .remove(id)
            .ok_or(StoreError::NotFound)?;
        Ok(())
    }

    async fn delete_expired_attachments(
        &self,
        now: DateTime<Utc>,
    ) -> StoreResult<Vec<AttachmentRecord>> {
        let mut g = self.inner.write().unwrap();
        let expired: Vec<AttachmentRecord> = g
            .attachments
            .values()
            .filter(|a| a.expires_at < now)
            .cloned()
            .collect();
        for item in &expired {
            g.attachments.remove(&item.id);
        }
        Ok(expired)
    }

    async fn record_usage(&self, mut entry: UsageLedgerEntry) -> StoreResult<()> {
        let mut g = self.inner.write().unwrap();
        g.next_usage_id += 1;
        entry.id = g.next_usage_id;
        if entry.created_at.timestamp() == 0 {
            entry.created_at = Utc::now();
        }
        g.usage.push(entry);
        Ok(())
    }

    async fn query_usage_summary(
        &self,
        days: i64,
        user_id: Option<&str>,
        limit: usize,
    ) -> StoreResult<UsageSummaryResponse> {
        use std::collections::{HashMap, HashSet};

        let now = Utc::now();
        let tz = shanghai_offset();
        let (window_days, cutoff, ordered_dates) = usage_window_bounds(now, days);
        let (_, _, mini_dates) = usage_window_bounds(now, 14);
        let filter_uid = user_id.map(str::trim).filter(|s| !s.is_empty());

        let g = self.inner.read().unwrap();
        let mut matched: Vec<UsageLedgerEntry> = g
            .usage
            .iter()
            .filter(|e| {
                if e.created_at < cutoff {
                    return false;
                }
                match filter_uid {
                    None => true,
                    Some("system") => {
                        e.user_id.trim() == "system"
                            || (e.user_id.trim().is_empty() && e.username.trim().is_empty())
                    }
                    Some(uid) => {
                        let key = if !e.user_id.trim().is_empty() {
                            e.user_id.trim()
                        } else if !e.username.trim().is_empty() {
                            e.username.trim()
                        } else {
                            "system"
                        };
                        key == uid
                    }
                }
            })
            .cloned()
            .collect();
        matched.sort_by_key(|a| std::cmp::Reverse(a.created_at));

        struct DailyAcc {
            point: UsageDailyPoint,
            users: HashSet<String>,
            model_tokens: HashMap<String, i64>,
        }
        let mut daily_map: HashMap<String, DailyAcc> = HashMap::with_capacity(ordered_dates.len());
        for d in &ordered_dates {
            daily_map.insert(
                d.clone(),
                DailyAcc {
                    point: UsageDailyPoint {
                        date: d.clone(),
                        ..Default::default()
                    },
                    users: HashSet::new(),
                    model_tokens: HashMap::new(),
                },
            );
        }

        struct UserAcc {
            stat: UsageUserStat,
            sessions: HashSet<String>,
            days: HashSet<String>,
            model_tokens: HashMap<String, i64>,
            mini: HashMap<String, (i64, i64, f64)>,
        }
        let mut user_map: HashMap<String, UserAcc> = HashMap::new();
        let mut model_map: HashMap<(String, String), UsageModelStat> = HashMap::new();
        let mut active_user_set: HashSet<String> = HashSet::new();

        let mut out = UsageSummaryResponse {
            window_days,
            ..Default::default()
        };

        for e in &matched {
            let total_tok = e.input_tokens + e.output_tokens;
            let day_key = e.created_at.with_timezone(&tz).format("%Y-%m-%d").to_string();
            let ukey = if !e.user_id.trim().is_empty() {
                e.user_id.trim().to_string()
            } else if !e.username.trim().is_empty() {
                e.username.trim().to_string()
            } else {
                "system".to_string()
            };
            let uname = if !e.username.trim().is_empty() {
                e.username.trim().to_string()
            } else if ukey == "system" {
                "系统任务".to_string()
            } else {
                ukey.clone()
            };

            out.total_requests += 1;
            if e.status != "ok" {
                out.error_requests += 1;
            }
            out.total_input_tokens += e.input_tokens;
            out.total_output_tokens += e.output_tokens;
            out.total_cached_tokens += e.cached_tokens;
            out.total_cost_usd += e.estimated_cost_usd;
            active_user_set.insert(ukey.clone());

            if let Some(dacc) = daily_map.get_mut(&day_key) {
                dacc.point.requests += 1;
                if e.status != "ok" {
                    dacc.point.error_requests += 1;
                }
                dacc.point.input_tokens += e.input_tokens;
                dacc.point.output_tokens += e.output_tokens;
                dacc.point.cached_tokens += e.cached_tokens;
                dacc.point.total_tokens += total_tok;
                dacc.point.cost_usd += e.estimated_cost_usd;
                dacc.users.insert(ukey.clone());
                if !e.model_name.trim().is_empty() {
                    *dacc.model_tokens.entry(e.model_name.clone()).or_insert(0) += total_tok.max(1);
                }
            }

            let uacc = user_map.entry(ukey.clone()).or_insert_with(|| UserAcc {
                stat: UsageUserStat {
                    user_id: ukey.clone(),
                    username: uname.clone(),
                    ..Default::default()
                },
                sessions: HashSet::new(),
                days: HashSet::new(),
                model_tokens: HashMap::new(),
                mini: HashMap::new(),
            });
            if uacc.stat.username.is_empty() || uacc.stat.username == uacc.stat.user_id {
                uacc.stat.username = uname;
            }
            uacc.stat.requests += 1;
            if e.status != "ok" {
                uacc.stat.error_requests += 1;
            }
            uacc.stat.input_tokens += e.input_tokens;
            uacc.stat.output_tokens += e.output_tokens;
            uacc.stat.cached_tokens += e.cached_tokens;
            uacc.stat.total_tokens += total_tok;
            uacc.stat.cost_usd += e.estimated_cost_usd;
            if !e.session_id.trim().is_empty() {
                uacc.sessions.insert(e.session_id.trim().to_string());
            }
            uacc.days.insert(day_key.clone());
            if uacc.stat.last_active_at.is_none_or(|prev| e.created_at > prev) {
                uacc.stat.last_active_at = Some(e.created_at);
            }
            if !e.model_name.trim().is_empty() {
                *uacc.model_tokens.entry(e.model_name.clone()).or_insert(0) += total_tok.max(1);
            }
            let m_ent = uacc.mini.entry(day_key).or_insert((0, 0, 0.0));
            m_ent.0 += total_tok;
            m_ent.1 += 1;
            m_ent.2 += e.estimated_cost_usd;

            let mkey = (e.model_name.clone(), e.provider.clone());
            let mstat = model_map.entry(mkey).or_insert_with(|| UsageModelStat {
                model_name: e.model_name.clone(),
                provider: e.provider.clone(),
                ..Default::default()
            });
            mstat.requests += 1;
            mstat.input_tokens += e.input_tokens;
            mstat.output_tokens += e.output_tokens;
            mstat.cached_tokens += e.cached_tokens;
            mstat.total_tokens += total_tok;
            mstat.cost_usd += e.estimated_cost_usd;
        }

        let mut daily_heatmap = Vec::with_capacity(ordered_dates.len());
        for d in ordered_dates {
            if let Some(mut dacc) = daily_map.remove(&d) {
                dacc.point.active_users = dacc.users.len() as i64;
                if let Some((top_m, _)) = dacc.model_tokens.into_iter().max_by_key(|(_, v)| *v) {
                    dacc.point.top_model = top_m;
                }
                if dacc.point.requests > 0 {
                    out.active_days += 1;
                }
                daily_heatmap.push(dacc.point);
            }
        }
        out.current_streak_days = compute_usage_streak(&daily_heatmap);
        out.daily_heatmap = daily_heatmap;
        out.active_users = active_user_set.len() as i64;

        let mut by_user: Vec<UsageUserStat> = user_map
            .into_values()
            .map(|mut uacc| {
                uacc.stat.sessions = uacc.sessions.len() as i64;
                uacc.stat.active_days = uacc.days.len() as i64;
                if let Some((top_m, _)) = uacc.model_tokens.into_iter().max_by_key(|(_, v)| *v) {
                    uacc.stat.top_model = top_m;
                }
                uacc.stat.recent_14d = mini_dates
                    .iter()
                    .map(|d| {
                        let (tok, req, cost) = uacc.mini.get(d).copied().unwrap_or((0, 0, 0.0));
                        UsageMiniDay {
                            date: d.clone(),
                            total_tokens: tok,
                            requests: req,
                            cost_usd: cost,
                        }
                    })
                    .collect();
                uacc.stat
            })
            .collect();
        by_user.sort_by(|a, b| {
            b.total_tokens
                .cmp(&a.total_tokens)
                .then_with(|| b.requests.cmp(&a.requests))
                .then_with(|| a.username.cmp(&b.username))
        });
        out.by_user = by_user;

        let mut by_model: Vec<UsageModelStat> = model_map.into_values().collect();
        by_model.sort_by(|a, b| {
            b.total_tokens
                .cmp(&a.total_tokens)
                .then_with(|| b.requests.cmp(&a.requests))
        });
        out.by_model = by_model;

        let effective_limit = limit.min(100);
        out.recent_limit = effective_limit;
        if effective_limit > 0 {
            matched.truncate(effective_limit);
            out.recent = matched;
        }
        Ok(out)
    }
}
