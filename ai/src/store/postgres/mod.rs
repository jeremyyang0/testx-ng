//! PostgreSQL `AiStore` 实现，按领域拆分为独立子模块：
//! - `mod`：连接池、版本化迁移、行解码辅助与 `AiStore` 委派实现
//! - `models_and_config`：模型配置、Agent 配置、用户偏好与用量台账
//! - `sessions_and_projects`：项目、会话与增量变更日志、附件元数据
//! - `skills_and_mcp`：全局与个人技能、全局与个人 MCP 服务

mod models_and_config;
mod sessions_and_projects;
mod skills_and_mcp;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use sqlx::postgres::{PgPoolOptions, PgRow};
use sqlx::types::Json;
use sqlx::{Connection, Executor, PgPool, Row};
use std::collections::{BTreeMap, HashMap};

use crate::domain::*;
use crate::store::{
    migration_checksum, AiStore, SessionMetadataPatch, SessionPromptStartUpdate, StoreError,
    StoreResult, MIGRATIONS,
};

const AI_MIGRATION_ADVISORY_LOCK_KEY: i64 = 0x5445_5354_585f_4149_u64 as i64;

pub struct PostgresAiStore {
    pool: PgPool,
}

impl PostgresAiStore {
    pub async fn connect(database_url: &str) -> anyhow::Result<Self> {
        Self::connect_with_pool_size(database_url, 24).await
    }

    pub async fn connect_with_pool_size(
        database_url: &str,
        max_connections: u32,
    ) -> anyhow::Result<Self> {
        let max_conns = max_connections.clamp(4, 128);
        let min_conns = (max_conns / 8).clamp(2, 8);
        let pool = PgPoolOptions::new()
            .max_connections(max_conns)
            .min_connections(min_conns)
            .idle_timeout(std::time::Duration::from_secs(300))
            .acquire_timeout(std::time::Duration::from_secs(10))
            .connect(database_url)
            .await?;
        let store = Self { pool };
        store.run_migrations().await?;
        Ok(store)
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub async fn run_migrations(&self) -> anyhow::Result<()> {
        let mut conn = self
            .pool
            .acquire()
            .await
            .map_err(|e| anyhow::anyhow!("获取 AI PostgreSQL 迁移连接失败: {e}"))?;

        sqlx::query("SELECT pg_advisory_lock($1)")
            .bind(AI_MIGRATION_ADVISORY_LOCK_KEY)
            .execute(&mut *conn)
            .await
            .map_err(|e| anyhow::anyhow!("获取 AI PostgreSQL 迁移锁失败: {e}"))?;

        let result: anyhow::Result<()> = async {
            sqlx::query("CREATE SCHEMA IF NOT EXISTS ai")
                .execute(&mut *conn)
                .await
                .map_err(|e| anyhow::anyhow!("初始化 ai schema 失败: {e}"))?;
            sqlx::query(
                r#"
                CREATE TABLE IF NOT EXISTS ai.schema_migrations (
                    version VARCHAR(128) PRIMARY KEY,
                    checksum VARCHAR(64) NOT NULL DEFAULT '',
                    applied_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
                )
                "#,
            )
            .execute(&mut *conn)
            .await
            .map_err(|e| anyhow::anyhow!("初始化 ai.schema_migrations 表失败: {e}"))?;

            let rows = sqlx::query("SELECT version, checksum FROM ai.schema_migrations")
                .fetch_all(&mut *conn)
                .await
                .map_err(|e| anyhow::anyhow!("读取 ai.schema_migrations 记录失败: {e}"))?;
            let mut applied: HashMap<String, String> = HashMap::with_capacity(rows.len());
            for row in rows {
                let version: String = row.try_get("version")?;
                let checksum: String = row.try_get("checksum")?;
                applied.insert(version, checksum);
            }

            for (name, sql) in MIGRATIONS {
                let checksum = migration_checksum(sql);
                if let Some(existing_checksum) = applied.get(*name) {
                    if !existing_checksum.is_empty() && existing_checksum != &checksum {
                        tracing::warn!(
                            migration = *name,
                            recorded_checksum = %existing_checksum,
                            current_checksum = %checksum,
                            "AI 数据库迁移文件校验和与已应用记录不一致，已跳过重复执行"
                        );
                    }
                    continue;
                }

                let mut tx = conn
                    .begin()
                    .await
                    .map_err(|e| anyhow::anyhow!("开启 AI 迁移事务 {name} 失败: {e}"))?;
                (&mut *tx)
                    .execute(*sql)
                    .await
                    .map_err(|e| anyhow::anyhow!("AI 数据库迁移 {name} 执行失败: {e}"))?;
                sqlx::query(
                    r#"
                    INSERT INTO ai.schema_migrations (version, checksum)
                    VALUES ($1, $2)
                    ON CONFLICT (version) DO NOTHING
                    "#,
                )
                .bind(*name)
                .bind(&checksum)
                .execute(&mut *tx)
                .await
                .map_err(|e| anyhow::anyhow!("记录 AI 数据库迁移 {name} 版本失败: {e}"))?;
                tx.commit()
                    .await
                    .map_err(|e| anyhow::anyhow!("提交 AI 迁移事务 {name} 失败: {e}"))?;
                tracing::info!(migration = *name, "已应用 AI 数据库迁移");
            }
            Ok(())
        }
        .await;

        let _ = sqlx::query("SELECT pg_advisory_unlock($1)")
            .bind(AI_MIGRATION_ADVISORY_LOCK_KEY)
            .execute(&mut *conn)
            .await;

        result
    }
}

pub(super) fn map_pg_err(err: sqlx::Error) -> StoreError {
    match err {
        sqlx::Error::RowNotFound => StoreError::NotFound,
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            StoreError::Conflict(db.message().to_string())
        }
        other => StoreError::Other(other.to_string()),
    }
}

