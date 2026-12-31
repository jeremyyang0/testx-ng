//! 代码知识库渐进式原生工具集（零嵌套代理，主模型与 readonly subagent 直连）：
//! - `code_enter`：进入代码库统一入口（仅返回静态索引概览 + `OVERVIEW` 总导览 + 可用子导览清单 + 技术栈提示）
//! - `code_read_guide`：按需加载超大仓的模块子导览
//! - `code_search`：Tantivy 代码全文/标识符/中文字面量 BM25 或 ripgrep 精确/正则扫描
//! - `code_symbol`：符号定义、类继承树（hierarchy）、调用方/信号槽（callers）、前后端接口关联（api_links）
//! - `code_ui`：UI 控件及参数边界（widgets）、功能入口候选（entries）、`.ts`/i18n 中英文翻译双向反查（i18n）
//! - `code_read`：按文件路径与行段精读源码，并自动签发 `#evidence:code:<kb_id>:<path>#L<start>-L<end>` 证据
//! - `code_diff`：任意两分支/标签/提交的文件变更与 hunk diff（用于版本回归评估）

use std::sync::Arc;

use async_trait::async_trait;
use rpi_agent::types::{AgentToolResult, ToolResultPartial};
use rpi_agent::{AgentError, AgentTool};
use rpi_ai::types::Tool;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::knowledge::code_repo::{CodeDiffRequest, CodeSearchRequest};
use crate::knowledge::domain::make_code_evidence_ref;
use crate::workspace::budget::{
    attach_provider_retention, clip_text_for_llm, finalize_json_for_llm, DISCOVERY_TOOL_MAX_CHARS,
};

use super::knowledge::parse_str_array;
use super::{text_result, ToolRuntimeContext};

