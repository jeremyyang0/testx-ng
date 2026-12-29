use std::sync::Arc;

use async_trait::async_trait;
use rpi_agent::types::{AgentToolResult, ToolResultPartial};
use rpi_agent::{AgentError, AgentTool};
use rpi_ai::types::Tool;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::attachments::{glob_matches, GrepOptions, JsonQueryFilter, JsonQueryOptions};
use crate::workspace::budget::{
    attach_provider_retention, clip_chars, finalize_json_for_llm,
    AUTO_EXPIRE_RESULT_THRESHOLD_CHARS, DEFAULT_TOOL_OUTPUT_MAX_CHARS, DISCOVERY_TOOL_MAX_CHARS,
};

use super::knowledge::parse_str_array;
use super::{text_result, ToolRuntimeContext};

// 8. read_attachment
pub struct ReadAttachmentTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl ReadAttachmentTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "read_attachment".into(),
                description: "按行分页精读会话附件（用户上传的日志/文档或工具超长溢出保存的 `tool_*.json`/`tool_*.txt`）。面对大文件时建议先用 `query_attachment_json` 或 `grep_attachment` 定位，再用本工具读取目标行段。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "attachment_id": { "type": "string", "description": "附件 ID" },
                        "offset_line": { "type": "integer", "minimum": 1, "default": 1 },
                        "limit_lines": { "type": "integer", "minimum": 1, "maximum": 500, "default": 200 }
                    },
                    "required": ["attachment_id"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for ReadAttachmentTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "读取会话附件"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let id = params["attachment_id"].as_str().unwrap_or("").trim();
        if id.is_empty() {
            return Err(AgentError::Tool("缺少 attachment_id".into()));
        }
        let rec = self
            .ctx
            .store
            .get_attachment(id)
            .await
            .map_err(|_| AgentError::Tool("附件不存在".into()))?;
        if rec.user_id != self.ctx.user_id {
            return Err(AgentError::Tool("无权访问他人的附件".into()));
        }
        let offset = params["offset_line"].as_u64().unwrap_or(1) as usize;
        let limit = params["limit_lines"].as_u64().unwrap_or(200) as usize;
        let mut slice = self
            .ctx
            .attachments
            .read_text_slice(&rec, offset, limit)
            .await
            .map_err(AgentError::Tool)?;
        let (text, truncated, _) = finalize_json_for_llm(
            None,
            "read_attachment",
            &slice,
            DEFAULT_TOOL_OUTPUT_MAX_CHARS,
        )
        .await;
        if truncated || text.chars().count() > AUTO_EXPIRE_RESULT_THRESHOLD_CHARS {
            attach_provider_retention(&mut slice, "attachment", "read_attachment", id, 4);
        }
        Ok(text_result(text, slice))
    }
}

// 8a. list_attachments（会话内 glob / 清单）
pub struct ListAttachmentsTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl ListAttachmentsTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "list_attachments".into(),
                description: "列出当前会话内可用附件（包含用户上传文件与超长工具输出自动落盘的 `tool_*.json` / `tool_*.txt`），支持按文件名通配符（glob）与类型筛选，便于在上下文折叠或压缩后快速找回 `attachment_id`。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "pattern": { "type": "string", "description": "可选：文件名通配符过滤（支持 * / ? / {a,b}，如 tool_*.json、*.log）" },
                        "kind": { "type": "string", "enum": ["text", "document", "image"], "description": "可选：按附件类型过滤" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30 }
                    }
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for ListAttachmentsTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "列出会话附件"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let pattern = params["pattern"].as_str().unwrap_or("").trim();
        let kind_filter = params["kind"].as_str().unwrap_or("").trim();
        let limit = params["limit"].as_u64().unwrap_or(30).clamp(1, 100) as usize;

        let all = self
            .ctx
            .store
            .list_attachments(&self.ctx.user_id, &self.ctx.session_id)
            .await
            .map_err(|e| AgentError::Tool(format!("列出会话附件失败: {e}")))?;

        let matched: Vec<_> = all
            .into_iter()
            .filter(|rec| {
                if !kind_filter.is_empty() && !rec.kind.eq_ignore_ascii_case(kind_filter) {
                    return false;
                }
                if !pattern.is_empty() && !glob_matches(pattern, &rec.filename, true) {
                    return false;
                }
                true
            })
            .collect();

        let total = matched.len();
        let mut items = Vec::with_capacity(total.min(limit));
        for rec in matched.into_iter().take(limit) {
            let total_lines = self.ctx.attachments.count_text_lines(&rec).await;
            let mut obj = serde_json::Map::new();
            obj.insert("attachment_id".into(), json!(rec.id));
            obj.insert("filename".into(), json!(rec.filename));
            obj.insert("kind".into(), json!(rec.kind));
            obj.insert("mime_type".into(), json!(rec.mime_type));
            obj.insert("size_bytes".into(), json!(rec.size_bytes));
            if let Some(lines) = total_lines {
                obj.insert("total_lines".into(), json!(lines));
            }
            obj.insert("created_at".into(), json!(rec.created_at.to_rfc3339()));
            if !rec.text_preview.trim().is_empty() {
                obj.insert(
                    "preview".into(),
                    json!(clip_chars(rec.text_preview.trim(), 160)),
                );
            }
            items.push(Value::Object(obj));
        }

        let mut payload = json!({
            "total": total,
            "returned": items.len(),
            "truncated": total > items.len(),
            "items": items,
        });
        let (text, _, _) =
            finalize_json_for_llm(None, "list_attachments", &payload, DISCOVERY_TOOL_MAX_CHARS)
                .await;
        attach_provider_retention(&mut payload, "discovery", "list_attachments", "session", 2);
        Ok(text_result(text, payload))
    }
}

