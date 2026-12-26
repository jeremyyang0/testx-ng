use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::types::Json;
use sqlx::Row;
use uuid::Uuid;

use crate::domain::*;
use crate::store::{
    AiStore, SessionMetadataPatch, SessionPromptStartUpdate, StoreError, StoreResult,
};

use super::{map_pg_err, scan_session, PostgresAiStore};

impl PostgresAiStore {
    pub(super) async fn pg_list_projects(
        &self,
        user_id: &str,
    ) -> StoreResult<Vec<WorkspaceProject>> {
        let rows = sqlx::query(
            "SELECT * FROM ai.workspace_projects WHERE user_id = $1 ORDER BY updated_at DESC",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        rows.iter()
            .map(|r| {
                Ok(WorkspaceProject {
                    id: r.try_get("id").map_err(map_pg_err)?,
                    user_id: r.try_get("user_id").map_err(map_pg_err)?,
                    name: r.try_get("name").map_err(map_pg_err)?,
                    description: r.try_get("description").map_err(map_pg_err)?,
                    testx_project_id: r.try_get("testx_project_id").map_err(map_pg_err)?,
                    system_prompt: r.try_get("system_prompt").map_err(map_pg_err)?,
                    default_model_id: r.try_get("default_model_id").map_err(map_pg_err)?,
                    created_at: r.try_get("created_at").map_err(map_pg_err)?,
                    updated_at: r.try_get("updated_at").map_err(map_pg_err)?,
                })
            })
            .collect()
    }

    pub(super) async fn pg_get_project(&self, id: &str) -> StoreResult<WorkspaceProject> {
        let r = sqlx::query("SELECT * FROM ai.workspace_projects WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        Ok(WorkspaceProject {
            id: r.try_get("id").map_err(map_pg_err)?,
            user_id: r.try_get("user_id").map_err(map_pg_err)?,
            name: r.try_get("name").map_err(map_pg_err)?,
            description: r.try_get("description").map_err(map_pg_err)?,
            testx_project_id: r.try_get("testx_project_id").map_err(map_pg_err)?,
            system_prompt: r.try_get("system_prompt").map_err(map_pg_err)?,
            default_model_id: r.try_get("default_model_id").map_err(map_pg_err)?,
            created_at: r.try_get("created_at").map_err(map_pg_err)?,
            updated_at: r.try_get("updated_at").map_err(map_pg_err)?,
        })
    }

    pub(super) async fn pg_upsert_project(
        &self,
        mut project: WorkspaceProject,
    ) -> StoreResult<WorkspaceProject> {
        if project.id.is_empty() {
            project.id = Uuid::new_v4().to_string();
        }
        sqlx::query(
            r#"
            INSERT INTO ai.workspace_projects (
                id, user_id, name, description, testx_project_id, system_prompt, default_model_id, updated_at
            ) VALUES ($1,$2,$3,$4,$5,$6,$7,NOW())
            ON CONFLICT (id) DO UPDATE SET
                name = EXCLUDED.name,
                description = EXCLUDED.description,
                testx_project_id = EXCLUDED.testx_project_id,
                system_prompt = EXCLUDED.system_prompt,
                default_model_id = EXCLUDED.default_model_id,
                updated_at = NOW()
            "#,
        )
        .bind(&project.id)
        .bind(&project.user_id)
        .bind(&project.name)
        .bind(&project.description)
        .bind(&project.testx_project_id)
        .bind(&project.system_prompt)
        .bind(&project.default_model_id)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        self.get_project(&project.id).await
    }