// 1. code_enter
pub struct CodeEnterTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl CodeEnterTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "code_enter".into(),
                description: "进入指定代码知识库的第一步统一入口：仅返回静态索引概览（语言/文件/符号/控件/翻译/路由统计与顶层目录）、仓库总导览（OVERVIEW）、可用模块子导览清单及技术栈查码提示。进入代码库查询前请务必先调用本工具，并按用户意图调用 `load_skill(slug=\"code-kb-strategy\")` 加载对应检索与回复策略。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "kb_id": { "type": "string", "description": "目标代码知识库 ID（见系统提示知识库目录或 knowledge_catalog）" }
                    },
                    "required": ["kb_id"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for CodeEnterTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "进入代码知识库"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let kb_id = params["kb_id"].as_str().unwrap_or("").trim();
        if kb_id.is_empty() {
            return Err(AgentError::Tool("缺少代码知识库 kb_id".into()));
        }
        let ov = self
            .ctx
            .knowledge
            .get_code_overview(&self.ctx.identity, kb_id)
            .await
            .map_err(|e| AgentError::Tool(e.to_string()))?;

        let short_sha = if ov.repo.indexed_commit.len() >= 10 {
            &ov.repo.indexed_commit[..10]
        } else {
            &ov.repo.indexed_commit
        };

        let mut text = format!(
            "# 代码知识库：{space} / {name}\n\
             - `kb_id`: `{kb_id}` | 分支: `{branch}` | 已索引提交: `{sha}` | 同步状态: `{status}`\n",
            space = ov.space_name,
            name = ov.kb_name,
            kb_id = ov.kb_id,
            branch = ov.repo.branch,
            sha = if short_sha.is_empty() { "未同步" } else { short_sha },
            status = ov.repo.sync_status,
        );
        if !ov.repo.subpath.is_empty() {
            text.push_str(&format!("- 索引子目录范围: `{}`\n", ov.repo.subpath));
        }
        if !ov.repo.linked_project_name.is_empty() {
            text.push_str(&format!(
                "- 关联测试项目: {} (`{}`)\n",
                ov.repo.linked_project_name, ov.repo.linked_project_id
            ));
        }
        if let Some(drift) = ov.drift_changed_files {
            text.push_str(&format!(
                "- 提示：自上次生成引导以来已有 {drift} 个文件变更，关键结论请以实时源码为准。\n"
            ));
        }
        text.push_str(
            "- 策略提醒：请先按用户当前意图调用 `load_skill(slug=\"code-kb-strategy\")` 加载对应检索重点与回复视角（手工用例/需求整理严禁带代码术语与源码链接；代码问答/排障可从代码角度分析并附源码证据）。\n\n",
        );

        let st = &ov.repo.index_stats;
        text.push_str(&format!(
            "## 静态索引概览\n\
             - 规模：{} 文件，{} 行，{} 符号，{} 调用边，{} UI 控件，{} 翻译词条，{} 入口候选，{} API 路由\n",
            st.files,
            st.lines,
            st.symbols,
            st.call_edges,
            st.ui_widgets,
            st.translations,
            st.entry_candidates,
            st.api_routes,
        ));
        if !st.languages.is_empty() {
            let mut langs: Vec<(&String, usize, usize)> = st
                .languages
                .iter()
                .map(|(k, v)| (k, v.files, v.lines))
                .collect();
            langs.sort_by(|a, b| b.2.cmp(&a.2));
            let lang_str = langs
                .into_iter()
                .take(10)
                .map(|(k, f, l)| format!("{k}({f}文件/{l}行)"))
                .collect::<Vec<_>>()
                .join(", ");
            text.push_str(&format!("- 主要语言：{lang_str}\n"));
        }
        if !st.top_dirs.is_empty() {
            let mut dirs: Vec<(&String, usize)> =
                st.top_dirs.iter().map(|(k, &v)| (k, v)).collect();
            dirs.sort_by(|a, b| b.1.cmp(&a.1));
            let dir_str = dirs
                .into_iter()
                .take(20)
                .map(|(k, v)| format!("`{k}`({v})"))
                .collect::<Vec<_>>()
                .join(", ");
            text.push_str(&format!("- 顶层目录：{dir_str}\n"));
        }

        if let Some(ref guide) = ov.overview_guide {
            text.push_str(&format!(
                "\n## 仓库 AI 引导总览（{}）\n{}\n",
                guide.title, guide.content
            ));
        } else {
            text.push_str("\n## 仓库 AI 引导总览\n（尚未生成仓库总导览，请直接结合上方静态索引概览与下方技术栈建议展开精准查询。）\n");
        }

        let subguides: Vec<_> = ov.guides.iter().filter(|g| g.slug != "overview").collect();
        if !subguides.is_empty() {
            text.push_str("\n## 可按需加载的模块子导览（调用 `code_read_guide(kb_id, slug)`）\n");
            for g in subguides {
                text.push_str(&format!(
                    "- `slug=\"{}\"` — {}{}（{} 行）\n",
                    g.slug,
                    g.title,
                    if g.scope_path.is_empty() {
                        String::new()
                    } else {
                        format!("，范围 `{}`", g.scope_path)
                    },
                    g.line_count
                ));
            }
        }

        text.push_str(&format!("\n## 技术栈导航提示\n{}\n", ov.builtin_stack_hint));

        let (final_text, _, _) = clip_text_for_llm(&text, 20_000);
        let mut details = serde_json::to_value(&ov).unwrap_or_else(|_| json!({}));
        attach_provider_retention(&mut details, "discovery", "code_enter", kb_id, 1);
        Ok(text_result(final_text, details))
    }
}

// 2. code_read_guide
pub struct CodeReadGuideTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl CodeReadGuideTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "code_read_guide".into(),
                description: "按需读取超大代码仓库的指定模块子导览文档（`slug` 见 `code_enter` 返回的子导览列表）。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "kb_id": { "type": "string", "description": "代码知识库 ID" },
                        "slug": { "type": "string", "description": "子导览 slug（如 \"cad-export\"）" }
                    },
                    "required": ["kb_id", "slug"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for CodeReadGuideTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "读取模块导览"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let kb_id = params["kb_id"].as_str().unwrap_or("").trim();
        let slug = params["slug"].as_str().unwrap_or("").trim();
        if kb_id.is_empty() || slug.is_empty() {
            return Err(AgentError::Tool("缺少 kb_id 或 slug".into()));
        }
        let g = self
            .ctx
            .knowledge
            .get_code_guide(&self.ctx.identity, kb_id, slug)
            .await
            .map_err(|e| AgentError::Tool(e.to_string()))?;
        let text = format!(
            "# 模块导览：{} (`slug=\"{}\"`, scope=`{}`)\n\n{}",
            g.title, g.slug, g.scope_path, g.content
        );
        let (final_text, _, _) = clip_text_for_llm(&text, 16_000);
        Ok(text_result(
            final_text,
            serde_json::to_value(&g).unwrap_or_else(|_| json!({})),
        ))
    }
}

