//! 代码知识库高速只读查询引擎（SQLite 结构查询 + Tantivy 全文检索 + ripgrep 精确正则搜索 + 源码精读）。

use globset::Glob;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::sinks::UTF8;
use grep_searcher::{BinaryDetection, SearcherBuilder};
use rayon::prelude::*;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::knowledge::domain::normalize_subpath;

use super::index_schema::open_readonly_index;
use super::indexer::compile_exclude_globs;
use super::parsers::decode_source_bytes;
use super::tantivy_code::{search_code_tantivy, CodeBm25Hit};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeTreeEntry {
    pub kind: String, // "dir" | "file"
    pub name: String,
    pub path: String,
    pub file_count: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lang: String,
    #[serde(default)]
    pub lines: usize,
    #[serde(default)]
    pub bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeFileSummary {
    pub path: String,
    pub lang: String,
    pub lines: usize,
    pub bytes: usize,
    pub category: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeSymbolHit {
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    pub parent: String,
    pub base_classes: Vec<String>,
    pub signature: String,
    pub file: String,
    pub line_start: usize,
    pub line_end: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeCallerHit {
    pub file: String,
    pub caller: String,
    pub kind: String,
    pub callee: String,
    pub receiver: String,
    pub event: String,
    pub handler: String,
    pub str_literals: Vec<String>,
    pub line_start: usize,
    pub line_end: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeWidgetHit {
    pub file: String,
    pub source_kind: String,
    pub owner_class: String,
    pub var_name: String,
    pub widget_type: String,
    pub label_raw: String,
    pub label_zh: String,
    pub properties: Value,
    pub bindings: Value,
    pub line_start: usize,
    pub line_end: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeEntryHit {
    pub file: String,
    pub origin: String,
    pub owner_class: String,
    pub category: String,
    pub display_text: String,
    pub target_hint: String,
    pub target_file: String,
    pub confidence: f64,
    pub line_start: usize,
    pub line_end: usize,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeTranslationHit {
    pub file: String,
    pub context: String,
    pub source_text: String,
    pub translated: String,
    pub locale: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeGrepMatch {
    pub file: String,
    pub line: usize,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_before: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_after: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeSourceReadResult {
    pub path: String,
    pub lang: String,
    pub encoding: String,
    pub total_lines: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub truncated: bool,
    pub content: String,
    pub symbols: Vec<CodeSymbolHit>,
}

fn norm_scope(scope: Option<&str>) -> String {
    normalize_subpath(scope.unwrap_or(""))
}

fn path_in_scope(path: &str, clean_scope: &str) -> bool {
    if clean_scope.is_empty() {
        return true;
    }
    path == clean_scope || path.starts_with(&format!("{clean_scope}/"))
}

fn escape_like(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// 静态结构概览（支持整仓或指定目录 scope）。
pub fn query_overview(index_path: &Path, scope: Option<&str>) -> Result<Value, String> {
    let conn = open_readonly_index(index_path)?;
    let clean_scope = norm_scope(scope);
    let mut langs: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut cats: BTreeMap<String, usize> = BTreeMap::new();
    let mut top_dirs: BTreeMap<String, usize> = BTreeMap::new();
    let mut total_files = 0usize;
    let mut total_lines = 0usize;

    let mut stmt = conn
        .prepare("SELECT path, lang, lines, category FROM files")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?.max(0) as usize,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for (p, lang, lns, cat) in rows.flatten() {
        if !path_in_scope(&p, &clean_scope) {
            continue;
        }
        total_files += 1;
        total_lines += lns;
        let e = langs.entry(lang).or_insert((0, 0));
        e.0 += 1;
        e.1 += lns;
        *cats.entry(cat).or_insert(0) += 1;
        let rel = if clean_scope.is_empty() {
            p.as_str()
        } else {
            p.strip_prefix(&format!("{clean_scope}/")).unwrap_or(&p)
        };
        let head = if let Some((h, _)) = rel.split_once('/') {
            h.to_string()
        } else {
            ".".to_string()
        };
        *top_dirs.entry(head).or_insert(0) += 1;
    }

    let mut dir_pairs: Vec<(String, usize)> = top_dirs.into_iter().collect();
    dir_pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    dir_pairs.truncate(30);

    let (sym_cnt, widget_cnt, tr_cnt, entry_cats) = if clean_scope.is_empty() {
        let sc: i64 = conn.query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0)).unwrap_or(0);
        let wc: i64 = conn.query_row("SELECT COUNT(*) FROM ui_widgets", [], |r| r.get(0)).unwrap_or(0);
        let tc: i64 = conn.query_row("SELECT COUNT(*) FROM translations", [], |r| r.get(0)).unwrap_or(0);
        let mut ec = BTreeMap::new();
        if let Ok(mut st) = conn.prepare("SELECT category, COUNT(*) FROM entry_candidates GROUP BY category") {
            if let Ok(rs) = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) {
                for (k, v) in rs.flatten() {
                    ec.insert(k, v);
                }
            }
        }
        (sc, wc, tc, ec)
    } else {
        let like_p = format!("{}/%", escape_like(&clean_scope));
        let sc: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM symbols s JOIN files f ON s.file_id=f.file_id WHERE f.path=?1 OR f.path LIKE ?2 ESCAPE '\\'",
                params![clean_scope, like_p],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let wc: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM ui_widgets w JOIN files f ON w.file_id=f.file_id WHERE f.path=?1 OR f.path LIKE ?2 ESCAPE '\\'",
                params![clean_scope, like_p],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let tc: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM translations t JOIN files f ON t.file_id=f.file_id WHERE f.path=?1 OR f.path LIKE ?2 ESCAPE '\\'",
                params![clean_scope, like_p],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let mut ec = BTreeMap::new();
        if let Ok(mut st) = conn.prepare(
            "SELECT e.category, COUNT(*) FROM entry_candidates e JOIN files f ON e.file_id=f.file_id WHERE f.path=?1 OR f.path LIKE ?2 ESCAPE '\\' GROUP BY e.category",
        ) {
            if let Ok(rs) = st.query_map(params![clean_scope, like_p], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            }) {
                for (k, v) in rs.flatten() {
                    ec.insert(k, v);
                }
            }
        }
        (sc, wc, tc, ec)
    };

    let commit: String = conn
        .query_row("SELECT value FROM meta WHERE key='commit'", [], |r| r.get(0))
        .unwrap_or_default();

    Ok(json!({
        "scope": clean_scope,
        "commit": commit,
        "counts": {
            "files": total_files,
            "lines": total_lines,
            "symbols": sym_cnt,
            "ui_widgets": widget_cnt,
            "translations": tr_cnt,
            "entries_by_category": entry_cats,
        },
        "languages": langs.into_iter().map(|(k, (f, l))| (k, json!({ "files": f, "lines": l }))).collect::<serde_json::Map<String, Value>>(),
        "file_categories": cats,
        "top_dirs": dir_pairs.into_iter().map(|(k, v)| (k, json!(v))).collect::<serde_json::Map<String, Value>>(),
    }))
}

/// 懒加载目录树：返回指定 `dir_prefix` 下的直接子目录与直接子文件（用于前端代码浏览与 `@` 范围选择器）。
pub fn query_tree_children(index_path: &Path, dir_prefix: Option<&str>) -> Result<Vec<CodeTreeEntry>, String> {
    let conn = open_readonly_index(index_path)?;
    let prefix = norm_scope(dir_prefix);
    let prefix_slash = if prefix.is_empty() {
        String::new()
    } else {
        format!("{prefix}/")
    };

    let mut dirs: BTreeMap<String, usize> = BTreeMap::new();
    let mut files: Vec<CodeTreeEntry> = Vec::new();

    let mut stmt = conn
        .prepare("SELECT path, lang, lines, bytes FROM files ORDER BY path ASC")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?.max(0) as usize,
                r.get::<_, i64>(3)?.max(0) as usize,
            ))
        })
        .map_err(|e| e.to_string())?;

    for (path, lang, lines, bytes) in rows.flatten() {
        let rest = if prefix_slash.is_empty() {
            path.as_str()
        } else if let Some(r) = path.strip_prefix(&prefix_slash) {
            r
        } else {
            continue;
        };
        if let Some((seg, _)) = rest.split_once('/') {
            let full_dir = if prefix_slash.is_empty() {
                seg.to_string()
            } else {
                format!("{prefix_slash}{seg}")
            };
            *dirs.entry(full_dir).or_insert(0) += 1;
        } else {
            files.push(CodeTreeEntry {
                kind: "file".to_string(),
                name: rest.to_string(),
                path,
                file_count: 1,
                lang,
                lines,
                bytes,
            });
        }
    }

    let mut out: Vec<CodeTreeEntry> = dirs
        .into_iter()
        .map(|(full_path, count)| {
            let name = full_path
                .rsplit('/')
                .next()
                .unwrap_or(&full_path)
                .to_string();
            CodeTreeEntry {
                kind: "dir".to_string(),
                name,
                path: full_path,
                file_count: count,
                lang: String::new(),
                lines: 0,
                bytes: 0,
            }
        })
        .collect();
    out.extend(files);
    Ok(out)
}

/// 按路径/关键词/语言/类别筛选已索引源码文件列表。
pub fn query_files(
    index_path: &Path,
    keyword: Option<&str>,
    lang: Option<&str>,
    scope: Option<&str>,
    limit: usize,
) -> Result<(Vec<CodeFileSummary>, usize), String> {
    let conn = open_readonly_index(index_path)?;
    let clean_scope = norm_scope(scope);
    let kw = keyword.unwrap_or("").trim().to_ascii_lowercase();
    let lang_f = lang.unwrap_or("").trim().to_ascii_lowercase();
    let cap = limit.clamp(1, 500);

    let mut stmt = conn
        .prepare("SELECT path, lang, lines, bytes, category FROM files ORDER BY path ASC")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(CodeFileSummary {
                path: r.get(0)?,
                lang: r.get(1)?,
                lines: r.get::<_, i64>(2)?.max(0) as usize,
                bytes: r.get::<_, i64>(3)?.max(0) as usize,
                category: r.get(4)?,
            })
        })
        .map_err(|e| e.to_string())?;

    let mut items = Vec::new();
    let mut total = 0usize;
    for f in rows.flatten() {
        if !path_in_scope(&f.path, &clean_scope) {
            continue;
        }
        if !lang_f.is_empty() && f.lang.to_ascii_lowercase() != lang_f {
            continue;
        }
        if !kw.is_empty() && !f.path.to_ascii_lowercase().contains(&kw) {
            continue;
        }
        total += 1;
        if items.len() < cap {
            items.push(f);
        }
    }
    Ok((items, total))
}

