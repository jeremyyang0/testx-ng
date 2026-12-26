//! 会话附件管理（本地图片/日志直读 + 可插拔外部 `DocumentParser` HTTP 接口 + 定时 TTL 清理），拆分为：
//! - `mod`：上传落盘、文本提取/切片/正则检索、TTL 清理与通用 glob/MIME 工具
//! - `json_query`：结构化 JSON 附件下钻、过滤、投影、排序与分组聚合

mod json_query;
#[cfg(test)]
mod tests;

pub use json_query::{JsonQueryFilter, JsonQueryOptions};

use chrono::{Duration as ChronoDuration, Utc};
use regex::RegexBuilder;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::domain::AttachmentRecord;
use crate::store::AiStore;

pub const MAX_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;
const PREVIEW_CHARS: usize = 600;
pub(in crate::attachments) const GREP_REGEX_SIZE_LIMIT: usize = 2 * 1024 * 1024;
const GREP_MAX_MATCH_LINE_CHARS: usize = 500;
const GREP_MAX_CTX_LINE_CHARS: usize = 300;

#[derive(Debug, Clone)]
pub struct GrepOptions {
    pub pattern: String,
    pub is_regex: bool,
    pub case_insensitive: bool,
    pub line_start: usize,
    pub line_end: Option<usize>,
    pub context_lines: usize,
    pub max_matches: usize,
    pub count_only: bool,
}

pub struct AttachmentService {
    store: Arc<dyn AiStore>,
    base_dir: PathBuf,
    ttl_hours: i64,
    doc_parser_url: String,
    doc_parser_token: String,
    client: reqwest::Client,
}

