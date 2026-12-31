mod chunks;
mod code_repos;
mod documents;
mod spaces_bases;

use async_trait::async_trait;
use sqlx::postgres::PgRow;
use sqlx::types::Json;
use sqlx::{PgPool, Postgres, QueryBuilder, Row};
use std::collections::HashMap;

use crate::knowledge::domain::*;
use crate::store::{StoreError, StoreResult};

use super::{KbStore, VectorSearchHit};

pub struct PostgresKbStore {
    pub(super) pool: PgPool,
}

impl PostgresKbStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

pub(super) fn map_pg(err: sqlx::Error) -> StoreError {
    match err {
        sqlx::Error::RowNotFound => StoreError::NotFound,
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            StoreError::Conflict(db.message().to_string())
        }
        other => StoreError::Other(other.to_string()),
    }
}

pub(super) fn scan_space(row: &PgRow) -> StoreResult<KbSpaceRecord> {
    let rc: Json<KbSpaceRetrievalConfig> = row
        .try_get("retrieval_config")
        .unwrap_or_else(|_| Json(KbSpaceRetrievalConfig::default()));
    Ok(KbSpaceRecord {
        id: row.try_get("id").map_err(map_pg)?,
        name: row.try_get("name").map_err(map_pg)?,
        description: row.try_get("description").map_err(map_pg)?,
        created_by: row.try_get("created_by").map_err(map_pg)?,
        created_by_name: row.try_get("created_by_name").map_err(map_pg)?,
        retrieval_config: rc.0,
        created_at: row.try_get("created_at").map_err(map_pg)?,
        updated_at: row.try_get("updated_at").map_err(map_pg)?,
    })
}

pub(super) fn scan_member(row: &PgRow) -> StoreResult<KbMemberRecord> {
    let role_str: String = row.try_get("role").map_err(map_pg)?;
    Ok(KbMemberRecord {
        user_id: row.try_get("user_id").map_err(map_pg)?,
        username: row.try_get("username").map_err(map_pg)?,
        display_name: row.try_get("display_name").map_err(map_pg)?,
        role: KbRole::parse(&role_str),
        created_at: row.try_get("created_at").map_err(map_pg)?,
        updated_at: row.try_get("updated_at").map_err(map_pg)?,
    })
}

pub(super) fn scan_base(row: &PgRow) -> StoreResult<KbBaseRecord> {
    let cfg: Json<KbBaseConfig> = row
        .try_get("config")
        .unwrap_or_else(|_| Json(KbBaseConfig::default()));
    let kind_str: String = row
        .try_get("kb_kind")
        .unwrap_or_else(|_| "document".to_string());
    Ok(KbBaseRecord {
        id: row.try_get("id").map_err(map_pg)?,
        space_id: row.try_get("space_id").map_err(map_pg)?,
        name: row.try_get("name").map_err(map_pg)?,
        description: row.try_get("description").map_err(map_pg)?,
        kb_kind: KbKind::parse(&kind_str),
        embedding_model_id: row.try_get("embedding_model_id").map_err(map_pg)?,
        embedding_dim: row.try_get("embedding_dim").map_err(map_pg)?,
        vlm_model_id: row.try_get("vlm_model_id").map_err(map_pg)?,
        summary_model_id: row.try_get("summary_model_id").map_err(map_pg)?,
        config: cfg.0,
        created_by: row.try_get("created_by").map_err(map_pg)?,
        created_by_name: row.try_get("created_by_name").map_err(map_pg)?,
        created_at: row.try_get("created_at").map_err(map_pg)?,
        updated_at: row.try_get("updated_at").map_err(map_pg)?,
    })
}