// 8b. grep_attachment（会话内关键词/正则检索）
pub struct GrepAttachmentTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl GrepAttachmentTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "grep_attachment".into(),
                description: "在指定会话附件（或留空 `attachment_id` 时跨当前会话全部文本/日志/溢出附件）内按关键词或正则表达式检索命中行及前后上下文，避免顺序翻页撑爆上下文。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "pattern": { "type": "string", "description": "搜索关键词或正则表达式（默认按纯文本字面量匹配，正则需设 is_regex=true）" },
                        "attachment_id": { "type": "string", "description": "可选：指定单个附件 ID；留空则检索当前会话全部文本/文档附件" },
                        "filename_glob": { "type": "string", "description": "可选：跨附件检索时按文件名通配符筛选（如 tool_*.json、*.log）" },
                        "is_regex": { "type": "boolean", "default": false, "description": "是否按正则表达式解析 pattern（默认 false，安全字面量匹配）" },
                        "case_insensitive": { "type": "boolean", "default": true, "description": "是否忽略大小写（默认 true）" },
                        "line_start": { "type": "integer", "minimum": 1, "default": 1, "description": "可选：起始行号（仅单附件检索有效）" },
                        "line_end": { "type": "integer", "minimum": 1, "description": "可选：结束行号（仅单附件检索有效）" },
                        "context_lines": { "type": "integer", "minimum": 0, "maximum": 5, "default": 1, "description": "每条命中前后附带的上下文行数（0..=5）" },
                        "max_matches": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30, "description": "最多返回的命中条数" },
                        "count_only": { "type": "boolean", "default": false, "description": "设为 true 时仅返回各附件命中总数，不返回行内容" }
                    },
                    "required": ["pattern"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for GrepAttachmentTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "检索会话附件内容"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let pattern = params["pattern"].as_str().unwrap_or("").trim().to_string();
        if pattern.is_empty() {
            return Err(AgentError::Tool("缺少检索词 pattern".into()));
        }
        let is_regex = params["is_regex"].as_bool().unwrap_or(false);
        let case_insensitive = params["case_insensitive"].as_bool().unwrap_or(true);
        let line_start = params["line_start"].as_u64().unwrap_or(1).max(1) as usize;
        let line_end = params["line_end"]
            .as_u64()
            .filter(|&v| v > 0)
            .map(|v| v as usize);
        let context_lines = params["context_lines"].as_u64().unwrap_or(1).min(5) as usize;
        let max_matches = params["max_matches"].as_u64().unwrap_or(30).clamp(1, 100) as usize;
        let count_only = params["count_only"].as_bool().unwrap_or(false);

        let att_id = params["attachment_id"].as_str().unwrap_or("").trim();
        let mut payload = if !att_id.is_empty() {
            let rec = self
                .ctx
                .store
                .get_attachment(att_id)
                .await
                .map_err(|_| AgentError::Tool("附件不存在".into()))?;
            if rec.user_id != self.ctx.user_id {
                return Err(AgentError::Tool("无权访问他人的附件".into()));
            }
            self.ctx
                .attachments
                .grep_text(
                    &rec,
                    &GrepOptions {
                        pattern,
                        is_regex,
                        case_insensitive,
                        line_start,
                        line_end,
                        context_lines,
                        max_matches,
                        count_only,
                    },
                )
                .await
                .map_err(AgentError::Tool)?
        } else {
            let filename_glob = params["filename_glob"].as_str().unwrap_or("").trim();
            let all = self
                .ctx
                .store
                .list_attachments(&self.ctx.user_id, &self.ctx.session_id)
                .await
                .map_err(|e| AgentError::Tool(format!("列出会话附件失败: {e}")))?;
            let targets: Vec<_> = all
                .into_iter()
                .filter(|r| {
                    r.kind != "image"
                        && (filename_glob.is_empty()
                            || glob_matches(filename_glob, &r.filename, true))
                })
                .take(40)
                .collect();

            let mut files_scanned = 0usize;
            let mut total_matches = 0usize;
            let mut returned_matches = 0usize;
            let mut remaining = max_matches;
            let mut files_out = Vec::new();

            for rec in &targets {
                files_scanned += 1;
                let per_file_cap = if count_only { 1 } else { remaining.max(1) };
                let res = self
                    .ctx
                    .attachments
                    .grep_text(
                        rec,
                        &GrepOptions {
                            pattern: pattern.clone(),
                            is_regex,
                            case_insensitive,
                            line_start: 1,
                            line_end: None,
                            context_lines,
                            max_matches: per_file_cap,
                            count_only: count_only || remaining == 0,
                        },
                    )
                    .await;
                let Ok(val) = res else {
                    continue;
                };
                let matched_n = val["total_matches"].as_u64().unwrap_or(0) as usize;
                if matched_n == 0 {
                    continue;
                }
                total_matches += matched_n;
                if !count_only && remaining > 0 {
                    let got = val["returned_matches"].as_u64().unwrap_or(0) as usize;
                    returned_matches += got;
                    remaining = remaining.saturating_sub(got);
                }
                files_out.push(val);
            }

            json!({
                "scope": "session",
                "filename_glob": filename_glob,
                "pattern": pattern,
                "is_regex": is_regex,
                "files_scanned": files_scanned,
                "files_matched": files_out.len(),
                "total_matches": total_matches,
                "returned_matches": returned_matches,
                "truncated": !count_only && total_matches > returned_matches,
                "files": files_out,
            })
        };

        let (text, truncated, _) = finalize_json_for_llm(
            None,
            "grep_attachment",
            &payload,
            DEFAULT_TOOL_OUTPUT_MAX_CHARS,
        )
        .await;
        if truncated || text.chars().count() > AUTO_EXPIRE_RESULT_THRESHOLD_CHARS {
            let item_key = if att_id.is_empty() { "session" } else { att_id };
            attach_provider_retention(&mut payload, "attachment", "grep_attachment", item_key, 4);
        }
        Ok(text_result(text, payload))
    }
}

