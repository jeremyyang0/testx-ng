use chrono::Utc;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::io::SeekFrom;
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use uuid::Uuid;

use crate::domain::RequestIdentity;
use crate::knowledge::domain::*;
use crate::knowledge::parser::{extract_spreadsheet_sheets, SpreadsheetSheet};

use super::{KbContentSlice, KbError, KbResult, KnowledgeService, MAX_KB_FILE_BYTES};

impl KnowledgeService {
    pub async fn list_documents(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
    ) -> KbResult<Vec<KbDocumentRecord>> {
        self.require_kb_role(id, kb_id, KbRole::Viewer).await?;
        self.store
            .list_documents(kb_id)
            .await
            .map_err(KbError::from_store)
    }

    pub async fn list_documents_page(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
        query: KbDocumentQuery,
    ) -> KbResult<KbDocumentPage> {
        self.require_kb_role(id, kb_id, KbRole::Viewer).await?;
        self.store
            .list_documents_page(kb_id, &query)
            .await
            .map_err(KbError::from_store)
    }

    pub async fn summarize_document_folders(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
    ) -> KbResult<KbFolderSummary> {
        self.require_kb_role(id, kb_id, KbRole::Viewer).await?;
        self.store
            .summarize_document_folders(kb_id)
            .await
            .map_err(KbError::from_store)
    }

    pub async fn list_document_ids(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
        query: KbDocumentQuery,
    ) -> KbResult<Vec<String>> {
        self.require_kb_role(id, kb_id, KbRole::Viewer).await?;
        self.store
            .list_document_ids(kb_id, &query)
            .await
            .map_err(KbError::from_store)
    }

    pub async fn get_document_detail(
        &self,
        id: &RequestIdentity,
        doc_id: &str,
    ) -> KbResult<(KbDocumentRecord, Vec<KbDocumentAsset>, KbBaseRecord, KbRole)> {
        let doc = self
            .store
            .get_document(doc_id)
            .await
            .map_err(KbError::from_store)?;
        let (base, role) = self.require_kb_role(id, &doc.kb_id, KbRole::Viewer).await?;
        let assets = self
            .store
            .list_document_assets(doc_id)
            .await
            .map_err(KbError::from_store)?;
        Ok((doc, assets, base, role))
    }

    /// 读取文档详情（默认跳过 `parsed_markdown` 大字段以秒开预览；按需通过 `include_markdown` 返回全量）。
    pub async fn get_document_detail_meta(
        &self,
        id: &RequestIdentity,
        doc_id: &str,
        include_markdown: bool,
    ) -> KbResult<(
        KbDocumentRecord,
        usize,
        Vec<KbDocumentAsset>,
        KbBaseRecord,
        KbRole,
    )> {
        let (doc, md_len) = if include_markdown {
            let d = self
                .store
                .get_document(doc_id)
                .await
                .map_err(KbError::from_store)?;
            let len = d.parsed_markdown.chars().count();
            (d, len)
        } else {
            let (d, len) = self
                .store
                .get_document_meta(doc_id)
                .await
                .map_err(KbError::from_store)?;
            (d, len.max(0) as usize)
        };
        let (base, role) = self.require_kb_role(id, &doc.kb_id, KbRole::Viewer).await?;
        let assets = self
            .store
            .list_document_assets(doc_id)
            .await
            .map_err(KbError::from_store)?;
        Ok((doc, md_len, assets, base, role))
    }

