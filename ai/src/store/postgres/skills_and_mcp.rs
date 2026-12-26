use sqlx::types::Json;
use uuid::Uuid;

use crate::domain::*;
use crate::store::{StoreError, StoreResult};

use super::{map_pg_err, scan_mcp, scan_skill, PostgresAiStore};

impl PostgresAiStore {
    pub(super) async fn pg_list_global_skills(&self) -> StoreResult<Vec<SkillRecord>> {
        let rows = sqlx::query("SELECT * FROM ai.skills ORDER BY is_builtin DESC, slug ASC")
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(|r| scan_skill(r, "global")).collect()
    }

    pub(super) async fn pg_get_global_skill(&self, id: &str) -> StoreResult<SkillRecord> {
        let row = sqlx::query("SELECT * FROM ai.skills WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        scan_skill(&row, "global")
    }

    pub(super) async fn pg_upsert_global_skill(
        &self,
        mut skill: SkillRecord,
    ) -> StoreResult<SkillRecord> {
        if skill.id.is_empty() {
            skill.id = Uuid::new_v4().to_string();
        }
        let row = sqlx::query(
            r#"
            INSERT INTO ai.skills (id, slug, name, description, content, files, is_builtin, is_enabled, updated_at)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,NOW())
            ON CONFLICT (slug) DO UPDATE SET
                name = EXCLUDED.name,
                description = EXCLUDED.description,
                content = EXCLUDED.content,
                files = EXCLUDED.files,
                is_enabled = EXCLUDED.is_enabled,
                updated_at = NOW()
            RETURNING *
            "#,
        )
        .bind(&skill.id)
        .bind(&skill.slug)
        .bind(&skill.name)
        .bind(&skill.description)
        .bind(&skill.content)
        .bind(Json(&skill.files))
        .bind(skill.is_builtin)
        .bind(skill.is_enabled)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_skill(&row, "global")
    }

