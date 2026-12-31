use std::sync::Arc;

use async_trait::async_trait;
use rpi_agent::types::{AgentToolResult, TextContentOrImage, ToolResultPartial};
use rpi_agent::{AgentError, AgentTool};
use rpi_ai::types::{ImageContent, ImageContentType, TextContent, TextContentType, Tool};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::gateway::vision::compress_image_bytes;
use crate::knowledge::domain::{make_evidence_ref, KbChunkRecord, KbSearchRequest};
use crate::workspace::budget::{
    attach_provider_retention, clip_chars, clip_text_for_llm, finalize_json_for_llm,
    DISCOVERY_TOOL_MAX_CHARS,
};

use super::{text_result, ToolRuntimeContext};

// ============================================================================
// 知识库渐进式原生工具集（零嵌套 Agent，主模型直连）
// ============================================================================

// 9. knowledge_catalog
pub struct KnowledgeCatalogTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl KnowledgeCatalogTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "knowledge_catalog".into(),
                description: "查看当前用户有权限访问的知识空间、知识库目录；传入 `kb_id` 或 `space_id` 时可进一步列出该范围内的文档目录树与摘要。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "space_id": { "type": "string", "description": "可选：只查看指定知识空间下的知识库与文档" },
                        "kb_id": { "type": "string", "description": "可选：列出指定知识库内的文档目录树（doc_id、relative_path、摘要、分块数、图片数）" },
                        "keyword": { "type": "string", "description": "可选：配合 kb_id 按文件名或路径关键词过滤文档" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 50, "description": "可选：配合 kb_id 时最多返回的文档数量" }
                    }
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for KnowledgeCatalogTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "浏览知识库目录"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let kb_id = params["kb_id"].as_str().unwrap_or("").trim();
        let space_id = params["space_id"].as_str().unwrap_or("").trim();

        if !kb_id.is_empty() {
            let keyword = params["keyword"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let limit = params["limit"].as_u64().unwrap_or(50).clamp(1, 100) as usize;
            let base = self
                .ctx
                .knowledge
                .get_base_view(&self.ctx.identity, kb_id)
                .await
                .map_err(|e| AgentError::Tool(e.to_string()))?;
            if base.base.kb_kind.is_code_repo() {
                let mut payload = json!({
                    "kb": {
                        "id": base.base.id,
                        "name": base.base.name,
                        "kb_kind": "code_repo",
                        "space_id": base.base.space_id,
                        "space_name": base.space_name,
                        "description": clip_chars(&base.base.description, 160),
                    },
                    "code_repo": base.code_repo,
                    "hint": "这是一个代码知识库：请直接调用 `code_enter(kb_id=...)` 获取静态索引概览与 AI 导览手册，并结合 `load_skill(slug=\"code-kb-strategy\")` 按需查码。",
                });
                let (text, _, _) = finalize_json_for_llm(
                    None,
                    "knowledge_catalog",
                    &payload,
                    DISCOVERY_TOOL_MAX_CHARS,
                )
                .await;
                attach_provider_retention(&mut payload, "discovery", "knowledge_catalog", kb_id, 1);
                return Ok(text_result(text, payload));
            }
            let docs = self
                .ctx
                .knowledge
                .list_documents(&self.ctx.identity, kb_id)
                .await
                .map_err(|e| AgentError::Tool(e.to_string()))?;
            let filtered_docs: Vec<_> = docs
                .into_iter()
                .filter(|d| {
                    if keyword.is_empty() {
                        return true;
                    }
                    format!("{} {}", d.file_name, d.relative_path)
                        .to_ascii_lowercase()
                        .contains(&keyword)
                })
                .collect();
            let total_docs = filtered_docs.len();
            let truncated_docs = total_docs > limit;
            let doc_items: Vec<Value> = filtered_docs
                .into_iter()
                .take(limit)
                .map(|d| {
                    json!({
                        "doc_id": d.id,
                        "file_name": d.file_name,
                        "relative_path": d.relative_path,
                        "file_ext": d.file_ext,
                        "parse_status": d.parse_status,
                        "chunk_count": d.chunk_count,
                        "image_count": d.image_count,
                        "summary": clip_chars(&d.summary, 160),
                    })
                })
                .collect();
            let mut payload = json!({
                "kb": {
                    "id": base.base.id,
                    "name": base.base.name,
                    "space_id": base.base.space_id,
                    "space_name": base.space_name,
                    "description": clip_chars(&base.base.description, 160),
                },
                "total": total_docs,
                "returned": doc_items.len(),
                "truncated": truncated_docs,
                "documents": doc_items,
            });
            let (text, _, _) = finalize_json_for_llm(
                None,
                "knowledge_catalog",
                &payload,
                DISCOVERY_TOOL_MAX_CHARS,
            )
            .await;
            attach_provider_retention(&mut payload, "discovery", "knowledge_catalog", kb_id, 1);
            return Ok(text_result(text, payload));
        }

        let tree = self
            .ctx
            .knowledge
            .get_tree(&self.ctx.identity)
            .await
            .map_err(|e| AgentError::Tool(e.to_string()))?;
        let filtered: Vec<_> = if space_id.is_empty() {
            tree
        } else {
            tree.into_iter().filter(|s| s.id == space_id).collect()
        };
        let mut payload = json!({ "spaces": filtered });
        let (text, _, _) = finalize_json_for_llm(
            None,
            "knowledge_catalog",
            &payload,
            DISCOVERY_TOOL_MAX_CHARS,
        )
        .await;
        attach_provider_retention(&mut payload, "discovery", "knowledge_catalog", "tree", 1);
        Ok(text_result(text, payload))
    }
}