    /// 上传文档至知识库（支持文件夹相对路径、SHA-256 去重与异步解析入库）。
    #[allow(clippy::too_many_arguments)]
    pub async fn upload_document(
        self: &Arc<Self>,
        id: &RequestIdentity,
        kb_id: &str,
        raw_file_name: &str,
        raw_relative_path: Option<&str>,
        raw_mime: &str,
        bytes: Vec<u8>,
        overwrite_duplicate: bool,
    ) -> KbResult<KbDocumentRecord> {
        let (base, _) = self.require_kb_role(id, kb_id, KbRole::Admin).await?;
        if base.kb_kind.is_code_repo() {
            return Err(KbError::BadRequest(
                "代码知识库不支持手动上传文档，请通过「同步代码」从 Git 仓库拉取".to_string(),
            ));
        }
        if bytes.is_empty() || bytes.len() > MAX_KB_FILE_BYTES {
            return Err(KbError::BadRequest(format!(
                "文件大小需在 1B..={}MiB 之间",
                MAX_KB_FILE_BYTES / (1024 * 1024)
            )));
        }

        let file_name = sanitize_file_name(raw_file_name);
        let relative_path =
            sanitize_relative_path(raw_relative_path.unwrap_or(&file_name), &file_name);
        let file_ext = Path::new(&file_name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mime_type = if raw_mime.trim().is_empty() || raw_mime == "application/octet-stream" {
            guess_mime_from_ext(&file_ext).to_string()
        } else {
            raw_mime.trim().to_string()
        };

        let file_hash = {
            let mut h = Sha256::new();
            h.update(&bytes);
            hex::encode(h.finalize())
        };

        if let Some(existing) = self
            .store
            .find_document_by_hash(kb_id, &file_hash)
            .await
            .map_err(KbError::from_store)?
        {
            if !overwrite_duplicate {
                // 对齐老版 TestX：内容相同但相对路径不同时（如文件夹上传共享图片或旧路径引用），
                // 将新路径记入 path_aliases，保证同库 Markdown 相对链接两条路径均可正常解析。
                if relative_path != existing.relative_path
                    && !existing.path_aliases.iter().any(|a| a == &relative_path)
                {
                    let aliased = self
                        .store
                        .add_document_path_alias(&existing.id, &relative_path)
                        .await
                        .map_err(KbError::from_store)?;
                    return Ok(aliased);
                }
                return Err(KbError::Conflict(format!(
                    "知识库中已存在内容完全相同的文档「{}」",
                    existing.relative_path
                )));
            }
            // 覆盖：清理旧文档
            self.cancel_job(&existing.id);
            self.remove_document_files(&existing);
            let _ = self.store.delete_document(&existing.id).await;
            let _ = self.bm25.delete_doc(&existing.id);
        }

        let doc_id = Uuid::new_v4().to_string();
        let doc_dir = self.file_dir.join(kb_id).join(&doc_id);
        tokio::fs::create_dir_all(&doc_dir)
            .await
            .map_err(|e| KbError::Internal(format!("创建文档存储目录失败: {e}")))?;
        let orig_path = doc_dir.join(format!("source_{file_name}"));
        tokio::fs::write(&orig_path, &bytes)
            .await
            .map_err(|e| KbError::Internal(format!("写入文档原文件失败: {e}")))?;

        let now = Utc::now();
        let rec = KbDocumentRecord {
            id: doc_id.clone(),
            kb_id: kb_id.to_string(),
            file_name,
            relative_path,
            path_aliases: Vec::new(),
            file_ext,
            mime_type,
            file_size: bytes.len() as i64,
            file_hash,
            storage_path: orig_path.to_string_lossy().to_string(),
            parsed_markdown: String::new(),
            parse_status: "pending".to_string(),
            parse_stage: "排队等待解析".to_string(),
            error_message: String::new(),
            summary: String::new(),
            chunk_count: 0,
            image_count: 0,
            uploaded_by: id.user_id.clone(),
            uploaded_by_name: id.username.clone(),
            created_at: now,
            updated_at: now,
        };
        let saved = self
            .store
            .create_document(rec)
            .await
            .map_err(KbError::from_store)?;

        self.spawn_parse_job(doc_id, id.clone());
        Ok(saved)
    }

    pub async fn stop_documents(
        &self,
        id: &RequestIdentity,
        doc_ids: &[String],
    ) -> KbResult<usize> {
        let mut stopped = 0usize;
        for doc_id in doc_ids {
            let Ok(doc) = self.store.get_document(doc_id).await else {
                continue;
            };
            self.require_kb_role(id, &doc.kb_id, KbRole::Admin).await?;
            self.cancel_job(doc_id);
            if matches!(
                doc.parse_status.as_str(),
                "pending" | "processing" | "finalizing"
            ) {
                self.mark_cancelled(doc_id).await;
                stopped += 1;
            }
        }
        Ok(stopped)
    }

    pub async fn reparse_document(
        self: &Arc<Self>,
        id: &RequestIdentity,
        doc_id: &str,
    ) -> KbResult<KbDocumentRecord> {
        let doc = self
            .store
            .get_document(doc_id)
            .await
            .map_err(KbError::from_store)?;
        self.require_kb_role(id, &doc.kb_id, KbRole::Admin).await?;
        if doc.storage_path.is_empty() || !Path::new(&doc.storage_path).exists() {
            return Err(KbError::BadRequest(
                "原始文件已不存在，无法重新解析，请重新上传".to_string(),
            ));
        }
        self.cancel_job(doc_id);
        self.store
            .update_document_status(doc_id, "pending", "排队等待重新解析", "")
            .await
            .map_err(KbError::from_store)?;
        self.spawn_parse_job(doc_id.to_string(), id.clone());
        self.store
            .get_document(doc_id)
            .await
            .map_err(KbError::from_store)
    }

    pub async fn delete_document(&self, id: &RequestIdentity, doc_id: &str) -> KbResult<()> {
        let doc = self
            .store
            .get_document(doc_id)
            .await
            .map_err(KbError::from_store)?;
        self.require_kb_role(id, &doc.kb_id, KbRole::Admin).await?;
        self.cancel_job(doc_id);
        self.store
            .delete_document(doc_id)
            .await
            .map_err(KbError::from_store)?;
        let _ = self.bm25.delete_doc(doc_id);
        self.remove_document_files(&doc);
        Ok(())
    }

    pub async fn move_documents(
        self: &Arc<Self>,
        id: &RequestIdentity,
        doc_ids: &[String],
        target_kb_id: &str,
    ) -> KbResult<(usize, bool)> {
        let (target_base, _) = self
            .require_kb_role(id, target_kb_id, KbRole::Admin)
            .await?;
        if target_base.kb_kind.is_code_repo() {
            return Err(KbError::BadRequest(
                "不能将文档移动至代码知识库，请选择其他文档知识库".to_string(),
            ));
        }
        let mut valid_ids: Vec<String> = Vec::new();
        let mut needs_reindex = false;
        for doc_id in doc_ids {
            let doc = self
                .store
                .get_document(doc_id)
                .await
                .map_err(KbError::from_store)?;
            let (src_base, _) = self.require_kb_role(id, &doc.kb_id, KbRole::Admin).await?;
            if src_base.id == target_base.id {
                continue;
            }
            if src_base.embedding_model_id != target_base.embedding_model_id {
                needs_reindex = true;
            }
            valid_ids.push(doc.id);
        }
        if valid_ids.is_empty() {
            return Ok((0, false));
        }

        let moved = self
            .store
            .move_documents(&valid_ids, &target_base.id, &target_base.space_id)
            .await
            .map_err(KbError::from_store)?;

        if needs_reindex {
            for doc_id in &valid_ids {
                let _ = self
                    .store
                    .update_document_status(doc_id, "pending", "跨库移动后重建索引", "")
                    .await;
                self.spawn_parse_job(doc_id.clone(), id.clone());
            }
        } else {
            // 同步更新 Tantivy 中的 kb_id / space_id
            for doc_id in &valid_ids {
                if let Ok(chunks) = self.store.list_document_chunks(doc_id).await {
                    let _ = self.bm25.replace_doc_chunks(doc_id, &chunks);
                }
            }
        }
        Ok((moved, needs_reindex))
    }

    // ---------------- Preview & Assets ----------------

    pub async fn read_document_file(
        &self,
        id: &RequestIdentity,
        doc_id: &str,
    ) -> KbResult<(KbDocumentRecord, Vec<u8>)> {
        let (doc, _) = self
            .store
            .get_document_meta(doc_id)
            .await
            .map_err(KbError::from_store)?;
        self.require_kb_role(id, &doc.kb_id, KbRole::Viewer).await?;
        let bytes = tokio::fs::read(&doc.storage_path)
            .await
            .map_err(|e| KbError::NotFound(format!("原文件读取失败: {e}")))?;
        Ok((doc, bytes))
    }

    /// 打开文档原始文件句柄供流式/Range 传输（不将大文件一次性读入内存）。
    pub async fn open_document_file(
        &self,
        id: &RequestIdentity,
        doc_id: &str,
    ) -> KbResult<(KbDocumentRecord, tokio::fs::File, u64)> {
        let (doc, _) = self
            .store
            .get_document_meta(doc_id)
            .await
            .map_err(KbError::from_store)?;
        self.require_kb_role(id, &doc.kb_id, KbRole::Viewer).await?;
        let file = tokio::fs::File::open(&doc.storage_path)
            .await
            .map_err(|e| KbError::NotFound(format!("原文件打开失败: {e}")))?;
        let meta = file
            .metadata()
            .await
            .map_err(|e| KbError::NotFound(format!("读取文件元数据失败: {e}")))?;
        Ok((doc, file, meta.len()))
    }

    /// 分段读取文档原文（`kind="raw"`）或解析后 Markdown（`kind="markdown"`），避免大文件一次传输渲染导致卡顿。
    /// 当 `align_start` 为 true 且 `offset > 0`（用于大文档中部证据/锚点跳窗）时，自动向前对齐至最近的段落空行边界。
    pub async fn read_document_content_slice(
        &self,
        id: &RequestIdentity,
        doc_id: &str,
        kind: &str,
        offset: usize,
        limit: usize,
        align_start: bool,
    ) -> KbResult<KbContentSlice> {
        let (doc, _) = self
            .store
            .get_document_meta(doc_id)
            .await
            .map_err(KbError::from_store)?;
        self.require_kb_role(id, &doc.kb_id, KbRole::Viewer).await?;
        let capped_limit = limit.clamp(4 * 1024, 512 * 1024);

        if kind == "markdown" {
            let mut eff_offset = offset;
            let mut req_limit = capped_limit;
            // 跳窗模式向前多读最多 1024 字符寻找段落换行起点，避免截断 Markdown 标题/代码块/表格开头
            let mut lead_skip = 0usize;
            if align_start && eff_offset > 0 {
                let back = eff_offset.min(1024);
                eff_offset -= back;
                lead_skip = back;
                req_limit = (capped_limit + back).min(512 * 1024);
            }
            let (mut text, total_i64) = self
                .store
                .get_document_markdown_slice(doc_id, eff_offset as i64, req_limit as i64)
                .await
                .map_err(KbError::from_store)?;
            let total = total_i64.max(0) as usize;
            let mut actual_offset = eff_offset;
            if align_start && lead_skip > 0 && eff_offset > 0 {
                // 在前导窗口内找最近的空行或换行，尽量让实际起点落在段落边界
                let lead_byte = text
                    .char_indices()
                    .nth(lead_skip)
                    .map(|(b, _)| b)
                    .unwrap_or(text.len());
                let lead_str = &text[..lead_byte];
                if let Some(pos) = lead_str
                    .rfind("\n\n")
                    .map(|p| p + 2)
                    .or_else(|| lead_str.rfind('\n').map(|p| p + 1))
                {
                    let drop_chars = text[..pos].chars().count();
                    actual_offset += drop_chars;
                    text = text[pos..].to_string();
                }
            }
            let raw_chars = text.chars().count();
            let mut next_offset = (actual_offset + raw_chars).min(total);
            // 若后续仍有内容，尽量回退到最近段落空行/换行处截断，保证 Markdown 语法块完整
            if next_offset < total && raw_chars > 1024 {
                if let Some(pos) = text.rfind("\n\n").or_else(|| text.rfind('\n')) {
                    if pos > text.len() / 2 {
                        let kept = &text[..=pos];
                        let kept_chars = kept.chars().count();
                        next_offset = (actual_offset + kept_chars).min(total);
                        text = kept.to_string();
                    }
                }
            }
            return Ok(KbContentSlice {
                kind: "markdown".to_string(),
                text,
                offset: actual_offset,
                next_offset,
                total,
                has_more: next_offset < total,
                unit: "chars".to_string(),
            });
        }

        // kind == "raw": 直接 seek 原始磁盘文件读取指定字节窗口，零整文件内存占用
        let mut file = tokio::fs::File::open(&doc.storage_path)
            .await
            .map_err(|e| KbError::NotFound(format!("原文件读取失败: {e}")))?;
        let total = file
            .metadata()
            .await
            .map_err(|e| KbError::NotFound(format!("读取文件元数据失败: {e}")))?
            .len() as usize;
        if offset >= total {
            return Ok(KbContentSlice {
                kind: "raw".to_string(),
                text: String::new(),
                offset: total,
                next_offset: total,
                total,
                has_more: false,
                unit: "bytes".to_string(),
            });
        }

        file.seek(SeekFrom::Start(offset as u64))
            .await
            .map_err(|e| KbError::Internal(format!("文件定位失败: {e}")))?;
        let to_read = (total - offset).min(capped_limit);
        let mut buf = vec![0u8; to_read];
        let mut read_n = 0usize;
        while read_n < to_read {
            let n = file
                .read(&mut buf[read_n..])
                .await
                .map_err(|e| KbError::Internal(format!("文件读取失败: {e}")))?;
            if n == 0 {
                break;
            }
            read_n += n;
        }
        buf.truncate(read_n);
        let has_more_raw = offset + buf.len() < total;

        // 校验 UTF-8 截断边界，若后续还有数据则回退到完整字符/换行边界，避免切裂多字节中文字符
        let (text, consumed) = match std::str::from_utf8(&buf) {
            Ok(valid) => {
                if has_more_raw && valid.len() > 2048 {
                    if let Some(nl) = valid.rfind('\n') {
                        if nl > valid.len() / 2 {
                            (valid[..=nl].to_string(), nl + 1)
                        } else {
                            (valid.to_string(), buf.len())
                        }
                    } else {
                        (valid.to_string(), buf.len())
                    }
                } else {
                    (valid.to_string(), buf.len())
                }
            }
            Err(err) => {
                // 若尾部只是被截断的不完整 UTF-8 序列，截断到 valid_up_to
                let valid_up_to = err.valid_up_to();
                if err.error_len().is_none() && valid_up_to > 0 {
                    let valid = std::str::from_utf8(&buf[..valid_up_to]).unwrap_or_default();
                    if has_more_raw && valid.len() > 2048 {
                        if let Some(nl) = valid.rfind('\n') {
                            if nl > valid.len() / 2 {
                                (valid[..=nl].to_string(), nl + 1)
                            } else {
                                (valid.to_string(), valid_up_to)
                            }
                        } else {
                            (valid.to_string(), valid_up_to)
                        }
                    } else {
                        (valid.to_string(), valid_up_to)
                    }
                } else {
                    // 非 UTF-8（如 GBK/GB18030）回退按 GB18030 解码
                    let (decoded, _, _) = encoding_rs::GB18030.decode(&buf);
                    (decoded.into_owned(), buf.len())
                }
            }
        };

        let next_offset = (offset + consumed).min(total);
        Ok(KbContentSlice {
            kind: "raw".to_string(),
            text: text.replace("\r\n", "\n"),
            offset,
            next_offset,
            total,
            has_more: next_offset < total,
            unit: "bytes".to_string(),
        })
    }

    /// 在大文档中定位目标锚点 / 分块 / 引用正文，返回 `(char_start, char_end)` 供前端正文窗口精准跳窗与高亮。
    /// 优先级：1. `chunk_index` 查 `kb_chunks.char_start`（索引秒查，兼容历史旧会话）
    ///        2. `quote` 查正文首段特征文本
    ///        3. `anchor` 查 HTML `id`/`name` 或 Markdown 标题
    pub async fn locate_document_anchor(
        &self,
        id: &RequestIdentity,
        doc_id: &str,
        anchor: Option<&str>,
        quote: Option<&str>,
        chunk_index: Option<i32>,
    ) -> KbResult<Option<(usize, Option<usize>)>> {
        let (doc_meta, _) = self
            .store
            .get_document_meta(doc_id)
            .await
            .map_err(KbError::from_store)?;
        self.require_kb_role(id, &doc_meta.kb_id, KbRole::Viewer)
            .await?;

        // 1. 若提供了 chunk_index，优先直接从分块表 O(1) 获取 char_start/char_end（无需扫描数 MB 正文）
        if let Some(cidx) = chunk_index.filter(|&n| n > 0) {
            if let Ok(Some(pos)) = self.store.find_chunk_position(doc_id, cidx).await {
                if let Ok((items, _)) = self
                    .store
                    .list_document_chunks_page(doc_id, "", pos, 1)
                    .await
                {
                    if let Some(ch) = items.into_iter().find(|c| c.chunk_index == cidx) {
                        if ch.char_start >= 0 {
                            let end = (ch.char_end > ch.char_start).then_some(ch.char_end as usize);
                            return Ok(Some((ch.char_start as usize, end)));
                        }
                    }
                }
            }
        }

        let clean_anchor = anchor.map(str::trim).filter(|s| !s.is_empty());
        let clean_quote = quote.map(str::trim).filter(|s| !s.is_empty());
        if clean_anchor.is_none() && clean_quote.is_none() {
            return Ok(None);
        }

        let doc = self
            .store
            .get_document(doc_id)
            .await
            .map_err(KbError::from_store)?;
        if doc.parsed_markdown.is_empty() {
            return Ok(None);
        }

        if let Some(q) = clean_quote {
            if let Some(off) = find_markdown_quote_offset(&doc.parsed_markdown, q) {
                return Ok(Some((off, None)));
            }
        }
        if let Some(a) = clean_anchor {
            if let Some(off) = find_markdown_anchor_offset(&doc.parsed_markdown, a) {
                return Ok(Some((off, None)));
            }
        }
        Ok(None)
    }

    /// 批量按 `(doc_id, chunk_index)` 解析当前用户有权访问的知识库证据详情，
    /// 供 `get_session_detail` 补全子 Agent 回传或会话压缩后缺失的知识库证据池（严格执行 Viewer 权限与真实分块校验，防幻觉）。
    pub async fn resolve_evidence_refs(
        &self,
        id: &RequestIdentity,
        refs: &[(String, i32)],
    ) -> HashMap<String, Value> {
        let mut by_doc: BTreeMap<String, Vec<i32>> = BTreeMap::new();
        let mut total = 0usize;
        for (doc_id, cidx) in refs {
            let clean_doc = doc_id.trim();
            if clean_doc.is_empty() || *cidx <= 0 {
                continue;
            }
            let list = by_doc.entry(clean_doc.to_string()).or_default();
            if !list.contains(cidx) {
                list.push(*cidx);
                total += 1;
                if total >= 64 {
                    break;
                }
            }
        }

        let mut out: HashMap<String, Value> = HashMap::new();
        let mut base_cache: HashMap<String, (String, String)> = HashMap::new();
        let mut space_cache: HashMap<String, String> = HashMap::new();

        for (doc_id, chunk_indices) in by_doc {
            let Ok((doc, _)) = self.store.get_document_meta(&doc_id).await else {
                continue;
            };
            if self
                .require_kb_role(id, &doc.kb_id, KbRole::Viewer)
                .await
                .is_err()
            {
                continue;
            }
            let (space_id, kb_name) = if let Some(cached) = base_cache.get(&doc.kb_id) {
                cached.clone()
            } else {
                let pair = self
                    .store
                    .get_base(&doc.kb_id)
                    .await
                    .map(|b| (b.space_id, b.name))
                    .unwrap_or_default();
                base_cache.insert(doc.kb_id.clone(), pair.clone());
                pair
            };
            let space_name = if space_id.is_empty() {
                String::new()
            } else if let Some(cached) = space_cache.get(&space_id) {
                cached.clone()
            } else {
                let sname = self
                    .store
                    .get_space(&space_id)
                    .await
                    .map(|s| s.name)
                    .unwrap_or_default();
                space_cache.insert(space_id.clone(), sname.clone());
                sname
            };

            for cidx in chunk_indices {
                let Ok(Some(pos)) = self.store.find_chunk_position(&doc_id, cidx).await else {
                    continue;
                };
                let Ok((items, _)) = self
                    .store
                    .list_document_chunks_page(&doc_id, "", pos, 1)
                    .await
                else {
                    continue;
                };
                let Some(ch) = items
                    .into_iter()
                    .find(|c| c.chunk_index == cidx && c.is_enabled)
                else {
                    continue;
                };
                let ref_id = make_evidence_ref(&doc.id, ch.chunk_index);
                out.insert(
                    ref_id.clone(),
                    json!({
                        "ref": ref_id,
                        "doc_id": doc.id,
                        "kb_id": doc.kb_id,
                        "space_id": space_id,
                        "space_name": space_name,
                        "kb_name": kb_name,
                        "file_name": doc.file_name,
                        "relative_path": doc.relative_path,
                        "chunk_id": ch.id,
                        "chunk_index": ch.chunk_index,
                        "heading_path": ch.heading_path,
                        "page_no": ch.page_no,
                        "char_start": ch.char_start,
                        "char_end": ch.char_end,
                        "score": 1.0,
                        "snippet": ch.content,
                        "asset_ids": ch.asset_ids,
                    }),
                );
            }
        }
        out
    }

    pub async fn read_document_sheets(
        &self,
        id: &RequestIdentity,
        doc_id: &str,
    ) -> KbResult<Vec<SpreadsheetSheet>> {
        let (doc, bytes) = self.read_document_file(id, doc_id).await?;
        let ext = doc.file_ext.clone();
        tokio::task::spawn_blocking(move || extract_spreadsheet_sheets(&ext, &bytes))
            .await
            .map_err(|e| KbError::Internal(format!("解析电子表格工作线程异常: {e}")))?
            .map_err(KbError::BadRequest)
    }

    pub async fn read_document_asset(
        &self,
        id: &RequestIdentity,
        doc_id: &str,
        asset_index: i32,
    ) -> KbResult<(KbDocumentAsset, Vec<u8>)> {
        let (doc, _) = self
            .store
            .get_document_meta(doc_id)
            .await
            .map_err(KbError::from_store)?;
        self.require_kb_role(id, &doc.kb_id, KbRole::Viewer).await?;
        let asset = self
            .store
            .get_document_asset_by_index(doc_id, asset_index)
            .await
            .map_err(KbError::from_store)?;
        let bytes = tokio::fs::read(&asset.storage_path)
            .await
            .map_err(|e| KbError::NotFound(format!("读取图片资产失败: {e}")))?;
        Ok((asset, bytes))
    }

    // ---------------- Chunks & Online Revisions ----------------
}

fn heading_slug(text: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in text.trim().chars() {
        let lower = ch.to_lowercase();
        for c in lower {
            if c.is_alphanumeric() || c == '_' {
                out.push(c);
                prev_dash = false;
            } else if (c.is_whitespace() || c == '-') && !prev_dash && !out.is_empty() {
                out.push('-');
                prev_dash = true;
            }
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// 在 Markdown 正文中查找 HTML `id`/`name` 锚点或 ATX 标题匹配的字符偏移量。
fn find_markdown_anchor_offset(markdown: &str, anchor: &str) -> Option<usize> {
    let target = anchor.trim();
    if target.is_empty() {
        return None;
    }
    let patterns = [
        format!("id=\"{target}\""),
        format!("id='{target}'"),
        format!("name=\"{target}\""),
        format!("name='{target}'"),
        format!("id=\"user-content-{target}\""),
    ];
    for pat in &patterns {
        if let Some(byte_pos) = markdown.find(pat.as_str()) {
            return Some(markdown[..byte_pos].chars().count());
        }
    }
    // 尝试匹配 ATX 标题（支持原始标题与 GitHub slug）
    let target_lower = target.to_lowercase();
    let target_slug = heading_slug(target);
    let mut char_cursor = 0usize;
    let mut in_fence = false;
    for line in markdown.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            char_cursor += line.chars().count();
            continue;
        }
        if !in_fence && trimmed.starts_with('#') {
            let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&hashes) {
                let rest = &trimmed[hashes..];
                if rest.starts_with(' ') || rest.starts_with('\t') {
                    let title = rest.trim().trim_end_matches('#').trim();
                    if title.to_lowercase() == target_lower
                        || (!target_slug.is_empty() && heading_slug(title) == target_slug)
                    {
                        return Some(char_cursor);
                    }
                }
            }
        }
        char_cursor += line.chars().count();
    }
    None
}

/// 在 Markdown 正文中按引用片段首段有效文本快速定位字符偏移。
fn find_markdown_quote_offset(markdown: &str, quote: &str) -> Option<usize> {
    let probe = quote
        .lines()
        .map(str::trim)
        .find(|l| l.chars().count() >= 6)
        .unwrap_or_else(|| quote.trim());
    if probe.is_empty() {
        return None;
    }
    let short: String = probe.chars().take(64).collect();
    if let Some(byte_pos) = markdown.find(&short) {
        return Some(markdown[..byte_pos].chars().count());
    }
    let shorter: String = probe.chars().take(24).collect();
    if shorter.chars().count() >= 6 {
        if let Some(byte_pos) = markdown.find(&shorter) {
            return Some(markdown[..byte_pos].chars().count());
        }
    }
    None
}

pub(super) fn mime_to_ext(mime: &str) -> &'static str {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/svg+xml" => "svg",
        _ => "png",
    }
}
