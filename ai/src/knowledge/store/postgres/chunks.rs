use pgvector::Vector;
use sqlx::types::Json;
use sqlx::{Executor, Row};

use crate::knowledge::domain::*;
use crate::knowledge::store::{KbStore, VectorSearchHit};
use crate::store::{StoreError, StoreResult};

use super::{map_pg, scan_chunk, scan_revision, PostgresKbStore, CHUNK_SELECT_COLS};

impl PostgresKbStore {
    pub(super) async fn pg_replace_document_chunks(
        &self,
        doc_id: &str,
        chunks: &[KbChunkRecord],
    ) -> StoreResult<()> {
        let mut tx = self.pool.begin().await.map_err(map_pg)?;
        sqlx::query("DELETE FROM ai.kb_chunks WHERE doc_id = $1")
            .bind(doc_id)
            .execute(&mut *tx)
            .await
            .map_err(map_pg)?;

        // 先插入 parent / flat（无 parent_id），再插入 child，避免外键顺序违例
        let (parents, children): (Vec<&KbChunkRecord>, Vec<&KbChunkRecord>) =
            chunks.iter().partition(|c| c.parent_id.is_none());

        for c in parents.into_iter().chain(children) {
            let emb: Option<Vector> = c.embedding.as_ref().map(|v| Vector::from(v.clone()));
            let emb_dim = c.embedding.as_ref().map(|v| v.len() as i32).unwrap_or(0);
            sqlx::query(
                r#"
                INSERT INTO ai.kb_chunks (
                    id, doc_id, kb_id, space_id, parent_id, chunk_kind, chunk_index, heading_path,
                    page_no, char_start, char_end, content, search_text, asset_ids, token_count,
                    is_enabled, embedding, embedding_dim, version, updated_by, created_at, updated_at
                ) VALUES (
                    $1, $2, $3, $4, $5, $6, $7, $8,
                    $9, $10, $11, $12, $13, $14, $15,
                    $16, $17, $18, $19, $20, $21, $22
                )
                "#,
            )
            .bind(&c.id)
            .bind(&c.doc_id)
            .bind(&c.kb_id)
            .bind(&c.space_id)
            .bind(&c.parent_id)
            .bind(&c.chunk_kind)
            .bind(c.chunk_index)
            .bind(&c.heading_path)
            .bind(c.page_no)
            .bind(c.char_start)
            .bind(c.char_end)
            .bind(&c.content)
            .bind(&c.search_text)
            .bind(Json(&c.asset_ids))
            .bind(c.token_count)
            .bind(c.is_enabled)
            .bind(emb)
            .bind(emb_dim)
            .bind(c.version)
            .bind(&c.updated_by)
            .bind(c.created_at)
            .bind(c.updated_at)
            .execute(&mut *tx)
            .await
            .map_err(map_pg)?;
        }
        tx.commit().await.map_err(map_pg)?;
        Ok(())
    }

    pub(super) async fn pg_delete_document_chunks(&self, doc_id: &str) -> StoreResult<()> {
        sqlx::query("DELETE FROM ai.kb_chunks WHERE doc_id = $1")
            .bind(doc_id)
            .execute(&self.pool)
            .await
            .map_err(map_pg)?;
        Ok(())
    }

    pub(super) async fn pg_list_document_chunks(
        &self,
        doc_id: &str,
    ) -> StoreResult<Vec<KbChunkRecord>> {
        let sql = format!(
            "SELECT {CHUNK_SELECT_COLS} FROM ai.kb_chunks WHERE doc_id = $1 ORDER BY chunk_index ASC"
        );
        let rows = sqlx::query(&sql)
            .bind(doc_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg)?;
        rows.iter().map(scan_chunk).collect()
    }

