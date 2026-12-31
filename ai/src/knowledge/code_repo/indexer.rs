//! 双引擎代码索引构建器（SQLite 结构索引 + Tantivy 代码全文索引）：
//! - 基于 `rayon` 多核并行扫描与解析，扛住百万～千万行级代码仓库；
//! - 两遍 C++/Qt 解析（先头文件收类继承与成员控件表，再源文件还原手写 Qt/Qtitan 控件）+ `tree-sitter` 多语言 AST；
//! - 后处理完成：类继承传递闭包（区分顶层窗口入口与对话框控件）、`.ts`/i18n 中文翻译回填、符号/命令/API 路由目标文件 JOIN；
//! - 支持基于 `git diff` 的增量更新，变动过大时自动平滑回退全量并行构建。

use chrono::Utc;
use globset::{Glob, GlobSet, GlobSetBuilder};
use rayon::prelude::*;
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::knowledge::domain::{normalize_subpath, KbCodeIndexStats, KbCodeLangStat};

use super::git::GitFileChange;
use super::index_schema::{
    create_writable_index, finalize_writable_index, open_writable_existing, read_index_meta,
    CODE_INDEX_SCHEMA_VERSION,
};
use super::parsers::{
    classify_file, cpp_qt, decode_source_bytes, detect_language, is_binary_bytes,
    is_cpp_header_ext, treesitter_ast, web_backend, ParsedFile,
};
use super::tantivy_code::{
    rebuild_code_tantivy, update_code_tantivy_incremental, CodeIndexDoc,
};

const MAX_INDEX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const INCREMENTAL_MAX_CHANGED_FILES: usize = 400;

const SKIP_DIRS: &[&str] = &[
    ".git",
    ".svn",
    ".hg",
    "node_modules",
    "third_party",
    "thirdparty",
    "3rdparty",
    "vendor",
    "external",
    "extern",
    "build",
    "dist",
    "out",
    "target",
    "generated",
    "gen",
    "__pycache__",
    ".idea",
    ".vs",
    "venv",
    "env",
    "site-packages",
    "dist-packages",
    "uploads",
    "downloads",
    "coverage",
    "tmp",
    ".next",
    ".nuxt",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
];

pub fn kb_index_root(repo_root: &Path, kb_id: &str) -> PathBuf {
    repo_root.join("kb_indexes").join(kb_id)
}

pub fn kb_sqlite_path(repo_root: &Path, kb_id: &str) -> PathBuf {
    kb_index_root(repo_root, kb_id).join("index.sqlite")
}

pub fn kb_tantivy_dir(repo_root: &Path, kb_id: &str) -> PathBuf {
    kb_index_root(repo_root, kb_id).join("tantivy")
}

pub fn is_skipped_dir_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    SKIP_DIRS.contains(&low.as_str())
        || low.ends_with("-venv")
        || low.ends_with("_venv")
        || low.ends_with(".egg-info")
        || low.starts_with("venv-")
        || low.starts_with("venv_")
        || (name.starts_with('.') && name != ".github")
}

pub fn compile_exclude_globs(patterns: &[String]) -> GlobSet {
    let mut builder = GlobSetBuilder::new();
    for raw in patterns {
        let p = raw.trim().replace('\\', "/");
        if p.is_empty() {
            continue;
        }
        if let Ok(g) = Glob::new(&p) {
            builder.add(g);
        }
        // 目录型规则便捷展开（如 `legacy` 同时匹配 `legacy/**`）
        if !p.contains('*') && !p.ends_with('/') {
            if let Ok(g) = Glob::new(&format!("{p}/**")) {
                builder.add(g);
            }
        }
    }
    builder.build().unwrap_or_else(|_| GlobSet::empty())
}

