//! 代码知识库专用 Tantivy BM25 全文/标识符/中文字面量检索引擎：
//! - 自定义 `CodeTokenizer`：同时保留完整标识符（如 `QDoubleSpinBox`、`ERR_TIMEOUT_504`）与按驼峰/下划线/`::` 拆分的子词条，
//!   并对中文注释和界面字符串字面量走 `jieba-rs` 搜索模式分词；
//! - 每个代码知识库独立目录 `<repo_dir>/kb_indexes/<kb_id>/tantivy/`，支持全量原子重建与按 `path` 增量更新。

use jieba_rs::{Jieba, TokenizeMode};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::OnceLock;
use tantivy::collector::TopDocs;
use tantivy::query::{BooleanQuery, BoostQuery, Occur, Query, TermQuery};
use tantivy::schema::{
    Field, IndexRecordOption, Schema, TextFieldIndexing, TextOptions, Value as TantivyValue,
    STORED, STRING,
};
use tantivy::tokenizer::{Token, TokenStream, Tokenizer};
use tantivy::{doc, Index, ReloadPolicy, TantivyDocument, Term};

const CODE_TOKENIZER_NAME: &str = "code_jieba";

fn shared_jieba() -> &'static Jieba {
    static JIEBA: OnceLock<Jieba> = OnceLock::new();
    JIEBA.get_or_init(Jieba::new)
}

#[derive(Clone, Default)]
pub struct CodeTokenizer;

pub struct CodeTokenStream {
    tokens: Vec<Token>,
    index: usize,
}

impl TokenStream for CodeTokenStream {
    fn advance(&mut self) -> bool {
        if self.index < self.tokens.len() {
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn token(&self) -> &Token {
        &self.tokens[self.index - 1]
    }

    fn token_mut(&mut self) -> &mut Token {
        &mut self.tokens[self.index - 1]
    }
}

impl Tokenizer for CodeTokenizer {
    type TokenStream<'a> = CodeTokenStream;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> Self::TokenStream<'a> {
        let tokens = tokenize_code_text(text);
        CodeTokenStream { tokens, index: 0 }
    }
}

fn split_camel_case(ident: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let chars: Vec<char> = ident.chars().collect();
    if chars.len() < 2 {
        return parts;
    }
    let mut start = 0usize;
    for i in 1..chars.len() {
        let prev = chars[i - 1];
        let cur = chars[i];
        let next = chars.get(i + 1).copied();
        let boundary = (prev.is_ascii_lowercase() && cur.is_ascii_uppercase())
            || (prev.is_ascii_uppercase()
                && cur.is_ascii_uppercase()
                && next.is_some_and(|n| n.is_ascii_lowercase()))
            || (prev.is_ascii_alphabetic() && cur.is_ascii_digit())
            || (prev.is_ascii_digit() && cur.is_ascii_alphabetic());
        if boundary {
            let sub: String = chars[start..i].iter().collect();
            if sub.len() >= 2 {
                parts.push(sub.to_ascii_lowercase());
            }
            start = i;
        }
    }
    let tail: String = chars[start..].iter().collect();
    if tail.len() >= 2 && start > 0 {
        parts.push(tail.to_ascii_lowercase());
    }
    parts
}

/// 代码感知中英文混合分词：
/// - 提取完整标识符与路径片段（保留原完整词的小写形式 + 按 `_`/`-`/`.`/camelCase 拆出的子词）；
/// - 对包含汉字的片段用 `jieba-rs` 搜索模式细粒度分词。
pub fn tokenize_code_text(text: &str) -> Vec<Token> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity((text.len() / 5).min(4096));
    let mut pos: usize = 0;

    // 1. 提取 ASCII 标识符 / 错误码 / 路径词条并做 camelCase + snake_case 拆分
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-' | b'.'))
            {
                i += 1;
            }
            let raw = &text[start..i];
            let trimmed = raw.trim_matches(|c: char| !c.is_ascii_alphanumeric());
            if trimmed.len() >= 2 && trimmed.len() <= 120 {
                let lower = trimmed.to_ascii_lowercase();
                out.push(Token {
                    offset_from: start,
                    offset_to: i,
                    position: pos,
                    text: lower.clone(),
                    position_length: 1,
                });
                if trimmed.contains('_') || trimmed.contains('-') || trimmed.contains('.') {
                    for sub in trimmed.split(['_', '-', '.']) {
                        if sub.len() >= 2 {
                            let sl = sub.to_ascii_lowercase();
                            if sl != lower {
                                out.push(Token {
                                    offset_from: start,
                                    offset_to: i,
                                    position: pos,
                                    text: sl,
                                    position_length: 1,
                                });
                            }
                            for cc in split_camel_case(sub) {
                                if cc != lower {
                                    out.push(Token {
                                        offset_from: start,
                                        offset_to: i,
                                        position: pos,
                                        text: cc,
                                        position_length: 1,
                                    });
                                }
                            }
                        }
                    }
                } else {
                    for cc in split_camel_case(trimmed) {
                        if cc != lower {
                            out.push(Token {
                                offset_from: start,
                                offset_to: i,
                                position: pos,
                                text: cc,
                                position_length: 1,
                            });
                        }
                    }
                }
                pos += 1;
            }
        } else {
            i += 1;
        }
    }

    // 2. 仅当文本包含非 ASCII 字符（如中文注释/界面文案/翻译）时调用 jieba-rs 分词
    if text.bytes().any(|b| b >= 0x80) {
        let mut cjk_buf = String::new();
        for ch in text.chars() {
            if ('\u{4E00}'..='\u{9FFF}').contains(&ch) || ('\u{3400}'..='\u{4DBF}').contains(&ch) {
                cjk_buf.push(ch);
            } else if !cjk_buf.is_empty() {
                cjk_buf.push(' ');
            }
        }
        if !cjk_buf.trim().is_empty() {
            for jt in shared_jieba().tokenize(&cjk_buf, TokenizeMode::Search, true) {
                let w = jt.word.trim();
                if !w.is_empty() {
                    out.push(Token {
                        offset_from: 0,
                        offset_to: 0,
                        position: pos,
                        text: w.to_string(),
                        position_length: 1,
                    });
                    pos += 1;
                }
            }
        }
    }

    out
}

