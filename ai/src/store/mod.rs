pub mod memory;
pub mod postgres;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;
use thiserror::Error;

use crate::domain::*;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("resource not found")]
    NotFound,
    #[error("resource conflict: {0}")]
    Conflict(String),
    #[error("{0}")]
    Other(String),
}

pub type StoreResult<T> = Result<T, StoreError>;

pub const MIGRATIONS: &[(&str, &str)] = &[
    (
        "0001_init_ai_schema.sql",
        include_str!("../../migrations/0001_init_ai_schema.sql"),
    ),
    (
        "0002_thinking_and_permission_mode.sql",
        include_str!("../../migrations/0002_thinking_and_permission_mode.sql"),
    ),
    (
        "0003_knowledge_base.sql",
        include_str!("../../migrations/0003_knowledge_base.sql"),
    ),
    (
        "0004_kb_doc_path_aliases.sql",
        include_str!("../../migrations/0004_kb_doc_path_aliases.sql"),
    ),
    (
        "0005_kb_documents_pagination_idx.sql",
        include_str!("../../migrations/0005_kb_documents_pagination_idx.sql"),
    ),
    (
        "0006_raise_agent_tool_limits.sql",
        include_str!("../../migrations/0006_raise_agent_tool_limits.sql"),
    ),
    (
        "0007_session_sharing.sql",
        include_str!("../../migrations/0007_session_sharing.sql"),
    ),
    (
        "0008_session_target_machine.sql",
        include_str!("../../migrations/0008_session_target_machine.sql"),
    ),
    (
        "0009_code_knowledge_base.sql",
        include_str!("../../migrations/0009_code_knowledge_base.sql"),
    ),
];

pub fn migration_checksum(sql: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(sql.as_bytes());
    hex::encode(hasher.finalize())
}

/// 会话元数据局部更新载荷（绝不触碰 `share_token` / `shared_at` / `message_count` / `last_seq`）。
#[derive(Debug, Clone, Default)]
pub struct SessionMetadataPatch {
    pub title: Option<String>,
    pub project_id: Option<Option<String>>,
    pub model_id: Option<Option<String>>,
    pub thinking_level: Option<String>,
    pub permission_mode: Option<String>,
    pub target_machine_code: Option<Option<String>>,
    pub target_work_dir: Option<Option<String>>,
    pub is_archived: Option<bool>,
}

/// 开始新一轮提问时的原子元数据更新载荷（仅在默认标题时自动命名，绝不覆盖并发修改的分享链接或归档状态）。
#[derive(Debug, Clone)]
pub struct SessionPromptStartUpdate {
    pub auto_title: Option<String>,
    pub model_id: Option<String>,
    pub thinking_level: String,
    pub permission_mode: String,
    pub target_machine_code: Option<Option<String>>,
    pub target_work_dir: Option<Option<String>>,
}

#[async_trait]
pub trait AiStore: Send + Sync {
    // --- Models ---
    async fn list_models(&self) -> StoreResult<Vec<AiModelRecord>>;
    async fn get_model(&self, id: &str) -> StoreResult<AiModelRecord>;
    async fn get_model_by_name(&self, name: &str) -> StoreResult<AiModelRecord>;
    async fn upsert_model(&self, model: AiModelRecord) -> StoreResult<AiModelRecord>;
    async fn delete_model(&self, id: &str) -> StoreResult<()>;

    // --- Default Agent Config ---
    async fn get_agent_config(&self) -> StoreResult<WorkspaceAgentConfig>;
    async fn save_agent_config(
        &self,
        cfg: WorkspaceAgentConfig,
    ) -> StoreResult<WorkspaceAgentConfig>;

    // --- Workspace Projects ---
    async fn list_projects(&self, user_id: &str) -> StoreResult<Vec<WorkspaceProject>>;
    async fn get_project(&self, id: &str) -> StoreResult<WorkspaceProject>;
    async fn upsert_project(&self, project: WorkspaceProject) -> StoreResult<WorkspaceProject>;
    async fn delete_project(&self, id: &str) -> StoreResult<()>;