pub(super) fn scan_doc(row: &PgRow) -> StoreResult<KbDocumentRecord> {
    let aliases: Json<Vec<String>> = row
        .try_get("path_aliases")
        .unwrap_or_else(|_| Json(Vec::new()));
    Ok(KbDocumentRecord {
        id: row.try_get("id").map_err(map_pg)?,
        kb_id: row.try_get("kb_id").map_err(map_pg)?,
        file_name: row.try_get("file_name").map_err(map_pg)?,
        relative_path: row.try_get("relative_path").map_err(map_pg)?,
        path_aliases: aliases.0,
        file_ext: row.try_get("file_ext").map_err(map_pg)?,
        mime_type: row.try_get("mime_type").map_err(map_pg)?,
        file_size: row.try_get("file_size").map_err(map_pg)?,
        file_hash: row.try_get("file_hash").map_err(map_pg)?,
        storage_path: row.try_get("storage_path").map_err(map_pg)?,
        parsed_markdown: row.try_get("parsed_markdown").map_err(map_pg)?,
        parse_status: row.try_get("parse_status").map_err(map_pg)?,
        parse_stage: row.try_get("parse_stage").map_err(map_pg)?,
        error_message: row.try_get("error_message").map_err(map_pg)?,
        summary: row.try_get("summary").map_err(map_pg)?,
        chunk_count: row.try_get("chunk_count").map_err(map_pg)?,
        image_count: row.try_get("image_count").map_err(map_pg)?,
        uploaded_by: row.try_get("uploaded_by").map_err(map_pg)?,
        uploaded_by_name: row.try_get("uploaded_by_name").map_err(map_pg)?,
        created_at: row.try_get("created_at").map_err(map_pg)?,
        updated_at: row.try_get("updated_at").map_err(map_pg)?,
    })
}

pub(super) fn scan_asset(row: &PgRow) -> StoreResult<KbDocumentAsset> {
    Ok(KbDocumentAsset {
        id: row.try_get("id").map_err(map_pg)?,
        doc_id: row.try_get("doc_id").map_err(map_pg)?,
        kb_id: row.try_get("kb_id").map_err(map_pg)?,
        asset_index: row.try_get("asset_index").map_err(map_pg)?,
        origin_part: row.try_get("origin_part").map_err(map_pg)?,
        mime_type: row.try_get("mime_type").map_err(map_pg)?,
        storage_path: row.try_get("storage_path").map_err(map_pg)?,
        width: row.try_get("width").map_err(map_pg)?,
        height: row.try_get("height").map_err(map_pg)?,
        vlm_caption: row.try_get("vlm_caption").map_err(map_pg)?,
        page_no: row.try_get("page_no").map_err(map_pg)?,
        created_at: row.try_get("created_at").map_err(map_pg)?,
    })
}

pub(super) fn scan_chunk(row: &PgRow) -> StoreResult<KbChunkRecord> {
    let assets: Json<Vec<i32>> = row
        .try_get("asset_ids")
        .unwrap_or_else(|_| Json(Vec::new()));
    Ok(KbChunkRecord {
        id: row.try_get("id").map_err(map_pg)?,
        doc_id: row.try_get("doc_id").map_err(map_pg)?,
        kb_id: row.try_get("kb_id").map_err(map_pg)?,
        space_id: row.try_get("space_id").map_err(map_pg)?,
        parent_id: row.try_get("parent_id").map_err(map_pg)?,
        chunk_kind: row.try_get("chunk_kind").map_err(map_pg)?,
        chunk_index: row.try_get("chunk_index").map_err(map_pg)?,
        heading_path: row.try_get("heading_path").map_err(map_pg)?,
        page_no: row.try_get("page_no").map_err(map_pg)?,
        char_start: row.try_get("char_start").map_err(map_pg)?,
        char_end: row.try_get("char_end").map_err(map_pg)?,
        content: row.try_get("content").map_err(map_pg)?,
        search_text: row.try_get("search_text").map_err(map_pg)?,
        asset_ids: assets.0,
        token_count: row.try_get("token_count").map_err(map_pg)?,
        is_enabled: row.try_get("is_enabled").map_err(map_pg)?,
        embedding: None,
        embedding_dim: row.try_get("embedding_dim").map_err(map_pg)?,
        version: row.try_get("version").map_err(map_pg)?,
        updated_by: row.try_get("updated_by").map_err(map_pg)?,
        created_at: row.try_get("created_at").map_err(map_pg)?,
        updated_at: row.try_get("updated_at").map_err(map_pg)?,
    })
}