// 10. knowledge_search
pub struct KnowledgeSearchTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl KnowledgeSearchTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "knowledge_search".into(),
                description: "在当前用户授权的知识库范围内执行渐进式检索（pgvector 语义 + Tantivy 中文 BM25 + RRF + Rerank），返回命中片段、父块上下文、doc_id 及 `#evidence:REF` 证据句柄。默认 `hybrid` 覆盖多数问题；精确术语/错误码/编号/配置键改用 `keyword`；概念性/改写问题用 `semantic`（hybrid 与 semantic 建议把 query 写成完整问句）。回答引用知识库事实时必须在句末保留返回的 `[文件名](#evidence:REF)` 链接。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "检索问句或关键词：hybrid/semantic 模式请写成完整自然语言问句，keyword 模式填入精确错误码、术语、编号或标识符" },
                        "mode": { "type": "string", "enum": ["hybrid", "semantic", "keyword"], "description": "检索模式：默认 hybrid；精确术语/报错/编号用 keyword；概念性/语义改写问题用 semantic" },
                        "space_ids": { "type": "array", "items": { "type": "string" }, "description": "可选：限定检索的知识空间 ID 列表" },
                        "kb_ids": { "type": "array", "items": { "type": "string" }, "description": "可选：限定检索的知识库 ID 列表（优先传与问题匹配的知识库 ID）" },
                        "doc_ids": { "type": "array", "items": { "type": "string" }, "description": "可选：限定检索的文档 ID 列表" },
                        "top_k": { "type": "integer", "description": "返回条数（1..=20，默认 8）" }
                    },
                    "required": ["query"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

pub(super) fn parse_str_array(val: &Value) -> Vec<String> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

#[async_trait]
impl AgentTool for KnowledgeSearchTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "检索知识库"
    }
    async fn execute(
        &self,
        tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let query = params["query"].as_str().unwrap_or("").trim().to_string();
        if query.is_empty() {
            return Err(AgentError::Tool("缺少检索词 query".into()));
        }
        let req = KbSearchRequest {
            query,
            mode: params["mode"].as_str().unwrap_or("hybrid").to_string(),
            space_ids: parse_str_array(&params["space_ids"]),
            kb_ids: parse_str_array(&params["kb_ids"]),
            doc_ids: parse_str_array(&params["doc_ids"]),
            top_k: params["top_k"].as_u64().map(|n| (n as usize).clamp(1, 20)),
            rerank_threshold: None,
            use_rerank: Some(true),
        };
        let res = self
            .ctx
            .knowledge
            .search(&self.ctx.identity, req)
            .await
            .map_err(|e| AgentError::Tool(e.to_string()))?;

        // 实时通过 SSE 推送证据池，确保流式输出阶段前端即可渲染可点击证据标签
        if !res.hits.is_empty() {
            (self.ctx.emit_event)(
                "knowledge_evidences",
                json!({
                    "tool_call_id": tool_call_id,
                    "evidences": res.hits,
                }),
            );
        }

        let mut text = format!(
            "知识库检索完成（模式: {}，候选: {}，命中: {}）{}\n",
            res.mode_used,
            res.total_candidates,
            res.hits.len(),
            if res.degraded_reason.is_empty() {
                String::new()
            } else {
                format!("；提示：{}", res.degraded_reason)
            }
        );
        if res.hits.is_empty() {
            text.push_str(
                "未检索到匹配片段。建议：1) 改写更完整的问句，或对精确术语/错误码/编号切换 `mode=\"keyword\"` 重试；2) 调用 `knowledge_catalog` 确认知识库内有哪些文档与范围；注意不要把未命中直接当作该事实不存在的证明。",
            );
        } else {
            text.push_str("\n引用与核对规范：回答引用以下事实时，请在句末使用原样 `[文件名](#evidence:REF)` 链接（严禁编造或修改 REF）；若片段被截断或需核对完整表格/数字/代码，请用下方 `doc_id` 调用 `knowledge_read_document(doc_id=..., around_chunk=...)` 精读前后文。\n\n");
            for (idx, h) in res.hits.iter().enumerate() {
                text.push_str(&format!(
                    "### 证据 {} | [{}](#evidence:{}) (score={:.4})\n- 位置: {} / {} / {} | doc_id: `{}` | 分块 #{}{}{}\n",
                    idx + 1,
                    h.file_name,
                    h.ref_id,
                    h.score,
                    h.space_name,
                    h.kb_name,
                    h.relative_path,
                    h.doc_id,
                    h.chunk_index,
                    h.page_no.map(|p| format!(" | 第 {p} 页")).unwrap_or_default(),
                    if h.heading_path.is_empty() {
                        String::new()
                    } else {
                        format!(" | 章节: {}", h.heading_path)
                    }
                ));
                if !h.asset_ids.is_empty() {
                    text.push_str(&format!(
                        "- 内嵌插图: asset_index={:?}（可调用 `knowledge_read_image(doc_id=\"{}\", asset_index=...)` 查看原图）\n",
                        h.asset_ids, h.doc_id
                    ));
                }
                text.push_str(&format!("**命中片段**:\n{}\n", h.snippet));
                if !h.parent_content.is_empty() && h.parent_content != h.snippet {
                    let parent_short: String = h.parent_content.chars().take(1200).collect();
                    text.push_str(&format!("**父块完整上下文**:\n{parent_short}\n"));
                }
                text.push('\n');
            }
        }

        let (final_text, _, _) = clip_text_for_llm(&text, 24_000);
        let details = json!({
            "query": res.query,
            "mode_used": res.mode_used,
            "degraded_reason": res.degraded_reason,
            "rerank_used": res.rerank_used,
            "total_candidates": res.total_candidates,
            "evidences": res.hits,
        });
        Ok(text_result(final_text, details))
    }
}