#[derive(Clone, Copy)]
struct CodeFields {
    path: Field,
    path_text: Field,
    lang: Field,
    category: Field,
    symbols: Field,
    strings: Field,
    content: Field,
}

fn build_code_schema() -> (Schema, CodeFields) {
    let mut sb = Schema::builder();
    let code_text = TextOptions::default().set_indexing_options(
        TextFieldIndexing::default()
            .set_tokenizer(CODE_TOKENIZER_NAME)
            .set_index_option(IndexRecordOption::WithFreqs),
    );
    let path = sb.add_text_field("path", STRING | STORED);
    let path_text = sb.add_text_field("path_text", code_text.clone());
    let lang = sb.add_text_field("lang", STRING | STORED);
    let category = sb.add_text_field("category", STRING | STORED);
    let symbols = sb.add_text_field("symbols", code_text.clone());
    let strings = sb.add_text_field("strings", code_text.clone());
    let content = sb.add_text_field("content", code_text);
    (
        sb.build(),
        CodeFields {
            path,
            path_text,
            lang,
            category,
            symbols,
            strings,
            content,
        },
    )
}

#[derive(Debug, Clone)]
pub struct CodeIndexDoc {
    pub path: String,
    pub lang: String,
    pub category: String,
    pub symbols_text: String,
    pub strings_text: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeBm25Hit {
    pub path: String,
    pub lang: String,
    pub category: String,
    pub score: f64,
}

fn open_or_create_index(dir: &Path, recreate: bool) -> Result<(Index, CodeFields), String> {
    if recreate && dir.exists() {
        let _ = std::fs::remove_dir_all(dir);
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("创建代码 Tantivy 目录失败: {e}"))?;
    let (schema, fields) = build_code_schema();
    let index = if recreate || !dir.join("meta.json").is_file() {
        Index::create_in_dir(dir, schema).map_err(|e| format!("初始化代码 Tantivy 索引失败: {e}"))?
    } else {
        Index::open_in_dir(dir).map_err(|e| format!("打开代码 Tantivy 索引失败: {e}"))?
    };
    index
        .tokenizers()
        .register(CODE_TOKENIZER_NAME, CodeTokenizer);
    Ok((index, fields))
}

pub fn rebuild_code_tantivy(dir: &Path, docs: &[CodeIndexDoc]) -> Result<(), String> {
    let (index, fields) = open_or_create_index(dir, true)?;
    let mut writer = index
        .writer(64 * 1024 * 1024)
        .map_err(|e| format!("创建代码 Tantivy 写入器失败: {e}"))?;
    for d in docs {
        let content_capped: &str = if d.content.len() > 256 * 1024 {
            let mut end = 256 * 1024;
            while end > 0 && !d.content.is_char_boundary(end) {
                end -= 1;
            }
            &d.content[..end]
        } else {
            &d.content
        };
        writer
            .add_document(doc!(
                fields.path => d.path.as_str(),
                fields.path_text => d.path.as_str(),
                fields.lang => d.lang.as_str(),
                fields.category => d.category.as_str(),
                fields.symbols => d.symbols_text.as_str(),
                fields.strings => d.strings_text.as_str(),
                fields.content => content_capped,
            ))
            .map_err(|e| format!("写入代码 Tantivy 文档失败: {e}"))?;
    }
    writer
        .commit()
        .map_err(|e| format!("提交代码 Tantivy 索引失败: {e}"))?;
    Ok(())
}

pub fn update_code_tantivy_incremental(
    dir: &Path,
    delete_paths: &[String],
    upsert_docs: &[CodeIndexDoc],
) -> Result<(), String> {
    let (index, fields) = open_or_create_index(dir, false)?;
    let mut writer = index
        .writer(32 * 1024 * 1024)
        .map_err(|e| format!("创建增量 Tantivy 写入器失败: {e}"))?;
    for p in delete_paths {
        writer.delete_term(Term::from_field_text(fields.path, p));
    }
    for d in upsert_docs {
        writer.delete_term(Term::from_field_text(fields.path, &d.path));
        let content_capped: &str = if d.content.len() > 256 * 1024 {
            let mut end = 256 * 1024;
            while end > 0 && !d.content.is_char_boundary(end) {
                end -= 1;
            }
            &d.content[..end]
        } else {
            &d.content
        };
        writer
            .add_document(doc!(
                fields.path => d.path.as_str(),
                fields.path_text => d.path.as_str(),
                fields.lang => d.lang.as_str(),
                fields.category => d.category.as_str(),
                fields.symbols => d.symbols_text.as_str(),
                fields.strings => d.strings_text.as_str(),
                fields.content => content_capped,
            ))
            .map_err(|e| format!("增量写入代码 Tantivy 文档失败: {e}"))?;
    }
    writer
        .commit()
        .map_err(|e| format!("提交增量 Tantivy 索引失败: {e}"))?;
    Ok(())
}

pub fn search_code_tantivy(
    dir: &Path,
    query: &str,
    scope: Option<&str>,
    lang_filter: Option<&str>,
    limit: usize,
) -> Result<Vec<CodeBm25Hit>, String> {
    if !dir.join("meta.json").is_file() {
        return Err("代码全文索引尚未构建，请先同步仓库".to_string());
    }
    let tokens = tokenize_code_text(query);
    if tokens.is_empty() {
        return Ok(Vec::new());
    }
    let (index, fields) = open_or_create_index(dir, false)?;
    let reader = index
        .reader_builder()
        .reload_policy(ReloadPolicy::Manual)
        .try_into()
        .map_err(|e| format!("创建代码 Tantivy 读取器失败: {e}"))?;
    let searcher = reader.searcher();

    let mut term_clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for tok in tokens {
        if !seen.insert(tok.text.clone()) {
            continue;
        }
        let t_sym = Term::from_field_text(fields.symbols, &tok.text);
        let t_str = Term::from_field_text(fields.strings, &tok.text);
        let t_path = Term::from_field_text(fields.path_text, &tok.text);
        let t_body = Term::from_field_text(fields.content, &tok.text);
        let per_term = BooleanQuery::new(vec![
            (
                Occur::Should,
                Box::new(BoostQuery::new(
                    Box::new(TermQuery::new(t_sym, IndexRecordOption::WithFreqs)),
                    3.0,
                )),
            ),
            (
                Occur::Should,
                Box::new(BoostQuery::new(
                    Box::new(TermQuery::new(t_str, IndexRecordOption::WithFreqs)),
                    2.5,
                )),
            ),
            (
                Occur::Should,
                Box::new(BoostQuery::new(
                    Box::new(TermQuery::new(t_path, IndexRecordOption::WithFreqs)),
                    2.0,
                )),
            ),
            (
                Occur::Should,
                Box::new(TermQuery::new(t_body, IndexRecordOption::WithFreqs)),
            ),
        ]);
        term_clauses.push((Occur::Should, Box::new(per_term)));
    }

    let mut root_clauses: Vec<(Occur, Box<dyn Query>)> =
        vec![(Occur::Must, Box::new(BooleanQuery::new(term_clauses)))];

    if let Some(lang) = lang_filter.map(str::trim).filter(|s| !s.is_empty()) {
        root_clauses.push((
            Occur::Must,
            Box::new(TermQuery::new(
                Term::from_field_text(fields.lang, lang),
                IndexRecordOption::Basic,
            )),
        ));
    }

    let clean_scope = scope
        .unwrap_or("")
        .trim()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    let fetch_limit = if clean_scope.is_empty() {
        limit.clamp(1, 100)
    } else {
        (limit.clamp(1, 100) * 6).min(600)
    };

    let top = searcher
        .search(&BooleanQuery::new(root_clauses), &TopDocs::with_limit(fetch_limit))
        .map_err(|e| format!("代码 Tantivy 检索失败: {e}"))?;

    let mut hits = Vec::new();
    for (score, addr) in top {
        let Ok(doc) = searcher.doc::<TantivyDocument>(addr) else {
            continue;
        };
        let path = doc
            .get_first(fields.path)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if !clean_scope.is_empty()
            && path != clean_scope
            && !path.starts_with(&format!("{clean_scope}/"))
        {
            continue;
        }
        let lang = doc
            .get_first(fields.lang)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let category = doc
            .get_first(fields.category)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        hits.push(CodeBm25Hit {
            path,
            lang,
            category,
            score: score as f64,
        });
        if hits.len() >= limit.clamp(1, 100) {
            break;
        }
    }
    Ok(hits)
}