pub(super) fn scan_revision(row: &PgRow) -> StoreResult<KbChunkRevision> {
    Ok(KbChunkRevision {
        id: row.try_get("id").map_err(map_pg)?,
        chunk_id: row.try_get("chunk_id").map_err(map_pg)?,
        version: row.try_get("version").map_err(map_pg)?,
        content: row.try_get("content").map_err(map_pg)?,
        edited_by: row.try_get("edited_by").map_err(map_pg)?,
        edited_by_name: row.try_get("edited_by_name").map_err(map_pg)?,
        change_note: row.try_get("change_note").map_err(map_pg)?,
        created_at: row.try_get("created_at").map_err(map_pg)?,
    })
}

pub(super) const CHUNK_SELECT_COLS: &str = "id, doc_id, kb_id, space_id, parent_id, chunk_kind, chunk_index, heading_path, page_no, char_start, char_end, content, search_text, asset_ids, token_count, is_enabled, embedding_dim, version, updated_by, created_at, updated_at";
pub(super) const DOC_META_SELECT_COLS: &str = "id, kb_id, file_name, relative_path, path_aliases, file_ext, mime_type, file_size, file_hash, storage_path, ''::text AS parsed_markdown, parse_status, parse_stage, error_message, summary, chunk_count, image_count, uploaded_by, uploaded_by_name, created_at, updated_at";

pub(super) const DOC_NORM_PATH_SQL: &str = r#"btrim(regexp_replace(replace(COALESCE(NULLIF(relative_path, ''), file_name), '\', '/'), '/+', '/', 'g'), '/')"#;
const DOC_FOLDER_PATH_SQL: &str = r#"CASE WHEN strpos(btrim(regexp_replace(replace(COALESCE(NULLIF(relative_path, ''), file_name), '\', '/'), '/+', '/', 'g'), '/'), '/') > 0 THEN regexp_replace(btrim(regexp_replace(replace(COALESCE(NULLIF(relative_path, ''), file_name), '\', '/'), '/+', '/', 'g'), '/'), '/[^/]+$', '') ELSE '' END"#;