    pub(super) async fn pg_list_document_chunks_page(
        &self,
        doc_id: &str,
        keyword: &str,
        offset: i64,
        limit: i64,
    ) -> StoreResult<(Vec<KbChunkRecord>, i64)> {
        let kw = keyword.trim();
        let off = offset.max(0);
        let lim = limit.clamp(1, 500);
        if kw.is_empty() {
            let total: i64 =
                sqlx::query_scalar("SELECT COUNT(*)::bigint FROM ai.kb_chunks WHERE doc_id = $1")
                    .bind(doc_id)
                    .fetch_one(&self.pool)
                    .await
                    .map_err(map_pg)?;
            let sql = format!(
                "SELECT {CHUNK_SELECT_COLS} FROM ai.kb_chunks WHERE doc_id = $1 ORDER BY chunk_index ASC LIMIT $2 OFFSET $3"
            );
            let rows = sqlx::query(&sql)
                .bind(doc_id)
                .bind(lim)
                .bind(off)
                .fetch_all(&self.pool)
                .await
                .map_err(map_pg)?;
            let items = rows
                .iter()
                .map(scan_chunk)
                .collect::<StoreResult<Vec<_>>>()?;
            Ok((items, total))
        } else {
            let pattern = format!(
                "%{}%",
                kw.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            );
            let total: i64 = sqlx::query_scalar(
                "SELECT COUNT(*)::bigint FROM ai.kb_chunks WHERE doc_id = $1 AND (content ILIKE $2 ESCAPE '\\' OR heading_path ILIKE $2 ESCAPE '\\')",
            )
            .bind(doc_id)
            .bind(&pattern)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg)?;
            let sql = format!(
                "SELECT {CHUNK_SELECT_COLS} FROM ai.kb_chunks WHERE doc_id = $1 AND (content ILIKE $2 ESCAPE '\\' OR heading_path ILIKE $2 ESCAPE '\\') ORDER BY chunk_index ASC LIMIT $3 OFFSET $4"
            );
            let rows = sqlx::query(&sql)
                .bind(doc_id)
                .bind(&pattern)
                .bind(lim)
                .bind(off)
                .fetch_all(&self.pool)
                .await
                .map_err(map_pg)?;
            let items = rows
                .iter()
                .map(scan_chunk)
                .collect::<StoreResult<Vec<_>>>()?;
            Ok((items, total))
        }
    }

    pub(super) async fn pg_find_chunk_position(
        &self,
        doc_id: &str,
        chunk_index: i32,
    ) -> StoreResult<Option<i64>> {
        let exists: Option<i32> = sqlx::query_scalar(
            "SELECT chunk_index FROM ai.kb_chunks WHERE doc_id = $1 AND chunk_index = $2 LIMIT 1",
        )
        .bind(doc_id)
        .bind(chunk_index)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_pg)?;
        if exists.is_none() {
            return Ok(None);
        }
        let pos: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM ai.kb_chunks WHERE doc_id = $1 AND chunk_index < $2",
        )
        .bind(doc_id)
        .bind(chunk_index)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg)?;
        Ok(Some(pos))
    }

    pub(super) async fn pg_get_chunk(&self, chunk_id: &str) -> StoreResult<KbChunkRecord> {
        let sql = format!("SELECT {CHUNK_SELECT_COLS} FROM ai.kb_chunks WHERE id = $1");
        let row = sqlx::query(&sql)
            .bind(chunk_id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg)?;
        scan_chunk(&row)
    }

    pub(super) async fn pg_get_chunks_by_ids(
        &self,
        chunk_ids: &[String],
    ) -> StoreResult<Vec<KbChunkRecord>> {
        if chunk_ids.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!("SELECT {CHUNK_SELECT_COLS} FROM ai.kb_chunks WHERE id = ANY($1)");
        let rows = sqlx::query(&sql)
            .bind(chunk_ids)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg)?;
        rows.iter().map(scan_chunk).collect()
    }

    pub(super) async fn pg_update_chunk_content(
        &self,
        chunk_id: &str,
        content: &str,
        search_text: &str,
        token_count: i32,
        embedding: Option<Vec<f32>>,
        updated_by: &str,
    ) -> StoreResult<KbChunkRecord> {
        let emb: Option<Vector> = embedding.as_ref().map(|v| Vector::from(v.clone()));
        let emb_dim = embedding.as_ref().map(|v| v.len() as i32).unwrap_or(0);
        let res = sqlx::query(
            r#"
            UPDATE ai.kb_chunks
            SET content = $2, search_text = $3, token_count = $4,
                embedding = $5, embedding_dim = $6,
                version = version + 1, updated_by = $7, updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(chunk_id)
        .bind(content)
        .bind(search_text)
        .bind(token_count)
        .bind(emb)
        .bind(emb_dim)
        .bind(updated_by)
        .execute(&self.pool)
        .await
        .map_err(map_pg)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        self.get_chunk(chunk_id).await
    }

    pub(super) async fn pg_set_chunk_enabled(
        &self,
        chunk_id: &str,
        is_enabled: bool,
    ) -> StoreResult<KbChunkRecord> {
        let res = sqlx::query(
            "UPDATE ai.kb_chunks SET is_enabled = $2, updated_at = NOW() WHERE id = $1",
        )
        .bind(chunk_id)
        .bind(is_enabled)
        .execute(&self.pool)
        .await
        .map_err(map_pg)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        self.get_chunk(chunk_id).await
    }

    pub(super) async fn pg_list_all_searchable_chunks(&self) -> StoreResult<Vec<KbChunkRecord>> {
        let sql = format!(
            "SELECT {CHUNK_SELECT_COLS} FROM ai.kb_chunks WHERE is_enabled = TRUE AND chunk_kind <> 'parent' ORDER BY doc_id, chunk_index ASC"
        );
        let rows = sqlx::query(&sql)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg)?;
        rows.iter().map(scan_chunk).collect()
    }

    pub(super) async fn pg_ensure_kb_vector_index(&self, kb_id: &str, dim: i32) -> StoreResult<()> {
        if dim <= 0 || dim > 2000 {
            return Ok(());
        }
        if !kb_id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') || kb_id.len() > 36 {
            return Ok(());
        }
        let safe_name = kb_id.replace('-', "_");
        let idx_name = format!("idx_kb_vec_{safe_name}_{dim}");
        let ddl = format!(
            "CREATE INDEX IF NOT EXISTS {idx_name} ON ai.kb_chunks USING hnsw ((embedding::vector({dim})) vector_cosine_ops) WHERE kb_id = '{kb_id}' AND embedding_dim = {dim}"
        );
        if let Err(err) = self.pool.execute(ddl.as_str()).await {
            tracing::warn!(kb_id, dim, error = %err, "创建动态部分 HNSW 索引失败（不影响精确向量检索）");
        }
        Ok(())
    }

    pub(super) async fn pg_vector_search_chunks(
        &self,
        kb_ids: &[String],
        doc_ids: &[String],
        query_vec: &[f32],
        top_k: usize,
    ) -> StoreResult<Vec<VectorSearchHit>> {
        if kb_ids.is_empty() || query_vec.is_empty() || top_k == 0 {
            return Ok(Vec::new());
        }
        let dim = query_vec.len() as i32;
        let qv = Vector::from(query_vec.to_vec());
        let rows = if doc_ids.is_empty() {
            let sql = format!(
                r#"
                SELECT {CHUNK_SELECT_COLS},
                       GREATEST(0.0, 1.0 - ((embedding::vector({dim})) <=> ($1::vector({dim})))) AS sim_score
                FROM ai.kb_chunks
                WHERE kb_id = ANY($2)
                  AND is_enabled = TRUE
                  AND chunk_kind <> 'parent'
                  AND embedding IS NOT NULL
                  AND embedding_dim = $3
                ORDER BY (embedding::vector({dim})) <=> ($1::vector({dim})) ASC
                LIMIT $4
                "#
            );
            sqlx::query(&sql)
                .bind(qv)
                .bind(kb_ids)
                .bind(dim)
                .bind(top_k as i64)
                .fetch_all(&self.pool)
                .await
                .map_err(map_pg)?
        } else {
            let sql = format!(
                r#"
                SELECT {CHUNK_SELECT_COLS},
                       GREATEST(0.0, 1.0 - ((embedding::vector({dim})) <=> ($1::vector({dim})))) AS sim_score
                FROM ai.kb_chunks
                WHERE kb_id = ANY($2)
                  AND doc_id = ANY($3)
                  AND is_enabled = TRUE
                  AND chunk_kind <> 'parent'
                  AND embedding IS NOT NULL
                  AND embedding_dim = $4
                ORDER BY (embedding::vector({dim})) <=> ($1::vector({dim})) ASC
                LIMIT $5
                "#
            );
            sqlx::query(&sql)
                .bind(qv)
                .bind(kb_ids)
                .bind(doc_ids)
                .bind(dim)
                .bind(top_k as i64)
                .fetch_all(&self.pool)
                .await
                .map_err(map_pg)?
        };
        let mut hits = Vec::with_capacity(rows.len());
        for r in &rows {
            let chunk = scan_chunk(r)?;
            let score: f64 = r.try_get("sim_score").unwrap_or(0.0);
            hits.push(VectorSearchHit { chunk, score });
        }
        Ok(hits)
    }

    pub(super) async fn pg_add_chunk_revision(&self, rev: KbChunkRevision) -> StoreResult<()> {
        sqlx::query(
            r#"
            INSERT INTO ai.kb_chunk_revisions (id, chunk_id, version, content, edited_by, edited_by_name, change_note, created_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            "#,
        )
        .bind(&rev.id)
        .bind(&rev.chunk_id)
        .bind(rev.version)
        .bind(&rev.content)
        .bind(&rev.edited_by)
        .bind(&rev.edited_by_name)
        .bind(&rev.change_note)
        .bind(rev.created_at)
        .execute(&self.pool)
        .await
        .map_err(map_pg)?;
        Ok(())
    }

    pub(super) async fn pg_list_chunk_revisions(
        &self,
        chunk_id: &str,
    ) -> StoreResult<Vec<KbChunkRevision>> {
        let rows = sqlx::query(
            "SELECT * FROM ai.kb_chunk_revisions WHERE chunk_id = $1 ORDER BY version DESC, created_at DESC",
        )
        .bind(chunk_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg)?;
        rows.iter().map(scan_revision).collect()
    }

    pub(super) async fn pg_get_chunk_revision(
        &self,
        revision_id: &str,
    ) -> StoreResult<KbChunkRevision> {
        let row = sqlx::query("SELECT * FROM ai.kb_chunk_revisions WHERE id = $1")
            .bind(revision_id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg)?;
        scan_revision(&row)
    }
}