/// 符号定义查询。
pub fn query_symbols(
    index_path: &Path,
    name: &str,
    kind: Option<&str>,
    scope: Option<&str>,
    limit: usize,
) -> Result<Vec<CodeSymbolHit>, String> {
    let conn = open_readonly_index(index_path)?;
    let clean_name = name.trim();
    if clean_name.is_empty() {
        return Ok(Vec::new());
    }
    let clean_scope = norm_scope(scope);
    let kind_f = kind.unwrap_or("").trim().to_ascii_lowercase();
    let like_pat = format!("%{}%", escape_like(clean_name));
    let cap = limit.clamp(1, 100);

    let mut stmt = conn
        .prepare(
            r#"
            SELECT s.name, s.qualified_name, s.kind, s.parent_name, s.base_classes, s.signature,
                   s.line_start, s.line_end, f.path
            FROM symbols s JOIN files f ON s.file_id = f.file_id
            WHERE s.name = ?1 OR s.qualified_name = ?1 OR s.name LIKE ?2 ESCAPE '\' OR s.qualified_name LIKE ?2 ESCAPE '\'
            ORDER BY CASE WHEN s.qualified_name = ?1 THEN 0 WHEN s.name = ?1 THEN 1 ELSE 2 END, f.path, s.line_start
            LIMIT 400
            "#,
        )
        .map_err(|e| e.to_string())?;

    let rows = stmt
        .query_map(params![clean_name, like_pat], |r| {
            let bases_s: String = r.get(4)?;
            Ok(CodeSymbolHit {
                name: r.get(0)?,
                qualified_name: r.get(1)?,
                kind: r.get(2)?,
                parent: r.get(3)?,
                base_classes: serde_json::from_str(&bases_s).unwrap_or_default(),
                signature: r.get(5)?,
                line_start: r.get::<_, i64>(6)?.max(1) as usize,
                line_end: r.get::<_, i64>(7)?.max(1) as usize,
                file: r.get(8)?,
            })
        })
        .map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    for hit in rows.flatten() {
        if !path_in_scope(&hit.file, &clean_scope) {
            continue;
        }
        if !kind_f.is_empty() && hit.kind.to_ascii_lowercase() != kind_f {
            continue;
        }
        out.push(hit);
        if out.len() >= cap {
            break;
        }
    }
    Ok(out)
}