pub(super) fn push_doc_filter_clauses<'a>(
    qb: &mut QueryBuilder<'a, Postgres>,
    kb_id: &'a str,
    query: &'a KbDocumentQuery,
    normalized_folder: &'a Option<String>,
    q_like: &'a Option<String>,
    folder_prefix_like: &'a Option<String>,
) {
    qb.push(" WHERE kb_id = ").push_bind(kb_id);
    if !query.status.trim().is_empty() {
        qb.push(" AND parse_status = ")
            .push_bind(query.status.trim());
    }
    if let Some(ref like) = q_like {
        qb.push(" AND (file_name ILIKE ")
            .push_bind(like.as_str())
            .push(r#" ESCAPE '\' OR relative_path ILIKE "#)
            .push_bind(like.as_str())
            .push(r#" ESCAPE '\' OR parse_status ILIKE "#)
            .push_bind(like.as_str())
            .push(r#" ESCAPE '\')"#);
    }
    if let Some(ref folder) = normalized_folder {
        if folder.is_empty() {
            if !query.recursive {
                qb.push(" AND ").push(DOC_FOLDER_PATH_SQL).push(" = ''");
            }
        } else if query.recursive {
            let prefix = folder_prefix_like.as_deref().unwrap_or("");
            qb.push(" AND (")
                .push(DOC_FOLDER_PATH_SQL)
                .push(" = ")
                .push_bind(folder.as_str())
                .push(" OR ")
                .push(DOC_FOLDER_PATH_SQL)
                .push(" LIKE ")
                .push_bind(prefix)
                .push(r#" ESCAPE '\')"#);
        } else {
            qb.push(" AND ")
                .push(DOC_FOLDER_PATH_SQL)
                .push(" = ")
                .push_bind(folder.as_str());
        }
    }
}

#[async_trait]
impl KbStore for PostgresKbStore {
    async fn get_settings(&self) -> StoreResult<KbPlatformSettings> {
        self.pg_get_settings().await
    }

    async fn save_settings(&self, s: KbPlatformSettings) -> StoreResult<KbPlatformSettings> {
        self.pg_save_settings(s).await
    }

    async fn list_spaces(&self) -> StoreResult<Vec<KbSpaceRecord>> {
        self.pg_list_spaces().await
    }

    async fn get_space(&self, id: &str) -> StoreResult<KbSpaceRecord> {
        self.pg_get_space(id).await
    }

    async fn create_space(&self, space: KbSpaceRecord) -> StoreResult<KbSpaceRecord> {
        self.pg_create_space(space).await
    }

    async fn update_space(&self, space: KbSpaceRecord) -> StoreResult<KbSpaceRecord> {
        self.pg_update_space(space).await
    }

    async fn delete_space(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_space(id).await
    }

    async fn list_space_members(&self, space_id: &str) -> StoreResult<Vec<KbMemberRecord>> {
        self.pg_list_space_members(space_id).await
    }

    async fn replace_space_members(
        &self,
        space_id: &str,
        members: &[KbMemberRecord],
    ) -> StoreResult<Vec<KbMemberRecord>> {
        self.pg_replace_space_members(space_id, members).await
    }

    async fn list_user_space_roles(&self, user_id: &str) -> StoreResult<HashMap<String, KbRole>> {
        self.pg_list_user_space_roles(user_id).await
    }

    async fn list_bases(&self) -> StoreResult<Vec<KbBaseRecord>> {
        self.pg_list_bases().await
    }

    async fn list_bases_by_space(&self, space_id: &str) -> StoreResult<Vec<KbBaseRecord>> {
        self.pg_list_bases_by_space(space_id).await
    }

    async fn get_base(&self, id: &str) -> StoreResult<KbBaseRecord> {
        self.pg_get_base(id).await
    }

    async fn create_base(&self, base: KbBaseRecord) -> StoreResult<KbBaseRecord> {
        self.pg_create_base(base).await
    }

    async fn update_base(&self, base: KbBaseRecord) -> StoreResult<KbBaseRecord> {
        self.pg_update_base(base).await
    }

    async fn move_base(&self, kb_id: &str, target_space_id: &str) -> StoreResult<KbBaseRecord> {
        self.pg_move_base(kb_id, target_space_id).await
    }

    async fn delete_base(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_base(id).await
    }

    async fn list_base_members(&self, kb_id: &str) -> StoreResult<Vec<KbMemberRecord>> {
        self.pg_list_base_members(kb_id).await
    }

    async fn replace_base_members(
        &self,
        kb_id: &str,
        members: &[KbMemberRecord],
    ) -> StoreResult<Vec<KbMemberRecord>> {
        self.pg_replace_base_members(kb_id, members).await
    }

    async fn list_user_base_roles(&self, user_id: &str) -> StoreResult<HashMap<String, KbRole>> {
        self.pg_list_user_base_roles(user_id).await
    }

    async fn update_base_embedding_dim(&self, kb_id: &str, dim: i32) -> StoreResult<()> {
        self.pg_update_base_embedding_dim(kb_id, dim).await
    }

    async fn list_documents(&self, kb_id: &str) -> StoreResult<Vec<KbDocumentRecord>> {
        self.pg_list_documents(kb_id).await
    }

    async fn list_documents_page(
        &self,
        kb_id: &str,
        query: &KbDocumentQuery,
    ) -> StoreResult<KbDocumentPage> {
        self.pg_list_documents_page(kb_id, query).await
    }

    async fn summarize_document_folders(&self, kb_id: &str) -> StoreResult<KbFolderSummary> {
        self.pg_summarize_document_folders(kb_id).await
    }

    async fn list_document_ids(
        &self,
        kb_id: &str,
        query: &KbDocumentQuery,
    ) -> StoreResult<Vec<String>> {
        self.pg_list_document_ids(kb_id, query).await
    }

    async fn get_document(&self, id: &str) -> StoreResult<KbDocumentRecord> {
        self.pg_get_document(id).await
    }

    async fn get_document_meta(&self, id: &str) -> StoreResult<(KbDocumentRecord, i64)> {
        self.pg_get_document_meta(id).await
    }

    async fn get_document_markdown_slice(
        &self,
        id: &str,
        offset_chars: i64,
        limit_chars: i64,
    ) -> StoreResult<(String, i64)> {
        self.pg_get_document_markdown_slice(id, offset_chars, limit_chars)
            .await
    }

    async fn add_document_path_alias(
        &self,
        doc_id: &str,
        alias: &str,
    ) -> StoreResult<KbDocumentRecord> {
        self.pg_add_document_path_alias(doc_id, alias).await
    }

    async fn find_document_by_hash(
        &self,
        kb_id: &str,
        file_hash: &str,
    ) -> StoreResult<Option<KbDocumentRecord>> {
        self.pg_find_document_by_hash(kb_id, file_hash).await
    }

    async fn create_document(&self, doc: KbDocumentRecord) -> StoreResult<KbDocumentRecord> {
        self.pg_create_document(doc).await
    }

    async fn update_document_status(
        &self,
        doc_id: &str,
        parse_status: &str,
        parse_stage: &str,
        error_message: &str,
    ) -> StoreResult<()> {
        self.pg_update_document_status(doc_id, parse_status, parse_stage, error_message)
            .await
    }

    async fn update_document_completed(
        &self,
        doc_id: &str,
        parsed_markdown: &str,
        summary: &str,
        chunk_count: i32,
        image_count: i32,
    ) -> StoreResult<()> {
        self.pg_update_document_completed(
            doc_id,
            parsed_markdown,
            summary,
            chunk_count,
            image_count,
        )
        .await
    }

    async fn move_documents(
        &self,
        doc_ids: &[String],
        target_kb_id: &str,
        target_space_id: &str,
    ) -> StoreResult<usize> {
        self.pg_move_documents(doc_ids, target_kb_id, target_space_id)
            .await
    }

    async fn delete_document(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_document(id).await
    }

    async fn replace_document_assets(
        &self,
        doc_id: &str,
        assets: &[KbDocumentAsset],
    ) -> StoreResult<()> {
        self.pg_replace_document_assets(doc_id, assets).await
    }

    async fn list_document_assets(&self, doc_id: &str) -> StoreResult<Vec<KbDocumentAsset>> {
        self.pg_list_document_assets(doc_id).await
    }

    async fn get_document_asset_by_index(
        &self,
        doc_id: &str,
        asset_index: i32,
    ) -> StoreResult<KbDocumentAsset> {
        self.pg_get_document_asset_by_index(doc_id, asset_index)
            .await
    }

    async fn replace_document_chunks(
        &self,
        doc_id: &str,
        chunks: &[KbChunkRecord],
    ) -> StoreResult<()> {
        self.pg_replace_document_chunks(doc_id, chunks).await
    }

    async fn delete_document_chunks(&self, doc_id: &str) -> StoreResult<()> {
        self.pg_delete_document_chunks(doc_id).await
    }

    async fn list_document_chunks(&self, doc_id: &str) -> StoreResult<Vec<KbChunkRecord>> {
        self.pg_list_document_chunks(doc_id).await
    }

    async fn list_document_chunks_page(
        &self,
        doc_id: &str,
        keyword: &str,
        offset: i64,
        limit: i64,
    ) -> StoreResult<(Vec<KbChunkRecord>, i64)> {
        self.pg_list_document_chunks_page(doc_id, keyword, offset, limit)
            .await
    }

    async fn find_chunk_position(
        &self,
        doc_id: &str,
        chunk_index: i32,
    ) -> StoreResult<Option<i64>> {
        self.pg_find_chunk_position(doc_id, chunk_index).await
    }

    async fn get_chunk(&self, chunk_id: &str) -> StoreResult<KbChunkRecord> {
        self.pg_get_chunk(chunk_id).await
    }

    async fn get_chunks_by_ids(&self, chunk_ids: &[String]) -> StoreResult<Vec<KbChunkRecord>> {
        self.pg_get_chunks_by_ids(chunk_ids).await
    }

    async fn update_chunk_content(
        &self,
        chunk_id: &str,
        content: &str,
        search_text: &str,
        token_count: i32,
        embedding: Option<Vec<f32>>,
        updated_by: &str,
    ) -> StoreResult<KbChunkRecord> {
        self.pg_update_chunk_content(
            chunk_id,
            content,
            search_text,
            token_count,
            embedding,
            updated_by,
        )
        .await
    }

    async fn set_chunk_enabled(
        &self,
        chunk_id: &str,
        is_enabled: bool,
    ) -> StoreResult<KbChunkRecord> {
        self.pg_set_chunk_enabled(chunk_id, is_enabled).await
    }

    async fn list_all_searchable_chunks(&self) -> StoreResult<Vec<KbChunkRecord>> {
        self.pg_list_all_searchable_chunks().await
    }

    async fn ensure_kb_vector_index(&self, kb_id: &str, dim: i32) -> StoreResult<()> {
        self.pg_ensure_kb_vector_index(kb_id, dim).await
    }

    async fn vector_search_chunks(
        &self,
        kb_ids: &[String],
        doc_ids: &[String],
        query_vec: &[f32],
        top_k: usize,
    ) -> StoreResult<Vec<VectorSearchHit>> {
        self.pg_vector_search_chunks(kb_ids, doc_ids, query_vec, top_k)
            .await
    }

    async fn add_chunk_revision(&self, rev: KbChunkRevision) -> StoreResult<()> {
        self.pg_add_chunk_revision(rev).await
    }

    async fn list_chunk_revisions(&self, chunk_id: &str) -> StoreResult<Vec<KbChunkRevision>> {
        self.pg_list_chunk_revisions(chunk_id).await
    }

    async fn get_chunk_revision(&self, revision_id: &str) -> StoreResult<KbChunkRevision> {
        self.pg_get_chunk_revision(revision_id).await
    }

    async fn count_docs_and_chunks_by_kb(&self) -> StoreResult<HashMap<String, (i64, i64)>> {
        self.pg_count_docs_and_chunks_by_kb().await
    }

    async fn count_members_by_space(&self) -> StoreResult<HashMap<String, i64>> {
        self.pg_count_members_by_space().await
    }

    async fn count_members_by_kb(&self) -> StoreResult<HashMap<String, i64>> {
        self.pg_count_members_by_kb().await
    }

    async fn get_code_repo(&self, kb_id: &str) -> StoreResult<KbCodeRepoRecord> {
        self.pg_get_code_repo(kb_id).await
    }

    async fn list_code_repos(&self) -> StoreResult<Vec<KbCodeRepoRecord>> {
        self.pg_list_code_repos().await
    }

    async fn upsert_code_repo(&self, rec: KbCodeRepoRecord) -> StoreResult<KbCodeRepoRecord> {
        self.pg_upsert_code_repo(rec).await
    }

    async fn delete_code_repo(&self, kb_id: &str) -> StoreResult<()> {
        self.pg_delete_code_repo(kb_id).await
    }

    async fn list_code_guides(&self, kb_id: &str) -> StoreResult<Vec<KbCodeGuideRecord>> {
        self.pg_list_code_guides(kb_id).await
    }

    async fn get_code_guide(&self, kb_id: &str, slug: &str) -> StoreResult<KbCodeGuideRecord> {
        self.pg_get_code_guide(kb_id, slug).await
    }

    async fn upsert_code_guide(&self, guide: KbCodeGuideRecord) -> StoreResult<KbCodeGuideRecord> {
        self.pg_upsert_code_guide(guide).await
    }

    async fn delete_code_guide(&self, kb_id: &str, slug: &str) -> StoreResult<()> {
        self.pg_delete_code_guide(kb_id, slug).await
    }

    async fn delete_auto_code_guides(&self, kb_id: &str) -> StoreResult<()> {
        self.pg_delete_auto_code_guides(kb_id).await
    }
}
