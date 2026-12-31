use chrono::Utc;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use crate::domain::RequestIdentity;
use crate::gateway::UsageAttribution;
use crate::knowledge::chunker::build_search_text;
use crate::knowledge::domain::*;

use super::{KbChunkPage, KbError, KbResult, KnowledgeService, UpdateChunkInput};

impl KnowledgeService {
    pub async fn list_document_chunks(
        &self,
        id: &RequestIdentity,
        doc_id: &str,
    ) -> KbResult<Vec<KbChunkRecord>> {
        let (doc, _) = self
            .store
            .get_document_meta(doc_id)
            .await
            .map_err(KbError::from_store)?;
        self.require_kb_role(id, &doc.kb_id, KbRole::Viewer).await?;
        self.store
            .list_document_chunks(doc_id)
            .await
            .map_err(KbError::from_store)
    }

    /// 分页查询文档分块（支持关键字过滤与 `around_chunk` 自动定位所在页）。
    pub async fn list_document_chunks_page(
        &self,
        id: &RequestIdentity,
        doc_id: &str,
        page: usize,
        page_size: usize,
        keyword: &str,
        around_chunk: Option<i32>,
    ) -> KbResult<KbChunkPage> {
        let (doc, _) = self
            .store
            .get_document_meta(doc_id)
            .await
            .map_err(KbError::from_store)?;
        self.require_kb_role(id, &doc.kb_id, KbRole::Viewer).await?;
        let ps = page_size.clamp(1, 200);
        let mut effective_page = page.max(1);
        if keyword.trim().is_empty() {
            if let Some(target_idx) = around_chunk {
                if let Ok(Some(pos)) = self.store.find_chunk_position(doc_id, target_idx).await {
                    effective_page = (pos.max(0) as usize) / ps + 1;
                }
            }
        }
        let offset = ((effective_page - 1) * ps) as i64;
        let (items, total_i64) = self
            .store
            .list_document_chunks_page(doc_id, keyword, offset, ps as i64)
            .await
            .map_err(KbError::from_store)?;
        let total = total_i64.max(0) as usize;
        let has_more = (effective_page * ps) < total;
        Ok(KbChunkPage {
            items,
            total,
            page: effective_page,
            page_size: ps,
            has_more,
        })
    }

    pub async fn update_chunk(
        &self,
        id: &RequestIdentity,
        chunk_id: &str,
        input: UpdateChunkInput,
    ) -> KbResult<KbChunkRecord> {
        let existing = self
            .store
            .get_chunk(chunk_id)
            .await
            .map_err(KbError::from_store)?;
        let (base, _) = self
            .require_kb_role(id, &existing.kb_id, KbRole::Admin)
            .await?;
        let new_content = input.content.trim().to_string();
        if new_content.is_empty() {
            return Err(KbError::BadRequest("分块内容不能为空".to_string()));
        }

        // 先保存历史修订记录（保留修改前快照）
        let rev = KbChunkRevision {
            id: Uuid::new_v4().to_string(),
            chunk_id: existing.id.clone(),
            version: existing.version,
            content: existing.content.clone(),
            edited_by: id.user_id.clone(),
            edited_by_name: id.username.clone(),
            change_note: if input.change_note.trim().is_empty() {
                format!("修改前版本 v{}", existing.version)
            } else {
                input.change_note.trim().to_string()
            },
            created_at: Utc::now(),
        };
        self.store
            .add_chunk_revision(rev)
            .await
            .map_err(KbError::from_store)?;

        let assets = self
            .store
            .list_document_assets(&existing.doc_id)
            .await
            .unwrap_or_default();
        let captions: HashMap<i32, String> = assets
            .into_iter()
            .filter(|a| !a.vlm_caption.is_empty())
            .map(|a| (a.asset_index, a.vlm_caption))
            .collect();
        let new_search_text = build_search_text(
            &existing.heading_path,
            &new_content,
            &existing.asset_ids,
            &captions,
        );
        let new_tokens = estimate_token_count(&new_content);

        // 对非 parent 分块单条重算 Embedding
        let mut new_emb: Option<Vec<f32>> = None;
        if existing.chunk_kind != "parent" && !base.embedding_model_id.is_empty() {
            let attr = UsageAttribution {
                user_id: id.user_id.clone(),
                username: id.username.clone(),
                session_id: format!("kb-chunk-edit:{chunk_id}"),
                project_id: base.id.clone(),
                thinking_level: String::new(),
            };
            let (vecs, dim, _) = self
                .gateway
                .embed_texts(
                    &base.embedding_model_id,
                    std::slice::from_ref(&new_search_text),
                    attr,
                )
                .await
                .map_err(|e| KbError::Internal(format!("重算分块向量失败: {e}")))?;
            if let Some(v) = vecs.into_iter().next() {
                new_emb = Some(v);
                if dim > 0 && base.embedding_dim != dim as i32 {
                    let _ = self
                        .store
                        .update_base_embedding_dim(&base.id, dim as i32)
                        .await;
                    let _ = self
                        .store
                        .ensure_kb_vector_index(&base.id, dim as i32)
                        .await;
                }
            }
        }

        let updated = self
            .store
            .update_chunk_content(
                chunk_id,
                &new_content,
                &new_search_text,
                new_tokens,
                new_emb,
                &id.username,
            )
            .await
            .map_err(KbError::from_store)?;
        let _ = self.bm25.upsert_single_chunk(&updated);
        Ok(updated)
    }