impl AttachmentService {
    pub fn new(
        store: Arc<dyn AiStore>,
        base_dir: impl Into<PathBuf>,
        ttl_hours: i64,
        doc_parser_url: String,
        doc_parser_token: String,
    ) -> Self {
        let dir = base_dir.into();
        let _ = std::fs::create_dir_all(&dir);
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            store,
            base_dir: dir,
            ttl_hours: ttl_hours.clamp(1, 24 * 30),
            doc_parser_url,
            doc_parser_token,
            client,
        }
    }

    pub async fn save_upload(
        &self,
        user_id: &str,
        session_id: &str,
        filename: &str,
        mime_type: &str,
        bytes: &[u8],
    ) -> Result<AttachmentRecord, String> {
        if bytes.is_empty() || bytes.len() > MAX_ATTACHMENT_BYTES {
            return Err(format!(
                "附件大小需在 1B..={}MiB 之间",
                MAX_ATTACHMENT_BYTES / (1024 * 1024)
            ));
        }

        let safe_name = sanitize_filename(filename);
        let id = Uuid::new_v4().to_string();
        let ext = Path::new(&safe_name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mime = if mime_type.trim().is_empty() || mime_type == "application/octet-stream" {
            guess_mime(&ext).to_string()
        } else {
            mime_type.trim().to_string()
        };

        let kind = classify_kind(&mime, &ext);
        let stored_file = self.base_dir.join(format!("{id}_{safe_name}"));
        tokio::fs::write(&stored_file, bytes)
            .await
            .map_err(|e| format!("保存附件文件失败: {e}"))?;

        let mut text_preview = String::new();
        if kind == "text" {
            let txt = String::from_utf8_lossy(bytes);
            text_preview = txt.chars().take(PREVIEW_CHARS).collect();
        } else if kind == "document" {
            let parsed_text = self.try_parse_document(&safe_name, &mime, bytes).await;
            let parsed_path = self.base_dir.join(format!("{id}.parsed.txt"));
            let _ = tokio::fs::write(&parsed_path, parsed_text.as_bytes()).await;
            text_preview = parsed_text.chars().take(PREVIEW_CHARS).collect();
        }

        let now = Utc::now();
        let rec = AttachmentRecord {
            id,
            user_id: user_id.to_string(),
            session_id: session_id.to_string(),
            filename: safe_name,
            mime_type: mime,
            kind: kind.to_string(),
            size_bytes: bytes.len() as i64,
            storage_path: stored_file.to_string_lossy().to_string(),
            text_preview,
            expires_at: now + ChronoDuration::hours(self.ttl_hours),
            created_at: now,
        };
        self.store
            .create_attachment(rec)
            .await
            .map_err(|e| format!("记录附件元数据失败: {e}"))
    }

    pub async fn read_bytes(&self, rec: &AttachmentRecord) -> Result<Vec<u8>, String> {
        tokio::fs::read(&rec.storage_path)
            .await
            .map_err(|e| format!("读取附件文件失败: {e}"))
    }

    /// 读取文本或已解析文档附件的完整文本（自动支持 UTF-8 / GB18030）。
    pub async fn load_text(&self, rec: &AttachmentRecord) -> Result<String, String> {
        if rec.kind == "text" {
            let raw = self.read_bytes(rec).await?;
            Ok(decode_text_lossy(&raw))
        } else if rec.kind == "document" {
            let parsed_path = self.base_dir.join(format!("{}.parsed.txt", rec.id));
            tokio::fs::read_to_string(&parsed_path)
                .await
                .or_else(|_| Ok(rec.text_preview.clone()))
        } else {
            Err("图片附件不支持文本读取或检索，请直接结合视觉内容查看".to_string())
        }
    }

    /// 统计文本/文档附件行数（供 `list_attachments` 展示）。
    pub async fn count_text_lines(&self, rec: &AttachmentRecord) -> Option<usize> {
        if rec.kind == "image" {
            return None;
        }
        let text = self.load_text(rec).await.ok()?;
        Some(text.lines().count())
    }

    /// 分页读取文本或已解析文档附件（供 `read_attachment` 工具调用）。
    pub async fn read_text_slice(
        &self,
        rec: &AttachmentRecord,
        offset_line: usize,
        limit_lines: usize,
    ) -> Result<Value, String> {
        let text = self.load_text(rec).await?;

        let lines: Vec<&str> = text.lines().collect();
        let total = lines.len();
        let start = offset_line.max(1);
        let limit = limit_lines.clamp(1, 500);
        let start_idx = (start - 1).min(total);
        let end_idx = (start_idx + limit).min(total);
        let slice = lines[start_idx..end_idx].join("\n");
        Ok(json!({
            "attachment_id": rec.id,
            "filename": rec.filename,
            "kind": rec.kind,
            "total_lines": total,
            "start_line": if total == 0 { 0 } else { start_idx + 1 },
            "end_line": end_idx,
            "truncated": end_idx < total,
            "content": slice,
        }))
    }

    /// 在单个文本/文档附件内按关键词或正则检索命中行及上下文（供 `grep_attachment` 工具调用）。
    pub async fn grep_text(
        &self,
        rec: &AttachmentRecord,
        opts: &GrepOptions,
    ) -> Result<Value, String> {
        let pat = opts.pattern.trim();
        if pat.is_empty() {
            return Err("检索词 pattern 不能为空".to_string());
        }
        let expr = if opts.is_regex {
            pat.to_string()
        } else {
            regex::escape(pat)
        };
        let re = RegexBuilder::new(&expr)
            .size_limit(GREP_REGEX_SIZE_LIMIT)
            .case_insensitive(opts.case_insensitive)
            .build()
            .map_err(|e| format!("正则表达式不合法: {e}"))?;

        let text = self.load_text(rec).await?;
        let lines: Vec<&str> = text.lines().collect();
        let total_lines = lines.len();
        let start_idx = opts.line_start.max(1).saturating_sub(1).min(total_lines);
        let end_idx = opts
            .line_end
            .map(|e| e.min(total_lines))
            .unwrap_or(total_lines);
        let ctx_n = opts.context_lines.min(5);
        let max_matches = opts.max_matches.clamp(1, 100);

        let mut total_matches = 0usize;
        let mut matches = Vec::new();
        for idx in start_idx..end_idx {
            let line_str = lines[idx];
            if !re.is_match(line_str) {
                continue;
            }
            total_matches += 1;
            if opts.count_only || matches.len() >= max_matches {
                continue;
            }
            let mut item = Map::new();
            item.insert("line".into(), json!(idx + 1));
            item.insert(
                "text".into(),
                json!(clip_str(line_str, GREP_MAX_MATCH_LINE_CHARS)),
            );
            if ctx_n > 0 {
                let lo = idx.saturating_sub(ctx_n);
                let before: Vec<Value> = (lo..idx)
                    .map(|i| {
                        json!({
                            "line": i + 1,
                            "text": clip_str(lines[i], GREP_MAX_CTX_LINE_CHARS),
                        })
                    })
                    .collect();
                let hi = (idx + 1 + ctx_n).min(total_lines);
                let after: Vec<Value> = ((idx + 1)..hi)
                    .map(|i| {
                        json!({
                            "line": i + 1,
                            "text": clip_str(lines[i], GREP_MAX_CTX_LINE_CHARS),
                        })
                    })
                    .collect();
                if !before.is_empty() {
                    item.insert("before".into(), Value::Array(before));
                }
                if !after.is_empty() {
                    item.insert("after".into(), Value::Array(after));
                }
            }
            matches.push(Value::Object(item));
        }

        let mut out = Map::new();
        out.insert("attachment_id".into(), json!(rec.id));
        out.insert("filename".into(), json!(rec.filename));
        out.insert("total_lines".into(), json!(total_lines));
        out.insert("total_matches".into(), json!(total_matches));
        if !opts.count_only {
            out.insert("returned_matches".into(), json!(matches.len()));
            out.insert("truncated".into(), json!(total_matches > matches.len()));
            out.insert("matches".into(), Value::Array(matches));
        }
        Ok(Value::Object(out))
    }

    pub async fn delete_with_file(&self, rec: &AttachmentRecord) -> Result<(), String> {
        let _ = tokio::fs::remove_file(&rec.storage_path).await;
        let parsed = self.base_dir.join(format!("{}.parsed.txt", rec.id));
        let _ = tokio::fs::remove_file(&parsed).await;
        self.store
            .delete_attachment(&rec.id)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn run_ttl_cleaner(self: Arc<Self>, cancel: CancellationToken) {
        let mut ticker = tokio::time::interval(Duration::from_secs(1800));
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = ticker.tick() => {
                    if let Ok(expired) = self.store.delete_expired_attachments(Utc::now()).await {
                        for rec in expired {
                            let _ = tokio::fs::remove_file(&rec.storage_path).await;
                            let parsed = self.base_dir.join(format!("{}.parsed.txt", rec.id));
                            let _ = tokio::fs::remove_file(&parsed).await;
                        }
                    }
                }
            }
        }
    }

    async fn try_parse_document(&self, filename: &str, mime: &str, bytes: &[u8]) -> String {
        if self.doc_parser_url.is_empty() {
            return format!(
                "[文档附件 `{filename}` ({mime}) 尚未配置外部 DocumentParser（环境变量 TESTX_AI_DOC_PARSER_URL），如需解析 PDF/Office 请接入外部 HTTP 解析服务（如 MarkItDown / Docling）]"
            );
        }
        let part = reqwest::multipart::Part::bytes(bytes.to_vec())
            .file_name(filename.to_string())
            .mime_str(mime)
            .unwrap_or_else(|_| reqwest::multipart::Part::bytes(bytes.to_vec()));
        let form = reqwest::multipart::Form::new().part("file", part);
        let mut rb = self.client.post(&self.doc_parser_url).multipart(form);
        if !self.doc_parser_token.is_empty() {
            rb = rb.bearer_auth(&self.doc_parser_token);
        }
        match rb.send().await {
            Ok(resp) if resp.status().is_success() => {
                let text = resp.text().await.unwrap_or_default();
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    v.get("markdown")
                        .or_else(|| v.get("text"))
                        .or_else(|| v.get("content"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or(text)
                } else {
                    text
                }
            }
            Ok(resp) => format!("[外部文档解析器返回 HTTP {}]", resp.status().as_u16()),
            Err(e) => format!("[调用外部文档解析器失败: {e}]"),
        }
    }
}

