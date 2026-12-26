use chrono::Utc;
use sqlx::types::Json;
use sqlx::{Postgres, QueryBuilder, Row};

use crate::knowledge::domain::*;
use crate::knowledge::store::{
    build_folder_summary_from_counts, escape_like_pattern, normalize_folder_path, KbStore,
};
use crate::store::{StoreError, StoreResult};

use super::{
    map_pg, push_doc_filter_clauses, scan_asset, scan_doc, PostgresKbStore, DOC_META_SELECT_COLS,
    DOC_NORM_PATH_SQL,
};

impl PostgresKbStore {
    pub(super) async fn pg_list_documents(
        &self,
        kb_id: &str,
    ) -> StoreResult<Vec<KbDocumentRecord>> {
        let sql = format!(
            "SELECT {DOC_META_SELECT_COLS} FROM ai.kb_documents WHERE kb_id = $1 ORDER BY relative_path ASC, created_at DESC, id ASC"
        );
        let rows = sqlx::query(&sql)
            .bind(kb_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg)?;
        rows.iter().map(scan_doc).collect()
    }

    pub(super) async fn pg_list_documents_page(
        &self,
        kb_id: &str,
        query: &KbDocumentQuery,
    ) -> StoreResult<KbDocumentPage> {
        let meta_sql = format!(
            r#"
            SELECT
                COUNT(*)::bigint AS kb_total,
                COUNT(*) FILTER (WHERE parse_status IN ('pending', 'processing', 'finalizing'))::bigint AS active_count,
                COALESCE(BOOL_OR(strpos({DOC_NORM_PATH_SQL}, '/') > 0), FALSE) AS has_folders
            FROM ai.kb_documents
            WHERE kb_id = $1
            "#
        );
        let meta_row = sqlx::query(&meta_sql)
            .bind(kb_id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg)?;
        let kb_total: i64 = meta_row.try_get("kb_total").unwrap_or(0);
        let active_count: i64 = meta_row.try_get("active_count").unwrap_or(0);
        let has_folders: bool = meta_row.try_get("has_folders").unwrap_or(false);

        let normalized_folder = query.folder.as_deref().map(normalize_folder_path);
        let q_trim = query.q.trim();
        let q_like = if q_trim.is_empty() {
            None
        } else {
            Some(format!("%{}%", escape_like_pattern(q_trim)))
        };
        let folder_prefix_like = normalized_folder
            .as_deref()
            .filter(|f| !f.is_empty() && query.recursive)
            .map(|f| format!("{}/%", escape_like_pattern(f)));
        let has_filter = !query.status.trim().is_empty()
            || q_like.is_some()
            || normalized_folder
                .as_deref()
                .is_some_and(|f| !f.is_empty() || !query.recursive);

        let total: usize = if has_filter {
            let mut count_qb: QueryBuilder<'_, Postgres> =
                QueryBuilder::new("SELECT COUNT(*)::bigint AS cnt FROM ai.kb_documents");
            push_doc_filter_clauses(
                &mut count_qb,
                kb_id,
                query,
                &normalized_folder,
                &q_like,
                &folder_prefix_like,
            );
            let row = count_qb
                .build()
                .fetch_one(&self.pool)
                .await
                .map_err(map_pg)?;
            row.try_get::<i64, _>("cnt").unwrap_or(0).max(0) as usize
        } else {
            kb_total.max(0) as usize
        };

        let page = query.page.unwrap_or(1).max(1);
        let page_size = query.page_size.unwrap_or(100).clamp(1, 200);
        let offset = page.saturating_sub(1).saturating_mul(page_size);

        let mut list_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(format!(
            "SELECT {DOC_META_SELECT_COLS} FROM ai.kb_documents"
        ));
        push_doc_filter_clauses(
            &mut list_qb,
            kb_id,
            query,
            &normalized_folder,
            &q_like,
            &folder_prefix_like,
        );
        list_qb
            .push(" ORDER BY relative_path ASC, created_at DESC, id ASC LIMIT ")
            .push_bind(page_size as i64)
            .push(" OFFSET ")
            .push_bind(offset as i64);
        let rows = list_qb
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg)?;
        let items: Vec<KbDocumentRecord> = rows.iter().map(scan_doc).collect::<StoreResult<_>>()?;
        let has_more = offset.saturating_add(items.len()) < total;