/// 类继承层级查询（直接/间接祖先基类 + 所有子类）。
pub fn query_hierarchy(index_path: &Path, class_name: &str) -> Result<Value, String> {
    let conn = open_readonly_index(index_path)?;
    let target = class_name.trim();
    let mut bases_of: HashMap<String, Vec<String>> = HashMap::new();
    let mut children_of: HashMap<String, Vec<String>> = HashMap::new();
    let mut locs: HashMap<String, Value> = HashMap::new();

    let mut stmt = conn
        .prepare("SELECT s.name, s.base_classes, s.line_start, s.line_end, f.path FROM symbols s JOIN files f ON s.file_id = f.file_id WHERE s.kind IN ('class', 'struct', 'interface', 'trait')")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for (name, bases_s, ls, le, path) in rows.flatten() {
        let bases: Vec<String> = serde_json::from_str(&bases_s).unwrap_or_default();
        locs.entry(name.clone())
            .or_insert_with(|| json!({ "file": path, "line_start": ls, "line_end": le }));
        for b in &bases {
            children_of.entry(b.clone()).or_default().push(name.clone());
        }
        bases_of.entry(name).or_default().extend(bases);
    }

    let mut ancestors = Vec::new();
    let mut seen_a = HashSet::new();
    let mut stack = bases_of.get(target).cloned().unwrap_or_default();
    while let Some(cur) = stack.pop() {
        if !seen_a.insert(cur.clone()) {
            continue;
        }
        ancestors.push(cur.clone());
        if let Some(bs) = bases_of.get(&cur) {
            stack.extend(bs.iter().cloned());
        }
    }

    let mut descendants = Vec::new();
    let mut seen_d = HashSet::new();
    let mut queue: std::collections::VecDeque<(String, usize)> = children_of
        .get(target)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|c| (c, 1))
        .collect();
    while let Some((cur, depth)) = queue.pop_front() {
        if !seen_d.insert(cur.clone()) {
            continue;
        }
        let loc = locs.get(&cur).cloned().unwrap_or(Value::Null);
        descendants.push(json!({
            "name": cur,
            "depth": depth,
            "bases": bases_of.get(&cur).cloned().unwrap_or_default(),
            "file": loc.get("file").and_then(Value::as_str).unwrap_or(""),
            "line_start": loc.get("line_start").and_then(Value::as_i64).unwrap_or(0),
        }));
        if descendants.len() >= 200 {
            break;
        }
        if let Some(ch) = children_of.get(&cur) {
            for nxt in ch {
                if !seen_d.contains(nxt) {
                    queue.push_back((nxt.clone(), depth + 1));
                }
            }
        }
    }

    Ok(json!({
        "class": target,
        "location": locs.get(target).cloned().unwrap_or(Value::Null),
        "ancestors": ancestors,
        "descendants": descendants,
        "descendant_count": descendants.len(),
    }))
}

