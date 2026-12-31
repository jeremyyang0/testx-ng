use chrono::Utc;
use sqlx::types::Json;
use sqlx::Row;
use std::collections::HashMap;

use crate::knowledge::domain::*;
use crate::knowledge::store::KbStore;
use crate::store::{StoreError, StoreResult};

use super::{map_pg, scan_base, scan_member, scan_space, PostgresKbStore};

impl PostgresKbStore {
    pub(super) async fn pg_get_settings(&self) -> StoreResult<KbPlatformSettings> {
        let row = sqlx::query("SELECT * FROM ai.kb_platform_settings WHERE id = 1")
            .fetch_optional(&self.pool)
            .await
            .map_err(map_pg)?;
        let Some(r) = row else {
            return Ok(KbPlatformSettings::default());
        };
        let def_cfg: Json<KbDefaultConfig> = r
            .try_get("default_config")
            .unwrap_or_else(|_| Json(KbDefaultConfig::default()));
        let ct: String = r.try_get("ocr_parser_token_ciphertext").map_err(map_pg)?;
        let nonce: String = r.try_get("ocr_parser_token_nonce").map_err(map_pg)?;
        Ok(KbPlatformSettings {
            embedding_model_id: r.try_get("embedding_model_id").map_err(map_pg)?,
            rerank_model_id: r.try_get("rerank_model_id").map_err(map_pg)?,
            vlm_model_id: r.try_get("vlm_model_id").map_err(map_pg)?,
            summary_model_id: r.try_get("summary_model_id").map_err(map_pg)?,
            chat_model_id: r.try_get("chat_model_id").map_err(map_pg)?,
            default_config: def_cfg.0,
            ocr_parser_url: r.try_get("ocr_parser_url").map_err(map_pg)?,
            has_ocr_parser_token: !ct.is_empty(),
            ocr_parser_token_ciphertext: ct,
            ocr_parser_token_nonce: nonce,
            vlm_pdf_fallback_enabled: r.try_get("vlm_pdf_fallback_enabled").map_err(map_pg)?,
            updated_at: r.try_get("updated_at").map_err(map_pg)?,
        })
    }

    pub(super) async fn pg_save_settings(
        &self,
        mut s: KbPlatformSettings,
    ) -> StoreResult<KbPlatformSettings> {
        s.default_config.sanitize();
        s.updated_at = Utc::now();
        s.has_ocr_parser_token = !s.ocr_parser_token_ciphertext.is_empty();
        sqlx::query(
            r#"
            INSERT INTO ai.kb_platform_settings (
                id, embedding_model_id, rerank_model_id, vlm_model_id, summary_model_id, chat_model_id,
                default_config, ocr_parser_url, ocr_parser_token_ciphertext, ocr_parser_token_nonce,
                vlm_pdf_fallback_enabled, updated_at
            ) VALUES (1, $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
            ON CONFLICT (id) DO UPDATE SET
                embedding_model_id = EXCLUDED.embedding_model_id,
                rerank_model_id = EXCLUDED.rerank_model_id,
                vlm_model_id = EXCLUDED.vlm_model_id,
                summary_model_id = EXCLUDED.summary_model_id,
                chat_model_id = EXCLUDED.chat_model_id,
                default_config = EXCLUDED.default_config,
                ocr_parser_url = EXCLUDED.ocr_parser_url,
                ocr_parser_token_ciphertext = EXCLUDED.ocr_parser_token_ciphertext,
                ocr_parser_token_nonce = EXCLUDED.ocr_parser_token_nonce,
                vlm_pdf_fallback_enabled = EXCLUDED.vlm_pdf_fallback_enabled,
                updated_at = EXCLUDED.updated_at
            "#,
        )
        .bind(&s.embedding_model_id)
        .bind(&s.rerank_model_id)
        .bind(&s.vlm_model_id)
        .bind(&s.summary_model_id)
        .bind(&s.chat_model_id)
        .bind(Json(&s.default_config))
        .bind(&s.ocr_parser_url)
        .bind(&s.ocr_parser_token_ciphertext)
        .bind(&s.ocr_parser_token_nonce)
        .bind(s.vlm_pdf_fallback_enabled)
        .bind(s.updated_at)
        .execute(&self.pool)
        .await
        .map_err(map_pg)?;
        Ok(s)
    }

    pub(super) async fn pg_list_spaces(&self) -> StoreResult<Vec<KbSpaceRecord>> {
        let rows = sqlx::query("SELECT * FROM ai.kb_spaces ORDER BY created_at ASC")
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg)?;
        rows.iter().map(scan_space).collect()
    }