// 11. knowledge_read_document
pub struct KnowledgeReadDocumentTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl KnowledgeReadDocumentTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "knowledge_read_document".into(),
                description: "按 `doc_id` 精读知识库文档原文分块与图片清单。支持两种模式：1) 传 `around_chunk`（配合 `context`，默认前后各 2 块）精读 `knowledge_search` 命中分块的上下文（自动将子块定位到所属父块不漏读）；2) 传 `start_chunk` + `limit` 从头或指定位置顺序分页阅读。适用于核对完整表格、数字、代码配置或连续段落。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "doc_id": { "type": "string", "description": "文档 ID（见 knowledge_search 或 knowledge_catalog 返回）" },
                        "around_chunk": { "type": "integer", "description": "可选：以指定命中分块序号为中心读取前后文（优先于 start_chunk）" },
                        "context": { "type": "integer", "description": "可选：配合 around_chunk 时前后各扩展的块数（0..=8，默认 2）" },
                        "start_chunk": { "type": "integer", "description": "可选：顺序分页读取的起始分块序号（默认 1）" },
                        "limit": { "type": "integer", "description": "可选：顺序分页返回分块数量（1..=30，默认 12）" }
                    },
                    "required": ["doc_id"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for KnowledgeReadDocumentTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "精读知识文档"
    }
    async fn execute(
        &self,
        tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let doc_id = params["doc_id"].as_str().unwrap_or("").trim();
        if doc_id.is_empty() {
            return Err(AgentError::Tool("缺少 doc_id".into()));
        }
        let around_chunk = params["around_chunk"]
            .as_i64()
            .filter(|&v| v > 0)
            .map(|v| v as i32);
        let context = params["context"].as_u64().unwrap_or(2).clamp(0, 8) as usize;
        let start_chunk = params["start_chunk"].as_i64().unwrap_or(1).max(1) as i32;
        let limit = params["limit"].as_u64().unwrap_or(12).clamp(1, 30) as usize;

        let (doc, assets, base, _) = self
            .ctx
            .knowledge
            .get_document_detail(&self.ctx.identity, doc_id)
            .await
            .map_err(|e| AgentError::Tool(e.to_string()))?;
        let all_chunks = self
            .ctx
            .knowledge
            .list_document_chunks(&self.ctx.identity, doc_id)
            .await
            .map_err(|e| AgentError::Tool(e.to_string()))?;

        let readable =
            select_readable_chunks(&all_chunks, around_chunk, context, start_chunk, limit);

        let mut evidences = Vec::new();
        let mut text = format!(
            "文档「{}」（path: `{}`, 总分块: {}, 内嵌图片: {}）\n",
            doc.file_name,
            doc.relative_path,
            all_chunks.len(),
            assets.len()
        );
        if !doc.summary.is_empty() {
            text.push_str(&format!("摘要：{}\n", doc.summary));
        }
        if !assets.is_empty() {
            text.push_str("\n可用图片资产：\n");
            for a in &assets {
                text.push_str(&format!(
                    "- asset_index={} ({}, {}x{}){}\n",
                    a.asset_index,
                    a.mime_type,
                    a.width,
                    a.height,
                    if a.vlm_caption.is_empty() {
                        String::new()
                    } else {
                        format!("：{}", a.vlm_caption)
                    }
                ));
            }
        }
        text.push('\n');
        for c in &readable {
            let ref_id = make_evidence_ref(&doc.id, c.chunk_index);
            text.push_str(&format!(
                "--- 分块 #{} 开始 | 引用 `[{}](#evidence:{})` {}---\n{}\n--- 分块 #{} 结束（仅上述内容属于该引用）---\n\n",
                c.chunk_index,
                doc.file_name,
                ref_id,
                if c.heading_path.is_empty() {
                    String::new()
                } else {
                    format!("| {} ", c.heading_path)
                },
                c.content,
                c.chunk_index
            ));
            evidences.push(json!({
                "ref": ref_id,
                "doc_id": doc.id,
                "kb_id": doc.kb_id,
                "space_id": base.space_id,
                "space_name": "",
                "kb_name": base.name,
                "file_name": doc.file_name,
                "relative_path": doc.relative_path,
                "chunk_id": c.id,
                "chunk_index": c.chunk_index,
                "heading_path": c.heading_path,
                "page_no": c.page_no,
                "char_start": c.char_start,
                "char_end": c.char_end,
                "score": 1.0,
                "snippet": c.content,
                "asset_ids": c.asset_ids,
            }));
        }

        if !evidences.is_empty() {
            (self.ctx.emit_event)(
                "knowledge_evidences",
                json!({
                    "tool_call_id": tool_call_id,
                    "evidences": evidences,
                }),
            );
        }

        let (final_text, _, _) = clip_text_for_llm(&text, 24_000);
        let details = json!({
            "doc_id": doc.id,
            "file_name": doc.file_name,
            "total_chunks": all_chunks.len(),
            "returned": readable.len(),
            "evidences": evidences,
        });
        Ok(text_result(final_text, details))
    }
}