/// 查询调用方、信号槽连接或字符串字面量引用某符号/命令的位置。
pub fn query_callers(
    index_path: &Path,
    target: &str,
    scope: Option<&str>,
    limit: usize,
) -> Result<Vec<CodeCallerHit>, String> {
    let conn = open_readonly_index(index_path)?;
    let clean = target.trim();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    let clean_scope = norm_scope(scope);
    let like_pat = format!("%{}%", escape_like(clean));
    let cap = limit.clamp(1, 120);

    let mut stmt = conn
        .prepare(
            r#"
            SELECT e.caller_qual, e.kind, e.callee, e.receiver, e.event_name, e.handler,
                   e.str_literals, e.line_start, e.line_end, f.path
            FROM call_edges e JOIN files f ON e.file_id = f.file_id
            WHERE e.callee = ?1 OR e.handler = ?1
               OR e.callee LIKE ?2 ESCAPE '\' OR e.handler LIKE ?2 ESCAPE '\'
               OR e.str_literals LIKE ?2 ESCAPE '\'
            ORDER BY CASE WHEN e.callee = ?1 OR e.handler = ?1 THEN 0 ELSE 1 END, f.path, e.line_start
            LIMIT 400
            "#,
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![clean, like_pat], |r| {
            let lits_s: String = r.get(6)?;
            Ok(CodeCallerHit {
                caller: r.get(0)?,
                kind: r.get(1)?,
                callee: r.get(2)?,
                receiver: r.get(3)?,
                event: r.get(4)?,
                handler: r.get(5)?,
                str_literals: serde_json::from_str(&lits_s).unwrap_or_default(),
                line_start: r.get::<_, i64>(7)?.max(1) as usize,
                line_end: r.get::<_, i64>(8)?.max(1) as usize,
                file: r.get(9)?,
            })
        })
        .map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    for hit in rows.flatten() {
        if !path_in_scope(&hit.file, &clean_scope) {
            continue;
        }
        out.push(hit);
        if out.len() >= cap {
            break;
        }
    }
    Ok(out)
}