// 3. code_search
pub struct CodeSearchTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl CodeSearchTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "code_search".into(),
                description: "在代码知识库中检索文件与源码行：支持 `bm25`（Tantivy 标识符/驼峰/下划线/中文字面量模糊排序）、`grep`（ripgrep 精确字面扫描）、`regex`（ripgrep 正则扫描）与 `files`（按路径/语言列文件）。大仓库务必传入 `scope` 缩小目录范围。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "kb_id": { "type": "string", "description": "代码知识库 ID" },
                        "mode": { "type": "string", "enum": ["bm25", "grep", "regex", "files"], "default": "bm25", "description": "bm25 适合标识符/中文词快速找相关文件；grep/regex 精确命中具体代码行；files 按路径关键词列出文件" },
                        "query": { "type": "string", "description": "查询词、精确字符串、正则表达式或文件路径关键词" },
                        "scope": { "type": "string", "description": "可选：限定子目录范围（如 \"src/export\"）" },
                        "lang": { "type": "string", "description": "可选（bm25/files）：限定语言（如 cpp/ts/tsx/python/rust/qt_ui/qt_ts）" },
                        "file_glob": { "type": "string", "description": "可选（grep/regex）：文件 glob 过滤（如 \"*.cpp\" 或 \"**/*.ui\"）" },
                        "case_sensitive": { "type": "boolean", "default": false },
                        "context_lines": { "type": "integer", "minimum": 0, "maximum": 5, "default": 1 },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30 }
                    },
                    "required": ["kb_id", "query"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for CodeSearchTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "检索代码库"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let kb_id = params["kb_id"].as_str().unwrap_or("").trim();
        let mode = params["mode"].as_str().unwrap_or("bm25").trim().to_ascii_lowercase();
        let query = params["query"].as_str().unwrap_or("").trim().to_string();
        if kb_id.is_empty() {
            return Err(AgentError::Tool("缺少 kb_id".into()));
        }
        let scope = params["scope"].as_str().map(str::to_string);
        let lang = params["lang"].as_str().map(str::to_string);
        let limit = params["limit"].as_u64().unwrap_or(30).clamp(1, 100) as usize;

        if mode == "files" {
            let (items, total) = self
                .ctx
                .knowledge
                .code_list_files(
                    &self.ctx.identity,
                    kb_id,
                    if query.is_empty() { None } else { Some(query.as_str()) },
                    lang.as_deref(),
                    scope.as_deref(),
                    limit,
                )
                .await
                .map_err(|e| AgentError::Tool(e.to_string()))?;
            let payload = json!({ "mode": "files", "total": total, "items": items });
            let (text, _, _) = finalize_json_for_llm(
                None,
                "code_search",
                &payload,
                DISCOVERY_TOOL_MAX_CHARS,
            )
            .await;
            return Ok(text_result(text, payload));
        }

        let req = CodeSearchRequest {
            mode: mode.clone(),
            query,
            scope,
            lang,
            file_glob: params["file_glob"].as_str().map(str::to_string),
            is_regex: mode == "regex",
            case_sensitive: params["case_sensitive"].as_bool().unwrap_or(false),
            context_lines: params["context_lines"].as_u64().unwrap_or(1).min(5) as usize,
            limit: Some(limit),
            ..Default::default()
        };
        let payload = self
            .ctx
            .knowledge
            .code_search(&self.ctx.identity, kb_id, req)
            .await
            .map_err(|e| AgentError::Tool(e.to_string()))?;
        let (text, _, _) = finalize_json_for_llm(None, "code_search", &payload, 20_000).await;
        Ok(text_result(text, payload))
    }
}

