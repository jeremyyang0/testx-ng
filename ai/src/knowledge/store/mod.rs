//! 知识库统一持久化仓储：PostgreSQL (+ pgvector 变长向量与动态部分 HNSW 索引) 与内存双实现。

mod memory;
mod postgres;
#[cfg(test)]
mod tests;

pub use memory::MemoryKbStore;
pub use postgres::PostgresKbStore;

use async_trait::async_trait;
use std::collections::{BTreeMap, HashMap};

use crate::knowledge::domain::*;
use crate::store::StoreResult;

pub struct VectorSearchHit {
    pub chunk: KbChunkRecord,
    pub score: f64, // 余弦相似度 [0, 1]
}

#[async_trait]
pub trait KbStore: Send + Sync {
    // --- Platform Settings ---
    async fn get_settings(&self) -> StoreResult<KbPlatformSettings>;
    async fn save_settings(&self, s: KbPlatformSettings) -> StoreResult<KbPlatformSettings>;

    // --- Spaces & Members ---
    async fn list_spaces(&self) -> StoreResult<Vec<KbSpaceRecord>>;
    async fn get_space(&self, id: &str) -> StoreResult<KbSpaceRecord>;
    async fn create_space(&self, space: KbSpaceRecord) -> StoreResult<KbSpaceRecord>;
    async fn update_space(&self, space: KbSpaceRecord) -> StoreResult<KbSpaceRecord>;
    async fn delete_space(&self, id: &str) -> StoreResult<()>;
    async fn list_space_members(&self, space_id: &str) -> StoreResult<Vec<KbMemberRecord>>;
    async fn replace_space_members(
        &self,
        space_id: &str,
        members: &[KbMemberRecord],
    ) -> StoreResult<Vec<KbMemberRecord>>;
    async fn list_user_space_roles(&self, user_id: &str) -> StoreResult<HashMap<String, KbRole>>;

    // --- Bases & Members ---
    async fn list_bases(&self) -> StoreResult<Vec<KbBaseRecord>>;
    async fn list_bases_by_space(&self, space_id: &str) -> StoreResult<Vec<KbBaseRecord>>;
    async fn get_base(&self, id: &str) -> StoreResult<KbBaseRecord>;
    async fn create_base(&self, base: KbBaseRecord) -> StoreResult<KbBaseRecord>;
    async fn update_base(&self, base: KbBaseRecord) -> StoreResult<KbBaseRecord>;
    async fn move_base(&self, kb_id: &str, target_space_id: &str) -> StoreResult<KbBaseRecord>;
    async fn delete_base(&self, id: &str) -> StoreResult<()>;
    async fn list_base_members(&self, kb_id: &str) -> StoreResult<Vec<KbMemberRecord>>;
    async fn replace_base_members(
        &self,
        kb_id: &str,
        members: &[KbMemberRecord],
    ) -> StoreResult<Vec<KbMemberRecord>>;
    async fn list_user_base_roles(&self, user_id: &str) -> StoreResult<HashMap<String, KbRole>>;
    async fn update_base_embedding_dim(&self, kb_id: &str, dim: i32) -> StoreResult<()>;

    // --- Documents ---
    async fn list_documents(&self, kb_id: &str) -> StoreResult<Vec<KbDocumentRecord>>;
    async fn list_documents_page(
        &self,
        kb_id: &str,
        query: &KbDocumentQuery,
    ) -> StoreResult<KbDocumentPage>;
    async fn summarize_document_folders(&self, kb_id: &str) -> StoreResult<KbFolderSummary>;
    async fn list_document_ids(
        &self,
        kb_id: &str,
        query: &KbDocumentQuery,
    ) -> StoreResult<Vec<String>>;
    async fn get_document(&self, id: &str) -> StoreResult<KbDocumentRecord>;
    /// 读取文档元数据与 `parsed_markdown` 字符数（跳过 TOAST 大正文解压，秒开大文件预览）。
    async fn get_document_meta(&self, id: &str) -> StoreResult<(KbDocumentRecord, i64)>;
    /// 按字符偏移分段读取 `parsed_markdown`，返回 `(片段文本, 总字符数)`。
    async fn get_document_markdown_slice(
        &self,
        id: &str,
        offset_chars: i64,
        limit_chars: i64,
    ) -> StoreResult<(String, i64)>;
    /// 追加文档的路径别名（相同内容以新相对路径上传时复用已有文档并保留跨文件链接目标）。
    async fn add_document_path_alias(
        &self,
        doc_id: &str,
        alias: &str,
    ) -> StoreResult<KbDocumentRecord>;
    async fn find_document_by_hash(
        &self,
        kb_id: &str,
        file_hash: &str,
    ) -> StoreResult<Option<KbDocumentRecord>>;
    async fn create_document(&self, doc: KbDocumentRecord) -> StoreResult<KbDocumentRecord>;
    async fn update_document_status(
        &self,
        doc_id: &str,
        parse_status: &str,
        parse_stage: &str,
        error_message: &str,
    ) -> StoreResult<()>;
    async fn update_document_completed(
        &self,
        doc_id: &str,
        parsed_markdown: &str,
        summary: &str,
        chunk_count: i32,
        image_count: i32,
    ) -> StoreResult<()>;
    async fn move_documents(
        &self,
        doc_ids: &[String],
        target_kb_id: &str,
        target_space_id: &str,
    ) -> StoreResult<usize>;
    async fn delete_document(&self, id: &str) -> StoreResult<()>;

