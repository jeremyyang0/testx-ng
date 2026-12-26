use chrono::Utc;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::domain::RequestIdentity;
use crate::gateway::vision::compress_image_bytes;
use crate::gateway::UsageAttribution;
use crate::knowledge::chunker::chunk_markdown;
use crate::knowledge::domain::*;
use crate::knowledge::parser::parse_document_bytes;

use super::documents::mime_to_ext;
use super::{KbError, KbResult, KnowledgeService};

impl KnowledgeService {
    /// 重建整个知识库索引（支持同时切换 Embedding 模型或切分参数后重跑全部文档）。
    pub async fn rebuild_base(
        self: &Arc<Self>,
        id: &RequestIdentity,
        kb_id: &str,
        new_embedding_model_id: Option<String>,
    ) -> KbResult<usize> {
        let (mut base, _) = self.require_kb_role(id, kb_id, KbRole::Admin).await?;
        if let Some(new_emb) = new_embedding_model_id {
            base.embedding_model_id = new_emb.trim().to_string();
            base.embedding_dim = 0;
            self.store
                .update_base(base)
                .await
                .map_err(KbError::from_store)?;
        }
        let docs = self
            .store
            .list_documents(kb_id)
            .await
            .map_err(KbError::from_store)?;
        let mut scheduled = 0usize;
        for doc in docs {
            if doc.storage_path.is_empty() || !Path::new(&doc.storage_path).exists() {
                continue;
            }
            self.cancel_job(&doc.id);
            let _ = self
                .store
                .update_document_status(&doc.id, "pending", "排队等待重建索引", "")
                .await;
            self.spawn_parse_job(doc.id, id.clone());
            scheduled += 1;
        }
        Ok(scheduled)
    }

    // ---------------- Documents & Worker Pipeline ----------------