/// 前后端 API URL 关联查询（支持按关键字或目录 scope 过滤）。
pub fn query_api_links(
    index_path: &Path,
    scope: Option<&str>,
    keyword: Option<&str>,
    limit: usize,
) -> Result<Value, String> {
    let conn = open_readonly_index(index_path)?;
    let clean_scope = norm_scope(scope);
    let kw = keyword.unwrap_or("").trim().to_ascii_lowercase();
    let cap = limit.clamp(1, 120);

    let mut routes_by_key: HashMap<String, Vec<Value>> = HashMap::new();
    let mut routes_by_url: HashMap<String, Vec<Value>> = HashMap::new();
    let mut all_routes: Vec<Value> = Vec::new();

    {
        let mut stmt = conn
            .prepare("SELECT e.callee, e.event_name, e.handler, e.str_literals, e.line_start, f.path FROM call_edges e JOIN files f ON e.file_id = f.file_id WHERE e.kind = 'api_route' ORDER BY f.path, e.line_start")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for (callee, method, handler, lits_s, line, path) in rows.flatten() {
            let lits: Vec<String> = serde_json::from_str(&lits_s).unwrap_or_default();
            let url = lits.first().cloned().unwrap_or_default();
            let item = json!({
                "file": path,
                "line": line,
                "method": method,
                "url": url,
                "handler": handler,
            });
            routes_by_key.entry(callee).or_default().push(item.clone());
            if !url.is_empty() {
                routes_by_url.entry(url.clone()).or_default().push(item.clone());
            }
            if path_in_scope(&path, &clean_scope)
                && (kw.is_empty()
                    || url.to_ascii_lowercase().contains(&kw)
                    || handler.to_ascii_lowercase().contains(&kw)
                    || path.to_ascii_lowercase().contains(&kw))
                && all_routes.len() < cap
            {
                all_routes.push(item);
            }
        }
    }

    let mut links = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT e.caller_qual, e.callee, e.event_name, e.handler, e.line_start, f.path FROM call_edges e JOIN files f ON e.file_id = f.file_id WHERE e.kind = 'api_call' ORDER BY f.path, e.line_start")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for (caller, callee, method, url, line, path) in rows.flatten() {
            if !path_in_scope(&path, &clean_scope) {
                continue;
            }
            if !kw.is_empty()
                && !url.to_ascii_lowercase().contains(&kw)
                && !path.to_ascii_lowercase().contains(&kw)
            {
                continue;
            }
            let targets = routes_by_key
                .get(&callee)
                .or_else(|| routes_by_url.get(&url))
                .cloned()
                .unwrap_or_default();
            links.push(json!({
                "frontend_file": path,
                "frontend_line": line,
                "caller": caller,
                "method": method,
                "url": url,
                "backend_targets": targets,
            }));
            if links.len() >= cap {
                break;
            }
        }
    }

    Ok(json!({
        "frontend_to_backend_links": links,
        "backend_routes": all_routes,
    }))
}

/// 查询静态 UI 控件及参数边界约束（支持按类名、文件路径、中英文标签或控件名搜索）。
pub fn query_widgets(
    index_path: &Path,
    owner: Option<&str>,
    scope: Option<&str>,
    query: Option<&str>,
    limit: usize,
) -> Result<Vec<CodeWidgetHit>, String> {
    let conn = open_readonly_index(index_path)?;
    let clean_scope = norm_scope(scope);
    let owner_f = owner.unwrap_or("").trim().to_ascii_lowercase();
    let q_f = query.unwrap_or("").trim().to_ascii_lowercase();
    let cap = limit.clamp(1, 200);

    let mut stmt = conn
        .prepare(
            "SELECT w.source_kind, w.owner_class, w.var_name, w.widget_type, w.label_raw, w.label_zh, w.properties, w.bindings, w.line_start, w.line_end, f.path FROM ui_widgets w JOIN files f ON w.file_id = f.file_id ORDER BY f.path, w.line_start",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            let props_s: String = r.get(6)?;
            let binds_s: String = r.get(7)?;
            Ok(CodeWidgetHit {
                source_kind: r.get(0)?,
                owner_class: r.get(1)?,
                var_name: r.get(2)?,
                widget_type: r.get(3)?,
                label_raw: r.get(4)?,
                label_zh: r.get(5)?,
                properties: serde_json::from_str(&props_s).unwrap_or_else(|_| json!({})),
                bindings: serde_json::from_str(&binds_s).unwrap_or_else(|_| json!([])),
                line_start: r.get::<_, i64>(8)?.max(1) as usize,
                line_end: r.get::<_, i64>(9)?.max(1) as usize,
                file: r.get(10)?,
            })
        })
        .map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    for w in rows.flatten() {
        if !path_in_scope(&w.file, &clean_scope) {
            continue;
        }
        if !owner_f.is_empty()
            && !w.owner_class.to_ascii_lowercase().contains(&owner_f)
            && !w.file.to_ascii_lowercase().contains(&owner_f)
        {
            continue;
        }
        if !q_f.is_empty() {
            let props_str = w.properties.to_string().to_ascii_lowercase();
            let hit = w.label_zh.to_ascii_lowercase().contains(&q_f)
                || w.label_raw.to_ascii_lowercase().contains(&q_f)
                || w.var_name.to_ascii_lowercase().contains(&q_f)
                || w.widget_type.to_ascii_lowercase().contains(&q_f)
                || w.owner_class.to_ascii_lowercase().contains(&q_f)
                || props_str.contains(&q_f);
            if !hit {
                continue;
            }
        }
        out.push(w);
        if out.len() >= cap {
            break;
        }
    }
    Ok(out)
}