fn sanitize_filename(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("attachment.bin")
        .trim();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    if cleaned.is_empty() {
        "attachment.bin".to_string()
    } else {
        cleaned.chars().take(180).collect()
    }
}

fn guess_mime(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "json" => "application/json",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "patch" | "diff" => "text/x-diff",
        "md" | "markdown" => "text/markdown",
        "xml" => "application/xml",
        "yaml" | "yml" => "application/yaml",
        "pdf" => "application/pdf",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "txt" | "log" | "py" | "rs" | "ts" | "tsx" | "js" | "jsx" | "sh" | "bat" | "ps1"
        | "ini" | "toml" | "cfg" | "conf" | "sql" | "html" | "css" | "go" | "java" | "c"
        | "cpp" | "h" | "hpp" | "vue" | "rb" | "php" | "properties" | "env" => "text/plain",
        _ => "application/octet-stream",
    }
}

fn classify_kind(mime: &str, ext: &str) -> &'static str {
    let lower = mime.to_ascii_lowercase();
    if lower.starts_with("image/") {
        return "image";
    }
    if lower.starts_with("text/")
        || matches!(
            lower.as_str(),
            "application/json" | "application/xml" | "application/yaml" | "application/x-yaml"
        )
        || matches!(
            ext,
            "txt"
                | "log"
                | "md"
                | "json"
                | "yaml"
                | "yml"
                | "toml"
                | "ini"
                | "cfg"
                | "conf"
                | "csv"
                | "tsv"
                | "patch"
                | "diff"
                | "xml"
                | "html"
                | "css"
                | "py"
                | "rs"
                | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "sh"
                | "bat"
                | "ps1"
                | "sql"
                | "go"
                | "java"
                | "c"
                | "cpp"
                | "h"
                | "hpp"
                | "vue"
                | "rb"
                | "php"
                | "properties"
                | "env"
        )
    {
        return "text";
    }
    "document"
}