// 8c. query_attachment_json（会话内轻量 jq 结构化查询）
pub struct QueryAttachmentJsonTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl QueryAttachmentJsonTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "query_attachment_json".into(),
                description: "对 JSON 会话附件（尤其是平台命令/MCP 超长溢出自动保存的 `tool_*.json`）执行结构化路径下钻、条件过滤、字段投影、排序与 `group_by` 分组聚合，一条调用即可从超大 JSON 抽出精简结论。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "attachment_id": { "type": "string", "description": "JSON 附件 ID（可用 list_attachments 查看）" },
                        "path": { "type": "string", "description": "可选：下钻路径（如 data.items、rows、items[0].cases）；留空时若传了 filters/fields/group_by 会自动探测主数组，否则返回根节点结构摘要" },
                        "filters": {
                            "type": "array",
                            "description": "可选：数组元素过滤条件列表（AND 关系）",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "field": { "type": "string", "description": "字段路径（支持点号如 status、analysis.category）" },
                                    "op": { "type": "string", "enum": ["eq", "neq", "contains", "not_contains", "regex", "in", "not_in", "gt", "gte", "lt", "lte", "exists"], "default": "eq" },
                                    "value": { "description": "比较值（in/not_in 传数组，exists 传布尔值）" },
                                    "case_insensitive": { "type": "boolean", "description": "可选：是否忽略大小写（contains/regex 默认 true）" }
                                },
                                "required": ["field"]
                            }
                        },
                        "fields": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "可选：仅保留指定字段（支持点号路径），极大压缩返回体积"
                        },
                        "group_by": { "type": "string", "description": "可选：按指定字段分组计数并按数量降序返回分布（如 status、machine_code、err.kind）" },
                        "sort_by": { "type": "string", "description": "可选：按指定字段排序（支持数值与字符串）" },
                        "sort_order": { "type": "string", "enum": ["asc", "desc"], "default": "asc" },
                        "offset": { "type": "integer", "minimum": 0, "default": 0 },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                    },
                    "required": ["attachment_id"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for QueryAttachmentJsonTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "查询 JSON 附件"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let id = params["attachment_id"].as_str().unwrap_or("").trim();
        if id.is_empty() {
            return Err(AgentError::Tool("缺少 attachment_id".into()));
        }
        let rec = self
            .ctx
            .store
            .get_attachment(id)
            .await
            .map_err(|_| AgentError::Tool("附件不存在".into()))?;
        if rec.user_id != self.ctx.user_id {
            return Err(AgentError::Tool("无权访问他人的附件".into()));
        }

        let path = params["path"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let filters: Vec<JsonQueryFilter> = match params.get("filters") {
            Some(v) if !v.is_null() => serde_json::from_value(v.clone())
                .map_err(|e| AgentError::Tool(format!("filters 参数格式错误: {e}")))?,
            _ => Vec::new(),
        };
        let fields = parse_str_array(&params["fields"]);
        let group_by = params["group_by"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let sort_by = params["sort_by"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let sort_desc = params["sort_order"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("desc"));
        let offset = params["offset"].as_u64().unwrap_or(0) as usize;
        let default_lim = if group_by.is_some() { 30 } else { 20 };
        let limit = params["limit"].as_u64().unwrap_or(default_lim) as usize;

        let mut res = self
            .ctx
            .attachments
            .query_json(
                &rec,
                &JsonQueryOptions {
                    path,
                    filters,
                    fields,
                    group_by,
                    sort_by,
                    sort_desc,
                    offset,
                    limit,
                },
            )
            .await
            .map_err(AgentError::Tool)?;

        let (text, truncated, _) = finalize_json_for_llm(
            None,
            "query_attachment_json",
            &res,
            DEFAULT_TOOL_OUTPUT_MAX_CHARS,
        )
        .await;
        if truncated || text.chars().count() > AUTO_EXPIRE_RESULT_THRESHOLD_CHARS {
            attach_provider_retention(&mut res, "attachment", "query_attachment_json", id, 4);
        }
        Ok(text_result(text, res))
    }
}

// 8d. create_downloadable_file（在服务器生成纯文本文件并在对话界面渲染可预览/下载卡片）
const MAX_GENERATED_TEXT_FILE_BYTES: usize = 5 * 1024 * 1024;
const GENERATED_FILE_PREVIEW_MAX_LINES: usize = 80;
const GENERATED_FILE_PREVIEW_MAX_CHARS: usize = 4000;

fn is_disallowed_binary_extension(ext: &str) -> bool {
    matches!(
        ext,
        "exe"
            | "dll"
            | "so"
            | "dylib"
            | "bin"
            | "msi"
            | "com"
            | "scr"
            | "sys"
            | "drv"
            | "zip"
            | "7z"
            | "rar"
            | "tar"
            | "gz"
            | "bz2"
            | "xz"
            | "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "gif"
            | "bmp"
            | "ico"
            | "pdf"
            | "doc"
            | "docx"
            | "xls"
            | "xlsx"
            | "ppt"
            | "pptx"
            | "mp4"
            | "webm"
            | "avi"
            | "mp3"
            | "wav"
            | "wasm"
            | "pyc"
            | "class"
            | "jar"
            | "apk"
            | "ipa"
            | "iso"
            | "img"
            | "sqlite"
            | "db"
    )
}

fn plain_text_mime_for_ext(ext: &str) -> &'static str {
    match ext {
        "patch" | "diff" => "text/x-diff; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "tsv" => "text/tab-separated-values; charset=utf-8",
        "md" | "markdown" => "text/markdown; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "yaml" | "yml" => "application/yaml; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        _ => "text/plain; charset=utf-8",
    }
}

pub struct CreateDownloadableFileTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl CreateDownloadableFileTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "create_downloadable_file".into(),
                description: "在服务器生成一份 UTF-8 纯文本文件（如交互式报告 `.html`、修复补丁 `.patch`/`.diff`、分析汇总 `.csv`、排查报告 `.md`、脚本 `.py`/`.sh`/`.ps1`、配置 `.json`/`.yaml`/`.txt` 等），并在对话界面展示紧凑文件标签供用户在右侧预览面板直接查看（`.html` 支持渲染页面与源码切换）或一键下载。仅支持纯文本，单文件最大 5 MiB；`.csv` 默认自动添加 UTF-8 BOM 防止 Windows Excel 乱码。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "filename": { "type": "string", "description": "文件名（含后缀），例如 report.html、fix_login_timeout.patch、failed_cases_summary.csv、triage_report.md" },
                        "content": { "type": "string", "description": "完整 UTF-8 纯文本内容" },
                        "description": { "type": "string", "description": "可选：一句话说明文件用途，展示在悬停提示与右侧预览页头" },
                        "utf8_bom": { "type": "boolean", "description": "可选：是否写入 UTF-8 BOM（.csv 留空时默认 true 以兼容 Excel 中文打开，其余格式默认 false）" }
                    },
                    "required": ["filename", "content"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for CreateDownloadableFileTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "生成可下载文件"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let raw_name = params["filename"].as_str().unwrap_or("").trim();
        if raw_name.is_empty() {
            return Err(AgentError::Tool("filename 不能为空".to_string()));
        }
        let base_name = raw_name.rsplit(['/', '\\']).next().unwrap_or("").trim();
        if base_name.is_empty() || base_name == "." || base_name == ".." {
            return Err(AgentError::Tool("filename 不合法".to_string()));
        }
        let ext = std::path::Path::new(base_name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if is_disallowed_binary_extension(&ext) {
            return Err(AgentError::Tool(format!(
                "仅允许生成纯文本文件，不支持扩展名 `.{ext}`"
            )));
        }

        let Some(content) = params["content"].as_str() else {
            return Err(AgentError::Tool("content 必须为纯文本字符串".to_string()));
        };
        if content.is_empty() {
            return Err(AgentError::Tool("content 不能为空".to_string()));
        }
        if content.as_bytes().contains(&0) {
            return Err(AgentError::Tool(
                "检测到 NUL 二进制字节，仅允许生成纯文本文件".to_string(),
            ));
        }

        let add_bom = params
            .get("utf8_bom")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| ext == "csv");
        let mut bytes = Vec::with_capacity(content.len() + if add_bom { 3 } else { 0 });
        if add_bom && !content.starts_with('\u{feff}') {
            bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        }
        bytes.extend_from_slice(content.as_bytes());
        if bytes.len() > MAX_GENERATED_TEXT_FILE_BYTES {
            return Err(AgentError::Tool(format!(
                "纯文本文件超出上限（最大 {} MiB，当前 {} 字节）",
                MAX_GENERATED_TEXT_FILE_BYTES / (1024 * 1024),
                bytes.len()
            )));
        }

        let mime = plain_text_mime_for_ext(&ext);
        let rec = self
            .ctx
            .attachments
            .save_upload(
                &self.ctx.user_id,
                &self.ctx.session_id,
                base_name,
                mime,
                &bytes,
            )
            .await
            .map_err(AgentError::Tool)?;

        let line_count = content.lines().count().max(1);
        let preview_raw: String = content
            .lines()
            .take(GENERATED_FILE_PREVIEW_MAX_LINES)
            .collect::<Vec<_>>()
            .join("\n");
        let preview_chars: Vec<char> = preview_raw.chars().collect();
        let preview_truncated = line_count > GENERATED_FILE_PREVIEW_MAX_LINES
            || preview_chars.len() > GENERATED_FILE_PREVIEW_MAX_CHARS;
        let preview: String = if preview_chars.len() > GENERATED_FILE_PREVIEW_MAX_CHARS {
            preview_chars[..GENERATED_FILE_PREVIEW_MAX_CHARS]
                .iter()
                .collect()
        } else {
            preview_raw
        };
        let description = params["description"]
            .as_str()
            .unwrap_or("")
            .trim()
            .chars()
            .take(300)
            .collect::<String>();

        let content_url = format!("/api/v1/ai/workspace/attachments/{}/content", rec.id);
        let download_url = format!("{content_url}?download=1");
        let card = json!({
            "attachment_id": rec.id,
            "filename": rec.filename,
            "description": description,
            "mime_type": rec.mime_type,
            "extension": ext,
            "size_bytes": rec.size_bytes,
            "line_count": line_count,
            "preview": preview,
            "preview_truncated": preview_truncated,
            "content_url": content_url,
            "download_url": download_url,
            "expires_at": rec.expires_at,
        });
        (self.ctx.emit_event)("file_generated", card.clone());

        let summary_text = format!(
            "已在服务器生成文件 `{}`（{} 字节，{} 行，attachment_id={}），可在对话中点击文件标签在右侧面板预览或下载。",
            rec.filename, rec.size_bytes, line_count, rec.id
        );
        let details = json!({
            "file_card": card,
            "attachment_id": rec.id,
            "filename": rec.filename,
            "size_bytes": rec.size_bytes,
            "line_count": line_count,
            "download_url": download_url,
        });
        Ok(text_result(summary_text, details))
    }
}
