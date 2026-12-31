//! 多语言静态代码解析器集合：
//! - `treesitter_ast`：基于 `tree-sitter` 的多语言精准 AST 符号、类继承与调用提取（C/C++/TS/TSX/JS/Python/Rust/Java/C#）；
//! - `cpp_qt`：C++/Qt 领域专项提取（`.ui`/`.ts` XML、QML、纯 C++ 手写 Qt 与 QtitanRibbon/Docking/DataGrid 控件及约束）；
//! - `web_backend`：Web 前端（React/Vue/JSX/TSX/i18n）与多语言后端 API 路由及前后端 URL 关联提取。

pub mod cpp_qt;
pub mod treesitter_ast;
pub mod web_backend;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SymbolRow {
    pub name: String,
    pub qualified_name: String,
    pub kind: String, // class | struct | interface | trait | enum | component | function | method | impl | macro
    pub parent_name: String,
    pub base_classes: Vec<String>,
    pub specifiers: Vec<String>,
    pub signature: String,
    pub line_start: usize,
    pub line_end: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallEdgeRow {
    pub caller_qual: String,
    pub kind: String, // call | connect | api_route | api_call | command_reg
    pub callee: String,
    pub receiver: String,
    pub event_name: String,
    pub handler: String,
    pub str_literals: Vec<String>,
    pub line_start: usize,
    pub line_end: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiWidgetRow {
    pub source_kind: String, // qt_ui | qt_cpp_code | qml | jsx | vue
    pub owner_class: String,
    pub var_name: String,
    pub widget_type: String,
    pub parent_var: String,
    pub label_raw: String,
    pub label_zh: String,
    pub properties: Value,
    pub bindings: Value,
    pub line_start: usize,
    pub line_end: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslationRow {
    pub context: String,
    pub source_text: String,
    pub translated: String,
    pub locale: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntryCandidateRow {
    pub origin: String, // treesitter | qt_ui | qt_cpp_code | qml | web | backend_route
    pub owner_class: String,
    pub category: String, // menu_action | top_ui_entry | shortcut | command_reg | web_route | web_action | api_route | dialog_control
    pub display_text: String,
    pub target_hint: String,
    pub target_file: String,
    pub confidence: f64,
    pub line_start: usize,
    pub line_end: usize,
    pub snippet: String,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedFile {
    pub symbols: Vec<SymbolRow>,
    pub call_edges: Vec<CallEdgeRow>,
    pub ui_widgets: Vec<UiWidgetRow>,
    pub translations: Vec<TranslationRow>,
    pub entry_candidates: Vec<EntryCandidateRow>,
    /// C++ 头文件收集的 `ClassName -> { member_var -> widget_type }` 供第二遍源文件扫描还原控件类型。
    pub class_fields: HashMap<String, HashMap<String, String>>,
    /// 从源码提取的关键字符串字面量（供 Tantivy 中文/错误码字面量检索提权）。
    pub string_literals: Vec<String>,
}

const TEST_PATH_HINTS: &[&str] = &[
    "/test/",
    "/tests/",
    "/__tests__/",
    "/spec/",
    ".test.",
    ".spec.",
    "_test.",
    "test_",
];

const I18N_PATH_HINTS: &[&str] = &[
    "/locales/",
    "/locale/",
    "/i18n/",
    "/lang/",
    "/langs/",
    "/translations/",
];

pub fn is_cpp_header_ext(ext: &str) -> bool {
    matches!(ext, "h" | "hpp" | "hh" | "hxx")
}

pub fn is_cpp_source_ext(ext: &str) -> bool {
    matches!(ext, "cpp" | "cc" | "cxx" | "c" | "mm")
}

pub fn detect_language(rel_path: &str, head_bytes: &[u8]) -> String {
    let ext = Path::new(rel_path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "ts" => {
            if cpp_qt::is_qt_ts_xml(head_bytes) {
                "qt_ts".to_string()
            } else {
                "ts".to_string()
            }
        }
        "ui" => "qt_ui".to_string(),
        "qml" => "qt_qml".to_string(),
        "rc" | "qrc" => "rc".to_string(),
        "c" => "c".to_string(),
        "h" | "hpp" | "hh" | "hxx" | "cpp" | "cc" | "cxx" | "mm" => "cpp".to_string(),
        "vue" => "vue".to_string(),
        "tsx" => "tsx".to_string(),
        "jsx" => "jsx".to_string(),
        "js" | "mjs" | "cjs" => "js".to_string(),
        "py" | "pyi" => "python".to_string(),
        "rs" => "rust".to_string(),
        "java" | "kt" => "java".to_string(),
        "cs" => "csharp".to_string(),
        "go" => "go".to_string(),
        "json" => {
            let low = format!("/{}", rel_path.to_ascii_lowercase().replace('\\', "/"));
            if I18N_PATH_HINTS.iter().any(|h| low.contains(h)) {
                "i18n_json".to_string()
            } else {
                "json".to_string()
            }
        }
        "xml" => "xml".to_string(),
        "yml" | "yaml" => "yaml".to_string(),
        "toml" => "toml".to_string(),
        "md" | "markdown" | "rst" => "markdown".to_string(),
        "sql" => "sql".to_string(),
        "sh" | "bash" | "ps1" | "bat" | "cmd" => "shell".to_string(),
        "cmake" => "cmake".to_string(),
        other if !other.is_empty() => other.to_string(),
        _ => {
            let fname = Path::new(rel_path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if fname == "cmakelists.txt" {
                "cmake".to_string()
            } else if fname == "makefile" {
                "makefile".to_string()
            } else if fname.starts_with("dockerfile") {
                "dockerfile".to_string()
            } else {
                "other".to_string()
            }
        }
    }
}

pub fn classify_file(rel_path: &str, lang: &str) -> &'static str {
    let low = format!("/{}", rel_path.to_ascii_lowercase().replace('\\', "/"));
    if TEST_PATH_HINTS.iter().any(|h| low.contains(h)) {
        return "test";
    }
    match lang {
        "qt_ui" | "qt_qml" | "rc" => "ui",
        "qt_ts" | "i18n_json" => "i18n",
        "json" | "xml" | "yaml" | "toml" | "cmake" | "makefile" | "dockerfile" => "config",
        "markdown" => "doc",
        _ => "source",
    }
}

/// 自动解码源码文本：优先 UTF-8，非法 UTF-8 时自动回退 GB18030（兼容传统中文 Windows C++/Qt 工程）。
pub fn decode_source_bytes(raw: &[u8]) -> (String, &'static str) {
    if let Ok(s) = std::str::from_utf8(raw) {
        let cleaned = s.strip_prefix('\u{feff}').unwrap_or(s);
        return (cleaned.to_string(), "utf-8");
    }
    let (cow, _, _) = encoding_rs::GB18030.decode(raw);
    let cleaned = cow.strip_prefix('\u{feff}').unwrap_or(&cow);
    (cleaned.to_string(), "gb18030")
}

/// 检测二进制文件（前 1024 字节含 NUL 字节）。
pub fn is_binary_bytes(raw: &[u8]) -> bool {
    let prefix = &raw[..raw.len().min(1024)];
    memchr::memchr(0, prefix).is_some()
}