fn decode_text_lossy(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        s.to_owned()
    } else {
        let (cow, _, _) = encoding_rs::GB18030.decode(bytes);
        cow.into_owned()
    }
}

pub(in crate::attachments) fn clip_str(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let head: String = s.chars().take(max_chars).collect();
        format!("{head}…")
    }
}

/// 轻量 Glob 匹配（支持 `*` / `**` / `?` / `{a,b}` / `[abc]`），用于附件文件名筛选。
pub fn glob_matches(pattern: &str, candidate: &str, case_insensitive: bool) -> bool {
    let pat = pattern.trim();
    if pat.is_empty() || pat == "*" || pat == "**" {
        return true;
    }
    let normalized_pat = pat.replace('\\', "/");
    let normalized_cand = candidate.replace('\\', "/");
    let has_slash = normalized_pat.contains('/');
    let regex_str = glob_to_regex(&normalized_pat, has_slash);
    if let Ok(re) = RegexBuilder::new(&regex_str)
        .size_limit(GREP_REGEX_SIZE_LIMIT)
        .case_insensitive(case_insensitive)
        .build()
    {
        if re.is_match(&normalized_cand) {
            return true;
        }
        // 无斜杠模式时同时也匹配纯文件名
        if !has_slash {
            if let Some(base) = normalized_cand.rsplit('/').next() {
                return re.is_match(base);
            }
        }
        false
    } else if case_insensitive {
        normalized_cand
            .to_ascii_lowercase()
            .contains(&normalized_pat.to_ascii_lowercase())
    } else {
        normalized_cand.contains(&normalized_pat)
    }
}

fn glob_to_regex(pattern: &str, slash_sensitive: bool) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::from("^");
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                if i + 1 < chars.len() && chars[i + 1] == '*' {
                    if i + 2 < chars.len() && chars[i + 2] == '/' {
                        out.push_str("(?:.*/)?");
                        i += 3;
                    } else {
                        out.push_str(".*");
                        i += 2;
                    }
                } else {
                    out.push_str(if slash_sensitive { "[^/]*" } else { ".*" });
                    i += 1;
                }
            }
            '?' => {
                out.push_str(if slash_sensitive { "[^/]" } else { "." });
                i += 1;
            }
            '{' => {
                if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '}') {
                    let body: String = chars[i + 1..i + 1 + rel_end].iter().collect();
                    let parts: Vec<String> = body
                        .split(',')
                        .map(|seg| regex::escape(seg.trim()))
                        .collect();
                    out.push_str("(?:");
                    out.push_str(&parts.join("|"));
                    out.push(')');
                    i += rel_end + 2;
                } else {
                    out.push_str("\\{");
                    i += 1;
                }
            }
            '[' => {
                if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == ']') {
                    let inner: String = chars[i + 1..i + 1 + rel_end].iter().collect();
                    if let Some(rest) = inner.strip_prefix('!') {
                        out.push_str("[^");
                        out.push_str(rest);
                        out.push(']');
                    } else {
                        out.push('[');
                        out.push_str(&inner);
                        out.push(']');
                    }
                    i += rel_end + 2;
                } else {
                    out.push_str("\\[");
                    i += 1;
                }
            }
            c => {
                let mut buf = [0u8; 4];
                out.push_str(&regex::escape(c.encode_utf8(&mut buf)));
                i += 1;
            }
        }
    }
    out.push('$');
    out
}