    /// 同步执行单个文档的解析入库（供单元测试/确定性集成测试或 Worker 调用）。
    pub async fn process_document_now(
        self: &Arc<Self>,
        doc_id: &str,
        id: &RequestIdentity,
        cancel: CancellationToken,
    ) -> Result<(), String> {
        let doc = self
            .store
            .get_document(doc_id)
            .await
            .map_err(|e| format!("读取文档记录失败: {e}"))?;
        let base = self
            .store
            .get_base(&doc.kb_id)
            .await
            .map_err(|e| format!("读取知识库记录失败: {e}"))?;

        if cancel.is_cancelled() {
            self.mark_cancelled(doc_id).await;
            return Ok(());
        }

        let _ = self
            .store
            .update_document_status(doc_id, "processing", "正在解析文档内容", "")
            .await;

        let raw_bytes = tokio::fs::read(&doc.storage_path)
            .await
            .map_err(|e| format!("读取磁盘原文件失败: {e}"))?;
        let ocr_cfg = self.load_ocr_config().await;
        let parsed = parse_document_bytes(
            &doc.file_name,
            &doc.file_ext,
            &doc.mime_type,
            raw_bytes,
            &ocr_cfg,
        )
        .await?;

        if cancel.is_cancelled() {
            self.mark_cancelled(doc_id).await;
            return Ok(());
        }

        // 保存提取出的内嵌/独立图片资产到磁盘
        let assets_dir = self.file_dir.join(&doc.kb_id).join(doc_id).join("assets");
        if !parsed.assets.is_empty() {
            let _ = tokio::fs::create_dir_all(&assets_dir).await;
        }
        let mut asset_records: Vec<KbDocumentAsset> = Vec::with_capacity(parsed.assets.len());
        let mut asset_captions: HashMap<i32, String> = HashMap::new();
        let now = Utc::now();

        let attr = UsageAttribution {
            user_id: id.user_id.clone(),
            username: id.username.clone(),
            session_id: format!("kb-ingest:{doc_id}"),
            project_id: base.id.clone(),
            thinking_level: String::new(),
        };

        let should_run_vlm = !base.vlm_model_id.is_empty()
            && (base.config.vlm_enabled || parsed.is_standalone_image);

        for a in &parsed.assets {
            if cancel.is_cancelled() {
                self.mark_cancelled(doc_id).await;
                return Ok(());
            }
            let ext = mime_to_ext(&a.mime_type);
            let asset_path = assets_dir.join(format!("asset_{}.{ext}", a.asset_index));
            tokio::fs::write(&asset_path, &a.bytes)
                .await
                .map_err(|e| format!("保存文档图片资产失败: {e}"))?;

            let mut vlm_caption = String::new();
            if should_run_vlm {
                let _ = self
                    .store
                    .update_document_status(
                        doc_id,
                        "finalizing",
                        &format!("VLM 理解图片 #{}/{}", a.asset_index, parsed.assets.len()),
                        "",
                    )
                    .await;
                if let Ok(comp) = compress_image_bytes(&a.bytes, &a.mime_type) {
                    match self
                        .gateway
                        .complete_text(
                            &base.vlm_model_id,
                            "你是技术文档视觉解析专家。请用简明准确的中文描述图片中的核心信息、图表数据、架构流程或界面文字，便于知识检索，控制在 300 字以内。",
                            &format!("请解析文档「{}」中的第 {} 张图片：", doc.file_name, a.asset_index),
                            &[(comp.mime_type, comp.data_b64)],
                            512,
                            attr.clone(),
                        )
                        .await
                    {
                        Ok(cap) if !cap.trim().is_empty() => {
                            vlm_caption = cap.trim().to_string();
                            asset_captions.insert(a.asset_index, vlm_caption.clone());
                        }
                        Ok(_) => {}
                        Err(e) => {
                            tracing::warn!(doc_id, asset = a.asset_index, error = %e, "VLM 图片理解失败（降级跳过）");
                        }
                    }
                }
            }

            asset_records.push(KbDocumentAsset {
                id: Uuid::new_v4().to_string(),
                doc_id: doc_id.to_string(),
                kb_id: doc.kb_id.clone(),
                asset_index: a.asset_index,
                origin_part: a.origin_part.clone(),
                mime_type: a.mime_type.clone(),
                storage_path: asset_path.to_string_lossy().to_string(),
                width: a.width,
                height: a.height,
                vlm_caption,
                page_no: a.page_no,
                created_at: now,
            });
        }

        // 若是独立图片且生成了 VLM 描述，将描述拼入文档 Markdown 便于阅读和切分
        let mut final_markdown = parsed.markdown;
        if parsed.is_standalone_image {
            if let Some(cap) = asset_captions.get(&1) {
                final_markdown.push_str("\n## 图片内容描述\n\n");
                final_markdown.push_str(cap);
                final_markdown.push('\n');
            }
        }

        if cancel.is_cancelled() {
            self.mark_cancelled(doc_id).await;
            return Ok(());
        }

        let _ = self
            .store
            .update_document_status(doc_id, "finalizing", "正在执行结构化切分", "")
            .await;

        let mut chunks = chunk_markdown(
            doc_id,
            &base.id,
            &base.space_id,
            &final_markdown,
            &base.config,
            &asset_captions,
            &id.username,
        );
        if chunks.is_empty() {
            return Err("文档切分后未生成任何有效分块".to_string());
        }

        // 可选文档摘要
        let mut summary = String::new();
        if base.config.summary_enabled && !base.summary_model_id.is_empty() {
            let _ = self
                .store
                .update_document_status(doc_id, "finalizing", "正在生成文档摘要", "")
                .await;
            let sample: String = final_markdown.chars().take(6000).collect();
            if let Ok(sum_text) = self
                .gateway
                .complete_text(
                    &base.summary_model_id,
                    "请用简练的中文为该技术文档生成一段 120 字以内的摘要，突出主题、适用范围和关键结论。",
                    &format!("文档名：{}\n\n正文节选：\n{sample}", doc.file_name),
                    &[],
                    300,
                    attr.clone(),
                )
                .await
            {
                summary = sum_text.trim().to_string();
            }
        }

        if cancel.is_cancelled() {
            self.mark_cancelled(doc_id).await;
            return Ok(());
        }

        // 批量向量化（仅对可检索的 child / flat 分块生成向量；若知识库未绑定 Embedding 模型则走纯 BM25）
        let mut detected_dim: i32 = 0;
        if !base.embedding_model_id.is_empty() {
            let searchable_indices: Vec<usize> = chunks
                .iter()
                .enumerate()
                .filter(|(_, c)| c.chunk_kind != "parent")
                .map(|(i, _)| i)
                .collect();
            let texts: Vec<String> = searchable_indices
                .iter()
                .map(|&i| chunks[i].search_text.clone())
                .collect();
            if !texts.is_empty() {
                let _ = self
                    .store
                    .update_document_status(
                        doc_id,
                        "finalizing",
                        &format!("正在生成 {} 个分块的语义向量", texts.len()),
                        "",
                    )
                    .await;
                let (vectors, dim, _) = self
                    .gateway
                    .embed_texts(&base.embedding_model_id, &texts, attr)
                    .await?;
                detected_dim = dim as i32;
                for (slot, vec) in searchable_indices.into_iter().zip(vectors) {
                    chunks[slot].embedding_dim = vec.len() as i32;
                    chunks[slot].embedding = Some(vec);
                }
            }
        }

        if cancel.is_cancelled() {
            self.mark_cancelled(doc_id).await;
            return Ok(());
        }

        // 原子写入资产、分块、pgvector HNSW 索引与 Tantivy BM25
        self.store
            .replace_document_assets(doc_id, &asset_records)
            .await
            .map_err(|e| format!("保存图片资产记录失败: {e}"))?;
        self.store
            .replace_document_chunks(doc_id, &chunks)
            .await
            .map_err(|e| format!("保存分块与向量失败: {e}"))?;

        if detected_dim > 0 {
            if base.embedding_dim != detected_dim {
                let _ = self
                    .store
                    .update_base_embedding_dim(&base.id, detected_dim)
                    .await;
            }
            let _ = self
                .store
                .ensure_kb_vector_index(&base.id, detected_dim)
                .await;
        }

        self.bm25.replace_doc_chunks(doc_id, &chunks)?;

        let chunk_count = chunks.len() as i32;
        let image_count = asset_records.len() as i32;
        self.store
            .update_document_completed(doc_id, &final_markdown, &summary, chunk_count, image_count)
            .await
            .map_err(|e| format!("更新文档完成状态失败: {e}"))?;

        Ok(())
    }