pub(super) fn scan_model(row: &PgRow) -> StoreResult<AiModelRecord> {
    let ep_json: Json<Vec<ModelEndpointConfig>> = row.try_get("endpoints").map_err(map_pg_err)?;
    let compat_json: Json<Map<String, Value>> = row.try_get("compat").map_err(map_pg_err)?;
    let ov_json: Json<Map<String, Value>> = row.try_get("request_overrides").map_err(map_pg_err)?;
    let ct: String = row.try_get("api_key_ciphertext").map_err(map_pg_err)?;
    let nonce: String = row.try_get("api_key_nonce").map_err(map_pg_err)?;
    let supports_reasoning: bool = row.try_get("supports_reasoning").map_err(map_pg_err)?;
    let raw_levels: Vec<String> = row
        .try_get::<Json<Vec<String>>, _>("thinking_levels")
        .map(|j| j.0)
        .unwrap_or_else(|_| default_thinking_levels());
    let thinking_levels = normalize_thinking_levels(&raw_levels, supports_reasoning);
    let raw_def_thinking: String = row
        .try_get("default_thinking_level")
        .unwrap_or_else(|_| default_thinking_level());
    let default_thinking_level =
        normalize_default_thinking_level(&raw_def_thinking, &thinking_levels, supports_reasoning);
    let mut endpoints = ep_json.0;
    for ep in &mut endpoints {
        ep.has_api_key = !ep.api_key_ciphertext.is_empty();
    }
    Ok(AiModelRecord {
        id: row.try_get("id").map_err(map_pg_err)?,
        name: row.try_get("name").map_err(map_pg_err)?,
        provider: row.try_get("provider").map_err(map_pg_err)?,
        model_type: row.try_get("model_type").map_err(map_pg_err)?,
        model_id: row.try_get("model_id").map_err(map_pg_err)?,
        wire_api: row.try_get("wire_api").map_err(map_pg_err)?,
        base_url: row.try_get("base_url").map_err(map_pg_err)?,
        has_api_key: !ct.is_empty(),
        api_key_ciphertext: ct,
        api_key_nonce: nonce,
        endpoints,
        endpoint_strategy: row.try_get("endpoint_strategy").map_err(map_pg_err)?,
        compat: compat_json.0,
        request_overrides: ov_json.0,
        supports_images: row.try_get("supports_images").map_err(map_pg_err)?,
        supports_reasoning,
        thinking_prefill: row.try_get("thinking_prefill").map_err(map_pg_err)?,
        thinking_levels,
        default_thinking_level,
        context_window: row.try_get("context_window").map_err(map_pg_err)?,
        max_tokens: row.try_get("max_tokens").map_err(map_pg_err)?,
        input_price_per_1m: row.try_get("input_price_per_1m").map_err(map_pg_err)?,
        output_price_per_1m: row.try_get("output_price_per_1m").map_err(map_pg_err)?,
        is_default: row.try_get("is_default").map_err(map_pg_err)?,
        is_enabled: row.try_get("is_enabled").map_err(map_pg_err)?,
        max_concurrency: row.try_get("max_concurrency").map_err(map_pg_err)?,
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    })
}