/// 查询功能入口候选（菜单、工具栏、Ribbon、快捷键、命令注册、页面路由、API 路由）。
pub fn query_entries(
    index_path: &Path,
    scope: Option<&str>,
    category: Option<&str>,
    query: Option<&str>,
    limit: usize,
) -> Result<Vec<CodeEntryHit>, String> {
    let conn = open_readonly_index(index_path)?;
    let clean_scope = norm_scope(scope);
    let cat_f = category.unwrap_or("").trim().to_ascii_lowercase();
    let q_f = query.unwrap_or("").trim().to_ascii_lowercase();
    let cap = limit.clamp(1, 200);

    let mut stmt = conn
        .prepare(
            "SELECT e.origin, e.owner_class, e.category, e.display_text, e.target_hint, e.target_file, e.confidence, e.line_start, e.line_end, e.snippet, f.path FROM entry_candidates e JOIN files f ON e.file_id = f.file_id ORDER BY e.confidence DESC, f.path, e.line_start",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(CodeEntryHit {
                origin: r.get(0)?,
                owner_class: r.get(1)?,
                category: r.get(2)?,
                display_text: r.get(3)?,
                target_hint: r.get(4)?,
                target_file: r.get(5)?,
                confidence: r.get(6)?,
                line_start: r.get::<_, i64>(7)?.max(1) as usize,
                line_end: r.get::<_, i64>(8)?.max(1) as usize,
                snippet: r.get(9)?,
                file: r.get(10)?,
            })
        })
        .map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    for item in rows.flatten() {
        if !path_in_scope(&item.file, &clean_scope) {
            continue;
        }
        if !cat_f.is_empty() && item.category.to_ascii_lowercase() != cat_f {
            continue;
        }
        if cat_f.is_empty() && item.category == "dialog_control" {
            continue;
        }
        if !q_f.is_empty() {
            let hit = item.display_text.to_ascii_lowercase().contains(&q_f)
                || item.target_hint.to_ascii_lowercase().contains(&q_f)
                || item.owner_class.to_ascii_lowercase().contains(&q_f)
                || item.snippet.to_ascii_lowercase().contains(&q_f);
            if !hit {
                continue;
            }
        }
        out.push(item);
        if out.len() >= cap {
            break;
        }
    }
    Ok(out)
}