    pub(super) fn spawn_parse_job(self: &Arc<Self>, doc_id: String, id: RequestIdentity) {
        self.cancel_job(&doc_id);
        let token = CancellationToken::new();
        self.active_jobs.insert(doc_id.clone(), token.clone());

        let svc = Arc::clone(self);
        tokio::spawn(async move {
            let _permit = match svc.worker_sem.clone().acquire_owned().await {
                Ok(p) => p,
                Err(_) => return,
            };
            if token.is_cancelled() {
                svc.mark_cancelled(&doc_id).await;
                svc.active_jobs.remove(&doc_id);
                return;
            }
            if let Err(err) = svc.process_document_now(&doc_id, &id, token.clone()).await {
                if token.is_cancelled() {
                    svc.mark_cancelled(&doc_id).await;
                } else {
                    tracing::warn!(doc_id = %doc_id, error = %err, "知识库文档解析失败");
                    let _ = svc
                        .store
                        .update_document_status(&doc_id, "failed", "解析失败", &err)
                        .await;
                }
            }
            svc.active_jobs.remove(&doc_id);
        });
    }

    pub(super) async fn mark_cancelled(&self, doc_id: &str) {
        let _ = self.store.delete_document_chunks(doc_id).await;
        let _ = self.bm25.delete_doc(doc_id);
        let _ = self
            .store
            .update_document_status(doc_id, "cancelled", "已停止解析", "")
            .await;
    }

    pub(super) fn cancel_job(&self, doc_id: &str) {
        if let Some((_, tok)) = self.active_jobs.remove(doc_id) {
            tok.cancel();
        }
    }

    pub(super) fn remove_document_files(&self, doc: &KbDocumentRecord) {
        let doc_dir = self.file_dir.join(&doc.kb_id).join(&doc.id);
        let _ = std::fs::remove_dir_all(&doc_dir);
    }
}