pub(super) fn scan_session(row: &PgRow) -> StoreResult<AiSessionRecord> {
    let raw_pm: String = row
        .try_get("permission_mode")
        .unwrap_or_else(|_| default_permission_mode());
    Ok(AiSessionRecord {
        id: row.try_get("id").map_err(map_pg_err)?,
        user_id: row.try_get("user_id").map_err(map_pg_err)?,
        username: row.try_get("username").map_err(map_pg_err)?,
        project_id: row.try_get("project_id").map_err(map_pg_err)?,
        title: row.try_get("title").map_err(map_pg_err)?,
        model_id: row.try_get("model_id").map_err(map_pg_err)?,
        thinking_level: row.try_get("thinking_level").map_err(map_pg_err)?,
        permission_mode: normalize_permission_mode(&raw_pm),
        target_machine_code: row
            .try_get::<Option<String>, _>("target_machine_code")
            .unwrap_or(None)
            .filter(|s| !s.trim().is_empty()),
        target_work_dir: row
            .try_get::<Option<String>, _>("target_work_dir")
            .unwrap_or(None)
            .filter(|s| !s.trim().is_empty()),
        parent_session_id: row.try_get("parent_session_id").map_err(map_pg_err)?,
        is_archived: row.try_get("is_archived").map_err(map_pg_err)?,
        share_token: row
            .try_get::<Option<String>, _>("share_token")
            .unwrap_or(None)
            .filter(|s| !s.trim().is_empty()),
        shared_at: row
            .try_get::<Option<DateTime<Utc>>, _>("shared_at")
            .unwrap_or(None),
        last_seq: row.try_get("last_seq").map_err(map_pg_err)?,
        message_count: row.try_get("message_count").map_err(map_pg_err)?,
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    })
}

pub(super) fn scan_skill(row: &PgRow, scope: &str) -> StoreResult<SkillRecord> {
    let files: Json<BTreeMap<String, String>> = row.try_get("files").map_err(map_pg_err)?;
    Ok(SkillRecord {
        id: row.try_get("id").map_err(map_pg_err)?,
        user_id: if scope == "user" {
            Some(row.try_get("user_id").map_err(map_pg_err)?)
        } else {
            None
        },
        slug: row.try_get("slug").map_err(map_pg_err)?,
        name: row.try_get("name").map_err(map_pg_err)?,
        description: row.try_get("description").map_err(map_pg_err)?,
        content: row.try_get("content").map_err(map_pg_err)?,
        files: files.0,
        is_builtin: if scope == "global" {
            row.try_get("is_builtin").map_err(map_pg_err)?
        } else {
            false
        },
        is_enabled: row.try_get("is_enabled").map_err(map_pg_err)?,
        scope: scope.to_string(),
        workspace: None,
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    })
}