// 12. knowledge_read_image
pub struct KnowledgeReadImageTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl KnowledgeReadImageTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "knowledge_read_image".into(),
                description: "读取知识库文档中提取的内嵌插图或独立图片原图（经安全压缩后直接作为多模态视觉图像返回给主模型观察分析）。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "doc_id": { "type": "string", "description": "文档 ID" },
                        "asset_index": { "type": "integer", "description": "图片资产序号（从 1 开始，见 knowledge_search 或 knowledge_read_document 返回的 asset_ids）" }
                    },
                    "required": ["doc_id", "asset_index"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for KnowledgeReadImageTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "查看文档插图"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let doc_id = params["doc_id"].as_str().unwrap_or("").trim();
        let asset_index = params["asset_index"].as_i64().unwrap_or(1) as i32;
        if doc_id.is_empty() {
            return Err(AgentError::Tool("缺少 doc_id".into()));
        }
        let (asset, raw_bytes) = self
            .ctx
            .knowledge
            .read_document_asset(&self.ctx.identity, doc_id, asset_index)
            .await
            .map_err(|e| AgentError::Tool(e.to_string()))?;
        let comp = compress_image_bytes(&raw_bytes, &asset.mime_type)
            .map_err(|e| AgentError::Tool(format!("压缩文档图片失败: {e}")))?;

        let caption_note = if asset.vlm_caption.is_empty() {
            String::new()
        } else {
            format!("\n已有 VLM 预解析描述：{}", asset.vlm_caption)
        };
        let meta_text = format!(
            "已加载文档图片资产 #{}（origin: `{}`, 尺寸: {}x{}, 压缩后 {}B）{}",
            asset.asset_index,
            asset.origin_part,
            asset.width,
            asset.height,
            comp.byte_len,
            caption_note
        );

        Ok(AgentToolResult {
            content: vec![
                TextContentOrImage::Text(TextContent {
                    kind: TextContentType,
                    text: meta_text,
                    text_signature: None,
                }),
                TextContentOrImage::Image(ImageContent {
                    kind: ImageContentType,
                    data: comp.data_b64.into(),
                    mime_type: comp.mime_type,
                }),
            ],
            details: json!({
                "doc_id": doc_id,
                "asset_index": asset.asset_index,
                "origin_part": asset.origin_part,
                "width": asset.width,
                "height": asset.height,
                "vlm_caption": asset.vlm_caption,
            }),
            usage: None,
            added_tool_names: vec![],
            terminate: false,
        })
    }
}