    pub(super) async fn pg_delete_global_skill(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM ai.skills WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(super) async fn pg_list_user_skills(&self, user_id: &str) -> StoreResult<Vec<SkillRecord>> {
        let rows = sqlx::query("SELECT * FROM ai.user_skills WHERE user_id = $1 ORDER BY slug ASC")
            .bind(user_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(|r| scan_skill(r, "user")).collect()
    }

    pub(super) async fn pg_get_user_skill(&self, id: &str) -> StoreResult<SkillRecord> {
        let row = sqlx::query("SELECT * FROM ai.user_skills WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        scan_skill(&row, "user")
    }

    pub(super) async fn pg_upsert_user_skill(
        &self,
        mut skill: SkillRecord,
    ) -> StoreResult<SkillRecord> {
        if skill.id.is_empty() {
            skill.id = Uuid::new_v4().to_string();
        }
        let uid = skill.user_id.clone().unwrap_or_default();
        let row = sqlx::query(
            r#"
            INSERT INTO ai.user_skills (id, user_id, slug, name, description, content, files, is_enabled, updated_at)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,NOW())
            ON CONFLICT (user_id, slug) DO UPDATE SET
                name = EXCLUDED.name,
                description = EXCLUDED.description,
                content = EXCLUDED.content,
                files = EXCLUDED.files,
                is_enabled = EXCLUDED.is_enabled,
                updated_at = NOW()
            RETURNING *
            "#,
        )
        .bind(&skill.id)
        .bind(&uid)
        .bind(&skill.slug)
        .bind(&skill.name)
        .bind(&skill.description)
        .bind(&skill.content)
        .bind(Json(&skill.files))
        .bind(skill.is_enabled)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_skill(&row, "user")
    }

    pub(super) async fn pg_delete_user_skill(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM ai.user_skills WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(super) async fn pg_list_global_mcp_servers(&self) -> StoreResult<Vec<McpServerRecord>> {
        let rows = sqlx::query("SELECT * FROM ai.mcp_servers ORDER BY name ASC")
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(|r| scan_mcp(r, "global")).collect()
    }

    pub(super) async fn pg_get_global_mcp_server(&self, id: &str) -> StoreResult<McpServerRecord> {
        let row = sqlx::query("SELECT * FROM ai.mcp_servers WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        scan_mcp(&row, "global")
    }

    pub(super) async fn pg_upsert_global_mcp_server(
        &self,
        mut srv: McpServerRecord,
    ) -> StoreResult<McpServerRecord> {
        if srv.id.is_empty() {
            srv.id = Uuid::new_v4().to_string();
        }
        let row = sqlx::query(
            r#"
            INSERT INTO ai.mcp_servers (
                id, name, description, url, headers_ciphertext, headers_nonce, header_keys, timeout_secs, is_enabled, updated_at
            ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,NOW())
            ON CONFLICT (id) DO UPDATE SET
                name = EXCLUDED.name,
                description = EXCLUDED.description,
                url = EXCLUDED.url,
                headers_ciphertext = EXCLUDED.headers_ciphertext,
                headers_nonce = EXCLUDED.headers_nonce,
                header_keys = EXCLUDED.header_keys,
                timeout_secs = EXCLUDED.timeout_secs,
                is_enabled = EXCLUDED.is_enabled,
                updated_at = NOW()
            RETURNING *
            "#,
        )
        .bind(&srv.id)
        .bind(&srv.name)
        .bind(&srv.description)
        .bind(&srv.url)
        .bind(&srv.headers_ciphertext)
        .bind(&srv.headers_nonce)
        .bind(Json(&srv.header_keys))
        .bind(srv.timeout_secs)
        .bind(srv.is_enabled)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_mcp(&row, "global")
    }

    pub(super) async fn pg_delete_global_mcp_server(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM ai.mcp_servers WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(super) async fn pg_list_user_mcp_servers(
        &self,
        user_id: &str,
    ) -> StoreResult<Vec<McpServerRecord>> {
        let rows =
            sqlx::query("SELECT * FROM ai.user_mcp_servers WHERE user_id = $1 ORDER BY name ASC")
                .bind(user_id)
                .fetch_all(&self.pool)
                .await
                .map_err(map_pg_err)?;
        rows.iter().map(|r| scan_mcp(r, "user")).collect()
    }

    pub(super) async fn pg_get_user_mcp_server(&self, id: &str) -> StoreResult<McpServerRecord> {
        let row = sqlx::query("SELECT * FROM ai.user_mcp_servers WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        scan_mcp(&row, "user")
    }

    pub(super) async fn pg_upsert_user_mcp_server(
        &self,
        mut srv: McpServerRecord,
    ) -> StoreResult<McpServerRecord> {
        if srv.id.is_empty() {
            srv.id = Uuid::new_v4().to_string();
        }
        let uid = srv.user_id.clone().unwrap_or_default();
        let row = sqlx::query(
            r#"
            INSERT INTO ai.user_mcp_servers (
                id, user_id, name, description, url, headers_ciphertext, headers_nonce, header_keys, timeout_secs, is_enabled, updated_at
            ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,NOW())
            ON CONFLICT (id) DO UPDATE SET
                name = EXCLUDED.name,
                description = EXCLUDED.description,
                url = EXCLUDED.url,
                headers_ciphertext = EXCLUDED.headers_ciphertext,
                headers_nonce = EXCLUDED.headers_nonce,
                header_keys = EXCLUDED.header_keys,
                timeout_secs = EXCLUDED.timeout_secs,
                is_enabled = EXCLUDED.is_enabled,
                updated_at = NOW()
            RETURNING *
            "#,
        )
        .bind(&srv.id)
        .bind(&uid)
        .bind(&srv.name)
        .bind(&srv.description)
        .bind(&srv.url)
        .bind(&srv.headers_ciphertext)
        .bind(&srv.headers_nonce)
        .bind(Json(&srv.header_keys))
        .bind(srv.timeout_secs)
        .bind(srv.is_enabled)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_mcp(&row, "user")
    }

    pub(super) async fn pg_delete_user_mcp_server(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM ai.user_mcp_servers WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }
}