    pub async fn set_chunk_enabled(
        &self,
        id: &RequestIdentity,
        chunk_id: &str,
        is_enabled: bool,
    ) -> KbResult<KbChunkRecord> {
        let existing = self
            .store
            .get_chunk(chunk_id)
            .await
            .map_err(KbError::from_store)?;
        self.require_kb_role(id, &existing.kb_id, KbRole::Admin)
            .await?;
        let updated = self
            .store
            .set_chunk_enabled(chunk_id, is_enabled)
            .await
            .map_err(KbError::from_store)?;
        let _ = self.bm25.upsert_single_chunk(&updated);
        Ok(updated)
    }

    pub async fn list_chunk_revisions(
        &self,
        id: &RequestIdentity,
        chunk_id: &str,
    ) -> KbResult<Vec<KbChunkRevision>> {
        let existing = self
            .store
            .get_chunk(chunk_id)
            .await
            .map_err(KbError::from_store)?;
        self.require_kb_role(id, &existing.kb_id, KbRole::Viewer)
            .await?;
        self.store
            .list_chunk_revisions(chunk_id)
            .await
            .map_err(KbError::from_store)
    }

    pub async fn revert_chunk(
        &self,
        id: &RequestIdentity,
        chunk_id: &str,
        revision_id: &str,
    ) -> KbResult<KbChunkRecord> {
        let rev = self
            .store
            .get_chunk_revision(revision_id)
            .await
            .map_err(KbError::from_store)?;
        if rev.chunk_id != chunk_id {
            return Err(KbError::BadRequest("修订记录不属于该分块".to_string()));
        }
        self.update_chunk(
            id,
            chunk_id,
            UpdateChunkInput {
                content: rev.content,
                change_note: format!("回滚至历史版本 v{}", rev.version),
            },
        )
        .await
    }

    // ---------------- Hybrid Search + RRF + Rerank + Evidence Handles ----------------