    pub(super) async fn pg_get_space(&self, id: &str) -> StoreResult<KbSpaceRecord> {
        let row = sqlx::query("SELECT * FROM ai.kb_spaces WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg)?;
        scan_space(&row)
    }

    pub(super) async fn pg_create_space(&self, space: KbSpaceRecord) -> StoreResult<KbSpaceRecord> {
        sqlx::query(
            r#"
            INSERT INTO ai.kb_spaces (id, name, description, created_by, created_by_name, retrieval_config, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            "#,
        )
        .bind(&space.id)
        .bind(&space.name)
        .bind(&space.description)
        .bind(&space.created_by)
        .bind(&space.created_by_name)
        .bind(Json(&space.retrieval_config))
        .bind(space.created_at)
        .bind(space.updated_at)
        .execute(&self.pool)
        .await
        .map_err(map_pg)?;
        Ok(space)
    }

    pub(super) async fn pg_update_space(
        &self,
        mut space: KbSpaceRecord,
    ) -> StoreResult<KbSpaceRecord> {
        space.updated_at = Utc::now();
        let res = sqlx::query(
            "UPDATE ai.kb_spaces SET name = $2, description = $3, retrieval_config = $4, updated_at = $5 WHERE id = $1",
        )
        .bind(&space.id)
        .bind(&space.name)
        .bind(&space.description)
        .bind(Json(&space.retrieval_config))
        .bind(space.updated_at)
        .execute(&self.pool)
        .await
        .map_err(map_pg)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(space)
    }

    pub(super) async fn pg_delete_space(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM ai.kb_spaces WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(super) async fn pg_list_space_members(
        &self,
        space_id: &str,
    ) -> StoreResult<Vec<KbMemberRecord>> {
        let rows = sqlx::query(
            "SELECT user_id, username, display_name, role, created_at, updated_at FROM ai.kb_space_members WHERE space_id = $1 ORDER BY role ASC, username ASC",
        )
        .bind(space_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg)?;
        rows.iter().map(scan_member).collect()
    }

    pub(super) async fn pg_replace_space_members(
        &self,
        space_id: &str,
        members: &[KbMemberRecord],
    ) -> StoreResult<Vec<KbMemberRecord>> {
        let mut tx = self.pool.begin().await.map_err(map_pg)?;
        sqlx::query("DELETE FROM ai.kb_space_members WHERE space_id = $1")
            .bind(space_id)
            .execute(&mut *tx)
            .await
            .map_err(map_pg)?;
        for m in members {
            sqlx::query(
                r#"
                INSERT INTO ai.kb_space_members (space_id, user_id, username, display_name, role, created_at, updated_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7)
                ON CONFLICT (space_id, user_id) DO UPDATE SET
                    username = EXCLUDED.username,
                    display_name = EXCLUDED.display_name,
                    role = EXCLUDED.role,
                    updated_at = EXCLUDED.updated_at
                "#,
            )
            .bind(space_id)
            .bind(&m.user_id)
            .bind(&m.username)
            .bind(&m.display_name)
            .bind(m.role.as_str())
            .bind(m.created_at)
            .bind(m.updated_at)
            .execute(&mut *tx)
            .await
            .map_err(map_pg)?;
        }
        tx.commit().await.map_err(map_pg)?;
        self.list_space_members(space_id).await
    }

    pub(super) async fn pg_list_user_space_roles(
        &self,
        user_id: &str,
    ) -> StoreResult<HashMap<String, KbRole>> {
        let rows = sqlx::query("SELECT space_id, role FROM ai.kb_space_members WHERE user_id = $1")
            .bind(user_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg)?;
        let mut out = HashMap::new();
        for r in rows {
            let sid: String = r.try_get("space_id").map_err(map_pg)?;
            let role: String = r.try_get("role").map_err(map_pg)?;
            out.insert(sid, KbRole::parse(&role));
        }
        Ok(out)
    }

    pub(super) async fn pg_list_bases(&self) -> StoreResult<Vec<KbBaseRecord>> {
        let rows = sqlx::query("SELECT * FROM ai.kb_bases ORDER BY created_at ASC")
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg)?;
        rows.iter().map(scan_base).collect()
    }

    pub(super) async fn pg_list_bases_by_space(
        &self,
        space_id: &str,
    ) -> StoreResult<Vec<KbBaseRecord>> {
        let rows =
            sqlx::query("SELECT * FROM ai.kb_bases WHERE space_id = $1 ORDER BY created_at ASC")
                .bind(space_id)
                .fetch_all(&self.pool)
                .await
                .map_err(map_pg)?;
        rows.iter().map(scan_base).collect()
    }

    pub(super) async fn pg_get_base(&self, id: &str) -> StoreResult<KbBaseRecord> {
        let row = sqlx::query("SELECT * FROM ai.kb_bases WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg)?;
        scan_base(&row)
    }

    pub(super) async fn pg_create_base(&self, base: KbBaseRecord) -> StoreResult<KbBaseRecord> {
        sqlx::query(
            r#"
            INSERT INTO ai.kb_bases (
                id, space_id, name, description, kb_kind, embedding_model_id, embedding_dim,
                vlm_model_id, summary_model_id, config, created_by, created_by_name, created_at, updated_at
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
            "#,
        )
        .bind(&base.id)
        .bind(&base.space_id)
        .bind(&base.name)
        .bind(&base.description)
        .bind(base.kb_kind.as_str())
        .bind(&base.embedding_model_id)
        .bind(base.embedding_dim)
        .bind(&base.vlm_model_id)
        .bind(&base.summary_model_id)
        .bind(Json(&base.config))
        .bind(&base.created_by)
        .bind(&base.created_by_name)
        .bind(base.created_at)
        .bind(base.updated_at)
        .execute(&self.pool)
        .await
        .map_err(map_pg)?;
        Ok(base)
    }

    pub(super) async fn pg_update_base(&self, mut base: KbBaseRecord) -> StoreResult<KbBaseRecord> {
        base.updated_at = Utc::now();
        let res = sqlx::query(
            r#"
            UPDATE ai.kb_bases
            SET name = $2, description = $3, embedding_model_id = $4, embedding_dim = $5,
                vlm_model_id = $6, summary_model_id = $7, config = $8, updated_at = $9
            WHERE id = $1
            "#,
        )
        .bind(&base.id)
        .bind(&base.name)
        .bind(&base.description)
        .bind(&base.embedding_model_id)
        .bind(base.embedding_dim)
        .bind(&base.vlm_model_id)
        .bind(&base.summary_model_id)
        .bind(Json(&base.config))
        .bind(base.updated_at)
        .execute(&self.pool)
        .await
        .map_err(map_pg)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(base)
    }

    pub(super) async fn pg_move_base(
        &self,
        kb_id: &str,
        target_space_id: &str,
    ) -> StoreResult<KbBaseRecord> {
        let mut tx = self.pool.begin().await.map_err(map_pg)?;
        let now = Utc::now();
        let res =
            sqlx::query("UPDATE ai.kb_bases SET space_id = $2, updated_at = $3 WHERE id = $1")
                .bind(kb_id)
                .bind(target_space_id)
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(map_pg)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        sqlx::query("UPDATE ai.kb_chunks SET space_id = $2 WHERE kb_id = $1")
            .bind(kb_id)
            .bind(target_space_id)
            .execute(&mut *tx)
            .await
            .map_err(map_pg)?;
        tx.commit().await.map_err(map_pg)?;
        self.get_base(kb_id).await
    }

    pub(super) async fn pg_delete_base(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM ai.kb_bases WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(super) async fn pg_list_base_members(
        &self,
        kb_id: &str,
    ) -> StoreResult<Vec<KbMemberRecord>> {
        let rows = sqlx::query(
            "SELECT user_id, username, display_name, role, created_at, updated_at FROM ai.kb_base_members WHERE kb_id = $1 ORDER BY role ASC, username ASC",
        )
        .bind(kb_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg)?;
        rows.iter().map(scan_member).collect()
    }

    pub(super) async fn pg_replace_base_members(
        &self,
        kb_id: &str,
        members: &[KbMemberRecord],
    ) -> StoreResult<Vec<KbMemberRecord>> {
        let mut tx = self.pool.begin().await.map_err(map_pg)?;
        sqlx::query("DELETE FROM ai.kb_base_members WHERE kb_id = $1")
            .bind(kb_id)
            .execute(&mut *tx)
            .await
            .map_err(map_pg)?;
        for m in members {
            sqlx::query(
                r#"
                INSERT INTO ai.kb_base_members (kb_id, user_id, username, display_name, role, created_at, updated_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7)
                ON CONFLICT (kb_id, user_id) DO UPDATE SET
                    username = EXCLUDED.username,
                    display_name = EXCLUDED.display_name,
                    role = EXCLUDED.role,
                    updated_at = EXCLUDED.updated_at
                "#,
            )
            .bind(kb_id)
            .bind(&m.user_id)
            .bind(&m.username)
            .bind(&m.display_name)
            .bind(m.role.as_str())
            .bind(m.created_at)
            .bind(m.updated_at)
            .execute(&mut *tx)
            .await
            .map_err(map_pg)?;
        }
        tx.commit().await.map_err(map_pg)?;
        self.list_base_members(kb_id).await
    }

    pub(super) async fn pg_list_user_base_roles(
        &self,
        user_id: &str,
    ) -> StoreResult<HashMap<String, KbRole>> {
        let rows = sqlx::query("SELECT kb_id, role FROM ai.kb_base_members WHERE user_id = $1")
            .bind(user_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg)?;
        let mut out = HashMap::new();
        for r in rows {
            let kid: String = r.try_get("kb_id").map_err(map_pg)?;
            let role: String = r.try_get("role").map_err(map_pg)?;
            out.insert(kid, KbRole::parse(&role));
        }
        Ok(out)
    }

    pub(super) async fn pg_update_base_embedding_dim(
        &self,
        kb_id: &str,
        dim: i32,
    ) -> StoreResult<()> {
        sqlx::query("UPDATE ai.kb_bases SET embedding_dim = $2, updated_at = NOW() WHERE id = $1")
            .bind(kb_id)
            .bind(dim)
            .execute(&self.pool)
            .await
            .map_err(map_pg)?;
        Ok(())
    }

    pub(super) async fn pg_count_docs_and_chunks_by_kb(
        &self,
    ) -> StoreResult<HashMap<String, (i64, i64)>> {
        let rows = sqlx::query(
            "SELECT kb_id, COUNT(*)::bigint AS doc_cnt, COALESCE(SUM(chunk_count), 0)::bigint AS chunk_cnt FROM ai.kb_documents GROUP BY kb_id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg)?;
        let mut out = HashMap::new();
        for r in rows {
            let kid: String = r.try_get("kb_id").map_err(map_pg)?;
            let dc: i64 = r.try_get("doc_cnt").unwrap_or(0);
            let cc: i64 = r.try_get("chunk_cnt").unwrap_or(0);
            out.insert(kid, (dc, cc));
        }
        Ok(out)
    }

    pub(super) async fn pg_count_members_by_space(&self) -> StoreResult<HashMap<String, i64>> {
        let rows = sqlx::query(
            "SELECT space_id, COUNT(*)::bigint AS cnt FROM ai.kb_space_members GROUP BY space_id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg)?;
        let mut out = HashMap::new();
        for r in rows {
            let sid: String = r.try_get("space_id").map_err(map_pg)?;
            let cnt: i64 = r.try_get("cnt").unwrap_or(0);
            out.insert(sid, cnt);
        }
        Ok(out)
    }

    pub(super) async fn pg_count_members_by_kb(&self) -> StoreResult<HashMap<String, i64>> {
        let rows = sqlx::query(
            "SELECT kb_id, COUNT(*)::bigint AS cnt FROM ai.kb_base_members GROUP BY kb_id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg)?;
        let mut out = HashMap::new();
        for r in rows {
            let kid: String = r.try_get("kb_id").map_err(map_pg)?;
            let cnt: i64 = r.try_get("cnt").unwrap_or(0);
            out.insert(kid, cnt);
        }
        Ok(out)
    }
}
