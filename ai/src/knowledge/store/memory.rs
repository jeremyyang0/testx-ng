use async_trait::async_trait;
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::sync::RwLock;

use crate::knowledge::domain::*;
use crate::store::{StoreError, StoreResult};

use super::{
    build_folder_summary_from_counts, doc_folder_path, doc_matches_query, is_active_parse_status,
    normalize_folder_path, KbStore, VectorSearchHit,
};

// ============================================================================
// In-Memory Implementation (Tests & Local Dev Without PG)
// ============================================================================

#[derive(Default)]
struct MemState {
    settings: KbPlatformSettings,
    spaces: HashMap<String, KbSpaceRecord>,
    space_members: HashMap<String, Vec<KbMemberRecord>>,
    bases: HashMap<String, KbBaseRecord>,
    base_members: HashMap<String, Vec<KbMemberRecord>>,
    documents: HashMap<String, KbDocumentRecord>,
    assets: HashMap<String, Vec<KbDocumentAsset>>,
    chunks: HashMap<String, KbChunkRecord>,
    revisions: HashMap<String, Vec<KbChunkRevision>>,
    code_repos: HashMap<String, KbCodeRepoRecord>,
    code_guides: HashMap<String, Vec<KbCodeGuideRecord>>,
}

pub struct MemoryKbStore {
    inner: RwLock<MemState>,
}

impl MemoryKbStore {
    pub fn new() -> Self {
        Self {
            inner: RwLock::new(MemState::default()),
        }
    }
}

impl Default for MemoryKbStore {
    fn default() -> Self {
        Self::new()
    }
}

fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for (&x, &y) in a.iter().zip(b.iter()) {
        let xf = x as f64;
        let yf = y as f64;
        dot += xf * yf;
        na += xf * xf;
        nb += yf * yf;
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom <= f64::EPSILON {
        0.0
    } else {
        (dot / denom).clamp(0.0, 1.0)
    }
}

#[async_trait]
impl KbStore for MemoryKbStore {
    async fn get_settings(&self) -> StoreResult<KbPlatformSettings> {
        Ok(self.inner.read().unwrap().settings.clone())
    }

    async fn save_settings(&self, mut s: KbPlatformSettings) -> StoreResult<KbPlatformSettings> {
        s.default_config.sanitize();
        s.updated_at = Utc::now();
        s.has_ocr_parser_token = !s.ocr_parser_token_ciphertext.is_empty();
        self.inner.write().unwrap().settings = s.clone();
        Ok(s)
    }

    async fn list_spaces(&self) -> StoreResult<Vec<KbSpaceRecord>> {
        let mut list: Vec<KbSpaceRecord> = self
            .inner
            .read()
            .unwrap()
            .spaces
            .values()
            .cloned()
            .collect();
        list.sort_by_key(|s| s.created_at);
        Ok(list)
    }