    pub async fn search(
        &self,
        id: &RequestIdentity,
        req: KbSearchRequest,
    ) -> KbResult<KbSearchResponse> {
        let query = req.query.trim();
        if query.is_empty() {
            return Err(KbError::BadRequest("检索词不能为空".to_string()));
        }

        let settings = self
            .store
            .get_settings()
            .await
            .map_err(KbError::from_store)?;
        let visible_bases = self.list_bases(id, None).await?;
        if visible_bases.is_empty() {
            return Ok(KbSearchResponse {
                query: query.to_string(),
                mode_used: "keyword".to_string(),
                degraded_reason: "当前用户暂无任何可见知识库".to_string(),
                rerank_used: false,
                total_candidates: 0,
                hits: Vec::new(),
            });
        }

        // 1. 严格权限与请求范围取交集
        let space_filter: HashSet<&str> = req
            .space_ids
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        let kb_filter: HashSet<&str> = req
            .kb_ids
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        let doc_filter: Vec<String> = req
            .doc_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let matched_code_repos: Vec<String> = visible_bases
            .iter()
            .filter(|b| b.base.kb_kind.is_code_repo())
            .filter(|b| {
                let space_ok =
                    space_filter.is_empty() || space_filter.contains(b.base.space_id.as_str());
                let kb_ok = kb_filter.is_empty() || kb_filter.contains(b.base.id.as_str());
                if !space_filter.is_empty() && !kb_filter.is_empty() {
                    space_filter.contains(b.base.space_id.as_str())
                        || kb_filter.contains(b.base.id.as_str())
                } else {
                    space_ok && kb_ok
                }
            })
            .map(|b| format!("{} (`{}`)", b.base.name, b.base.id))
            .collect();

        let scoped_bases: Vec<KbBaseView> = visible_bases
            .into_iter()
            .filter(|b| !b.base.kb_kind.is_code_repo())
            .filter(|b| {
                let space_ok =
                    space_filter.is_empty() || space_filter.contains(b.base.space_id.as_str());
                let kb_ok = kb_filter.is_empty() || kb_filter.contains(b.base.id.as_str());
                // 若同时传入了 space_ids 和 kb_ids，则合并作为白名单范围（用户可能 @选了空间A + 另一个空间的库B）
                if !space_filter.is_empty() && !kb_filter.is_empty() {
                    space_filter.contains(b.base.space_id.as_str())
                        || kb_filter.contains(b.base.id.as_str())
                } else {
                    space_ok && kb_ok
                }
            })
            .collect();

        if scoped_bases.is_empty() {
            let reason = if !matched_code_repos.is_empty() {
                format!(
                    "指定范围内仅包含代码知识库（{}），请改用 `code_enter(kb_id=...)` 与 `code_search`/`code_symbol`/`code_ui`/`code_read` 检索源码",
                    matched_code_repos.join("、")
                )
            } else {
                "指定检索范围内没有授权可访问的文档知识库".to_string()
            };
            return Ok(KbSearchResponse {
                query: query.to_string(),
                mode_used: "keyword".to_string(),
                degraded_reason: reason,
                rerank_used: false,
                total_candidates: 0,
                hits: Vec::new(),
            });
        }

        // 读取单空间覆写配置（若检索范围仅落在单个空间内）
        let distinct_spaces: HashSet<&str> = scoped_bases
            .iter()
            .map(|b| b.base.space_id.as_str())
            .collect();
        let space_override = if distinct_spaces.len() == 1 {
            let sid = *distinct_spaces.iter().next().unwrap();
            self.store
                .get_space(sid)
                .await
                .ok()
                .map(|s| s.retrieval_config)
        } else {
            None
        };

        let def_cfg = &settings.default_config;
        let requested_mode = {
            let m = req.mode.trim().to_ascii_lowercase();
            if !m.is_empty() {
                m
            } else if let Some(ref ov) = space_override {
                if !ov.default_mode.trim().is_empty() {
                    ov.default_mode.trim().to_ascii_lowercase()
                } else {
                    "hybrid".to_string()
                }
            } else {
                "hybrid".to_string()
            }
        };
        let top_k = req
            .top_k
            .or_else(|| space_override.as_ref().and_then(|o| o.top_k))
            .unwrap_or(def_cfg.rerank_top_k)
            .clamp(1, 30);
        let rerank_threshold = req
            .rerank_threshold
            .or_else(|| space_override.as_ref().and_then(|o| o.rerank_threshold))
            .unwrap_or(def_cfg.rerank_threshold)
            .clamp(0.0, 1.0);
        let rerank_model_id = space_override
            .as_ref()
            .map(|o| o.rerank_model_id.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| settings.rerank_model_id.clone());

        let all_kb_ids: Vec<String> = scoped_bases.iter().map(|b| b.base.id.clone()).collect();
        let base_map: HashMap<String, &KbBaseView> = scoped_bases
            .iter()
            .map(|b| (b.base.id.clone(), b))
            .collect();

        // 2. 语义路（pgvector，按各 KB 绑定的 embedding_model_id 分组向量化）
        let mut degraded_reason = String::new();
        let mut semantic_ranks: HashMap<String, (usize, f64)> = HashMap::new();
        let mut chunk_cache: HashMap<String, KbChunkRecord> = HashMap::new();

        let want_semantic = requested_mode == "hybrid" || requested_mode == "semantic";
        let want_keyword = requested_mode == "hybrid" || requested_mode == "keyword";

        if want_semantic {
            let mut by_emb_model: HashMap<String, Vec<String>> = HashMap::new();
            for b in &scoped_bases {
                if !b.base.embedding_model_id.trim().is_empty() && b.base.embedding_dim > 0 {
                    by_emb_model
                        .entry(b.base.embedding_model_id.clone())
                        .or_default()
                        .push(b.base.id.clone());
                }
            }

            if by_emb_model.is_empty() {
                degraded_reason =
                    "目标知识库尚未绑定嵌入模型或未生成向量，已自动降级为关键词（BM25）检索"
                        .to_string();
            } else {
                let mut all_vec_hits: Vec<(KbChunkRecord, f64)> = Vec::new();
                for (emb_model, group_kbs) in by_emb_model {
                    let attr = UsageAttribution {
                        user_id: id.user_id.clone(),
                        username: id.username.clone(),
                        session_id: "kb-search".to_string(),
                        project_id: String::new(),
                        thinking_level: String::new(),
                    };
                    match self
                        .gateway
                        .embed_texts(&emb_model, &[query.to_string()], attr)
                        .await
                    {
                        Ok((vecs, _, _)) => {
                            if let Some(qvec) = vecs.into_iter().next() {
                                if let Ok(hits) = self
                                    .store
                                    .vector_search_chunks(
                                        &group_kbs,
                                        &doc_filter,
                                        &qvec,
                                        def_cfg.embedding_top_k,
                                    )
                                    .await
                                {
                                    for h in hits {
                                        all_vec_hits.push((h.chunk, h.score));
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            tracing::warn!(model = %emb_model, error = %e, "查询向量化失败，降级 BM25");
                            degraded_reason =
                                format!("语义向量化失败（{e}），已自动降级为 BM25 检索");
                        }
                    }
                }
                all_vec_hits
                    .sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                for (rank, (chunk, score)) in all_vec_hits.into_iter().enumerate() {
                    semantic_ranks.insert(chunk.id.clone(), (rank + 1, score));
                    chunk_cache.insert(chunk.id.clone(), chunk);
                }
            }
        }

        // 3. 关键词路（Tantivy 中文 BM25；若语义模式彻底降级也会兜底运行）
        let run_bm25 = want_keyword || (semantic_ranks.is_empty() && !degraded_reason.is_empty());
        let mut bm25_ranks: HashMap<String, (usize, f64)> = HashMap::new();
        if run_bm25 {
            match self
                .bm25
                .search(query, &all_kb_ids, &doc_filter, def_cfg.bm25_top_k)
            {
                Ok(hits) => {
                    let missing_ids: Vec<String> = hits
                        .iter()
                        .filter(|h| !chunk_cache.contains_key(&h.chunk_id))
                        .map(|h| h.chunk_id.clone())
                        .collect();
                    if !missing_ids.is_empty() {
                        if let Ok(loaded) = self.store.get_chunks_by_ids(&missing_ids).await {
                            for c in loaded {
                                if c.is_enabled {
                                    chunk_cache.insert(c.id.clone(), c);
                                }
                            }
                        }
                    }
                    for (rank, h) in hits.into_iter().enumerate() {
                        if chunk_cache.contains_key(&h.chunk_id) {
                            bm25_ranks.insert(h.chunk_id, (rank + 1, h.score));
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "Tantivy BM25 检索异常");
                }
            }
        }

        let mode_used = if !semantic_ranks.is_empty() && !bm25_ranks.is_empty() {
            "hybrid".to_string()
        } else if !semantic_ranks.is_empty() {
            "semantic".to_string()
        } else {
            "keyword".to_string()
        };

        // 4. RRF 融合排序
        let rrf_k = def_cfg.rrf_k.max(1) as f64;
        let mut candidate_ids: Vec<String> = chunk_cache.keys().cloned().collect();
        let mut rrf_scores: HashMap<String, f64> = HashMap::with_capacity(candidate_ids.len());
        for cid in &candidate_ids {
            let mut s = 0.0f64;
            if let Some(&(rank, _)) = semantic_ranks.get(cid) {
                s += 1.0 / (rrf_k + rank as f64);
            }
            if let Some(&(rank, _)) = bm25_ranks.get(cid) {
                s += 1.0 / (rrf_k + rank as f64);
            }
            rrf_scores.insert(cid.clone(), s);
        }
        candidate_ids.sort_by(|a, b| {
            let sa = rrf_scores.get(a).copied().unwrap_or(0.0);
            let sb = rrf_scores.get(b).copied().unwrap_or(0.0);
            sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
        });
        let total_candidates = candidate_ids.len();
        candidate_ids.truncate((top_k * 3).clamp(12, 40));

        // 5. 可选 ModelGateway Rerank 精排
        let use_rerank = req.use_rerank.unwrap_or(true) && !rerank_model_id.is_empty();
        let mut rerank_used = false;
        let mut rerank_scores: HashMap<String, f64> = HashMap::new();

        if use_rerank && candidate_ids.len() > 1 {
            let doc_texts: Vec<String> = candidate_ids
                .iter()
                .map(|cid| {
                    chunk_cache
                        .get(cid)
                        .map(|c| {
                            if c.search_text.is_empty() {
                                c.content.clone()
                            } else {
                                c.search_text.clone()
                            }
                        })
                        .unwrap_or_default()
                })
                .collect();
            let attr = UsageAttribution {
                user_id: id.user_id.clone(),
                username: id.username.clone(),
                session_id: "kb-rerank".to_string(),
                project_id: String::new(),
                thinking_level: String::new(),
            };
            match self
                .gateway
                .rerank_documents(&rerank_model_id, query, &doc_texts, top_k, attr)
                .await
            {
                Ok(ranked) if !ranked.is_empty() => {
                    rerank_used = true;
                    let mut next_order = Vec::new();
                    for (idx, score) in ranked {
                        if score < rerank_threshold && !next_order.is_empty() {
                            continue;
                        }
                        if let Some(cid) = candidate_ids.get(idx) {
                            rerank_scores.insert(cid.clone(), score);
                            next_order.push(cid.clone());
                        }
                    }
                    if !next_order.is_empty() {
                        candidate_ids = next_order;
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(model = %rerank_model_id, error = %e, "Rerank 精排失败，回退 RRF 排序");
                }
            }
        }

        candidate_ids.truncate(top_k);

        // 6. 拉取父块上下文与文档元信息，构造稳定 `#evidence:REF`
        let parent_ids: Vec<String> = candidate_ids
            .iter()
            .filter_map(|cid| chunk_cache.get(cid).and_then(|c| c.parent_id.clone()))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let parent_map: HashMap<String, KbChunkRecord> = if !parent_ids.is_empty() {
            self.store
                .get_chunks_by_ids(&parent_ids)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|c| (c.id.clone(), c))
                .collect()
        } else {
            HashMap::new()
        };

        let mut doc_map: HashMap<String, KbDocumentRecord> = HashMap::new();
        for cid in &candidate_ids {
            if let Some(c) = chunk_cache.get(cid) {
                if !doc_map.contains_key(&c.doc_id) {
                    if let Ok(d) = self.store.get_document(&c.doc_id).await {
                        doc_map.insert(d.id.clone(), d);
                    }
                }
            }
        }

        let mut hits: Vec<KbEvidenceItem> = Vec::with_capacity(candidate_ids.len());
        for cid in candidate_ids {
            let Some(chunk) = chunk_cache.get(&cid) else {
                continue;
            };
            let Some(doc) = doc_map.get(&chunk.doc_id) else {
                continue;
            };
            let (space_name, kb_name) = base_map
                .get(&chunk.kb_id)
                .map(|b| (b.space_name.clone(), b.base.name.clone()))
                .unwrap_or_default();
            let parent_content = chunk
                .parent_id
                .as_ref()
                .and_then(|pid| parent_map.get(pid))
                .map(|p| p.content.clone())
                .unwrap_or_default();

            let rr_score = rerank_scores.get(&cid).copied();
            let sem_score = semantic_ranks.get(&cid).map(|(_, s)| *s);
            let kw_score = bm25_ranks.get(&cid).map(|(_, s)| *s);
            let final_score = rr_score
                .or_else(|| rrf_scores.get(&cid).copied())
                .unwrap_or(0.0);

            hits.push(KbEvidenceItem {
                ref_id: make_evidence_ref(&doc.id, chunk.chunk_index),
                doc_id: doc.id.clone(),
                kb_id: chunk.kb_id.clone(),
                space_id: chunk.space_id.clone(),
                space_name,
                kb_name,
                file_name: doc.file_name.clone(),
                relative_path: doc.relative_path.clone(),
                chunk_id: chunk.id.clone(),
                chunk_index: chunk.chunk_index,
                heading_path: chunk.heading_path.clone(),
                page_no: chunk.page_no,
                char_start: chunk.char_start,
                char_end: chunk.char_end,
                score: final_score,
                semantic_score: sem_score,
                bm25_score: kw_score,
                rerank_score: rr_score,
                snippet: chunk.content.clone(),
                parent_content,
                asset_ids: chunk.asset_ids.clone(),
            });
        }

        Ok(KbSearchResponse {
            query: query.to_string(),
            mode_used,
            degraded_reason,
            rerank_used,
            total_candidates,
            hits,
        })
    }
}