// 4. code_symbol
pub struct CodeSymbolTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl CodeSymbolTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "code_symbol".into(),
                description: "查询代码知识库的静态结构符号图谱：`definition`（类/函数/方法/组件定义与行号）、`hierarchy`（类继承祖先与全部子类）、`callers`（调用方、Qt 信号槽 connect 或命令字面量引用）、`api_links`（前后端 API 请求与后端路由自动关联）。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "kb_id": { "type": "string", "description": "代码知识库 ID" },
                        "mode": { "type": "string", "enum": ["definition", "hierarchy", "callers", "api_links"], "default": "definition" },
                        "query": { "type": "string", "description": "符号名、类名、被调函数/槽名、命令 ID 或 API 路由关键词" },
                        "kind": { "type": "string", "description": "可选（definition）：class|struct|interface|trait|enum|component|function|method" },
                        "scope": { "type": "string", "description": "可选：限定子目录范围" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 120, "default": 40 }
                    },
                    "required": ["kb_id", "mode"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for CodeSymbolTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "查询符号与调用链"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let kb_id = params["kb_id"].as_str().unwrap_or("").trim();
        let mode = params["mode"].as_str().unwrap_or("definition").trim().to_string();
        if kb_id.is_empty() {
            return Err(AgentError::Tool("缺少 kb_id".into()));
        }
        let req = CodeSearchRequest {
            mode,
            query: params["query"].as_str().unwrap_or("").trim().to_string(),
            kind: params["kind"].as_str().map(str::to_string),
            scope: params["scope"].as_str().map(str::to_string),
            limit: Some(params["limit"].as_u64().unwrap_or(40).clamp(1, 120) as usize),
            ..Default::default()
        };
        let payload = self
            .ctx
            .knowledge
            .code_search(&self.ctx.identity, kb_id, req)
            .await
            .map_err(|e| AgentError::Tool(e.to_string()))?;
        let (text, _, _) = finalize_json_for_llm(None, "code_symbol", &payload, 20_000).await;
        Ok(text_result(text, payload))
    }
}

// 5. code_ui
pub struct CodeUiTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl CodeUiTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "code_ui".into(),
                description: "查询软件界面层静态索引（尤其适合测试设计、手工用例与需求核对）：`i18n`（`.ts`/i18n 中英文界面文案双向反查，快速从中文菜单/按钮名反定位源码类）、`entries`（菜单、QtitanRibbon、工具栏、快捷键、命令注册与页面路由入口）、`widgets`（对话框/表单控件的标签、类型、min/max/step/decimals/maxLength/默认值/选项/提示/快捷键与绑定槽函数）。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "kb_id": { "type": "string", "description": "代码知识库 ID" },
                        "mode": { "type": "string", "enum": ["i18n", "entries", "widgets"], "default": "entries" },
                        "query": { "type": "string", "description": "中文界面词、英文原文、控件标签、控件名或入口关键词" },
                        "owner": { "type": "string", "description": "可选（widgets）：限定所属对话框/窗口类名或文件路径片段" },
                        "category": { "type": "string", "description": "可选（entries）：menu_action|top_ui_entry|shortcut|command_reg|web_route|web_action|api_route|dialog_control" },
                        "scope": { "type": "string", "description": "可选：限定子目录范围" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 150, "default": 50 }
                    },
                    "required": ["kb_id", "mode"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for CodeUiTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "查询界面与翻译索引"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let kb_id = params["kb_id"].as_str().unwrap_or("").trim();
        let mode = params["mode"].as_str().unwrap_or("entries").trim().to_string();
        if kb_id.is_empty() {
            return Err(AgentError::Tool("缺少 kb_id".into()));
        }
        let req = CodeSearchRequest {
            mode,
            query: params["query"].as_str().unwrap_or("").trim().to_string(),
            owner: params["owner"].as_str().map(str::to_string),
            category: params["category"].as_str().map(str::to_string),
            scope: params["scope"].as_str().map(str::to_string),
            limit: Some(params["limit"].as_u64().unwrap_or(50).clamp(1, 150) as usize),
            ..Default::default()
        };
        let payload = self
            .ctx
            .knowledge
            .code_search(&self.ctx.identity, kb_id, req)
            .await
            .map_err(|e| AgentError::Tool(e.to_string()))?;
        let (text, _, _) = finalize_json_for_llm(None, "code_ui", &payload, 20_000).await;
        Ok(text_result(text, payload))
    }
}