    async fn get_space(&self, id: &str) -> StoreResult<KbSpaceRecord> {
        self.inner
            .read()
            .unwrap()
            .spaces
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn create_space(&self, space: KbSpaceRecord) -> StoreResult<KbSpaceRecord> {
        let mut g = self.inner.write().unwrap();
        if g.spaces.values().any(|s| s.name == space.name) {
            return Err(StoreError::Conflict(format!(
                "知识空间 `{}` 已存在",
                space.name
            )));
        }
        g.spaces.insert(space.id.clone(), space.clone());
        Ok(space)
    }

    async fn update_space(&self, mut space: KbSpaceRecord) -> StoreResult<KbSpaceRecord> {
        let mut g = self.inner.write().unwrap();
        if !g.spaces.contains_key(&space.id) {
            return Err(StoreError::NotFound);
        }
        if g.spaces
            .values()
            .any(|s| s.id != space.id && s.name == space.name)
        {
            return Err(StoreError::Conflict(format!(
                "知识空间 `{}` 已存在",
                space.name
            )));
        }
        space.updated_at = Utc::now();
        g.spaces.insert(space.id.clone(), space.clone());
        Ok(space)
    }

    async fn delete_space(&self, id: &str) -> StoreResult<()> {
        let mut g = self.inner.write().unwrap();
        if g.spaces.remove(id).is_none() {
            return Err(StoreError::NotFound);
        }
        g.space_members.remove(id);
        let kb_ids: Vec<String> = g
            .bases
            .values()
            .filter(|b| b.space_id == id)
            .map(|b| b.id.clone())
            .collect();
        for kid in kb_ids {
            g.bases.remove(&kid);
            g.base_members.remove(&kid);
            let doc_ids: Vec<String> = g
                .documents
                .values()
                .filter(|d| d.kb_id == kid)
                .map(|d| d.id.clone())
                .collect();
            for did in doc_ids {
                g.documents.remove(&did);
                g.assets.remove(&did);
            }
            g.chunks.retain(|_, c| c.kb_id != kid);
            g.code_repos.remove(&kid);
            g.code_guides.remove(&kid);
        }
        Ok(())
    }

    async fn list_space_members(&self, space_id: &str) -> StoreResult<Vec<KbMemberRecord>> {
        Ok(self
            .inner
            .read()
            .unwrap()
            .space_members
            .get(space_id)
            .cloned()
            .unwrap_or_default())
    }

    async fn replace_space_members(
        &self,
        space_id: &str,
        members: &[KbMemberRecord],
    ) -> StoreResult<Vec<KbMemberRecord>> {
        let mut g = self.inner.write().unwrap();
        g.space_members
            .insert(space_id.to_string(), members.to_vec());
        Ok(members.to_vec())
    }

    async fn list_user_space_roles(&self, user_id: &str) -> StoreResult<HashMap<String, KbRole>> {
        let g = self.inner.read().unwrap();
        let mut out = HashMap::new();
        for (sid, list) in &g.space_members {
            if let Some(m) = list.iter().find(|m| m.user_id == user_id) {
                out.insert(sid.clone(), m.role);
            }
        }
        Ok(out)
    }

    async fn list_bases(&self) -> StoreResult<Vec<KbBaseRecord>> {
        let mut list: Vec<KbBaseRecord> =
            self.inner.read().unwrap().bases.values().cloned().collect();
        list.sort_by_key(|b| b.created_at);
        Ok(list)
    }

    async fn list_bases_by_space(&self, space_id: &str) -> StoreResult<Vec<KbBaseRecord>> {
        let mut list: Vec<KbBaseRecord> = self
            .inner
            .read()
            .unwrap()
            .bases
            .values()
            .filter(|b| b.space_id == space_id)
            .cloned()
            .collect();
        list.sort_by_key(|b| b.created_at);
        Ok(list)
    }

    async fn get_base(&self, id: &str) -> StoreResult<KbBaseRecord> {
        self.inner
            .read()
            .unwrap()
            .bases
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn create_base(&self, base: KbBaseRecord) -> StoreResult<KbBaseRecord> {
        let mut g = self.inner.write().unwrap();
        if g.bases
            .values()
            .any(|b| b.space_id == base.space_id && b.name == base.name)
        {
            return Err(StoreError::Conflict(format!(
                "同空间下知识库 `{}` 已存在",
                base.name
            )));
        }
        g.bases.insert(base.id.clone(), base.clone());
        Ok(base)
    }

    async fn update_base(&self, mut base: KbBaseRecord) -> StoreResult<KbBaseRecord> {
        let mut g = self.inner.write().unwrap();
        if !g.bases.contains_key(&base.id) {
            return Err(StoreError::NotFound);
        }
        if g.bases
            .values()
            .any(|b| b.id != base.id && b.space_id == base.space_id && b.name == base.name)
        {
            return Err(StoreError::Conflict(format!(
                "同空间下知识库 `{}` 已存在",
                base.name
            )));
        }
        base.updated_at = Utc::now();
        g.bases.insert(base.id.clone(), base.clone());
        Ok(base)
    }

    async fn move_base(&self, kb_id: &str, target_space_id: &str) -> StoreResult<KbBaseRecord> {
        let mut g = self.inner.write().unwrap();
        let existing_name = g
            .bases
            .get(kb_id)
            .map(|b| b.name.clone())
            .ok_or(StoreError::NotFound)?;
        if g.bases
            .values()
            .any(|b| b.id != kb_id && b.space_id == target_space_id && b.name == existing_name)
        {
            return Err(StoreError::Conflict("目标空间已存在同名知识库".to_string()));
        }
        let updated = {
            let b = g.bases.get_mut(kb_id).ok_or(StoreError::NotFound)?;
            b.space_id = target_space_id.to_string();
            b.updated_at = Utc::now();
            b.clone()
        };
        for c in g.chunks.values_mut() {
            if c.kb_id == kb_id {
                c.space_id = target_space_id.to_string();
            }
        }
        Ok(updated)
    }

    async fn delete_base(&self, id: &str) -> StoreResult<()> {
        let mut g = self.inner.write().unwrap();
        if g.bases.remove(id).is_none() {
            return Err(StoreError::NotFound);
        }
        g.base_members.remove(id);
        let doc_ids: Vec<String> = g
            .documents
            .values()
            .filter(|d| d.kb_id == id)
            .map(|d| d.id.clone())
            .collect();
        for did in doc_ids {
            g.documents.remove(&did);
            g.assets.remove(&did);
        }
        g.chunks.retain(|_, c| c.kb_id != id);
        g.code_repos.remove(id);
        g.code_guides.remove(id);
        Ok(())
    }

    async fn list_base_members(&self, kb_id: &str) -> StoreResult<Vec<KbMemberRecord>> {
        Ok(self
            .inner
            .read()
            .unwrap()
            .base_members
            .get(kb_id)
            .cloned()
            .unwrap_or_default())
    }

    async fn replace_base_members(
        &self,
        kb_id: &str,
        members: &[KbMemberRecord],
    ) -> StoreResult<Vec<KbMemberRecord>> {
        self.inner
            .write()
            .unwrap()
            .base_members
            .insert(kb_id.to_string(), members.to_vec());
        Ok(members.to_vec())
    }

    async fn list_user_base_roles(&self, user_id: &str) -> StoreResult<HashMap<String, KbRole>> {
        let g = self.inner.read().unwrap();
        let mut out = HashMap::new();
        for (kid, list) in &g.base_members {
            if let Some(m) = list.iter().find(|m| m.user_id == user_id) {
                out.insert(kid.clone(), m.role);
            }
        }
        Ok(out)
    }

    async fn update_base_embedding_dim(&self, kb_id: &str, dim: i32) -> StoreResult<()> {
        if let Some(b) = self.inner.write().unwrap().bases.get_mut(kb_id) {
            b.embedding_dim = dim;
            b.updated_at = Utc::now();
        }
        Ok(())
    }

    async fn list_documents(&self, kb_id: &str) -> StoreResult<Vec<KbDocumentRecord>> {
        let mut list: Vec<KbDocumentRecord> = self
            .inner
            .read()
            .unwrap()
            .documents
            .values()
            .filter(|d| d.kb_id == kb_id)
            .cloned()
            .collect();
        list.sort_by(|a, b| {
            a.relative_path
                .cmp(&b.relative_path)
                .then_with(|| b.created_at.cmp(&a.created_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(list)
    }

    async fn list_documents_page(
        &self,
        kb_id: &str,
        query: &KbDocumentQuery,
    ) -> StoreResult<KbDocumentPage> {
        let all = self.list_documents(kb_id).await?;
        let kb_total = all.len();
        let active_count = all
            .iter()
            .filter(|d| is_active_parse_status(&d.parse_status))
            .count();
        let has_folders = all
            .iter()
            .any(|d| !doc_folder_path(&d.relative_path, &d.file_name).is_empty());

        let normalized_folder = query.folder.as_deref().map(normalize_folder_path);
        let q_lower = query.q.trim().to_lowercase();
        let filtered: Vec<KbDocumentRecord> = all
            .into_iter()
            .filter(|d| doc_matches_query(d, query, &normalized_folder, &q_lower))
            .collect();
        let total = filtered.len();
        let page = query.page.unwrap_or(1).max(1);
        let page_size = query.page_size.unwrap_or(100).clamp(1, 200);
        let offset = page.saturating_sub(1).saturating_mul(page_size);
        let items: Vec<KbDocumentRecord> =
            filtered.into_iter().skip(offset).take(page_size).collect();
        let has_more = offset.saturating_add(items.len()) < total;
        Ok(KbDocumentPage {
            items,
            total,
            kb_total,
            active_count,
            has_folders,
            page,
            page_size,
            has_more,
        })
    }

    async fn summarize_document_folders(&self, kb_id: &str) -> StoreResult<KbFolderSummary> {
        let mut counts: HashMap<String, (usize, usize)> = HashMap::new();
        for doc in self
            .inner
            .read()
            .unwrap()
            .documents
            .values()
            .filter(|d| d.kb_id == kb_id)
        {
            let fp = doc_folder_path(&doc.relative_path, &doc.file_name);
            let entry = counts.entry(fp).or_insert((0, 0));
            entry.0 += 1;
            if is_active_parse_status(&doc.parse_status) {
                entry.1 += 1;
            }
        }
        Ok(build_folder_summary_from_counts(
            counts.into_iter().map(|(p, (d, a))| (p, d, a)),
        ))
    }

    async fn list_document_ids(
        &self,
        kb_id: &str,
        query: &KbDocumentQuery,
    ) -> StoreResult<Vec<String>> {
        let all = self.list_documents(kb_id).await?;
        let normalized_folder = query.folder.as_deref().map(normalize_folder_path);
        let q_lower = query.q.trim().to_lowercase();
        Ok(all
            .into_iter()
            .filter(|d| doc_matches_query(d, query, &normalized_folder, &q_lower))
            .take(20001)
            .map(|d| d.id)
            .collect())
    }

    async fn get_document(&self, id: &str) -> StoreResult<KbDocumentRecord> {
        self.inner
            .read()
            .unwrap()
            .documents
            .get(id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn get_document_meta(&self, id: &str) -> StoreResult<(KbDocumentRecord, i64)> {
        let mut doc = self.get_document(id).await?;
        let md_len = doc.parsed_markdown.chars().count() as i64;
        doc.parsed_markdown.clear();
        Ok((doc, md_len))
    }

    async fn get_document_markdown_slice(
        &self,
        id: &str,
        offset_chars: i64,
        limit_chars: i64,
    ) -> StoreResult<(String, i64)> {
        let doc = self.get_document(id).await?;
        let total = doc.parsed_markdown.chars().count() as i64;
        let skip = offset_chars.max(0) as usize;
        let take = limit_chars.clamp(1, 1_000_000) as usize;
        let slice: String = doc.parsed_markdown.chars().skip(skip).take(take).collect();
        Ok((slice, total))
    }

    async fn add_document_path_alias(
        &self,
        doc_id: &str,
        alias: &str,
    ) -> StoreResult<KbDocumentRecord> {
        let mut g = self.inner.write().unwrap();
        let doc = g.documents.get_mut(doc_id).ok_or(StoreError::NotFound)?;
        let trimmed = alias.trim();
        if !trimmed.is_empty()
            && trimmed != doc.relative_path
            && !doc.path_aliases.iter().any(|a| a == trimmed)
        {
            doc.path_aliases.push(trimmed.to_string());
            doc.updated_at = Utc::now();
        }
        Ok(doc.clone())
    }

    async fn find_document_by_hash(
        &self,
        kb_id: &str,
        file_hash: &str,
    ) -> StoreResult<Option<KbDocumentRecord>> {
        if file_hash.is_empty() {
            return Ok(None);
        }
        Ok(self
            .inner
            .read()
            .unwrap()
            .documents
            .values()
            .find(|d| d.kb_id == kb_id && d.file_hash == file_hash)
            .cloned())
    }

    async fn create_document(&self, doc: KbDocumentRecord) -> StoreResult<KbDocumentRecord> {
        self.inner
            .write()
            .unwrap()
            .documents
            .insert(doc.id.clone(), doc.clone());
        Ok(doc)
    }

    async fn update_document_status(
        &self,
        doc_id: &str,
        parse_status: &str,
        parse_stage: &str,
        error_message: &str,
    ) -> StoreResult<()> {
        if let Some(d) = self.inner.write().unwrap().documents.get_mut(doc_id) {
            d.parse_status = parse_status.to_string();
            d.parse_stage = parse_stage.to_string();
            d.error_message = error_message.to_string();
            d.updated_at = Utc::now();
        }
        Ok(())
    }

    async fn update_document_completed(
        &self,
        doc_id: &str,
        parsed_markdown: &str,
        summary: &str,
        chunk_count: i32,
        image_count: i32,
    ) -> StoreResult<()> {
        if let Some(d) = self.inner.write().unwrap().documents.get_mut(doc_id) {
            d.parsed_markdown = parsed_markdown.to_string();
            d.summary = summary.to_string();
            d.chunk_count = chunk_count;
            d.image_count = image_count;
            d.parse_status = "completed".to_string();
            d.parse_stage = "已完成".to_string();
            d.error_message.clear();
            d.updated_at = Utc::now();
        }
        Ok(())
    }

    async fn move_documents(
        &self,
        doc_ids: &[String],
        target_kb_id: &str,
        target_space_id: &str,
    ) -> StoreResult<usize> {
        let set: HashSet<&String> = doc_ids.iter().collect();
        let mut g = self.inner.write().unwrap();
        let mut moved = 0usize;
        for (id, d) in g.documents.iter_mut() {
            if set.contains(id) {
                d.kb_id = target_kb_id.to_string();
                d.updated_at = Utc::now();
                moved += 1;
            }
        }
        for id in doc_ids {
            if let Some(assets) = g.assets.get_mut(id) {
                for a in assets {
                    a.kb_id = target_kb_id.to_string();
                }
            }
        }
        for c in g.chunks.values_mut() {
            if set.contains(&c.doc_id) {
                c.kb_id = target_kb_id.to_string();
                c.space_id = target_space_id.to_string();
                c.updated_at = Utc::now();
            }
        }
        Ok(moved)
    }

    async fn delete_document(&self, id: &str) -> StoreResult<()> {
        let mut g = self.inner.write().unwrap();
        if g.documents.remove(id).is_none() {
            return Err(StoreError::NotFound);
        }
        g.assets.remove(id);
        let removed_chunks: Vec<String> = g
            .chunks
            .values()
            .filter(|c| c.doc_id == id)
            .map(|c| c.id.clone())
            .collect();
        for cid in removed_chunks {
            g.chunks.remove(&cid);
            g.revisions.remove(&cid);
        }
        Ok(())
    }

    async fn replace_document_assets(
        &self,
        doc_id: &str,
        assets: &[KbDocumentAsset],
    ) -> StoreResult<()> {
        self.inner
            .write()
            .unwrap()
            .assets
            .insert(doc_id.to_string(), assets.to_vec());
        Ok(())
    }

    async fn list_document_assets(&self, doc_id: &str) -> StoreResult<Vec<KbDocumentAsset>> {
        let mut list = self
            .inner
            .read()
            .unwrap()
            .assets
            .get(doc_id)
            .cloned()
            .unwrap_or_default();
        list.sort_by_key(|a| a.asset_index);
        Ok(list)
    }

    async fn get_document_asset_by_index(
        &self,
        doc_id: &str,
        asset_index: i32,
    ) -> StoreResult<KbDocumentAsset> {
        self.inner
            .read()
            .unwrap()
            .assets
            .get(doc_id)
            .and_then(|v| v.iter().find(|a| a.asset_index == asset_index).cloned())
            .ok_or(StoreError::NotFound)
    }

    async fn replace_document_chunks(
        &self,
        doc_id: &str,
        chunks: &[KbChunkRecord],
    ) -> StoreResult<()> {
        let mut g = self.inner.write().unwrap();
        g.chunks.retain(|_, c| c.doc_id != doc_id);
        for c in chunks {
            g.chunks.insert(c.id.clone(), c.clone());
        }
        Ok(())
    }

    async fn delete_document_chunks(&self, doc_id: &str) -> StoreResult<()> {
        self.inner
            .write()
            .unwrap()
            .chunks
            .retain(|_, c| c.doc_id != doc_id);
        Ok(())
    }

    async fn list_document_chunks(&self, doc_id: &str) -> StoreResult<Vec<KbChunkRecord>> {
        let mut list: Vec<KbChunkRecord> = self
            .inner
            .read()
            .unwrap()
            .chunks
            .values()
            .filter(|c| c.doc_id == doc_id)
            .cloned()
            .collect();
        list.sort_by_key(|c| c.chunk_index);
        Ok(list)
    }

    async fn list_document_chunks_page(
        &self,
        doc_id: &str,
        keyword: &str,
        offset: i64,
        limit: i64,
    ) -> StoreResult<(Vec<KbChunkRecord>, i64)> {
        let kw = keyword.trim().to_lowercase();
        let mut list: Vec<KbChunkRecord> = self
            .inner
            .read()
            .unwrap()
            .chunks
            .values()
            .filter(|c| {
                c.doc_id == doc_id
                    && (kw.is_empty()
                        || c.content.to_lowercase().contains(&kw)
                        || c.heading_path.to_lowercase().contains(&kw))
            })
            .cloned()
            .collect();
        list.sort_by_key(|c| c.chunk_index);
        let total = list.len() as i64;
        let off = offset.max(0) as usize;
        let lim = limit.clamp(1, 500) as usize;
        let items = list.into_iter().skip(off).take(lim).collect();
        Ok((items, total))
    }

    async fn find_chunk_position(
        &self,
        doc_id: &str,
        chunk_index: i32,
    ) -> StoreResult<Option<i64>> {
        let list = self.list_document_chunks(doc_id).await?;
        Ok(list
            .iter()
            .position(|c| c.chunk_index == chunk_index)
            .map(|p| p as i64))
    }

    async fn get_chunk(&self, chunk_id: &str) -> StoreResult<KbChunkRecord> {
        self.inner
            .read()
            .unwrap()
            .chunks
            .get(chunk_id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn get_chunks_by_ids(&self, chunk_ids: &[String]) -> StoreResult<Vec<KbChunkRecord>> {
        let g = self.inner.read().unwrap();
        Ok(chunk_ids
            .iter()
            .filter_map(|id| g.chunks.get(id).cloned())
            .collect())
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
        let mut g = self.inner.write().unwrap();
        let c = g.chunks.get_mut(chunk_id).ok_or(StoreError::NotFound)?;
        c.content = content.to_string();
        c.search_text = search_text.to_string();
        c.token_count = token_count;
        c.embedding_dim = embedding.as_ref().map(|v| v.len() as i32).unwrap_or(0);
        c.embedding = embedding;
        c.version += 1;
        c.updated_by = updated_by.to_string();
        c.updated_at = Utc::now();
        Ok(c.clone())
    }

    async fn set_chunk_enabled(
        &self,
        chunk_id: &str,
        is_enabled: bool,
    ) -> StoreResult<KbChunkRecord> {
        let mut g = self.inner.write().unwrap();
        let c = g.chunks.get_mut(chunk_id).ok_or(StoreError::NotFound)?;
        c.is_enabled = is_enabled;
        c.updated_at = Utc::now();
        Ok(c.clone())
    }

    async fn list_all_searchable_chunks(&self) -> StoreResult<Vec<KbChunkRecord>> {
        Ok(self
            .inner
            .read()
            .unwrap()
            .chunks
            .values()
            .filter(|c| c.is_enabled && c.chunk_kind != "parent")
            .cloned()
            .collect())
    }

    async fn ensure_kb_vector_index(&self, _kb_id: &str, _dim: i32) -> StoreResult<()> {
        Ok(())
    }

    async fn vector_search_chunks(
        &self,
        kb_ids: &[String],
        doc_ids: &[String],
        query_vec: &[f32],
        top_k: usize,
    ) -> StoreResult<Vec<VectorSearchHit>> {
        let kb_set: HashSet<&String> = kb_ids.iter().collect();
        let doc_set: HashSet<&String> = doc_ids.iter().collect();
        let dim = query_vec.len() as i32;
        let g = self.inner.read().unwrap();
        let mut scored: Vec<VectorSearchHit> = g
            .chunks
            .values()
            .filter(|c| {
                c.is_enabled
                    && c.chunk_kind != "parent"
                    && kb_set.contains(&c.kb_id)
                    && (doc_set.is_empty() || doc_set.contains(&c.doc_id))
                    && c.embedding_dim == dim
            })
            .filter_map(|c| {
                let emb = c.embedding.as_ref()?;
                let score = cosine_similarity(emb, query_vec);
                Some(VectorSearchHit {
                    chunk: c.clone(),
                    score,
                })
            })
            .collect();
        scored.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        scored.truncate(top_k);
        Ok(scored)
    }

    async fn add_chunk_revision(&self, rev: KbChunkRevision) -> StoreResult<()> {
        self.inner
            .write()
            .unwrap()
            .revisions
            .entry(rev.chunk_id.clone())
            .or_default()
            .push(rev);
        Ok(())
    }

    async fn list_chunk_revisions(&self, chunk_id: &str) -> StoreResult<Vec<KbChunkRevision>> {
        let mut list = self
            .inner
            .read()
            .unwrap()
            .revisions
            .get(chunk_id)
            .cloned()
            .unwrap_or_default();
        list.sort_by_key(|a| std::cmp::Reverse(a.version));
        Ok(list)
    }

    async fn get_chunk_revision(&self, revision_id: &str) -> StoreResult<KbChunkRevision> {
        let g = self.inner.read().unwrap();
        for revs in g.revisions.values() {
            if let Some(r) = revs.iter().find(|r| r.id == revision_id) {
                return Ok(r.clone());
            }
        }
        Err(StoreError::NotFound)
    }

    async fn count_docs_and_chunks_by_kb(&self) -> StoreResult<HashMap<String, (i64, i64)>> {
        let g = self.inner.read().unwrap();
        let mut out: HashMap<String, (i64, i64)> = HashMap::new();
        for d in g.documents.values() {
            let e = out.entry(d.kb_id.clone()).or_insert((0, 0));
            e.0 += 1;
            e.1 += d.chunk_count as i64;
        }
        Ok(out)
    }

    async fn count_members_by_space(&self) -> StoreResult<HashMap<String, i64>> {
        let g = self.inner.read().unwrap();
        Ok(g.space_members
            .iter()
            .map(|(k, v)| (k.clone(), v.len() as i64))
            .collect())
    }

    async fn count_members_by_kb(&self) -> StoreResult<HashMap<String, i64>> {
        let g = self.inner.read().unwrap();
        Ok(g.base_members
            .iter()
            .map(|(k, v)| (k.clone(), v.len() as i64))
            .collect())
    }

    async fn get_code_repo(&self, kb_id: &str) -> StoreResult<KbCodeRepoRecord> {
        self.inner
            .read()
            .unwrap()
            .code_repos
            .get(kb_id)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn list_code_repos(&self) -> StoreResult<Vec<KbCodeRepoRecord>> {
        let mut list: Vec<KbCodeRepoRecord> = self
            .inner
            .read()
            .unwrap()
            .code_repos
            .values()
            .cloned()
            .collect();
        list.sort_by_key(|r| r.created_at);
        Ok(list)
    }

    async fn upsert_code_repo(&self, mut rec: KbCodeRepoRecord) -> StoreResult<KbCodeRepoRecord> {
        rec.updated_at = Utc::now();
        self.inner
            .write()
            .unwrap()
            .code_repos
            .insert(rec.kb_id.clone(), rec.clone());
        Ok(rec)
    }

    async fn delete_code_repo(&self, kb_id: &str) -> StoreResult<()> {
        let mut g = self.inner.write().unwrap();
        g.code_repos.remove(kb_id);
        g.code_guides.remove(kb_id);
        Ok(())
    }

    async fn list_code_guides(&self, kb_id: &str) -> StoreResult<Vec<KbCodeGuideRecord>> {
        let mut list = self
            .inner
            .read()
            .unwrap()
            .code_guides
            .get(kb_id)
            .cloned()
            .unwrap_or_default();
        list.sort_by(|a, b| {
            let ao = if a.slug == "overview" { 0 } else { 1 };
            let bo = if b.slug == "overview" { 0 } else { 1 };
            ao.cmp(&bo).then_with(|| a.slug.cmp(&b.slug))
        });
        Ok(list)
    }

    async fn get_code_guide(&self, kb_id: &str, slug: &str) -> StoreResult<KbCodeGuideRecord> {
        self.inner
            .read()
            .unwrap()
            .code_guides
            .get(kb_id)
            .and_then(|v| v.iter().find(|g| g.slug == slug).cloned())
            .ok_or(StoreError::NotFound)
    }

    async fn upsert_code_guide(
        &self,
        mut guide: KbCodeGuideRecord,
    ) -> StoreResult<KbCodeGuideRecord> {
        guide.updated_at = Utc::now();
        let mut g = self.inner.write().unwrap();
        let entry = g.code_guides.entry(guide.kb_id.clone()).or_default();
        if let Some(existing) = entry.iter_mut().find(|item| item.slug == guide.slug) {
            existing.title = guide.title;
            existing.scope_path = guide.scope_path;
            existing.content = guide.content;
            existing.source = guide.source;
            existing.commit_sha = guide.commit_sha;
            existing.updated_by = guide.updated_by;
            existing.updated_at = guide.updated_at;
            return Ok(existing.clone());
        }
        entry.push(guide.clone());
        Ok(guide)
    }

    async fn delete_code_guide(&self, kb_id: &str, slug: &str) -> StoreResult<()> {
        let mut g = self.inner.write().unwrap();
        let Some(list) = g.code_guides.get_mut(kb_id) else {
            return Err(StoreError::NotFound);
        };
        let before = list.len();
        list.retain(|item| item.slug != slug);
        if list.len() == before {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    async fn delete_auto_code_guides(&self, kb_id: &str) -> StoreResult<()> {
        let mut g = self.inner.write().unwrap();
        if let Some(list) = g.code_guides.get_mut(kb_id) {
            list.retain(|item| item.source != "auto");
        }
        Ok(())
    }
}