    // --- Document Assets ---
    async fn replace_document_assets(
        &self,
        doc_id: &str,
        assets: &[KbDocumentAsset],
    ) -> StoreResult<()>;
    async fn list_document_assets(&self, doc_id: &str) -> StoreResult<Vec<KbDocumentAsset>>;
    async fn get_document_asset_by_index(
        &self,
        doc_id: &str,
        asset_index: i32,
    ) -> StoreResult<KbDocumentAsset>;

    // --- Chunks & Vectors ---
    async fn replace_document_chunks(
        &self,
        doc_id: &str,
        chunks: &[KbChunkRecord],
    ) -> StoreResult<()>;
    async fn delete_document_chunks(&self, doc_id: &str) -> StoreResult<()>;
    async fn list_document_chunks(&self, doc_id: &str) -> StoreResult<Vec<KbChunkRecord>>;
    /// 分页查询文档分块（支持关键字筛选），返回 `(当前页分块, 总数)`。
    async fn list_document_chunks_page(
        &self,
        doc_id: &str,
        keyword: &str,
        offset: i64,
        limit: i64,
    ) -> StoreResult<(Vec<KbChunkRecord>, i64)>;
    /// 查找目标 `chunk_index` 在按 `chunk_index ASC` 排序中的 0-based 位置，用于证据跳转精准翻页。
    async fn find_chunk_position(&self, doc_id: &str, chunk_index: i32)
        -> StoreResult<Option<i64>>;
    async fn get_chunk(&self, chunk_id: &str) -> StoreResult<KbChunkRecord>;
    async fn get_chunks_by_ids(&self, chunk_ids: &[String]) -> StoreResult<Vec<KbChunkRecord>>;
    async fn update_chunk_content(
        &self,
        chunk_id: &str,
        content: &str,
        search_text: &str,
        token_count: i32,
        embedding: Option<Vec<f32>>,
        updated_by: &str,
    ) -> StoreResult<KbChunkRecord>;
    async fn set_chunk_enabled(
        &self,
        chunk_id: &str,
        is_enabled: bool,
    ) -> StoreResult<KbChunkRecord>;
    async fn list_all_searchable_chunks(&self) -> StoreResult<Vec<KbChunkRecord>>;
    async fn ensure_kb_vector_index(&self, kb_id: &str, dim: i32) -> StoreResult<()>;
    async fn vector_search_chunks(
        &self,
        kb_ids: &[String],
        doc_ids: &[String],
        query_vec: &[f32],
        top_k: usize,
    ) -> StoreResult<Vec<VectorSearchHit>>;

    // --- Chunk Revisions ---
    async fn add_chunk_revision(&self, rev: KbChunkRevision) -> StoreResult<()>;
    async fn list_chunk_revisions(&self, chunk_id: &str) -> StoreResult<Vec<KbChunkRevision>>;
    async fn get_chunk_revision(&self, revision_id: &str) -> StoreResult<KbChunkRevision>;

    // --- Aggregate Counts ---
    async fn count_docs_and_chunks_by_kb(&self) -> StoreResult<HashMap<String, (i64, i64)>>;
    async fn count_members_by_space(&self) -> StoreResult<HashMap<String, i64>>;
    async fn count_members_by_kb(&self) -> StoreResult<HashMap<String, i64>>;