/// 在文档全部分块中选出适合精读的连续内容块：
/// - 若存在 parent 分块，优先以 parent 序列阅读避免父子重复；
/// - 当 `around_chunk` 或 `start_chunk` 指向某个 child 分块时，自动解析回所属 parent 位置，避免跳过包含该命中片段的父块。
pub(super) fn select_readable_chunks(
    all_chunks: &[KbChunkRecord],
    around_chunk: Option<i32>,
    context: usize,
    start_chunk: i32,
    limit: usize,
) -> Vec<&KbChunkRecord> {
    let has_parents = all_chunks
        .iter()
        .any(|c| c.is_enabled && c.chunk_kind == "parent");
    let pool: Vec<&KbChunkRecord> = all_chunks
        .iter()
        .filter(|c| c.is_enabled && (!has_parents || c.chunk_kind == "parent"))
        .collect();
    if pool.is_empty() {
        return Vec::new();
    }

    let resolve_index = |target: i32| -> i32 {
        if has_parents {
            if let Some(hit) = all_chunks.iter().find(|c| c.chunk_index == target) {
                if let Some(pid) = hit.parent_id.as_deref() {
                    if let Some(parent) = pool.iter().find(|p| p.id == pid) {
                        return parent.chunk_index;
                    }
                }
            }
        }
        target
    };

    if let Some(target) = around_chunk {
        let resolved = resolve_index(target);
        let pos = pool
            .iter()
            .position(|c| c.chunk_index >= resolved)
            .unwrap_or(pool.len() - 1);
        let lo = pos.saturating_sub(context);
        let hi = (pos + context + 1).min(pool.len());
        return pool[lo..hi].to_vec();
    }

    let resolved_start = resolve_index(start_chunk);
    pool.into_iter()
        .filter(|c| c.chunk_index >= resolved_start)
        .take(limit)
        .collect()
}