// 6. code_read
pub struct CodeReadTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl CodeReadTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "code_read".into(),
                description: "按相对路径与行范围精读代码知识库源码原文，同时返回当前文件的符号大纲，并签发可供技术/排障回答引用的行级源码证据链接 `[文件名#L起-L止](#evidence:code:...)`（注：手工用例编写与需求整理类回答严禁在正文中输出该链接与代码术语）。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "kb_id": { "type": "string", "description": "代码知识库 ID" },
                        "path": { "type": "string", "description": "相对仓库根目录的文件路径" },
                        "start_line": { "type": "integer", "minimum": 1, "default": 1, "description": "起始行号（1-based）" },
                        "end_line": { "type": "integer", "minimum": 1, "description": "可选：结束行号（默认向后读 200 行，单次最多 400 行）" }
                    },
                    "required": ["kb_id", "path"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for CodeReadTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "精读源码文件"
    }
    async fn execute(
        &self,
        tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let kb_id = params["kb_id"].as_str().unwrap_or("").trim();
        let rel_path = params["path"].as_str().unwrap_or("").trim();
        if kb_id.is_empty() || rel_path.is_empty() {
            return Err(AgentError::Tool("缺少 kb_id 或 path".into()));
        }
        let start_line = params["start_line"].as_u64().unwrap_or(1).max(1) as usize;
        let end_line = params["end_line"].as_u64().map(|v| v.max(1) as usize);

        let base_view = self
            .ctx
            .knowledge
            .get_base_view(&self.ctx.identity, kb_id)
            .await
            .map_err(|e| AgentError::Tool(e.to_string()))?;
        let file = self
            .ctx
            .knowledge
            .code_read_file(&self.ctx.identity, kb_id, rel_path, start_line, end_line, 240)
            .await
            .map_err(|e| AgentError::Tool(e.to_string()))?;

        let file_name = file
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&file.path)
            .to_string();
        let ref_id = make_code_evidence_ref(kb_id, &file.path, file.start_line, file.end_line);
        let evidence = json!({
            "ref": ref_id,
            "doc_id": format!("code:{}:{}", kb_id, file.path),
            "kb_id": kb_id,
            "space_id": base_view.base.space_id,
            "space_name": base_view.space_name,
            "kb_name": base_view.base.name,
            "file_name": file_name,
            "relative_path": file.path,
            "chunk_id": format!("L{}-L{}", file.start_line, file.end_line),
            "chunk_index": file.start_line as i32,
            "heading_path": format!("L{}-L{}", file.start_line, file.end_line),
            "page_no": file.end_line as i32,
            "char_start": file.start_line as i32,
            "char_end": file.end_line as i32,
            "score": 1.0,
            "snippet": file.content.chars().take(1200).collect::<String>(),
            "asset_ids": [],
        });

        (self.ctx.emit_event)(
            "knowledge_evidences",
            json!({
                "tool_call_id": tool_call_id,
                "evidences": [evidence],
            }),
        );

        let mut text = format!(
            "源码文件 `{}`（语言: {}, 编码: {}, 行范围: L{}-L{} / 共 {} 行{}）\n\
             技术/排障引用链接：`[{}#L{}-L{}](#evidence:{})`\n",
            file.path,
            file.lang,
            file.encoding,
            file.start_line,
            file.end_line,
            file.total_lines,
            if file.truncated { "，还有后续行" } else { "" },
            file_name,
            file.start_line,
            file.end_line,
            ref_id,
        );
        if !file.symbols.is_empty() {
            let sym_brief: Vec<String> = file
                .symbols
                .iter()
                .take(25)
                .map(|s| format!("{} `{}`(L{}-L{})", s.kind, s.qualified_name, s.line_start, s.line_end))
                .collect();
            text.push_str(&format!("文件符号大纲：{}\n", sym_brief.join("；")));
        }
        text.push_str("\n```");
        text.push_str(&file.lang);
        text.push('\n');
        for (idx, line) in file.content.lines().enumerate() {
            let ln = file.start_line + idx;
            text.push_str(&format!("{ln:>5} | {line}\n"));
        }
        text.push_str("```\n");

        let (final_text, _, _) = clip_text_for_llm(&text, 24_000);
        let details = json!({
            "kb_id": kb_id,
            "path": file.path,
            "start_line": file.start_line,
            "end_line": file.end_line,
            "total_lines": file.total_lines,
            "evidences": [evidence],
        });
        Ok(text_result(final_text, details))
    }
}