    // --- Sessions & SessionMutation Frames ---
    async fn list_sessions(
        &self,
        user_id: &str,
        include_archived: bool,
    ) -> StoreResult<Vec<AiSessionRecord>>;
    async fn get_session(&self, id: &str) -> StoreResult<AiSessionRecord>;
    async fn get_session_by_share_token(&self, token: &str) -> StoreResult<AiSessionRecord>;
    async fn upsert_session(&self, session: AiSessionRecord) -> StoreResult<AiSessionRecord>;
    /// 局部更新会话元数据，不覆写并发修改的公开分享令牌或消息计数。
    async fn patch_session(
        &self,
        id: &str,
        patch: SessionMetadataPatch,
    ) -> StoreResult<AiSessionRecord>;
    /// 仅更新公开分享令牌与分享时间，不覆写标题、模型或归档状态。
    async fn set_session_share(
        &self,
        id: &str,
        share_token: Option<String>,
        shared_at: Option<DateTime<Utc>>,
    ) -> StoreResult<AiSessionRecord>;
    /// 启动对话回合时的原子局部更新（条件自动标题 + 模型/思考/权限 + `message_count + 1`）。
    async fn apply_prompt_session_update(
        &self,
        id: &str,
        update: SessionPromptStartUpdate,
    ) -> StoreResult<AiSessionRecord>;
    /// 仅原子递增消息计数；若会话已在运行期间被删除则安全返回 `Ok(false)`，绝不复活已删会话或回写旧分享令牌。
    async fn increment_session_message_count(&self, id: &str, delta: i32) -> StoreResult<bool>;
    async fn delete_session(&self, id: &str) -> StoreResult<()>;
    async fn append_session_mutations(
        &self,
        session_id: &str,
        mutations: &[Value],
    ) -> StoreResult<i64>;
    async fn load_session_mutations(&self, session_id: &str) -> StoreResult<Vec<(i64, Value)>>;
    async fn replace_session_mutations(
        &self,
        session_id: &str,
        mutations: &[Value],
    ) -> StoreResult<i64>;

    // --- Skills ---
    async fn list_global_skills(&self) -> StoreResult<Vec<SkillRecord>>;
    async fn get_global_skill(&self, id: &str) -> StoreResult<SkillRecord>;
    async fn upsert_global_skill(&self, skill: SkillRecord) -> StoreResult<SkillRecord>;
    async fn delete_global_skill(&self, id: &str) -> StoreResult<()>;

    async fn list_user_skills(&self, user_id: &str) -> StoreResult<Vec<SkillRecord>>;
    async fn get_user_skill(&self, id: &str) -> StoreResult<SkillRecord>;
    async fn upsert_user_skill(&self, skill: SkillRecord) -> StoreResult<SkillRecord>;
    async fn delete_user_skill(&self, id: &str) -> StoreResult<()>;

    // --- MCP Servers ---
    async fn list_global_mcp_servers(&self) -> StoreResult<Vec<McpServerRecord>>;
    async fn get_global_mcp_server(&self, id: &str) -> StoreResult<McpServerRecord>;
    async fn upsert_global_mcp_server(&self, srv: McpServerRecord) -> StoreResult<McpServerRecord>;
    async fn delete_global_mcp_server(&self, id: &str) -> StoreResult<()>;

    async fn list_user_mcp_servers(&self, user_id: &str) -> StoreResult<Vec<McpServerRecord>>;
    async fn get_user_mcp_server(&self, id: &str) -> StoreResult<McpServerRecord>;
    async fn upsert_user_mcp_server(&self, srv: McpServerRecord) -> StoreResult<McpServerRecord>;
    async fn delete_user_mcp_server(&self, id: &str) -> StoreResult<()>;

    // --- User Prefs ---
    async fn get_user_prefs(&self, user_id: &str) -> StoreResult<UserWorkspacePrefs>;
    async fn save_user_prefs(&self, prefs: UserWorkspacePrefs) -> StoreResult<UserWorkspacePrefs>;

    // --- Attachments ---
    async fn create_attachment(&self, rec: AttachmentRecord) -> StoreResult<AttachmentRecord>;
    async fn get_attachment(&self, id: &str) -> StoreResult<AttachmentRecord>;
    async fn list_attachments(
        &self,
        user_id: &str,
        session_id: &str,
    ) -> StoreResult<Vec<AttachmentRecord>>;
    async fn delete_attachment(&self, id: &str) -> StoreResult<()>;
    async fn delete_expired_attachments(
        &self,
        now: DateTime<Utc>,
    ) -> StoreResult<Vec<AttachmentRecord>>;

    // --- Usage Ledger ---
    async fn record_usage(&self, entry: UsageLedgerEntry) -> StoreResult<()>;
    async fn query_usage_summary(
        &self,
        days: i64,
        user_id: Option<&str>,
        limit: usize,
    ) -> StoreResult<UsageSummaryResponse>;
}