fn collect_eligible_files(
    snapshot_dir: &Path,
    subpath: &str,
    excludes: &GlobSet,
) -> Vec<(String, PathBuf)> {
    let norm_sub = normalize_subpath(subpath);
    let walk_root = if norm_sub.is_empty() {
        snapshot_dir.to_path_buf()
    } else {
        snapshot_dir.join(&norm_sub)
    };
    if !walk_root.is_dir() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut stack = vec![walk_root];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let Ok(rel_os) = path.strip_prefix(snapshot_dir) else {
                continue;
            };
            let rel = rel_os.to_string_lossy().replace('\\', "/");
            if excludes.is_match(&rel) {
                continue;
            }
            if ft.is_dir() {
                if !is_skipped_dir_name(&name) {
                    stack.push(path);
                }
            } else if ft.is_file() {
                out.push((rel, path));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

struct LoadedFile {
    rel_path: String,
    lang: String,
    category: &'static str,
    lines: usize,
    bytes: usize,
    sha1: String,
    text: String,
    is_cpp_header: bool,
}

fn load_single_file(rel_path: String, full_path: PathBuf) -> Option<LoadedFile> {
    let meta = fs::metadata(&full_path).ok()?;
    if meta.len() > MAX_INDEX_FILE_BYTES {
        return None;
    }
    let raw = fs::read(&full_path).ok()?;
    if is_binary_bytes(&raw) {
        return None;
    }
    let lang = detect_language(&rel_path, &raw);
    let category = classify_file(&rel_path, &lang);
    let (text, _) = decode_source_bytes(&raw);
    let lines = if text.is_empty() {
        0
    } else {
        text.bytes().filter(|&b| b == b'\n').count() + usize::from(!text.ends_with('\n'))
    };
    let digest = Sha256::digest(&raw);
    let sha1 = hex::encode(&digest[..20]);
    let ext = Path::new(&rel_path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_cpp_header = lang == "cpp" && is_cpp_header_ext(&ext);

    Some(LoadedFile {
        rel_path,
        lang,
        category,
        lines,
        bytes: raw.len(),
        sha1,
        text,
        is_cpp_header,
    })
}

fn parse_loaded_file(
    f: &LoadedFile,
    known_class_fields: &HashMap<String, HashMap<String, String>>,
    extra_widget_types: &HashSet<String>,
) -> ParsedFile {
    match f.lang.as_str() {
        "qt_ts" => cpp_qt::parse_qt_ts(&f.text),
        "qt_ui" => cpp_qt::parse_qt_ui(&f.rel_path, &f.text),
        "qt_qml" => cpp_qt::parse_qml(&f.rel_path, &f.text),
        "i18n_json" => web_backend::parse_i18n_json(&f.rel_path, &f.text),
        "vue" => web_backend::parse_vue_file(&f.rel_path, &f.text),
        "cpp" => {
            let mut res = treesitter_ast::parse_with_treesitter("cpp", &f.text);
            let dom = cpp_qt::parse_cpp_qt_domain(
                &f.rel_path,
                &f.text,
                f.is_cpp_header,
                known_class_fields,
                extra_widget_types,
            );
            merge_into(&mut res, dom);
            res
        }
        "c" => treesitter_ast::parse_with_treesitter("c", &f.text),
        "ts" | "tsx" | "js" | "jsx" => {
            if f.rel_path.ends_with(".min.js") || f.rel_path.ends_with(".bundle.js") {
                return ParsedFile::default();
            }
            let mut res = treesitter_ast::parse_with_treesitter(&f.lang, &f.text);
            let dom = web_backend::parse_ts_js_domain(
                &f.rel_path,
                &f.text,
                matches!(f.lang.as_str(), "tsx" | "jsx"),
            );
            merge_into(&mut res, dom);
            res
        }
        "python" | "rust" | "java" | "csharp" => {
            let mut res = treesitter_ast::parse_with_treesitter(&f.lang, &f.text);
            let routes = web_backend::parse_backend_routes(&f.rel_path, &f.lang, &f.text);
            merge_into(&mut res, routes);
            res
        }
        _ => ParsedFile::default(),
    }
}

fn merge_into(dst: &mut ParsedFile, src: ParsedFile) {
    dst.symbols.extend(src.symbols);
    dst.call_edges.extend(src.call_edges);
    dst.ui_widgets.extend(src.ui_widgets);
    dst.translations.extend(src.translations);
    dst.entry_candidates.extend(src.entry_candidates);
    for (cls, fields) in src.class_fields {
        dst.class_fields.entry(cls).or_default().extend(fields);
    }
    dst.string_literals.extend(src.string_literals);
}

fn compute_ancestor_map(class_bases: &HashMap<String, Vec<String>>) -> HashMap<String, HashSet<String>> {
    let mut memo: HashMap<String, HashSet<String>> = HashMap::new();
    for cname in class_bases.keys() {
        let mut visited = HashSet::new();
        let mut stack: Vec<String> = class_bases.get(cname).cloned().unwrap_or_default();
        while let Some(cur) = stack.pop() {
            if !visited.insert(cur.clone()) {
                continue;
            }
            if let Some(bases) = class_bases.get(&cur) {
                for b in bases {
                    if !visited.contains(b) {
                        stack.push(b.clone());
                    }
                }
            }
        }
        memo.insert(cname.clone(), visited);
    }
    memo
}

fn insert_file_and_parsed(
    conn: &Connection,
    f: &LoadedFile,
    parsed: &ParsedFile,
) -> Result<i64, String> {
    conn.execute(
        "INSERT INTO files(path, lang, lines, bytes, sha1, category) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            f.rel_path,
            f.lang,
            f.lines as i64,
            f.bytes as i64,
            f.sha1,
            f.category
        ],
    )
    .map_err(|e| format!("写入 files 表失败: {e}"))?;
    let fid = conn.last_insert_rowid();

    if !parsed.symbols.is_empty() {
        let mut stmt = conn
            .prepare_cached(
                "INSERT INTO symbols(file_id, name, qualified_name, kind, parent_name, base_classes, specifiers, signature, line_start, line_end) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )
            .map_err(|e| format!("prepare symbols 失败: {e}"))?;
        for s in &parsed.symbols {
            let bases = serde_json::to_string(&s.base_classes).unwrap_or_else(|_| "[]".into());
            let specs = serde_json::to_string(&s.specifiers).unwrap_or_else(|_| "[]".into());
            stmt.execute(params![
                fid,
                s.name,
                s.qualified_name,
                s.kind,
                s.parent_name,
                bases,
                specs,
                s.signature,
                s.line_start as i64,
                s.line_end as i64
            ])
            .map_err(|e| format!("写入 symbols 失败: {e}"))?;
        }
    }

    if !parsed.call_edges.is_empty() {
        let mut stmt = conn
            .prepare_cached(
                "INSERT INTO call_edges(file_id, caller_qual, kind, callee, receiver, event_name, handler, str_literals, line_start, line_end) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )
            .map_err(|e| format!("prepare call_edges 失败: {e}"))?;
        for e in &parsed.call_edges {
            let lits = serde_json::to_string(&e.str_literals).unwrap_or_else(|_| "[]".into());
            stmt.execute(params![
                fid,
                e.caller_qual,
                e.kind,
                e.callee,
                e.receiver,
                e.event_name,
                e.handler,
                lits,
                e.line_start as i64,
                e.line_end as i64
            ])
            .map_err(|e| format!("写入 call_edges 失败: {e}"))?;
        }
    }

    if !parsed.ui_widgets.is_empty() {
        let mut stmt = conn
            .prepare_cached(
                "INSERT INTO ui_widgets(source_kind, file_id, owner_class, var_name, widget_type, parent_var, label_raw, label_zh, properties, bindings, line_start, line_end) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )
            .map_err(|e| format!("prepare ui_widgets 失败: {e}"))?;
        for w in &parsed.ui_widgets {
            let props = serde_json::to_string(&w.properties).unwrap_or_else(|_| "{}".into());
            let binds = serde_json::to_string(&w.bindings).unwrap_or_else(|_| "[]".into());
            stmt.execute(params![
                w.source_kind,
                fid,
                w.owner_class,
                w.var_name,
                w.widget_type,
                w.parent_var,
                w.label_raw,
                w.label_zh,
                props,
                binds,
                w.line_start as i64,
                w.line_end as i64
            ])
            .map_err(|e| format!("写入 ui_widgets 失败: {e}"))?;
        }
    }

    if !parsed.translations.is_empty() {
        let mut stmt = conn
            .prepare_cached(
                "INSERT INTO translations(context, source_text, translated, locale, file_id, line) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .map_err(|e| format!("prepare translations 失败: {e}"))?;
        for t in &parsed.translations {
            stmt.execute(params![
                t.context,
                t.source_text,
                t.translated,
                t.locale,
                fid,
                t.line as i64
            ])
            .map_err(|e| format!("写入 translations 失败: {e}"))?;
        }
    }

    if !parsed.entry_candidates.is_empty() {
        let mut stmt = conn
            .prepare_cached(
                "INSERT INTO entry_candidates(origin, file_id, owner_class, category, display_text, target_hint, target_file, confidence, line_start, line_end, snippet) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )
            .map_err(|e| format!("prepare entry_candidates 失败: {e}"))?;
        for c in &parsed.entry_candidates {
            stmt.execute(params![
                c.origin,
                fid,
                c.owner_class,
                c.category,
                c.display_text,
                c.target_hint,
                c.target_file,
                c.confidence,
                c.line_start as i64,
                c.line_end as i64,
                c.snippet
            ])
            .map_err(|e| format!("写入 entry_candidates 失败: {e}"))?;
        }
    }

    Ok(fid)
}

/// 后处理（等价于老版 `builder.py` 第 4~6 步）：
/// 1. 类继承传递闭包 -> 对话框控件降级 / 顶层主窗口动作提升
/// 2. `.ts` / i18n 中文翻译回填至 `ui_widgets.label_zh` 与 `entry_candidates.display_text`
/// 3. `target_hint` -> `target_file` 解析（符号表 + 命令宏 + 前后端 API URL JOIN）
fn run_post_processing(conn: &Connection) -> Result<(), String> {
    // 1. 类继承关系图
    let mut class_bases: HashMap<String, Vec<String>> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT name, base_classes FROM symbols WHERE kind IN ('class', 'struct') AND base_classes != '[]'")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            if let Ok(bases) = serde_json::from_str::<Vec<String>>(&row.1) {
                if !bases.is_empty() {
                    class_bases.entry(row.0).or_default().extend(bases);
                }
            }
        }
    }
    let ancestors = compute_ancestor_map(&class_bases);
    let dialog_classes: HashSet<String> = ancestors
        .iter()
        .filter(|(_, ancs)| {
            ancs.iter().any(|b| cpp_qt::QT_DIALOG_BASES.contains(&b.as_str()))
                && !ancs.iter().any(|b| cpp_qt::QT_WINDOW_BASES.contains(&b.as_str()))
        })
        .map(|(c, _)| c.clone())
        .collect();
    let window_classes: HashSet<String> = ancestors
        .iter()
        .filter(|(_, ancs)| ancs.iter().any(|b| cpp_qt::QT_WINDOW_BASES.contains(&b.as_str())))
        .map(|(c, _)| c.clone())
        .collect();

    if !dialog_classes.is_empty() {
        let mut upd = conn
            .prepare("UPDATE entry_candidates SET category = 'dialog_control', confidence = MIN(confidence, 0.35) WHERE owner_class = ?1 AND category IN ('top_ui_entry', 'menu_action')")
            .map_err(|e| e.to_string())?;
        for dc in &dialog_classes {
            let _ = upd.execute(params![dc]);
        }
    }

    // 提升顶层窗口类中手写的 QAction / QShortcut / 带绑定的按钮
    let mut existing_keys: HashSet<(i64, i64, String)> = HashSet::new();
    {
        let mut stmt = conn
            .prepare("SELECT file_id, line_start, display_text FROM entry_candidates")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)))
            .map_err(|e| e.to_string())?;
        for k in rows.flatten() {
            existing_keys.insert(k);
        }
    }
    let mut to_promote = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT file_id, owner_class, var_name, widget_type, label_raw, properties, bindings, line_start, line_end FROM ui_widgets WHERE source_kind = 'qt_cpp_code'")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, i64>(8)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for (fid, owner, var_name, wtype, label_raw, props_s, binds_s, ls, le) in rows.flatten() {
            if dialog_classes.contains(&owner) {
                continue;
            }
            let props: serde_json::Value = serde_json::from_str(&props_s).unwrap_or_default();
            let binds: Vec<serde_json::Value> = serde_json::from_str(&binds_s).unwrap_or_default();
            let is_top = window_classes.contains(&owner);
            let is_act = cpp_qt::QT_ACTION_TYPES.contains(&wtype.as_str())
                || props.get("shortcut").is_some();
            if !(is_act || (is_top && matches!(wtype.as_str(), "QPushButton" | "QToolButton") && !binds.is_empty())) {
                continue;
            }
            let disp = if !label_raw.is_empty() {
                label_raw
            } else if !var_name.is_empty() {
                var_name.clone()
            } else {
                wtype.clone()
            };
            if existing_keys.contains(&(fid, ls, disp.clone())) {
                continue;
            }
            existing_keys.insert((fid, ls, disp.clone()));
            let target_hint = binds
                .first()
                .and_then(|v| v.get("target"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let cat = if wtype == "QShortcut" {
                "shortcut"
            } else if cpp_qt::QT_ACTION_TYPES.contains(&wtype.as_str()) {
                "menu_action"
            } else {
                "top_ui_entry"
            };
            to_promote.push((
                fid,
                owner,
                cat.to_string(),
                disp.clone(),
                target_hint,
                if is_top { 0.9 } else { 0.75 },
                ls,
                le,
                format!("{wtype} {var_name} ({disp})").chars().take(160).collect::<String>(),
            ));
        }
    }
    if !to_promote.is_empty() {
        let mut ins = conn
            .prepare("INSERT INTO entry_candidates(origin, file_id, owner_class, category, display_text, target_hint, target_file, confidence, line_start, line_end, snippet) VALUES ('qt_cpp_code', ?1, ?2, ?3, ?4, ?5, '', ?6, ?7, ?8, ?9)")
            .map_err(|e| e.to_string())?;
        for (fid, owner, cat, disp, th, conf, ls, le, snip) in to_promote {
            let _ = ins.execute(params![fid, owner, cat, disp, th, conf, ls, le, snip]);
        }
    }

    // 2. 中文翻译回填
    let mut tr_by_ctx: HashMap<(String, String), String> = HashMap::new();
    let mut tr_global: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT context, source_text, translated FROM translations WHERE translated != ''")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for (ctx, src, zh) in rows.flatten() {
            tr_by_ctx.insert((ctx, src.clone()), zh.clone());
            tr_global.entry(src).or_insert(zh);
        }
    }
    if !tr_global.is_empty() {
        let mut widget_updates = Vec::new();
        {
            let mut stmt = conn
                .prepare("SELECT widget_id, owner_class, label_raw FROM ui_widgets WHERE label_raw != '' AND label_zh = ''")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
                })
                .map_err(|e| e.to_string())?;
            for (wid, owner, raw) in rows.flatten() {
                if let Some(zh) = tr_by_ctx
                    .get(&(owner, raw.clone()))
                    .or_else(|| tr_global.get(&raw))
                {
                    widget_updates.push((zh.clone(), wid));
                }
            }
        }
        if !widget_updates.is_empty() {
            let mut upd = conn
                .prepare("UPDATE ui_widgets SET label_zh = ?1 WHERE widget_id = ?2")
                .map_err(|e| e.to_string())?;
            for (zh, wid) in widget_updates {
                let _ = upd.execute(params![zh, wid]);
            }
        }

        let mut entry_updates = Vec::new();
        {
            let mut stmt = conn
                .prepare("SELECT cand_id, owner_class, display_text FROM entry_candidates WHERE display_text != ''")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
                })
                .map_err(|e| e.to_string())?;
            for (cid, owner, raw) in rows.flatten() {
                if raw.contains(" > ") {
                    let mut changed = false;
                    let translated_segs: Vec<String> = raw
                        .split(" > ")
                        .map(|seg| {
                            let s = seg.trim();
                            if let Some(zh) = tr_by_ctx
                                .get(&(owner.clone(), s.to_string()))
                                .or_else(|| tr_global.get(s))
                            {
                                if zh != s && !s.contains(zh.as_str()) {
                                    changed = true;
                                    return zh.clone();
                                }
                            }
                            s.to_string()
                        })
                        .collect();
                    if changed {
                        let zh_path = translated_segs.join(" > ");
                        entry_updates.push((format!("{zh_path} [{raw}]"), cid));
                    }
                } else if let Some(zh) = tr_by_ctx
                    .get(&(owner, raw.clone()))
                    .or_else(|| tr_global.get(&raw))
                {
                    if zh != &raw && !raw.contains(zh.as_str()) {
                        entry_updates.push((format!("{zh} [{raw}]"), cid));
                    }
                }
            }
        }
        if !entry_updates.is_empty() {
            let mut upd = conn
                .prepare("UPDATE entry_candidates SET display_text = ?1 WHERE cand_id = ?2")
                .map_err(|e| e.to_string())?;
            for (disp, cid) in entry_updates {
                let _ = upd.execute(params![disp, cid]);
            }
        }
    }

    // 3. target_hint -> target_file 解析（符号表 + 命令注册 + 前后端 API URL JOIN）
    let mut sym_file_map: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT s.name, s.qualified_name, f.path FROM symbols s JOIN files f ON s.file_id = f.file_id ORDER BY CASE s.kind WHEN 'class' THEN 0 WHEN 'component' THEN 1 WHEN 'method' THEN 2 ELSE 3 END")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })
            .map_err(|e| e.to_string())?;
        for (name, qual, path) in rows.flatten() {
            sym_file_map.entry(qual).or_insert_with(|| path.clone());
            sym_file_map.entry(name).or_insert(path);
        }
    }

    let mut api_route_map: HashMap<String, String> = HashMap::new();
    let mut api_url_only: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT e.callee, e.str_literals, f.path FROM call_edges e JOIN files f ON e.file_id = f.file_id WHERE e.kind = 'api_route'")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })
            .map_err(|e| e.to_string())?;
        for (callee, lits_s, path) in rows.flatten() {
            api_route_map.entry(callee).or_insert_with(|| path.clone());
            if let Ok(lits) = serde_json::from_str::<Vec<String>>(&lits_s) {
                if let Some(url) = lits.first() {
                    api_url_only.entry(url.clone()).or_insert(path);
                }
            }
        }
    }

    let mut frontend_api_targets: HashMap<i64, String> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT file_id, callee, handler FROM call_edges WHERE kind = 'api_call'")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })
            .map_err(|e| e.to_string())?;
        for (fid, callee, handler) in rows.flatten() {
            if let Some(tf) = api_route_map
                .get(&callee)
                .or_else(|| api_url_only.get(&handler))
            {
                frontend_api_targets
                    .entry(fid)
                    .or_insert_with(|| tf.clone());
            }
        }
    }

    let mut target_updates = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT cand_id, file_id, category, target_hint FROM entry_candidates WHERE target_file = ''")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for (cid, fid, cat, hint) in rows.flatten() {
            let trimmed = hint.trim();
            let mut resolved = String::new();
            if !trimmed.is_empty() {
                let simple_cpp = trimmed.rsplit("::").next().unwrap_or(trimmed);
                let simple_dot = trimmed.rsplit('.').next().unwrap_or(trimmed);
                if let Some(p) = sym_file_map
                    .get(trimmed)
                    .or_else(|| sym_file_map.get(simple_cpp))
                    .or_else(|| sym_file_map.get(simple_dot))
                {
                    resolved = p.clone();
                }
            }
            if resolved.is_empty() && cat == "web_action" {
                if let Some(tf) = frontend_api_targets.get(&fid) {
                    resolved = tf.clone();
                }
            }
            if !resolved.is_empty() {
                target_updates.push((resolved, cid));
            }
        }
    }
    if !target_updates.is_empty() {
        let mut upd = conn
            .prepare("UPDATE entry_candidates SET target_file = ?1 WHERE cand_id = ?2")
            .map_err(|e| e.to_string())?;
        for (tf, cid) in target_updates {
            let _ = upd.execute(params![tf, cid]);
        }
    }

    Ok(())
}