pub(super) fn scan_mcp(row: &PgRow, scope: &str) -> StoreResult<McpServerRecord> {
    let keys: Json<Vec<String>> = row.try_get("header_keys").map_err(map_pg_err)?;
    Ok(McpServerRecord {
        id: row.try_get("id").map_err(map_pg_err)?,
        user_id: if scope == "user" {
            Some(row.try_get("user_id").map_err(map_pg_err)?)
        } else {
            None
        },
        name: row.try_get("name").map_err(map_pg_err)?,
        description: row.try_get("description").map_err(map_pg_err)?,
        url: row.try_get("url").map_err(map_pg_err)?,
        headers_ciphertext: row.try_get("headers_ciphertext").map_err(map_pg_err)?,
        headers_nonce: row.try_get("headers_nonce").map_err(map_pg_err)?,
        header_keys: keys.0,
        timeout_secs: row.try_get("timeout_secs").map_err(map_pg_err)?,
        is_enabled: row.try_get("is_enabled").map_err(map_pg_err)?,
        scope: scope.to_string(),
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    })
}

#[async_trait]
impl AiStore for PostgresAiStore {
    async fn list_models(&self) -> StoreResult<Vec<AiModelRecord>> {
        self.pg_list_models().await
    }

    async fn get_model(&self, id: &str) -> StoreResult<AiModelRecord> {
        self.pg_get_model(id).await
    }

    async fn get_model_by_name(&self, name: &str) -> StoreResult<AiModelRecord> {
        self.pg_get_model_by_name(name).await
    }

    async fn upsert_model(&self, model: AiModelRecord) -> StoreResult<AiModelRecord> {
        self.pg_upsert_model(model).await
    }

    async fn delete_model(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_model(id).await
    }

    async fn get_agent_config(&self) -> StoreResult<WorkspaceAgentConfig> {
        self.pg_get_agent_config().await
    }

    async fn save_agent_config(
        &self,
        cfg: WorkspaceAgentConfig,
    ) -> StoreResult<WorkspaceAgentConfig> {
        self.pg_save_agent_config(cfg).await
    }

    async fn list_projects(&self, user_id: &str) -> StoreResult<Vec<WorkspaceProject>> {
        self.pg_list_projects(user_id).await
    }

    async fn get_project(&self, id: &str) -> StoreResult<WorkspaceProject> {
        self.pg_get_project(id).await
    }

    async fn upsert_project(&self, project: WorkspaceProject) -> StoreResult<WorkspaceProject> {
        self.pg_upsert_project(project).await
    }

    async fn delete_project(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_project(id).await
    }

    async fn list_sessions(
        &self,
        user_id: &str,
        include_archived: bool,
    ) -> StoreResult<Vec<AiSessionRecord>> {
        self.pg_list_sessions(user_id, include_archived).await
    }

    async fn get_session(&self, id: &str) -> StoreResult<AiSessionRecord> {
        self.pg_get_session(id).await
    }

    async fn get_session_by_share_token(&self, token: &str) -> StoreResult<AiSessionRecord> {
        self.pg_get_session_by_share_token(token).await
    }

    async fn upsert_session(&self, session: AiSessionRecord) -> StoreResult<AiSessionRecord> {
        self.pg_upsert_session(session).await
    }

    async fn patch_session(
        &self,
        id: &str,
        patch: SessionMetadataPatch,
    ) -> StoreResult<AiSessionRecord> {
        self.pg_patch_session(id, patch).await
    }

    async fn set_session_share(
        &self,
        id: &str,
        share_token: Option<String>,
        shared_at: Option<DateTime<Utc>>,
    ) -> StoreResult<AiSessionRecord> {
        self.pg_set_session_share(id, share_token, shared_at).await
    }

    async fn apply_prompt_session_update(
        &self,
        id: &str,
        update: SessionPromptStartUpdate,
    ) -> StoreResult<AiSessionRecord> {
        self.pg_apply_prompt_session_update(id, update).await
    }

    async fn increment_session_message_count(&self, id: &str, delta: i32) -> StoreResult<bool> {
        self.pg_increment_session_message_count(id, delta).await
    }

    async fn delete_session(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_session(id).await
    }

    async fn append_session_mutations(
        &self,
        session_id: &str,
        mutations: &[Value],
    ) -> StoreResult<i64> {
        self.pg_append_session_mutations(session_id, mutations)
            .await
    }

    async fn load_session_mutations(&self, session_id: &str) -> StoreResult<Vec<(i64, Value)>> {
        self.pg_load_session_mutations(session_id).await
    }