    pub(super) async fn pg_delete_project(&self, id: &str) -> StoreResult<()> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        sqlx::query("UPDATE ai.sessions SET project_id = NULL WHERE project_id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        let res = sqlx::query("DELETE FROM ai.workspace_projects WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        tx.commit().await.map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(super) async fn pg_list_sessions(
        &self,
        user_id: &str,
        include_archived: bool,
    ) -> StoreResult<Vec<AiSessionRecord>> {
        let sql = if include_archived {
            "SELECT * FROM ai.sessions WHERE user_id = $1 ORDER BY updated_at DESC LIMIT 200"
        } else {
            "SELECT * FROM ai.sessions WHERE user_id = $1 AND is_archived = FALSE ORDER BY updated_at DESC LIMIT 200"
        };
        let rows = sqlx::query(sql)
            .bind(user_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(scan_session).collect()
    }

    pub(super) async fn pg_get_session(&self, id: &str) -> StoreResult<AiSessionRecord> {
        let row = sqlx::query("SELECT * FROM ai.sessions WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        scan_session(&row)
    }

    pub(super) async fn pg_get_session_by_share_token(
        &self,
        token: &str,
    ) -> StoreResult<AiSessionRecord> {
        let tok = token.trim();
        if tok.is_empty() {
            return Err(StoreError::NotFound);
        }
        let row = sqlx::query(
            "SELECT * FROM ai.sessions WHERE share_token = $1 AND share_token IS NOT NULL AND share_token <> ''",
        )
        .bind(tok)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_session(&row)
    }

    pub(super) async fn pg_upsert_session(
        &self,
        mut session: AiSessionRecord,
    ) -> StoreResult<AiSessionRecord> {
        if session.id.is_empty() {
            session.id = Uuid::new_v4().to_string();
        }
        let perm_mode = normalize_permission_mode(&session.permission_mode);
        let share_token = session
            .share_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let target_machine_code = session
            .target_machine_code
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let target_work_dir = if target_machine_code.is_some() {
            session
                .target_work_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        };
        let row = sqlx::query(
            r#"
            INSERT INTO ai.sessions (
                id, user_id, username, project_id, title, model_id, thinking_level,
                permission_mode, target_machine_code, target_work_dir,
                parent_session_id, is_archived, share_token, shared_at,
                last_seq, message_count, updated_at
            ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,NOW())
            ON CONFLICT (id) DO UPDATE SET
                project_id = EXCLUDED.project_id,
                title = EXCLUDED.title,
                model_id = EXCLUDED.model_id,
                thinking_level = EXCLUDED.thinking_level,
                permission_mode = EXCLUDED.permission_mode,
                target_machine_code = EXCLUDED.target_machine_code,
                target_work_dir = EXCLUDED.target_work_dir,
                is_archived = EXCLUDED.is_archived,
                share_token = EXCLUDED.share_token,
                shared_at = EXCLUDED.shared_at,
                last_seq = GREATEST(ai.sessions.last_seq, EXCLUDED.last_seq),
                message_count = EXCLUDED.message_count,
                updated_at = NOW()
            RETURNING *
            "#,
        )
        .bind(&session.id)
        .bind(&session.user_id)
        .bind(&session.username)
        .bind(&session.project_id)
        .bind(&session.title)
        .bind(&session.model_id)
        .bind(&session.thinking_level)
        .bind(&perm_mode)
        .bind(&target_machine_code)
        .bind(&target_work_dir)
        .bind(&session.parent_session_id)
        .bind(session.is_archived)
        .bind(&share_token)
        .bind(session.shared_at)
        .bind(session.last_seq)
        .bind(session.message_count)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_session(&row)
    }

    pub(super) async fn pg_patch_session(
        &self,
        id: &str,
        patch: SessionMetadataPatch,
    ) -> StoreResult<AiSessionRecord> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let cur_row = sqlx::query("SELECT * FROM ai.sessions WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        let mut cur = scan_session(&cur_row)?;
        if let Some(t) = patch.title {
            if !t.trim().is_empty() {
                cur.title = t.trim().to_string();
            }
        }
        if let Some(pid) = patch.project_id {
            cur.project_id = pid;
        }
        if let Some(mid) = patch.model_id {
            cur.model_id = mid;
        }
        if let Some(tl) = patch.thinking_level {
            if !tl.trim().is_empty() {
                cur.thinking_level = tl;
            }
        }
        if let Some(pm) = patch.permission_mode {
            if !pm.trim().is_empty() {
                cur.permission_mode = normalize_permission_mode(&pm);
            }
        }
        if let Some(tmc) = patch.target_machine_code {
            let next_code = tmc
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if next_code != cur.target_machine_code {
                cur.target_work_dir = None;
            }
            cur.target_machine_code = next_code;
        }
        if let Some(twd) = patch.target_work_dir {
            cur.target_work_dir = if cur.target_machine_code.is_some() {
                twd.as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            } else {
                None
            };
        }
        if cur.target_machine_code.is_none() {
            cur.target_work_dir = None;
        }
        if let Some(ar) = patch.is_archived {
            cur.is_archived = ar;
        }
        let row = sqlx::query(
            r#"
            UPDATE ai.sessions
            SET title = $2,
                project_id = $3,
                model_id = $4,
                thinking_level = $5,
                permission_mode = $6,
                target_machine_code = $7,
                target_work_dir = $8,
                is_archived = $9,
                updated_at = NOW()
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(&cur.title)
        .bind(&cur.project_id)
        .bind(&cur.model_id)
        .bind(&cur.thinking_level)
        .bind(&cur.permission_mode)
        .bind(&cur.target_machine_code)
        .bind(&cur.target_work_dir)
        .bind(cur.is_archived)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_pg_err)?;
        tx.commit().await.map_err(map_pg_err)?;
        scan_session(&row)
    }

    pub(super) async fn pg_set_session_share(
        &self,
        id: &str,
        share_token: Option<String>,
        shared_at: Option<DateTime<Utc>>,
    ) -> StoreResult<AiSessionRecord> {
        let clean_tok = share_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let row = sqlx::query(
            r#"
            UPDATE ai.sessions
            SET share_token = $2,
                shared_at = $3,
                updated_at = NOW()
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(&clean_tok)
        .bind(shared_at)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_session(&row)
    }

    pub(super) async fn pg_apply_prompt_session_update(
        &self,
        id: &str,
        update: SessionPromptStartUpdate,
    ) -> StoreResult<AiSessionRecord> {
        let perm_mode = normalize_permission_mode(&update.permission_mode);
        let auto_title = update
            .auto_title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let set_target_machine = update.target_machine_code.is_some();
        let target_machine_val = update
            .target_machine_code
            .flatten()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let set_target_work_dir = update.target_work_dir.is_some();
        let target_work_dir_val = update
            .target_work_dir
            .flatten()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let row = sqlx::query(
            r#"
            UPDATE ai.sessions
            SET title = CASE
                    WHEN ($2::text IS NOT NULL) AND (TRIM(title) = '' OR title = '新对话') THEN $2
                    ELSE title
                END,
                model_id = $3,
                thinking_level = $4,
                permission_mode = $5,
                target_machine_code = CASE
                    WHEN $6 AND message_count = 0 THEN $7
                    ELSE target_machine_code
                END,
                target_work_dir = CASE
                    WHEN $6 AND message_count = 0 AND $7::text IS NULL THEN NULL
                    WHEN $8 AND message_count = 0 THEN CASE
                        WHEN COALESCE(CASE WHEN $6 THEN $7 ELSE target_machine_code END, '') = '' THEN NULL
                        ELSE $9
                    END
                    ELSE target_work_dir
                END,
                message_count = message_count + 1,
                updated_at = NOW()
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(&auto_title)
        .bind(&update.model_id)
        .bind(&update.thinking_level)
        .bind(&perm_mode)
        .bind(set_target_machine)
        .bind(&target_machine_val)
        .bind(set_target_work_dir)
        .bind(&target_work_dir_val)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_session(&row)
    }

    pub(super) async fn pg_increment_session_message_count(
        &self,
        id: &str,
        delta: i32,
    ) -> StoreResult<bool> {
        let res = sqlx::query(
            r#"
            UPDATE ai.sessions
            SET message_count = GREATEST(0, message_count + $2),
                updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(id)
        .bind(delta)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        Ok(res.rows_affected() > 0)
    }

    pub(super) async fn pg_delete_session(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM ai.sessions WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(super) async fn pg_append_session_mutations(
        &self,
        session_id: &str,
        mutations: &[Value],
    ) -> StoreResult<i64> {
        if mutations.is_empty() {
            let s = self.get_session(session_id).await?;
            return Ok(s.last_seq);
        }
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        // 按 session 行级加锁，避免并发工具调用同时写入同一会话触发 uq_ai_session_mutations_seq 冲突
        sqlx::query("SELECT id FROM ai.sessions WHERE id = $1 FOR UPDATE")
            .bind(session_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        let cur: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(seq), 0) FROM ai.session_mutations WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_pg_err)?;
        let mut seq = cur;
        for m in mutations {
            seq += 1;
            sqlx::query(
                "INSERT INTO ai.session_mutations (session_id, seq, mutation) VALUES ($1, $2, $3)",
            )
            .bind(session_id)
            .bind(seq)
            .bind(Json(m))
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        }
        sqlx::query("UPDATE ai.sessions SET last_seq = $2, updated_at = NOW() WHERE id = $1")
            .bind(session_id)
            .bind(seq)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        tx.commit().await.map_err(map_pg_err)?;
        Ok(seq)
    }

    pub(super) async fn pg_load_session_mutations(
        &self,
        session_id: &str,
    ) -> StoreResult<Vec<(i64, Value)>> {
        let rows = sqlx::query(
            "SELECT seq, mutation FROM ai.session_mutations WHERE session_id = $1 ORDER BY seq ASC",
        )
        .bind(session_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let seq: i64 = r.try_get("seq").map_err(map_pg_err)?;
            let mut_json: Json<Value> = r.try_get("mutation").map_err(map_pg_err)?;
            out.push((seq, mut_json.0));
        }
        Ok(out)
    }

    pub(super) async fn pg_replace_session_mutations(
        &self,
        session_id: &str,
        mutations: &[Value],
    ) -> StoreResult<i64> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        // 按 session 行级加锁并确认会话未被删除，串行化同一会话的快照持久化
        let exists: Option<i64> =
            sqlx::query_scalar("SELECT last_seq FROM ai.sessions WHERE id = $1 FOR UPDATE")
                .bind(session_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_pg_err)?;
        let Some(prev_last_seq) = exists else {
            return Err(StoreError::NotFound);
        };
        sqlx::query("DELETE FROM ai.session_mutations WHERE session_id = $1")
            .bind(session_id)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        let mut seq = 0i64;
        for m in mutations {
            seq += 1;
            sqlx::query(
                "INSERT INTO ai.session_mutations (session_id, seq, mutation) VALUES ($1, $2, $3)",
            )
            .bind(session_id)
            .bind(seq)
            .bind(Json(m))
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        }
        let next_last_seq = (prev_last_seq + 1).max(seq);
        sqlx::query("UPDATE ai.sessions SET last_seq = $2, updated_at = NOW() WHERE id = $1")
            .bind(session_id)
            .bind(next_last_seq)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        tx.commit().await.map_err(map_pg_err)?;
        Ok(next_last_seq)
    }

    pub(super) async fn pg_create_attachment(
        &self,
        mut rec: AttachmentRecord,
    ) -> StoreResult<AttachmentRecord> {
        if rec.id.is_empty() {
            rec.id = Uuid::new_v4().to_string();
        }
        sqlx::query(
            r#"
            INSERT INTO ai.attachments (
                id, user_id, session_id, filename, mime_type, kind, size_bytes, storage_path, text_preview, expires_at
            ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
            "#,
        )
        .bind(&rec.id)
        .bind(&rec.user_id)
        .bind(&rec.session_id)
        .bind(&rec.filename)
        .bind(&rec.mime_type)
        .bind(&rec.kind)
        .bind(rec.size_bytes)
        .bind(&rec.storage_path)
        .bind(&rec.text_preview)
        .bind(rec.expires_at)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        self.get_attachment(&rec.id).await
    }

    pub(super) async fn pg_get_attachment(&self, id: &str) -> StoreResult<AttachmentRecord> {
        let r = sqlx::query("SELECT * FROM ai.attachments WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        Ok(AttachmentRecord {
            id: r.try_get("id").map_err(map_pg_err)?,
            user_id: r.try_get("user_id").map_err(map_pg_err)?,
            session_id: r.try_get("session_id").map_err(map_pg_err)?,
            filename: r.try_get("filename").map_err(map_pg_err)?,
            mime_type: r.try_get("mime_type").map_err(map_pg_err)?,
            kind: r.try_get("kind").map_err(map_pg_err)?,
            size_bytes: r.try_get("size_bytes").map_err(map_pg_err)?,
            storage_path: r.try_get("storage_path").map_err(map_pg_err)?,
            text_preview: r.try_get("text_preview").map_err(map_pg_err)?,
            expires_at: r.try_get("expires_at").map_err(map_pg_err)?,
            created_at: r.try_get("created_at").map_err(map_pg_err)?,
        })
    }

    pub(super) async fn pg_list_attachments(
        &self,
        user_id: &str,
        session_id: &str,
    ) -> StoreResult<Vec<AttachmentRecord>> {
        let rows = if session_id.is_empty() {
            sqlx::query(
                "SELECT * FROM ai.attachments WHERE user_id = $1 ORDER BY created_at DESC LIMIT 100",
            )
            .bind(user_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?
        } else {
            sqlx::query(
                "SELECT * FROM ai.attachments WHERE user_id = $1 AND session_id = $2 ORDER BY created_at DESC LIMIT 100",
            )
            .bind(user_id)
            .bind(session_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?
        };
        rows.iter()
            .map(|r| {
                Ok(AttachmentRecord {
                    id: r.try_get("id").map_err(map_pg_err)?,
                    user_id: r.try_get("user_id").map_err(map_pg_err)?,
                    session_id: r.try_get("session_id").map_err(map_pg_err)?,
                    filename: r.try_get("filename").map_err(map_pg_err)?,
                    mime_type: r.try_get("mime_type").map_err(map_pg_err)?,
                    kind: r.try_get("kind").map_err(map_pg_err)?,
                    size_bytes: r.try_get("size_bytes").map_err(map_pg_err)?,
                    storage_path: r.try_get("storage_path").map_err(map_pg_err)?,
                    text_preview: r.try_get("text_preview").map_err(map_pg_err)?,
                    expires_at: r.try_get("expires_at").map_err(map_pg_err)?,
                    created_at: r.try_get("created_at").map_err(map_pg_err)?,
                })
            })
            .collect()
    }

    pub(super) async fn pg_delete_attachment(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM ai.attachments WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(super) async fn pg_delete_expired_attachments(
        &self,
        now: DateTime<Utc>,
    ) -> StoreResult<Vec<AttachmentRecord>> {
        let rows = sqlx::query("DELETE FROM ai.attachments WHERE expires_at < $1 RETURNING *")
            .bind(now)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        rows.iter()
            .map(|r| {
                Ok(AttachmentRecord {
                    id: r.try_get("id").map_err(map_pg_err)?,
                    user_id: r.try_get("user_id").map_err(map_pg_err)?,
                    session_id: r.try_get("session_id").map_err(map_pg_err)?,
                    filename: r.try_get("filename").map_err(map_pg_err)?,
                    mime_type: r.try_get("mime_type").map_err(map_pg_err)?,
                    kind: r.try_get("kind").map_err(map_pg_err)?,
                    size_bytes: r.try_get("size_bytes").map_err(map_pg_err)?,
                    storage_path: r.try_get("storage_path").map_err(map_pg_err)?,
                    text_preview: r.try_get("text_preview").map_err(map_pg_err)?,
                    expires_at: r.try_get("expires_at").map_err(map_pg_err)?,
                    created_at: r.try_get("created_at").map_err(map_pg_err)?,
                })
            })
            .collect()
    }
}