fn compute_stats_from_conn(conn: &Connection, elapsed_ms: u64) -> Result<KbCodeIndexStats, String> {
    let mut languages: BTreeMap<String, KbCodeLangStat> = BTreeMap::new();
    let mut total_files = 0usize;
    let mut total_lines = 0usize;
    {
        let mut stmt = conn
            .prepare("SELECT lang, COUNT(*), COALESCE(SUM(lines), 0) FROM files GROUP BY lang")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?.max(0) as usize,
                    r.get::<_, i64>(2)?.max(0) as usize,
                ))
            })
            .map_err(|e| e.to_string())?;
        for (lang, cnt, lns) in rows.flatten() {
            total_files += cnt;
            total_lines += lns;
            languages.insert(
                lang,
                KbCodeLangStat {
                    files: cnt,
                    lines: lns,
                },
            );
        }
    }

    let mut file_categories: BTreeMap<String, usize> = BTreeMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT category, COUNT(*) FROM files GROUP BY category")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as usize)))
            .map_err(|e| e.to_string())?;
        for (cat, cnt) in rows.flatten() {
            file_categories.insert(cat, cnt);
        }
    }

    let mut top_dirs: BTreeMap<String, usize> = BTreeMap::new();
    {
        let mut stmt = conn.prepare("SELECT path FROM files").map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        for path in rows.flatten() {
            let head = path.split('/').next().unwrap_or(".").to_string();
            let key = if path.contains('/') { head } else { ".".to_string() };
            *top_dirs.entry(key).or_insert(0) += 1;
        }
    }
    // 保留文件数最多的前 30 个顶层目录
    if top_dirs.len() > 30 {
        let mut pairs: Vec<(String, usize)> = top_dirs.into_iter().collect();
        pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        pairs.truncate(30);
        top_dirs = pairs.into_iter().collect();
    }

    let count_table = |sql: &str| -> usize {
        conn.query_row(sql, [], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            .max(0) as usize
    };

    Ok(KbCodeIndexStats {
        files: total_files,
        lines: total_lines,
        symbols: count_table("SELECT COUNT(*) FROM symbols"),
        call_edges: count_table("SELECT COUNT(*) FROM call_edges"),
        ui_widgets: count_table("SELECT COUNT(*) FROM ui_widgets"),
        translations: count_table("SELECT COUNT(*) FROM translations"),
        entry_candidates: count_table("SELECT COUNT(*) FROM entry_candidates"),
        api_routes: count_table("SELECT COUNT(*) FROM call_edges WHERE kind = 'api_route'"),
        elapsed_ms,
        engine: "tree_sitter+qt_web_rust".to_string(),
        languages,
        file_categories,
        top_dirs,
    })
}

