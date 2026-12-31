//! 代码知识库 SQLite 静态结构索引（`index.sqlite`）Schema 与生命周期工具：
//! - 借鉴老版 `indexer/schema.py` 的六张核心表（files / symbols / call_edges / ui_widgets / translations / entry_candidates）；
//! - 开启 `ON DELETE CASCADE`，支持同步新 Commit 时按文件增量删改重建；
//! - 落盘前执行 `ANALYZE` 并切回 `DELETE` 日志模式，确保并发只读查询零锁争用。

use rusqlite::{Connection, OpenFlags};
use std::path::Path;

pub const CODE_INDEX_SCHEMA_VERSION: &str = "3";

const DDL: &str = r#"
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS files (
    file_id  INTEGER PRIMARY KEY AUTOINCREMENT,
    path     TEXT UNIQUE NOT NULL,
    lang     TEXT NOT NULL,
    lines    INTEGER NOT NULL,
    bytes    INTEGER NOT NULL,
    sha1     TEXT NOT NULL,
    category TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS symbols (
    symbol_id      INTEGER PRIMARY KEY AUTOINCREMENT,
    file_id        INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    name           TEXT NOT NULL,
    qualified_name TEXT NOT NULL,
    kind           TEXT NOT NULL,
    parent_name    TEXT NOT NULL DEFAULT '',
    base_classes   TEXT NOT NULL DEFAULT '[]',
    specifiers     TEXT NOT NULL DEFAULT '[]',
    signature      TEXT NOT NULL DEFAULT '',
    line_start     INTEGER NOT NULL,
    line_end       INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS call_edges (
    edge_id      INTEGER PRIMARY KEY AUTOINCREMENT,
    file_id      INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    caller_qual  TEXT NOT NULL DEFAULT '',
    kind         TEXT NOT NULL,
    callee       TEXT NOT NULL,
    receiver     TEXT NOT NULL DEFAULT '',
    event_name   TEXT NOT NULL DEFAULT '',
    handler      TEXT NOT NULL DEFAULT '',
    str_literals TEXT NOT NULL DEFAULT '[]',
    line_start   INTEGER NOT NULL,
    line_end     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS ui_widgets (
    widget_id   INTEGER PRIMARY KEY AUTOINCREMENT,
    source_kind TEXT NOT NULL,
    file_id     INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    owner_class TEXT NOT NULL DEFAULT '',
    var_name    TEXT NOT NULL DEFAULT '',
    widget_type TEXT NOT NULL,
    parent_var  TEXT NOT NULL DEFAULT '',
    label_raw   TEXT NOT NULL DEFAULT '',
    label_zh    TEXT NOT NULL DEFAULT '',
    properties  TEXT NOT NULL DEFAULT '{}',
    bindings    TEXT NOT NULL DEFAULT '[]',
    line_start  INTEGER NOT NULL,
    line_end    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS translations (
    tr_id       INTEGER PRIMARY KEY AUTOINCREMENT,
    context     TEXT NOT NULL DEFAULT '',
    source_text TEXT NOT NULL,
    translated  TEXT NOT NULL,
    locale      TEXT NOT NULL DEFAULT 'zh_CN',
    file_id     INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    line        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS entry_candidates (
    cand_id      INTEGER PRIMARY KEY AUTOINCREMENT,
    origin       TEXT NOT NULL,
    file_id      INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    owner_class  TEXT NOT NULL DEFAULT '',
    category     TEXT NOT NULL,
    display_text TEXT NOT NULL DEFAULT '',
    target_hint  TEXT NOT NULL DEFAULT '',
    target_file  TEXT NOT NULL DEFAULT '',
    confidence   REAL NOT NULL DEFAULT 0.5,
    line_start   INTEGER NOT NULL,
    line_end     INTEGER NOT NULL,
    snippet      TEXT NOT NULL DEFAULT ''
);

CREATE INDEX IF NOT EXISTS idx_files_lang ON files(lang);
CREATE INDEX IF NOT EXISTS idx_files_cat ON files(category);
CREATE INDEX IF NOT EXISTS idx_symbols_file ON symbols(file_id);
CREATE INDEX IF NOT EXISTS idx_symbols_name ON symbols(name);
CREATE INDEX IF NOT EXISTS idx_symbols_qual ON symbols(qualified_name);
CREATE INDEX IF NOT EXISTS idx_symbols_kind ON symbols(kind);
CREATE INDEX IF NOT EXISTS idx_symbols_parent ON symbols(parent_name);
CREATE INDEX IF NOT EXISTS idx_edges_file ON call_edges(file_id);
CREATE INDEX IF NOT EXISTS idx_edges_callee ON call_edges(callee);
CREATE INDEX IF NOT EXISTS idx_edges_kind ON call_edges(kind);
CREATE INDEX IF NOT EXISTS idx_edges_handler ON call_edges(handler);
CREATE INDEX IF NOT EXISTS idx_widgets_file ON ui_widgets(file_id);
CREATE INDEX IF NOT EXISTS idx_widgets_owner ON ui_widgets(owner_class);
CREATE INDEX IF NOT EXISTS idx_widgets_label_zh ON ui_widgets(label_zh);
CREATE INDEX IF NOT EXISTS idx_tr_file ON translations(file_id);
CREATE INDEX IF NOT EXISTS idx_tr_source ON translations(source_text);
CREATE INDEX IF NOT EXISTS idx_tr_translated ON translations(translated);
CREATE INDEX IF NOT EXISTS idx_cand_file ON entry_candidates(file_id);
CREATE INDEX IF NOT EXISTS idx_cand_cat ON entry_candidates(category);
CREATE INDEX IF NOT EXISTS idx_cand_target ON entry_candidates(target_hint);
"#;

pub fn create_writable_index(path: &Path) -> Result<Connection, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建索引目录失败: {e}"))?;
    }
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    let conn = Connection::open(path).map_err(|e| format!("创建 SQLite 索引失败: {e}"))?;
    conn.execute_batch(
        "PRAGMA synchronous = OFF; PRAGMA journal_mode = MEMORY; PRAGMA temp_store = MEMORY; PRAGMA foreign_keys = ON;",
    )
    .map_err(|e| format!("设置 SQLite 构建参数失败: {e}"))?;
    conn.execute_batch(DDL)
        .map_err(|e| format!("初始化 SQLite 索引表失败: {e}"))?;
    Ok(conn)
}

pub fn open_writable_existing(path: &Path) -> Result<Connection, String> {
    let conn = Connection::open(path).map_err(|e| format!("打开 SQLite 索引失败: {e}"))?;
    conn.execute_batch(
        "PRAGMA synchronous = OFF; PRAGMA journal_mode = MEMORY; PRAGMA temp_store = MEMORY; PRAGMA foreign_keys = ON;",
    )
    .map_err(|e| format!("配置 SQLite 增量写入失败: {e}"))?;
    Ok(conn)
}

pub fn finalize_writable_index(conn: Connection) -> Result<(), String> {
    conn.execute_batch("ANALYZE; PRAGMA journal_mode = DELETE;")
        .map_err(|e| format!("收尾 SQLite 索引失败: {e}"))?;
    conn.close()
        .map_err(|(_, e)| format!("关闭 SQLite 索引失败: {e}"))?;
    Ok(())
}

pub fn open_readonly_index(path: &Path) -> Result<Connection, String> {
    if !path.is_file() {
        return Err("代码索引尚未构建，请先同步代码仓库".to_string());
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    Connection::open_with_flags(path, flags).map_err(|e| format!("打开只读代码索引失败: {e}"))
}

pub fn read_index_meta(path: &Path, key: &str) -> Option<String> {
    let conn = open_readonly_index(path).ok()?;
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .ok()
}