// 7. code_diff
pub struct CodeDiffTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl CodeDiffTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "code_diff".into(),
                description: "基于共享裸仓库对比代码知识库的任意两个版本（分支、标签或 Commit SHA），返回变更文件清单、增删行数统计与裁剪后的统一 Diff 补丁，适用于版本变更影响评估与回归测试范围分析。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "kb_id": { "type": "string", "description": "代码知识库 ID" },
                        "base_ref": { "type": "string", "description": "基线版本（分支名、标签名、Commit SHA 或相对引用如 HEAD~5）" },
                        "head_ref": { "type": "string", "description": "可选：目标版本（默认当前已索引的最新 Commit）" },
                        "paths": { "type": "array", "items": { "type": "string" }, "description": "可选：限定只对比某些目录或文件路径" },
                        "include_patch": { "type": "boolean", "default": true, "description": "是否返回局部代码 Diff 内容（先看变更清单再按文件精看 patch 时可传 false）" }
                    },
                    "required": ["kb_id", "base_ref"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for CodeDiffTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "对比代码版本差异"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let kb_id = params["kb_id"].as_str().unwrap_or("").trim();
        let base_ref = params["base_ref"].as_str().unwrap_or("").trim().to_string();
        if kb_id.is_empty() || base_ref.is_empty() {
            return Err(AgentError::Tool("缺少 kb_id 或 base_ref".into()));
        }
        let req = CodeDiffRequest {
            base_ref,
            head_ref: params["head_ref"].as_str().map(str::to_string),
            paths: parse_str_array(&params["paths"]),
            include_patch: params["include_patch"].as_bool().unwrap_or(true),
            max_patch_bytes: Some(48_000),
        };
        let diff = self
            .ctx
            .knowledge
            .code_diff(&self.ctx.identity, kb_id, req)
            .await
            .map_err(|e| AgentError::Tool(e.to_string()))?;

        let mut text = format!(
            "版本差异：`{}` ({}) → `{}` ({})\n共变更 {} 个文件（+{} / -{} 行）\n\n### 变更文件清单\n",
            diff.base_ref,
            &diff.base_commit[..diff.base_commit.len().min(10)],
            diff.head_ref,
            &diff.head_commit[..diff.head_commit.len().min(10)],
            diff.total_files,
            diff.total_additions,
            diff.total_deletions,
        );
        for f in diff.files.iter().take(120) {
            if let Some(ref old) = f.old_path {
                text.push_str(&format!(
                    "- [{}] `{}` → `{}` (+{}/-{})\n",
                    f.status, old, f.path, f.additions, f.deletions
                ));
            } else {
                text.push_str(&format!(
                    "- [{}] `{}` (+{}/-{})\n",
                    f.status, f.path, f.additions, f.deletions
                ));
            }
        }
        if diff.files.len() > 120 {
            text.push_str(&format!("（其余 {} 个文件已省略，可传 `paths` 分模块查看）\n", diff.files.len() - 120));
        }
        if !diff.patch.is_empty() {
            text.push_str("\n### Diff 补丁\n```diff\n");
            text.push_str(&diff.patch);
            text.push_str("\n```\n");
            if diff.patch_truncated {
                text.push_str("（补丁已截断，请传入具体 `paths` 定向查看核心文件差异）\n");
            }
        }
        let (final_text, _, _) = clip_text_for_llm(&text, 24_000);
        let details = serde_json::to_value(&diff).unwrap_or_else(|_| json!({}));
        Ok(text_result(final_text, details))
    }
}