/// 双向中英文翻译反查（从中文界面词反查 Qt `.ts` / i18n 英文原文及所属上下文类，反之亦然）。
pub fn query_translations(
    index_path: &Path,
    query: &str,
    limit: usize,
) -> Result<Vec<CodeTranslationHit>, String> {
    let conn = open_readonly_index(index_path)?;
    let clean = query.trim();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    let like_pat = format!("%{}%", escape_like(clean));
    let cap = limit.clamp(1, 120) as i64;

    let mut stmt = conn
        .prepare(
            r#"
            SELECT t.context, t.source_text, t.translated, t.locale, t.line, f.path
            FROM translations t JOIN files f ON t.file_id = f.file_id
            WHERE t.translated LIKE ?1 ESCAPE '\' OR t.source_text LIKE ?1 ESCAPE '\' OR t.context LIKE ?1 ESCAPE '\'
            ORDER BY CASE WHEN t.translated = ?2 OR t.source_text = ?2 THEN 0 ELSE 1 END, LENGTH(t.translated), f.path
            LIMIT ?3
            "#,
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![like_pat, clean, cap], |r| {
            Ok(CodeTranslationHit {
                context: r.get(0)?,
                source_text: r.get(1)?,
                translated: r.get(2)?,
                locale: r.get(3)?,
                line: r.get::<_, i64>(4)?.max(1) as usize,
                file: r.get(5)?,
            })
        })
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

/// ripgrep 内核（`grep-searcher` + `grep-regex` + `rayon`）并行精确/正则代码搜索。
#[allow(clippy::too_many_arguments)]
pub fn search_code_grep(
    snapshot_dir: &Path,
    index_path: &Path,
    subpath: &str,
    exclude_globs: &[String],
    pattern: &str,
    is_regex: bool,
    case_sensitive: bool,
    scope: Option<&str>,
    file_glob: Option<&str>,
    context_lines: usize,
    max_matches: usize,
) -> Result<(Vec<CodeGrepMatch>, bool), String> {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return Err("搜索关键词不能为空".to_string());
    }
    if !snapshot_dir.is_dir() {
        return Err("源码快照尚未就绪，请先同步仓库".to_string());
    }

    let mut builder = RegexMatcherBuilder::new();
    builder
        .case_insensitive(!case_sensitive)
        .fixed_strings(!is_regex);
    let matcher = builder
        .build(trimmed)
        .map_err(|e| format!("正则表达式不合法: {e}"))?;

    let clean_scope = norm_scope(scope);
    let norm_sub = normalize_subpath(subpath);
    let excludes = compile_exclude_globs(exclude_globs);
    let glob_matcher = file_glob
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|g| {
            let pat = if g.contains('/') || g.starts_with("**") {
                g.to_string()
            } else {
                format!("**/{g}")
            };
            Glob::new(&pat)
                .map(|gb| gb.compile_matcher())
                .map_err(|e| format!("文件过滤 glob `{g}` 不合法: {e}"))
        })
        .transpose()?;

    // 优先使用 SQLite 已索引的文件清单（避免反复遍历忽略目录与二进制文件）
    let mut candidate_paths: Vec<String> = Vec::new();
    if let Ok(conn) = open_readonly_index(index_path) {
        if let Ok(mut stmt) = conn.prepare("SELECT path FROM files ORDER BY path ASC") {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                for p in rows.flatten() {
                    if !path_in_scope(&p, &clean_scope) {
                        continue;
                    }
                    if !norm_sub.is_empty() && !path_in_scope(&p, &norm_sub) {
                        continue;
                    }
                    if excludes.is_match(&p) {
                        continue;
                    }
                    if let Some(ref gm) = glob_matcher {
                        if !gm.is_match(&p) {
                            continue;
                        }
                    }
                    candidate_paths.push(p);
                }
            }
        }
    }

    let cap = max_matches.clamp(1, 200);
    let ctx_lines = context_lines.min(5);
    let per_file_cap = 15usize;

    let per_file_results: Vec<Vec<CodeGrepMatch>> = candidate_paths
        .par_iter()
        .filter_map(|rel| {
            let full = snapshot_dir.join(rel);
            let raw = fs::read(&full).ok()?;
            let (decoded, _) = decode_source_bytes(&raw);
            let all_lines: Vec<&str> = if ctx_lines > 0 {
                decoded.lines().collect()
            } else {
                Vec::new()
            };

            let mut searcher = SearcherBuilder::new()
                .binary_detection(BinaryDetection::quit(b'\x00'))
                .line_number(true)
                .build();
            let mut local_hits = Vec::new();
            let _ = searcher.search_slice(
                &matcher,
                decoded.as_bytes(),
                UTF8(|lnum, line| {
                    let ln = lnum as usize;
                    let text = line.trim_end_matches(['\r', '\n']);
                    let mut before = Vec::new();
                    let mut after = Vec::new();
                    if ctx_lines > 0 && ln >= 1 && ln <= all_lines.len() {
                        let lo = ln.saturating_sub(1 + ctx_lines);
                        let hi = (ln - 1).min(all_lines.len());
                        for l in &all_lines[lo..hi] {
                            before.push(l.chars().take(240).collect());
                        }
                        let a_lo = ln.min(all_lines.len());
                        let a_hi = (ln + ctx_lines).min(all_lines.len());
                        for l in &all_lines[a_lo..a_hi] {
                            after.push(l.chars().take(240).collect());
                        }
                    }
                    local_hits.push(CodeGrepMatch {
                        file: rel.clone(),
                        line: ln,
                        text: text.chars().take(320).collect(),
                        context_before: before,
                        context_after: after,
                    });
                    Ok(local_hits.len() < per_file_cap)
                }),
            );
            if local_hits.is_empty() {
                None
            } else {
                Some(local_hits)
            }
        })
        .collect();

    let mut flat = Vec::new();
    let mut truncated = false;
    for group in per_file_results {
        for hit in group {
            if flat.len() >= cap {
                truncated = true;
                break;
            }
            flat.push(hit);
        }
        if truncated {
            break;
        }
    }
    Ok((flat, truncated))
}