    async fn replace_session_mutations(
        &self,
        session_id: &str,
        mutations: &[Value],
    ) -> StoreResult<i64> {
        self.pg_replace_session_mutations(session_id, mutations)
            .await
    }

    async fn list_global_skills(&self) -> StoreResult<Vec<SkillRecord>> {
        self.pg_list_global_skills().await
    }

    async fn get_global_skill(&self, id: &str) -> StoreResult<SkillRecord> {
        self.pg_get_global_skill(id).await
    }

    async fn upsert_global_skill(&self, skill: SkillRecord) -> StoreResult<SkillRecord> {
        self.pg_upsert_global_skill(skill).await
    }

    async fn delete_global_skill(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_global_skill(id).await
    }

    async fn list_user_skills(&self, user_id: &str) -> StoreResult<Vec<SkillRecord>> {
        self.pg_list_user_skills(user_id).await
    }

    async fn get_user_skill(&self, id: &str) -> StoreResult<SkillRecord> {
        self.pg_get_user_skill(id).await
    }

    async fn upsert_user_skill(&self, skill: SkillRecord) -> StoreResult<SkillRecord> {
        self.pg_upsert_user_skill(skill).await
    }

    async fn delete_user_skill(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_user_skill(id).await
    }

    async fn list_global_mcp_servers(&self) -> StoreResult<Vec<McpServerRecord>> {
        self.pg_list_global_mcp_servers().await
    }

    async fn get_global_mcp_server(&self, id: &str) -> StoreResult<McpServerRecord> {
        self.pg_get_global_mcp_server(id).await
    }

    async fn upsert_global_mcp_server(&self, srv: McpServerRecord) -> StoreResult<McpServerRecord> {
        self.pg_upsert_global_mcp_server(srv).await
    }

    async fn delete_global_mcp_server(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_global_mcp_server(id).await
    }

    async fn list_user_mcp_servers(&self, user_id: &str) -> StoreResult<Vec<McpServerRecord>> {
        self.pg_list_user_mcp_servers(user_id).await
    }

    async fn get_user_mcp_server(&self, id: &str) -> StoreResult<McpServerRecord> {
        self.pg_get_user_mcp_server(id).await
    }

    async fn upsert_user_mcp_server(&self, srv: McpServerRecord) -> StoreResult<McpServerRecord> {
        self.pg_upsert_user_mcp_server(srv).await
    }

    async fn delete_user_mcp_server(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_user_mcp_server(id).await
    }

    async fn get_user_prefs(&self, user_id: &str) -> StoreResult<UserWorkspacePrefs> {
        self.pg_get_user_prefs(user_id).await
    }

    async fn save_user_prefs(&self, prefs: UserWorkspacePrefs) -> StoreResult<UserWorkspacePrefs> {
        self.pg_save_user_prefs(prefs).await
    }

    async fn create_attachment(&self, rec: AttachmentRecord) -> StoreResult<AttachmentRecord> {
        self.pg_create_attachment(rec).await
    }

    async fn get_attachment(&self, id: &str) -> StoreResult<AttachmentRecord> {
        self.pg_get_attachment(id).await
    }

    async fn list_attachments(
        &self,
        user_id: &str,
        session_id: &str,
    ) -> StoreResult<Vec<AttachmentRecord>> {
        self.pg_list_attachments(user_id, session_id).await
    }

    async fn delete_attachment(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_attachment(id).await
    }

    async fn delete_expired_attachments(
        &self,
        now: DateTime<Utc>,
    ) -> StoreResult<Vec<AttachmentRecord>> {
        self.pg_delete_expired_attachments(now).await
    }

    async fn record_usage(&self, entry: UsageLedgerEntry) -> StoreResult<()> {
        self.pg_record_usage(entry).await
    }

    async fn query_usage_summary(
        &self,
        days: i64,
        user_id: Option<&str>,
        limit: usize,
    ) -> StoreResult<UsageSummaryResponse> {
        self.pg_query_usage_summary(days, user_id, limit).await
    }
}