        Ok(KbDocumentPage {
            items,
            total,
            kb_total: kb_total.max(0) as usize,
            active_count: active_count.max(0) as usize,
            has_folders,
            page,
            page_size,
            has_more,
        })
    }

    pub(super) async fn pg_summarize_document_folders(
        &self,
        kb_id: &str,
    ) -> StoreResult<KbFolderSummary> {
        let sql = format!(
            r#"
            SELECT
                CASE WHEN strpos(norm, '/') > 0 THEN regexp_replace(norm, '/[^/]+$', '') ELSE '' END AS folder_path,
                COUNT(*)::bigint AS direct_count,
                COUNT(*) FILTER (WHERE parse_status IN ('pending', 'processing', 'finalizing'))::bigint AS active_count
            FROM (
                SELECT {DOC_NORM_PATH_SQL} AS norm, parse_status
                FROM ai.kb_documents
                WHERE kb_id = $1
            ) t
            GROUP BY folder_path
            ORDER BY folder_path ASC
            "#
        );
        let rows = sqlx::query(&sql)
            .bind(kb_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg)?;
        let counts = rows.into_iter().map(|r| {
            let path: String = r.try_get("folder_path").unwrap_or_default();
            let direct: i64 = r.try_get("direct_count").unwrap_or(0);
            let active: i64 = r.try_get("active_count").unwrap_or(0);
            (path, direct.max(0) as usize, active.max(0) as usize)
        });
        Ok(build_folder_summary_from_counts(counts))
    }

    pub(super) async fn pg_list_document_ids(
        &self,
        kb_id: &str,
        query: &KbDocumentQuery,
    ) -> StoreResult<Vec<String>> {
        let normalized_folder = query.folder.as_deref().map(normalize_folder_path);
        let q_trim = query.q.trim();
        let q_like = if q_trim.is_empty() {
            None
        } else {
            Some(format!("%{}%", escape_like_pattern(q_trim)))
        };
        let folder_prefix_like = normalized_folder
            .as_deref()
            .filter(|f| !f.is_empty() && query.recursive)
            .map(|f| format!("{}/%", escape_like_pattern(f)));
        let mut qb: QueryBuilder<'_, Postgres> =
            QueryBuilder::new("SELECT id FROM ai.kb_documents");
        push_doc_filter_clauses(
            &mut qb,
            kb_id,
            query,
            &normalized_folder,
            &q_like,
            &folder_prefix_like,
        );
        qb.push(" ORDER BY relative_path ASC, created_at DESC, id ASC LIMIT 20001");
        let rows = qb.build().fetch_all(&self.pool).await.map_err(map_pg)?;
        Ok(rows
            .into_iter()
            .filter_map(|r| r.try_get::<String, _>("id").ok())
            .collect())
    }

    pub(super) async fn pg_get_document(&self, id: &str) -> StoreResult<KbDocumentRecord> {
        let row = sqlx::query("SELECT * FROM ai.kb_documents WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg)?;
        scan_doc(&row)
    }

    pub(super) async fn pg_get_document_meta(
        &self,
        id: &str,
    ) -> StoreResult<(KbDocumentRecord, i64)> {
        let sql = format!(
            "SELECT {DOC_META_SELECT_COLS}, COALESCE(char_length(parsed_markdown), 0)::bigint AS parsed_markdown_len FROM ai.kb_documents WHERE id = $1"
        );
        let row = sqlx::query(&sql)
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg)?;
        let doc = scan_doc(&row)?;
        let md_len: i64 = row.try_get("parsed_markdown_len").unwrap_or(0);
        Ok((doc, md_len))
    }

    pub(super) async fn pg_get_document_markdown_slice(
        &self,
        id: &str,
        offset_chars: i64,
        limit_chars: i64,
    ) -> StoreResult<(String, i64)> {
        // PostgreSQL substring() 位置参数是 1-based 字符偏移（天然 UTF-8 安全）
        let pg_start = offset_chars.max(0) + 1;
        let pg_len = limit_chars.clamp(1, 1_000_000);
        let row = sqlx::query(
            r#"
            SELECT
                COALESCE(substring(parsed_markdown FROM $2::integer FOR $3::integer), '') AS slice,
                COALESCE(char_length(parsed_markdown), 0)::bigint AS total_len
            FROM ai.kb_documents
            WHERE id = $1
            "#,
        )
        .bind(id)
        .bind(pg_start as i32)
        .bind(pg_len as i32)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg)?;
        let slice: String = row.try_get("slice").map_err(map_pg)?;
        let total: i64 = row.try_get("total_len").map_err(map_pg)?;
        Ok((slice, total))
    }

    pub(super) async fn pg_add_document_path_alias(
        &self,
        doc_id: &str,
        alias: &str,
    ) -> StoreResult<KbDocumentRecord> {
        let (mut doc, _) = self.get_document_meta(doc_id).await?;
        let trimmed = alias.trim();
        if !trimmed.is_empty()
            && trimmed != doc.relative_path
            && !doc.path_aliases.iter().any(|a| a == trimmed)
        {
            doc.path_aliases.push(trimmed.to_string());
            doc.updated_at = Utc::now();
            sqlx::query(
                "UPDATE ai.kb_documents SET path_aliases = $2, updated_at = $3 WHERE id = $1",
            )
            .bind(doc_id)
            .bind(Json(&doc.path_aliases))
            .bind(doc.updated_at)
            .execute(&self.pool)
            .await
            .map_err(map_pg)?;
        }
        Ok(doc)
    }

    pub(super) async fn pg_find_document_by_hash(
        &self,
        kb_id: &str,
        file_hash: &str,
    ) -> StoreResult<Option<KbDocumentRecord>> {
        if file_hash.is_empty() {
            return Ok(None);
        }
        let row = sqlx::query(
            "SELECT * FROM ai.kb_documents WHERE kb_id = $1 AND file_hash = $2 LIMIT 1",
        )
        .bind(kb_id)
        .bind(file_hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_pg)?;
        row.as_ref().map(scan_doc).transpose()
    }

    pub(super) async fn pg_create_document(
        &self,
        doc: KbDocumentRecord,
    ) -> StoreResult<KbDocumentRecord> {
        sqlx::query(
            r#"
            INSERT INTO ai.kb_documents (
                id, kb_id, file_name, relative_path, path_aliases, file_ext, mime_type, file_size, file_hash,
                storage_path, parsed_markdown, parse_status, parse_stage, error_message, summary,
                chunk_count, image_count, uploaded_by, uploaded_by_name, created_at, updated_at
            ) VALUES (
                $1, $2, $3, $4, $5, $6, $7, $8, $9,
                $10, $11, $12, $13, $14, $15,
                $16, $17, $18, $19, $20, $21
            )
            "#,
        )
        .bind(&doc.id)
        .bind(&doc.kb_id)
        .bind(&doc.file_name)
        .bind(&doc.relative_path)
        .bind(Json(&doc.path_aliases))
        .bind(&doc.file_ext)
        .bind(&doc.mime_type)
        .bind(doc.file_size)
        .bind(&doc.file_hash)
        .bind(&doc.storage_path)
        .bind(&doc.parsed_markdown)
        .bind(&doc.parse_status)
        .bind(&doc.parse_stage)
        .bind(&doc.error_message)
        .bind(&doc.summary)
        .bind(doc.chunk_count)
        .bind(doc.image_count)
        .bind(&doc.uploaded_by)
        .bind(&doc.uploaded_by_name)
        .bind(doc.created_at)
        .bind(doc.updated_at)
        .execute(&self.pool)
        .await
        .map_err(map_pg)?;
        Ok(doc)
    }

    pub(super) async fn pg_update_document_status(
        &self,
        doc_id: &str,
        parse_status: &str,
        parse_stage: &str,
        error_message: &str,
    ) -> StoreResult<()> {
        sqlx::query(
            "UPDATE ai.kb_documents SET parse_status = $2, parse_stage = $3, error_message = $4, updated_at = NOW() WHERE id = $1",
        )
        .bind(doc_id)
        .bind(parse_status)
        .bind(parse_stage)
        .bind(error_message)
        .execute(&self.pool)
        .await
        .map_err(map_pg)?;
        Ok(())
    }

    pub(super) async fn pg_update_document_completed(
        &self,
        doc_id: &str,
        parsed_markdown: &str,
        summary: &str,
        chunk_count: i32,
        image_count: i32,
    ) -> StoreResult<()> {
        sqlx::query(
            r#"
            UPDATE ai.kb_documents
            SET parsed_markdown = $2, summary = $3, chunk_count = $4, image_count = $5,
                parse_status = 'completed', parse_stage = '已完成', error_message = '', updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(doc_id)
        .bind(parsed_markdown)
        .bind(summary)
        .bind(chunk_count)
        .bind(image_count)
        .execute(&self.pool)
        .await
        .map_err(map_pg)?;
        Ok(())
    }

    pub(super) async fn pg_move_documents(
        &self,
        doc_ids: &[String],
        target_kb_id: &str,
        target_space_id: &str,
    ) -> StoreResult<usize> {
        if doc_ids.is_empty() {
            return Ok(0);
        }
        let mut tx = self.pool.begin().await.map_err(map_pg)?;
        let res = sqlx::query(
            "UPDATE ai.kb_documents SET kb_id = $2, updated_at = NOW() WHERE id = ANY($1)",
        )
        .bind(doc_ids)
        .bind(target_kb_id)
        .execute(&mut *tx)
        .await
        .map_err(map_pg)?;
        sqlx::query("UPDATE ai.kb_document_assets SET kb_id = $2 WHERE doc_id = ANY($1)")
            .bind(doc_ids)
            .bind(target_kb_id)
            .execute(&mut *tx)
            .await
            .map_err(map_pg)?;
        sqlx::query(
            "UPDATE ai.kb_chunks SET kb_id = $2, space_id = $3, updated_at = NOW() WHERE doc_id = ANY($1)",
        )
        .bind(doc_ids)
        .bind(target_kb_id)
        .bind(target_space_id)
        .execute(&mut *tx)
        .await
        .map_err(map_pg)?;
        tx.commit().await.map_err(map_pg)?;
        Ok(res.rows_affected() as usize)
    }

    pub(super) async fn pg_delete_document(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM ai.kb_documents WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(super) async fn pg_replace_document_assets(
        &self,
        doc_id: &str,
        assets: &[KbDocumentAsset],
    ) -> StoreResult<()> {
        let mut tx = self.pool.begin().await.map_err(map_pg)?;
        sqlx::query("DELETE FROM ai.kb_document_assets WHERE doc_id = $1")
            .bind(doc_id)
            .execute(&mut *tx)
            .await
            .map_err(map_pg)?;
        for a in assets {
            sqlx::query(
                r#"
                INSERT INTO ai.kb_document_assets (
                    id, doc_id, kb_id, asset_index, origin_part, mime_type, storage_path,
                    width, height, vlm_caption, page_no, created_at
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
                "#,
            )
            .bind(&a.id)
            .bind(&a.doc_id)
            .bind(&a.kb_id)
            .bind(a.asset_index)
            .bind(&a.origin_part)
            .bind(&a.mime_type)
            .bind(&a.storage_path)
            .bind(a.width)
            .bind(a.height)
            .bind(&a.vlm_caption)
            .bind(a.page_no)
            .bind(a.created_at)
            .execute(&mut *tx)
            .await
            .map_err(map_pg)?;
        }
        tx.commit().await.map_err(map_pg)?;
        Ok(())
    }

    pub(super) async fn pg_list_document_assets(
        &self,
        doc_id: &str,
    ) -> StoreResult<Vec<KbDocumentAsset>> {
        let rows = sqlx::query(
            "SELECT * FROM ai.kb_document_assets WHERE doc_id = $1 ORDER BY asset_index ASC",
        )
        .bind(doc_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg)?;
        rows.iter().map(scan_asset).collect()
    }

    pub(super) async fn pg_get_document_asset_by_index(
        &self,
        doc_id: &str,
        asset_index: i32,
    ) -> StoreResult<KbDocumentAsset> {
        let row = sqlx::query(
            "SELECT * FROM ai.kb_document_assets WHERE doc_id = $1 AND asset_index = $2",
        )
        .bind(doc_id)
        .bind(asset_index)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg)?;
        scan_asset(&row)
    }
}