/// 包装 Tantivy 代码 BM25 检索，供服务层统一调用。
pub fn search_code_bm25(
    tantivy_dir: &Path,
    query: &str,
    scope: Option<&str>,
    lang: Option<&str>,
    limit: usize,
) -> Result<Vec<CodeBm25Hit>, String> {
    search_code_tantivy(tantivy_dir, query, scope, lang, limit)
}

/// 校验并解析快照内的安全源码路径（防止目录穿越）。
fn resolve_snapshot_file(snapshot_dir: &Path, rel_path: &str) -> Result<(String, PathBuf), String> {
    let norm = rel_path
        .trim()
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_string();
    if norm.is_empty() {
        return Err("文件路径不能为空".to_string());
    }
    let mut joined = snapshot_dir.to_path_buf();
    for comp in Path::new(&norm).components() {
        match comp {
            Component::Normal(seg) => joined.push(seg),
            Component::CurDir => {}
            _ => return Err("非法源码文件路径".to_string()),
        }
    }
    if !joined.is_file() {
        return Err(format!("源码文件 `{norm}` 不存在"));
    }
    Ok((norm, joined))
}

/// 按行范围精读源码，并返回当前文件的符号大纲（用于 AI 精读与前端右侧代码预览）。
pub fn read_source_file(
    snapshot_dir: &Path,
    index_path: &Path,
    rel_path: &str,
    start_line: usize,
    end_line: Option<usize>,
    max_lines: usize,
) -> Result<CodeSourceReadResult, String> {
    let (norm, full) = resolve_snapshot_file(snapshot_dir, rel_path)?;
    let raw = fs::read(&full).map_err(|e| format!("读取源码文件失败: {e}"))?;
    let (text, encoding) = decode_source_bytes(&raw);
    let all_lines: Vec<&str> = text.lines().collect();
    let total_lines = all_lines.len();

    let cap = max_lines.clamp(1, 600);
    let ls = start_line.max(1).min(total_lines.max(1));
    let requested_end = end_line.unwrap_or(ls + cap - 1).max(ls);
    let le = requested_end.min(ls + cap - 1).min(total_lines.max(1));
    let truncated = le < total_lines;

    let content = if total_lines == 0 {
        String::new()
    } else {
        all_lines[(ls - 1)..le].join("\n")
    };

    let mut lang = String::new();
    let mut symbols = Vec::new();
    if let Ok(conn) = open_readonly_index(index_path) {
        lang = conn
            .query_row("SELECT lang FROM files WHERE path = ?1", params![norm], |r| {
                r.get(0)
            })
            .unwrap_or_default();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT s.name, s.qualified_name, s.kind, s.parent_name, s.base_classes, s.signature, s.line_start, s.line_end FROM symbols s JOIN files f ON s.file_id = f.file_id WHERE f.path = ?1 ORDER BY s.line_start ASC LIMIT 200",
        ) {
            if let Ok(rows) = stmt.query_map(params![norm], |r| {
                let bases_s: String = r.get(4)?;
                Ok(CodeSymbolHit {
                    name: r.get(0)?,
                    qualified_name: r.get(1)?,
                    kind: r.get(2)?,
                    parent: r.get(3)?,
                    base_classes: serde_json::from_str(&bases_s).unwrap_or_default(),
                    signature: r.get(5)?,
                    line_start: r.get::<_, i64>(6)?.max(1) as usize,
                    line_end: r.get::<_, i64>(7)?.max(1) as usize,
                    file: norm.clone(),
                })
            }) {
                symbols = rows.flatten().collect();
            }
        }
    }

    Ok(CodeSourceReadResult {
        path: norm,
        lang,
        encoding: encoding.to_string(),
        total_lines,
        start_line: ls,
        end_line: le,
        truncated,
        content,
        symbols,
    })
}