    // --- Code Knowledge Base Repos & Progressive Guides ---
    async fn get_code_repo(&self, kb_id: &str) -> StoreResult<KbCodeRepoRecord>;
    async fn list_code_repos(&self) -> StoreResult<Vec<KbCodeRepoRecord>>;
    async fn upsert_code_repo(&self, rec: KbCodeRepoRecord) -> StoreResult<KbCodeRepoRecord>;
    async fn delete_code_repo(&self, kb_id: &str) -> StoreResult<()>;

    async fn list_code_guides(&self, kb_id: &str) -> StoreResult<Vec<KbCodeGuideRecord>>;
    async fn get_code_guide(&self, kb_id: &str, slug: &str) -> StoreResult<KbCodeGuideRecord>;
    async fn upsert_code_guide(&self, guide: KbCodeGuideRecord) -> StoreResult<KbCodeGuideRecord>;
    async fn delete_code_guide(&self, kb_id: &str, slug: &str) -> StoreResult<()>;
    async fn delete_auto_code_guides(&self, kb_id: &str) -> StoreResult<()>;
}

pub fn is_active_parse_status(status: &str) -> bool {
    matches!(status, "pending" | "processing" | "finalizing")
}

pub fn normalize_folder_path(raw: &str) -> String {
    let replaced = raw.replace('\\', "/");
    replaced
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .collect::<Vec<_>>()
        .join("/")
}

pub fn doc_folder_path(relative_path: &str, file_name: &str) -> String {
    let src = if relative_path.trim().is_empty() {
        file_name
    } else {
        relative_path
    };
    let normalized = normalize_folder_path(src);
    match normalized.rfind('/') {
        Some(idx) => normalized[..idx].to_string(),
        None => String::new(),
    }
}

pub(super) fn escape_like_pattern(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub fn build_folder_summary_from_counts(
    raw_counts: impl IntoIterator<Item = (String, usize, usize)>,
) -> KbFolderSummary {
    let mut root_count = 0usize;
    let mut root_active_count = 0usize;
    let mut kb_total = 0usize;
    let mut active_count = 0usize;
    // path -> (direct_count, file_count, active_count)
    let mut map: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();

    for (raw_path, direct, active) in raw_counts {
        kb_total = kb_total.saturating_add(direct);
        active_count = active_count.saturating_add(active);
        let path = normalize_folder_path(&raw_path);
        if path.is_empty() {
            root_count = root_count.saturating_add(direct);
            root_active_count = root_active_count.saturating_add(active);
            continue;
        }
        let parts: Vec<&str> = path.split('/').collect();
        let mut cur = String::new();
        for (i, seg) in parts.iter().enumerate() {
            if i > 0 {
                cur.push('/');
            }
            cur.push_str(seg);
            let entry = map.entry(cur.clone()).or_insert((0, 0, 0));
            if i + 1 == parts.len() {
                entry.0 = entry.0.saturating_add(direct);
            }
            entry.1 = entry.1.saturating_add(direct);
            entry.2 = entry.2.saturating_add(active);
        }
    }

    let folders = map
        .into_iter()
        .map(|(path, (direct_count, file_count, active_count))| {
            let (parent_path, name) = match path.rfind('/') {
                Some(idx) => (path[..idx].to_string(), path[idx + 1..].to_string()),
                None => (String::new(), path.clone()),
            };
            KbFolderNodeSummary {
                path,
                name,
                parent_path,
                direct_count,
                file_count,
                active_count,
            }
        })
        .collect();

    KbFolderSummary {
        kb_total,
        root_count,
        root_active_count,
        active_count,
        folders,
    }
}

pub(super) fn doc_matches_query(
    doc: &KbDocumentRecord,
    query: &KbDocumentQuery,
    normalized_folder: &Option<String>,
    q_lower: &str,
) -> bool {
    let status = query.status.trim();
    if !status.is_empty() && doc.parse_status != status {
        return false;
    }
    if !q_lower.is_empty() {
        let hit = doc.file_name.to_lowercase().contains(q_lower)
            || doc.relative_path.to_lowercase().contains(q_lower)
            || doc.parse_status.to_lowercase().contains(q_lower);
        if !hit {
            return false;
        }
    }
    if let Some(ref folder) = normalized_folder {
        let df = doc_folder_path(&doc.relative_path, &doc.file_name);
        if folder.is_empty() {
            if !query.recursive && !df.is_empty() {
                return false;
            }
        } else if query.recursive {
            if df != *folder && !df.starts_with(&format!("{folder}/")) {
                return false;
            }
        } else if df != *folder {
            return false;
        }
    }
    true
}