fn write_meta(conn: &Connection, commit: &str, stats: &KbCodeIndexStats) -> Result<(), String> {
    let entries = [
        ("schema_version", CODE_INDEX_SCHEMA_VERSION.to_string()),
        ("commit", commit.to_string()),
        ("built_at", Utc::now().to_rfc3339()),
        ("elapsed_ms", stats.elapsed_ms.to_string()),
        ("engine", stats.engine.clone()),
        (
            "stats_json",
            serde_json::to_string(stats).unwrap_or_else(|_| "{}".into()),
        ),
    ];
    let mut stmt = conn
        .prepare("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)")
        .map_err(|e| e.to_string())?;
    for (k, v) in entries {
        stmt.execute(params![k, v]).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn build_tantivy_doc(f: &LoadedFile, parsed: &ParsedFile) -> CodeIndexDoc {
    let symbols_text = parsed
        .symbols
        .iter()
        .map(|s| {
            if s.qualified_name != s.name {
                format!("{} {}", s.name, s.qualified_name)
            } else {
                s.name.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let mut strings = parsed.string_literals.clone();
    for t in &parsed.translations {
        strings.push(t.source_text.clone());
        strings.push(t.translated.clone());
    }
    for w in &parsed.ui_widgets {
        if !w.label_raw.is_empty() {
            strings.push(w.label_raw.clone());
        }
        if !w.var_name.is_empty() {
            strings.push(w.var_name.clone());
        }
    }
    let strings_text = strings.join(" ");
    CodeIndexDoc {
        path: f.rel_path.clone(),
        lang: f.lang.clone(),
        category: f.category.to_string(),
        symbols_text,
        strings_text,
        content: f.text.clone(),
    }
}

/// 构建或增量更新代码知识库的双引擎索引（SQLite 结构索引 + Tantivy 全文索引）。
#[allow(clippy::too_many_arguments)]
pub fn build_or_update_code_index(
    repo_root: &Path,
    kb_id: &str,
    snapshot_dir: &Path,
    commit: &str,
    subpath: &str,
    exclude_globs: &[String],
    previous_commit: Option<&str>,
    changed_entries: Option<&[GitFileChange]>,
    cancel: Option<&CancellationToken>,
    on_stage: impl Fn(&str),
) -> Result<KbCodeIndexStats, String> {
    let started = Instant::now();
    let sqlite_target = kb_sqlite_path(repo_root, kb_id);
    let tantivy_dir = kb_tantivy_dir(repo_root, kb_id);
    let excludes = compile_exclude_globs(exclude_globs);
    let norm_sub = normalize_subpath(subpath);

    // 判断是否满足增量更新条件
    let can_incremental = previous_commit
        .zip(changed_entries)
        .is_some_and(|(prev, changes)| {
            !prev.is_empty()
                && changes.len() <= INCREMENTAL_MAX_CHANGED_FILES
                && sqlite_target.is_file()
                && tantivy_dir.join("meta.json").is_file()
                && read_index_meta(&sqlite_target, "schema_version").as_deref()
                    == Some(CODE_INDEX_SCHEMA_VERSION)
                && read_index_meta(&sqlite_target, "commit").as_deref() == Some(prev)
                && !changes
                    .iter()
                    .any(|c| c.path.ends_with(".h") || c.path.ends_with(".hpp") || c.path.ends_with(".ts"))
        });

    if can_incremental {
        if let Some(changes) = changed_entries {
            on_stage("增量更新代码结构与全文索引");
            return run_incremental_update(
                &sqlite_target,
                &tantivy_dir,
                snapshot_dir,
                commit,
                &norm_sub,
                &excludes,
                changes,
                started,
            );
        }
    }

    on_stage("扫描源码文件树");
    let file_entries = collect_eligible_files(snapshot_dir, &norm_sub, &excludes);
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err("操作已取消".to_string());
    }

    on_stage(&format!("并行读取与语法解析（{} 个文件）", file_entries.len()));
    let loaded: Vec<LoadedFile> = file_entries
        .into_par_iter()
        .filter_map(|(rel, full)| load_single_file(rel, full))
        .collect();
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err("操作已取消".to_string());
    }

    // 两遍 C++ 解析：先并行扫描全部头文件，汇总成员字段类型表和类继承关系
    let empty_fields = HashMap::new();
    let empty_widgets = HashSet::new();
    let header_parsed: Vec<(usize, ParsedFile)> = loaded
        .par_iter()
        .enumerate()
        .filter(|(_, f)| f.is_cpp_header)
        .map(|(i, f)| (i, parse_loaded_file(f, &empty_fields, &empty_widgets)))
        .collect();

    let mut known_class_fields: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut class_bases: HashMap<String, Vec<String>> = HashMap::new();
    let mut parsed_slots: Vec<Option<ParsedFile>> = vec![None; loaded.len()];

    for (idx, p) in header_parsed {
        for (cls, flds) in &p.class_fields {
            known_class_fields
                .entry(cls.clone())
                .or_default()
                .extend(flds.clone());
        }
        for s in &p.symbols {
            if matches!(s.kind.as_str(), "class" | "struct") && !s.base_classes.is_empty() {
                class_bases
                    .entry(s.name.clone())
                    .or_default()
                    .extend(s.base_classes.clone());
            }
        }
        parsed_slots[idx] = Some(p);
    }

    let ancestors_pass1 = compute_ancestor_map(&class_bases);
    let extra_widget_types: HashSet<String> = ancestors_pass1
        .into_iter()
        .filter(|(_, ancs)| {
            ancs.iter()
                .any(|b| cpp_qt::QT_WIDGET_TYPES.contains(&b.as_str()) || b == "QWidget")
        })
        .map(|(cls, _)| cls)
        .collect();

    let rest_parsed: Vec<(usize, ParsedFile)> = loaded
        .par_iter()
        .enumerate()
        .filter(|(_, f)| !f.is_cpp_header)
        .map(|(i, f)| (i, parse_loaded_file(f, &known_class_fields, &extra_widget_types)))
        .collect();
    for (idx, p) in rest_parsed {
        parsed_slots[idx] = Some(p);
    }
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err("操作已取消".to_string());
    }

    on_stage("落盘 SQLite 结构索引与关联后处理");
    let tmp_sqlite = sqlite_target.with_file_name(format!(
        "index.sqlite.tmp.{}",
        uuid::Uuid::new_v4().simple()
    ));
    let conn = create_writable_index(&tmp_sqlite)?;
    let mut tantivy_docs = Vec::with_capacity(loaded.len());
    {
        conn.execute_batch("BEGIN TRANSACTION;")
            .map_err(|e| format!("开启索引事务失败: {e}"))?;
        for (f, p_opt) in loaded.iter().zip(parsed_slots.iter()) {
            let empty = ParsedFile::default();
            let parsed = p_opt.as_ref().unwrap_or(&empty);
            insert_file_and_parsed(&conn, f, parsed)?;
            tantivy_docs.push(build_tantivy_doc(f, parsed));
        }
        run_post_processing(&conn)?;
        conn.execute_batch("COMMIT;")
            .map_err(|e| format!("提交索引事务失败: {e}"))?;
    }
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let stats = compute_stats_from_conn(&conn, elapsed_ms)?;
    write_meta(&conn, commit, &stats)?;
    finalize_writable_index(conn)?;

    if sqlite_target.exists() {
        let _ = fs::remove_file(&sqlite_target);
    }
    fs::rename(&tmp_sqlite, &sqlite_target).map_err(|e| {
        let _ = fs::remove_file(&tmp_sqlite);
        format!("原子替换代码索引文件失败: {e}")
    })?;

    on_stage("构建 Tantivy 代码全文/标识符索引");
    rebuild_code_tantivy(&tantivy_dir, &tantivy_docs)?;

    let mut final_stats = stats;
    final_stats.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(final_stats)
}

#[allow(clippy::too_many_arguments)]
fn run_incremental_update(
    sqlite_target: &Path,
    tantivy_dir: &Path,
    snapshot_dir: &Path,
    commit: &str,
    norm_sub: &str,
    excludes: &GlobSet,
    changes: &[GitFileChange],
    started: Instant,
) -> Result<KbCodeIndexStats, String> {
    let in_scope = |p: &str| -> bool {
        if excludes.is_match(p) {
            return false;
        }
        if norm_sub.is_empty() {
            true
        } else {
            p == norm_sub || p.starts_with(&format!("{norm_sub}/"))
        }
    };

    let mut delete_paths = Vec::new();
    let mut upsert_paths = Vec::new();
    for ch in changes {
        if let Some(ref old_p) = ch.old_path {
            delete_paths.push(old_p.clone());
        }
        delete_paths.push(ch.path.clone());
        if ch.status != "D" && in_scope(&ch.path) {
            let full = snapshot_dir.join(&ch.path);
            if full.is_file() {
                upsert_paths.push((ch.path.clone(), full));
            }
        }
    }

    let loaded: Vec<LoadedFile> = upsert_paths
        .into_par_iter()
        .filter_map(|(rel, full)| load_single_file(rel, full))
        .collect();
    let empty_fields = HashMap::new();
    let empty_widgets = HashSet::new();
    let parsed_list: Vec<ParsedFile> = loaded
        .par_iter()
        .map(|f| parse_loaded_file(f, &empty_fields, &empty_widgets))
        .collect();

    let conn = open_writable_existing(sqlite_target)?;
    let mut tantivy_upserts = Vec::with_capacity(loaded.len());
    {
        conn.execute_batch("BEGIN TRANSACTION;")
            .map_err(|e| format!("开启增量索引事务失败: {e}"))?;
        let mut del_stmt = conn
            .prepare("DELETE FROM files WHERE path = ?1")
            .map_err(|e| e.to_string())?;
        for p in &delete_paths {
            let _ = del_stmt.execute(params![p]);
        }
        for (f, parsed) in loaded.iter().zip(parsed_list.iter()) {
            insert_file_and_parsed(&conn, f, parsed)?;
            tantivy_upserts.push(build_tantivy_doc(f, parsed));
        }
        run_post_processing(&conn)?;
        conn.execute_batch("COMMIT;")
            .map_err(|e| format!("提交增量索引事务失败: {e}"))?;
    }
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let stats = compute_stats_from_conn(&conn, elapsed_ms)?;
    write_meta(&conn, commit, &stats)?;
    finalize_writable_index(conn)?;

    update_code_tantivy_incremental(tantivy_dir, &delete_paths, &tantivy_upserts)?;
    let mut final_stats = stats;
    final_stats.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(final_stats)
}
