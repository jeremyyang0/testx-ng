//! C++ / Qt 领域专项提取器（移植并升级自老版 `indexer/cpp_qt.py`）：
//! - Qt `.ts` XML 翻译表（`quick-xml` 高速流式解析）
//! - Qt `.ui` XML 控件树、属性约束与 `<action>` 顶层入口（`quick-xml`）
//! - QML 声明式入口与控件
//! - 纯 C++ 手写 Qt & QtitanRibbon / QtitanDocking / QtitanDataGrid 控件、参数边界、信号槽连接与命令注册宏

use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use super::{CallEdgeRow, EntryCandidateRow, ParsedFile, SymbolRow, TranslationRow, UiWidgetRow};

pub const QT_WINDOW_BASES: &[&str] = &[
    "QMainWindow",
    "QDockWidget",
    "QToolBar",
    "QMenuBar",
    "QMenu",
    "QStatusBar",
    "RibbonMainWindow",
    "RibbonBar",
    "RibbonPage",
    "RibbonGroup",
    "RibbonSystemMenu",
    "RibbonQuickAccessBar",
    "RibbonBackstageView",
    "RibbonBackstagePage",
    "RibbonStatusBar",
    "DockMainWindow",
    "DockWidgetPanel",
    "DockDocumentPanel",
    "DockToolBar",
    "DockPanelManager",
    "NavigationMainWindow",
    "NavigationView",
    "NavigationMenu",
    "NavigationBar",
];

pub const QT_DIALOG_BASES: &[&str] = &[
    "QDialog",
    "QWizard",
    "QWizardPage",
    "QMessageBox",
    "QFileDialog",
    "QInputDialog",
    "QPropertyDialog",
    "RibbonCustomizeDialog",
];

pub const QT_ACTION_TYPES: &[&str] = &[
    "QAction",
    "QWidgetAction",
    "QShortcut",
    "RibbonSystemButton",
    "RibbonBackstageButton",
    "RibbonOptionButton",
    "RibbonButtonControl",
];

pub const QT_WIDGET_TYPES: &[&str] = &[
    "QAction",
    "QWidgetAction",
    "QShortcut",
    "QMenu",
    "QToolBar",
    "QPushButton",
    "QToolButton",
    "QCheckBox",
    "QRadioButton",
    "QComboBox",
    "QFontComboBox",
    "QLineEdit",
    "QTextEdit",
    "QPlainTextEdit",
    "QSpinBox",
    "QDoubleSpinBox",
    "QSlider",
    "QDial",
    "QDateEdit",
    "QTimeEdit",
    "QDateTimeEdit",
    "QListWidget",
    "QListView",
    "QTableWidget",
    "QTableView",
    "QTreeWidget",
    "QTreeView",
    "QTabWidget",
    "QGroupBox",
    "QButtonGroup",
    "QDialogButtonBox",
    "RibbonBar",
    "RibbonPage",
    "RibbonGroup",
    "RibbonSystemButton",
    "RibbonSystemMenu",
    "RibbonQuickAccessBar",
    "RibbonBackstageView",
    "RibbonBackstagePage",
    "RibbonBackstageButton",
    "RibbonGallery",
    "RibbonGalleryGroup",
    "RibbonGalleryItem",
    "RibbonControl",
    "RibbonWidgetControl",
    "RibbonButtonControl",
    "RibbonToolBarControl",
    "RibbonCheckBoxControl",
    "RibbonRadioButtonControl",
    "RibbonComboBoxControl",
    "RibbonFontComboBoxControl",
    "RibbonLineEditControl",
    "RibbonSpinBoxControl",
    "RibbonDoubleSpinBoxControl",
    "RibbonSliderControl",
    "RibbonSliderPane",
    "RibbonDateEditControl",
    "RibbonTimeEditControl",
    "RibbonDateTimeEditControl",
    "RibbonOptionButton",
    "ColorButton",
    "PopupColorButton",
    "ColorPicker",
    "ToggleSwitch",
    "DockPanelManager",
    "DockWidgetPanel",
    "DockDocumentPanel",
    "DockToolBar",
    "DockWindow",
    "Grid",
    "TreeGrid",
    "GridTableView",
    "GridBandedTableView",
    "GridCardView",
    "GridTableColumn",
    "GridBandedTableColumn",
    "Chart",
    "Chart2D",
    "NavigationView",
    "NavigationMenu",
    "NavigationBar",
    "NavigationSidePane",
    "NavigationBackstageView",
];

pub fn is_qt_ts_xml(head_bytes: &[u8]) -> bool {
    let prefix = &head_bytes[..head_bytes.len().min(512)];
    let text = String::from_utf8_lossy(prefix);
    let trimmed = text.trim_start();
    trimmed.starts_with("<?xml")
        || trimmed.contains("<!DOCTYPE TS")
        || trimmed.contains("<TS ")
        || trimmed.starts_with("<TS>")
}

fn line_at_offset(src: &str, byte_offset: usize) -> usize {
    let end = byte_offset.min(src.len());
    memchr::memchr_iter(b'\n', &src.as_bytes()[..end]).count() + 1
}

/// 解析 Qt Linguist `.ts` 翻译 XML。
pub fn parse_qt_ts(source: &str) -> ParsedFile {
    let mut out = ParsedFile::default();
    let mut reader = Reader::from_str(source);
    reader.config_mut().trim_text(true);

    let mut locale = "zh_CN".to_string();
    let mut in_context = false;
    let mut in_message = false;
    let mut current_tag = String::new();
    let mut ctx_name = String::new();
    let mut msg_source = String::new();
    let mut msg_trans = String::new();
    let mut msg_line = 1usize;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let tag = e.name().as_ref().to_string();
                match tag.as_str() {
                    "TS" => {
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == "language" {
                                if let Ok(v) = attr.normalized_value(quick_xml::XmlVersion::default()) {
                                    if !v.trim().is_empty() {
                                        locale = v.trim().to_string();
                                    }
                                }
                            }
                        }
                    }
                    "context" => {
                        in_context = true;
                        ctx_name.clear();
                    }
                    "message" if in_context => {
                        in_message = true;
                        msg_source.clear();
                        msg_trans.clear();
                        msg_line = line_at_offset(source, reader.buffer_position() as usize);
                    }
                    _ => {}
                }
                current_tag = tag;
            }
            Ok(Event::Text(e)) => {
                let raw_txt = e.xml10_content();
                let txt = quick_xml::escape::unescape(&raw_txt)
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| raw_txt.into_owned());
                let trimmed = txt.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if in_context && !in_message && current_tag == "name" {
                    ctx_name = trimmed.to_string();
                } else if in_message {
                    if current_tag == "source" {
                        msg_source.push_str(trimmed);
                    } else if current_tag == "translation" {
                        msg_trans.push_str(trimmed);
                    }
                }
            }
            Ok(Event::End(e)) => {
                let tag = e.name().as_ref().to_string();
                if tag == "message" && in_message {
                    if !msg_source.is_empty() && !msg_trans.is_empty() {
                        out.string_literals.push(msg_trans.clone());
                        out.translations.push(TranslationRow {
                            context: ctx_name.clone(),
                            source_text: msg_source.clone(),
                            translated: msg_trans.clone(),
                            locale: locale.clone(),
                            line: msg_line,
                        });
                    }
                    in_message = false;
                } else if tag == "context" {
                    in_context = false;
                }
                current_tag.clear();
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

/// 解析 Qt Designer `.ui` XML：提取顶层类、全部控件属性（标签/最小最大值/步长/小数位/提示/快捷键）及顶层 `<action>` 入口。
pub fn parse_qt_ui(rel_path: &str, source: &str) -> ParsedFile {
    let mut out = ParsedFile::default();
    let mut reader = Reader::from_str(source);
    reader.config_mut().trim_text(true);

    let mut owner_class = std::path::Path::new(rel_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("UiForm")
        .to_string();

    struct OpenWidget {
        widget_type: String,
        var_name: String,
        parent_var: String,
        label_raw: String,
        props: Map<String, Value>,
        line_start: usize,
        is_action: bool,
    }

    let mut stack: Vec<OpenWidget> = Vec::new();
    let mut root_is_window = false;
    let mut in_class_tag = false;
    let mut current_prop_name: Option<String> = None;
    let mut current_val_tag = String::new();
    let mut pending_items: Vec<String> = Vec::new();
    let mut in_item = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let tag = e.name().as_ref().to_string();
                let line = line_at_offset(source, reader.buffer_position() as usize);
                match tag.as_str() {
                    "class" => in_class_tag = true,
                    "widget" | "action" => {
                        let mut wtype = if tag == "action" {
                            "QAction".to_string()
                        } else {
                            String::new()
                        };
                        let mut wname = String::new();
                        for attr in e.attributes().flatten() {
                            let k = attr.key.as_ref();
                            if let Ok(v) = attr.normalized_value(quick_xml::XmlVersion::default()) {
                                if k == "class" {
                                    wtype = v.to_string();
                                } else if k == "name" {
                                    wname = v.to_string();
                                }
                            }
                        }
                        if stack.is_empty() && QT_WINDOW_BASES.contains(&wtype.as_str()) {
                            root_is_window = true;
                        }
                        let parent_var = stack.last().map(|w| w.var_name.clone()).unwrap_or_default();
                        stack.push(OpenWidget {
                            widget_type: wtype,
                            var_name: wname,
                            parent_var,
                            label_raw: String::new(),
                            props: Map::new(),
                            line_start: line,
                            is_action: tag == "action",
                        });
                    }
                    "property" => {
                        current_prop_name = None;
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == "name" {
                                if let Ok(v) = attr.normalized_value(quick_xml::XmlVersion::default()) {
                                    current_prop_name = Some(v.to_string());
                                }
                            }
                        }
                    }
                    "item" => {
                        in_item = true;
                    }
                    "string" | "number" | "double" | "bool" | "enum" => {
                        current_val_tag = tag;
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(e)) => {
                let raw_txt = e.xml10_content();
                let txt = quick_xml::escape::unescape(&raw_txt)
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| raw_txt.into_owned());
                let val = txt.trim();
                if val.is_empty() {
                    continue;
                }
                if in_class_tag {
                    owner_class = val.to_string();
                    out.symbols.push(SymbolRow {
                        name: owner_class.clone(),
                        qualified_name: owner_class.clone(),
                        kind: "class".to_string(),
                        parent_name: String::new(),
                        base_classes: Vec::new(),
                        specifiers: vec!["qt_ui".to_string()],
                        signature: format!("ui {owner_class}"),
                        line_start: 1,
                        line_end: source.lines().count().max(1),
                    });
                } else if let Some(top) = stack.last_mut() {
                    if in_item && current_val_tag == "string" {
                        pending_items.push(val.to_string());
                    } else if let Some(ref pname) = current_prop_name {
                        match pname.as_str() {
                            "text" | "title" | "windowTitle" => {
                                let cleaned = val.replace('&', "");
                                if !cleaned.is_empty() {
                                    top.label_raw = cleaned.clone();
                                    out.string_literals.push(cleaned);
                                }
                            }
                            "minimum" => {
                                if let Ok(n) = val.parse::<f64>() {
                                    top.props.insert("min".into(), json!(n));
                                }
                            }
                            "maximum" => {
                                if let Ok(n) = val.parse::<f64>() {
                                    top.props.insert("max".into(), json!(n));
                                }
                            }
                            "singleStep" => {
                                if let Ok(n) = val.parse::<f64>() {
                                    top.props.insert("step".into(), json!(n));
                                }
                            }
                            "decimals" => {
                                if let Ok(n) = val.parse::<i64>() {
                                    top.props.insert("decimals".into(), json!(n));
                                }
                            }
                            "maxLength" => {
                                if let Ok(n) = val.parse::<i64>() {
                                    top.props.insert("max_length".into(), json!(n));
                                }
                            }
                            "value" | "checked" | "currentIndex" => {
                                top.props.insert("default".into(), json!(val));
                            }
                            "toolTip" | "statusTip" => {
                                top.props.insert("tooltip".into(), json!(val));
                                if top.label_raw.is_empty() {
                                    top.label_raw = val.to_string();
                                }
                                out.string_literals.push(val.to_string());
                            }
                            "placeholderText" => {
                                top.props.insert("placeholder".into(), json!(val));
                                if top.label_raw.is_empty() {
                                    top.label_raw = val.to_string();
                                }
                                out.string_literals.push(val.to_string());
                            }
                            "shortcut" => {
                                top.props.insert("shortcut".into(), json!(val));
                            }
                            "readOnly" => {
                                if val == "true" {
                                    top.props.insert("read_only".into(), json!(true));
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                let tag = e.name().as_ref().to_string();
                let line_end = line_at_offset(source, reader.buffer_position() as usize);
                match tag.as_str() {
                    "class" => in_class_tag = false,
                    "property" => current_prop_name = None,
                    "item" => {
                        in_item = false;
                        if !pending_items.is_empty() {
                            if let Some(top) = stack.last_mut() {
                                let arr = top
                                    .props
                                    .entry("options")
                                    .or_insert_with(|| Value::Array(Vec::new()));
                                if let Some(v) = arr.as_array_mut() {
                                    for item in pending_items.drain(..) {
                                        v.push(json!(item));
                                    }
                                }
                            }
                        }
                    }
                    "string" | "number" | "double" | "bool" | "enum" => current_val_tag.clear(),
                    "widget" | "action" => {
                        if let Some(w) = stack.pop() {
                            let is_interesting = w.is_action
                                || QT_WIDGET_TYPES.contains(&w.widget_type.as_str())
                                || !w.label_raw.is_empty();
                            if is_interesting && !w.widget_type.is_empty() {
                                if w.is_action || (root_is_window && w.widget_type == "QMenu") {
                                    let disp = if !w.label_raw.is_empty() {
                                        w.label_raw.clone()
                                    } else {
                                        w.var_name.clone()
                                    };
                                    out.entry_candidates.push(EntryCandidateRow {
                                        origin: "qt_ui".to_string(),
                                        owner_class: owner_class.clone(),
                                        category: "menu_action".to_string(),
                                        display_text: disp,
                                        target_hint: w.var_name.clone(),
                                        target_file: String::new(),
                                        confidence: 0.9,
                                        line_start: w.line_start,
                                        line_end: line_end.max(w.line_start),
                                        snippet: format!("<{} name=\"{}\">", w.widget_type, w.var_name),
                                    });
                                }
                                out.ui_widgets.push(UiWidgetRow {
                                    source_kind: "qt_ui".to_string(),
                                    owner_class: owner_class.clone(),
                                    var_name: w.var_name,
                                    widget_type: w.widget_type,
                                    parent_var: w.parent_var,
                                    label_raw: w.label_raw,
                                    label_zh: String::new(),
                                    properties: Value::Object(w.props),
                                    bindings: Value::Array(Vec::new()),
                                    line_start: w.line_start,
                                    line_end: line_end.max(w.line_start),
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    out
}

/// 解析 QML 声明式界面控件与动作入口。
pub fn parse_qml(rel_path: &str, source: &str) -> ParsedFile {
    static COMP_RE: OnceLock<Regex> = OnceLock::new();
    static TEXT_RE: OnceLock<Regex> = OnceLock::new();
    static ID_RE: OnceLock<Regex> = OnceLock::new();
    static HANDLER_RE: OnceLock<Regex> = OnceLock::new();

    let comp_re = COMP_RE.get_or_init(|| {
        Regex::new(r"(?m)^\s*(Action|MenuItem|ToolButton|Shortcut|Button|TextField|SpinBox|ComboBox|CheckBox|RadioButton|Slider)\s*\{").unwrap()
    });
    let text_re = TEXT_RE.get_or_init(|| Regex::new(r#"(?:text|title)\s*:\s*(?:qsTr\s*\(\s*)?["']([^"']+)["']"#).unwrap());
    let id_re = ID_RE.get_or_init(|| Regex::new(r"\bid\s*:\s*([A-Za-z_][A-Za-z0-9_]*)").unwrap());
    let handler_re = HANDLER_RE.get_or_init(|| {
        Regex::new(r"\b(onTriggered|onClicked|onActivated|onAccepted)\s*:\s*([^\n;]+)").unwrap()
    });

    let mut out = ParsedFile::default();
    let owner = std::path::Path::new(rel_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("QmlView")
        .to_string();

    for m in comp_re.find_iter(source) {
        let comp = comp_re
            .captures(m.as_str())
            .and_then(|c| c.get(1))
            .map(|c| c.as_str())
            .unwrap_or("");
        let line_start = line_at_offset(source, m.start());
        let win_end = (m.end() + 600).min(source.len());
        let window = &source[m.start()..win_end];
        let label = text_re
            .captures(window)
            .and_then(|c| c.get(1))
            .map(|c| c.as_str().replace('&', ""))
            .unwrap_or_default();
        let var_name = id_re
            .captures(window)
            .and_then(|c| c.get(1))
            .map(|c| c.as_str().to_string())
            .unwrap_or_default();
        let handler = handler_re
            .captures(window)
            .and_then(|c| c.get(2))
            .map(|c| c.as_str().trim().to_string())
            .unwrap_or_default();
        if !label.is_empty() {
            out.string_literals.push(label.clone());
        }
        let wtype = format!("QML.{comp}");
        out.ui_widgets.push(UiWidgetRow {
            source_kind: "qml".to_string(),
            owner_class: owner.clone(),
            var_name: var_name.clone(),
            widget_type: wtype.clone(),
            parent_var: String::new(),
            label_raw: label.clone(),
            label_zh: String::new(),
            properties: json!({}),
            bindings: if handler.is_empty() {
                json!([])
            } else {
                json!([{ "target": handler }])
            },
            line_start,
            line_end: line_start + 3,
        });
        if matches!(comp, "Action" | "MenuItem" | "ToolButton" | "Shortcut") {
            out.entry_candidates.push(EntryCandidateRow {
                origin: "qml".to_string(),
                owner_class: owner.clone(),
                category: if comp == "Shortcut" {
                    "shortcut".to_string()
                } else {
                    "menu_action".to_string()
                },
                display_text: if label.is_empty() { var_name } else { label },
                target_hint: handler,
                target_file: String::new(),
                confidence: 0.85,
                line_start,
                line_end: line_start + 3,
                snippet: format!("{comp} {{ ... }}"),
            });
        }
    }

    out
}

/// 纯 C++ 领域专项扫描：
/// - 头文件收集类成员控件类型表（`class_fields`）
/// - 源文件扫描手写 Qt/Qtitan 控件创建（`new Q*` / `addPage` / `addGroup` / `addAction` / `addDockPanel`）、
///   控件属性边界（`setRange` / `setDecimals` / `setMaxLength` / `setShortcut` / `setToolTip`）、
///   信号槽 `connect(...)`、`QSettings` 持久化键与 `REGISTER_*` 命令宏。
pub fn parse_cpp_qt_domain(
    rel_path: &str,
    source: &str,
    is_header: bool,
    known_class_fields: &HashMap<String, HashMap<String, String>>,
    extra_widget_types: &HashSet<String>,
) -> ParsedFile {
    static FIELD_DECL_RE: OnceLock<Regex> = OnceLock::new();
    static CLASS_HDR_RE: OnceLock<Regex> = OnceLock::new();
    static METHOD_SCOPE_RE: OnceLock<Regex> = OnceLock::new();
    static NEW_WIDGET_RE: OnceLock<Regex> = OnceLock::new();
    static RIBBON_PAGE_RE: OnceLock<Regex> = OnceLock::new();
    static RIBBON_GROUP_RE: OnceLock<Regex> = OnceLock::new();
    static ADD_ACTION_RE: OnceLock<Regex> = OnceLock::new();
    static SET_RANGE_RE: OnceLock<Regex> = OnceLock::new();
    static SET_SINGLE_PROP_RE: OnceLock<Regex> = OnceLock::new();
    static CONNECT_RE: OnceLock<Regex> = OnceLock::new();
    static REGISTER_MACRO_RE: OnceLock<Regex> = OnceLock::new();
    static STR_RE: OnceLock<Regex> = OnceLock::new();

    let field_decl_re = FIELD_DECL_RE.get_or_init(|| {
        Regex::new(r"\b(?:Qtitan::)?([A-Za-z_][A-Za-z0-9_]*)\s*\*\s*([A-Za-z_][A-Za-z0-9_]*)\s*(?:=[^;]*)?;").unwrap()
    });
    let class_hdr_re = CLASS_HDR_RE.get_or_init(|| {
        Regex::new(r"\b(?:class|struct)\s+(?:[A-Z][A-Z0-9_]{1,40}\s+)?([A-Za-z_][A-Za-z0-9_]*)\b").unwrap()
    });
    let method_scope_re = METHOD_SCOPE_RE.get_or_init(|| {
        Regex::new(r"\b([A-Za-z_][A-Za-z0-9_]*)::([~A-Za-z_][A-Za-z0-9_]*)\s*\(").unwrap()
    });
    let new_widget_re = NEW_WIDGET_RE.get_or_init(|| {
        Regex::new(r"\b([A-Za-z_][A-Za-z0-9_]*)\s*=\s*new\s+(?:Qtitan::)?([A-Za-z_][A-Za-z0-9_]*)\s*\(([^;\n]*)\)").unwrap()
    });
    let ribbon_page_re = RIBBON_PAGE_RE.get_or_init(|| {
        Regex::new(r#"\baddPage\s*\(\s*(?:[^,"']*,)?\s*(?:tr\s*\(\s*)?"([^"]+)"#).unwrap()
    });
    let ribbon_group_re = RIBBON_GROUP_RE.get_or_init(|| {
        Regex::new(r#"\baddGroup\s*\(\s*(?:tr\s*\(\s*)?"([^"]+)"#).unwrap()
    });
    let add_action_re = ADD_ACTION_RE.get_or_init(|| {
        Regex::new(r"\b(addAction|addMenu|addControl|addWidget|addDockPanel|addDocumentPanel)\s*\(([^;\n]{1,220})\)").unwrap()
    });
    let set_range_re = SET_RANGE_RE.get_or_init(|| {
        Regex::new(r"\b([A-Za-z_][A-Za-z0-9_]*)(?:->|\.)setRange\s*\(\s*([^,]+),\s*([^)]+)\)").unwrap()
    });
    let set_single_prop_re = SET_SINGLE_PROP_RE.get_or_init(|| {
        Regex::new(r"\b([A-Za-z_][A-Za-z0-9_]*)(?:->|\.)(setMinimum|setMaximum|setSingleStep|setDecimals|setMaxLength|setToolTip|setPlaceholderText|setShortcut|setText|setValue|setChecked|addItem)\s*\(([^;\n]{1,180})\)").unwrap()
    });
    let connect_re = CONNECT_RE.get_or_init(|| {
        Regex::new(r"\bconnect\s*\(\s*([^,\n]+),\s*([^,\n]+),\s*([^,\n]+),\s*([^)\n]+)\)").unwrap()
    });
    let register_macro_re = REGISTER_MACRO_RE.get_or_init(|| {
        Regex::new(r"\b(REGISTER_[A-Z0-9_]+|ADD_[A-Z0-9_]*CMD[A-Z0-9_]*)\s*\(([^;\n]{1,220})\)").unwrap()
    });
    let str_re = STR_RE.get_or_init(|| Regex::new(r#""((?:\\.|[^"\\])*)""#).unwrap());

    let extract_first_label = |expr: &str| -> String {
        for caps in str_re.captures_iter(expr) {
            let s = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            if s.is_empty() || s.starts_with(":/") || s.ends_with(".png") || s.ends_with(".svg") || s.ends_with(".ico") {
                continue;
            }
            return s.replace('&', "");
        }
        String::new()
    };

    let is_known_widget = |ty: &str| -> bool {
        QT_WIDGET_TYPES.contains(&ty) || extra_widget_types.contains(ty)
    };

    let mut out = ParsedFile::default();
    let default_owner = std::path::Path::new(rel_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();

    if is_header {
        let mut current_class = default_owner.clone();
        for line in source.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("//") {
                continue;
            }
            if let Some(c) = class_hdr_re.captures(trimmed) {
                if trimmed.contains('{') || trimmed.contains(':') {
                    current_class = c.get(1).unwrap().as_str().to_string();
                }
            }
            if let Some(c) = field_decl_re.captures(trimmed) {
                let ty = c.get(1).unwrap().as_str();
                let var = c.get(2).unwrap().as_str();
                if is_known_widget(ty) || ty.starts_with('Q') || ty.contains("Ribbon") || ty.contains("Grid") {
                    out.class_fields
                        .entry(current_class.clone())
                        .or_default()
                        .insert(var.to_string(), ty.to_string());
                }
            }
        }
    }

    // 追踪手写控件：var_name -> UiWidgetRow 索引
    let mut widget_index: HashMap<String, usize> = HashMap::new();
    let mut current_owner = default_owner;
    let mut current_ribbon_page = String::new();
    let mut current_ribbon_group = String::new();

    for (idx, line) in source.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*') {
            continue;
        }

        if let Some(c) = method_scope_re.captures(trimmed) {
            if !trimmed.starts_with("return") && !trimmed.contains("->") {
                current_owner = c.get(1).unwrap().as_str().to_string();
                current_ribbon_page.clear();
                current_ribbon_group.clear();
            }
        }

        if let Some(c) = ribbon_page_re.captures(trimmed) {
            current_ribbon_page = c.get(1).unwrap().as_str().replace('&', "");
            current_ribbon_group.clear();
        }
        if let Some(c) = ribbon_group_re.captures(trimmed) {
            current_ribbon_group = c.get(1).unwrap().as_str().replace('&', "");
        }

        // 1. new Q* / Qtitan* 手写控件实例化
        if let Some(c) = new_widget_re.captures(trimmed) {
            let var = c.get(1).unwrap().as_str().to_string();
            let ty = c.get(2).unwrap().as_str().to_string();
            let args = c.get(3).map(|m| m.as_str()).unwrap_or("");
            if is_known_widget(&ty) {
                let label = extract_first_label(args);
                if !label.is_empty() {
                    out.string_literals.push(label.clone());
                }
                let mut props = Map::new();
                if !current_ribbon_page.is_empty() {
                    let breadcrumb = if current_ribbon_group.is_empty() {
                        current_ribbon_page.clone()
                    } else {
                        format!("{current_ribbon_page} > {current_ribbon_group}")
                    };
                    props.insert("ribbon_path".into(), json!(breadcrumb));
                }
                let pos = out.ui_widgets.len();
                out.ui_widgets.push(UiWidgetRow {
                    source_kind: "qt_cpp_code".to_string(),
                    owner_class: current_owner.clone(),
                    var_name: var.clone(),
                    widget_type: ty,
                    parent_var: String::new(),
                    label_raw: label,
                    label_zh: String::new(),
                    properties: Value::Object(props),
                    bindings: json!([]),
                    line_start: line_no,
                    line_end: line_no,
                });
                widget_index.insert(var, pos);
            }
        }

        // 2. addAction / addMenu / addDockPanel 等手写入口
        if let Some(c) = add_action_re.captures(trimmed) {
            let call = c.get(1).unwrap().as_str();
            let args = c.get(2).unwrap().as_str();
            let label = extract_first_label(args);
            if !label.is_empty() {
                out.string_literals.push(label.clone());
                let full_label = if !current_ribbon_page.is_empty() {
                    if current_ribbon_group.is_empty() {
                        format!("{current_ribbon_page} > {label}")
                    } else {
                        format!("{current_ribbon_page} > {current_ribbon_group} > {label}")
                    }
                } else {
                    label.clone()
                };
                out.entry_candidates.push(EntryCandidateRow {
                    origin: "qt_cpp_code".to_string(),
                    owner_class: current_owner.clone(),
                    category: "menu_action".to_string(),
                    display_text: full_label,
                    target_hint: String::new(),
                    target_file: String::new(),
                    confidence: 0.8,
                    line_start: line_no,
                    line_end: line_no,
                    snippet: trimmed.chars().take(160).collect(),
                });
            } else if call == "addAction" {
                let first_arg = args.split(',').next().unwrap_or("").trim();
                if let Some(&pos) = widget_index.get(first_arg) {
                    if let Some(w) = out.ui_widgets.get_mut(pos) {
                        if !current_ribbon_page.is_empty() {
                            if let Some(obj) = w.properties.as_object_mut() {
                                let bc = if current_ribbon_group.is_empty() {
                                    current_ribbon_page.clone()
                                } else {
                                    format!("{current_ribbon_page} > {current_ribbon_group}")
                                };
                                obj.insert("ribbon_path".into(), json!(bc));
                            }
                        }
                    }
                }
            }
        }

        // 3. setRange(min, max) 边界约束聚合
        if let Some(c) = set_range_re.captures(trimmed) {
            let var = c.get(1).unwrap().as_str();
            let lo = c.get(2).unwrap().as_str().trim();
            let hi = c.get(3).unwrap().as_str().trim();
            let pos = ensure_cpp_widget_slot(
                var,
                &current_owner,
                line_no,
                known_class_fields,
                &mut widget_index,
                &mut out.ui_widgets,
            );
            if let Some(p) = pos {
                if let Some(obj) = out.ui_widgets[p].properties.as_object_mut() {
                    obj.insert("min".into(), json!(lo));
                    obj.insert("max".into(), json!(hi));
                }
            }
        }

        // 4. 其它常见控件属性方法聚合
        if let Some(c) = set_single_prop_re.captures(trimmed) {
            let var = c.get(1).unwrap().as_str();
            let method = c.get(2).unwrap().as_str();
            let arg = c.get(3).unwrap().as_str().trim();
            let pos = ensure_cpp_widget_slot(
                var,
                &current_owner,
                line_no,
                known_class_fields,
                &mut widget_index,
                &mut out.ui_widgets,
            );
            if let Some(p) = pos {
                let w = &mut out.ui_widgets[p];
                let lbl = extract_first_label(arg);
                if method == "setText" && !lbl.is_empty() && w.label_raw.is_empty() {
                    w.label_raw = lbl.clone();
                }
                if let Some(obj) = w.properties.as_object_mut() {
                    match method {
                        "setMinimum" => {
                            obj.insert("min".into(), json!(arg));
                        }
                        "setMaximum" => {
                            obj.insert("max".into(), json!(arg));
                        }
                        "setSingleStep" => {
                            obj.insert("step".into(), json!(arg));
                        }
                        "setDecimals" => {
                            obj.insert("decimals".into(), json!(arg));
                        }
                        "setMaxLength" => {
                            obj.insert("max_length".into(), json!(arg));
                        }
                        "setToolTip" if !lbl.is_empty() => {
                            obj.insert("tooltip".into(), json!(lbl));
                        }
                        "setPlaceholderText" if !lbl.is_empty() => {
                            obj.insert("placeholder".into(), json!(lbl));
                        }
                        "setShortcut" => {
                            let sc = if !lbl.is_empty() { lbl } else { arg.to_string() };
                            obj.insert("shortcut".into(), json!(sc));
                        }
                        "setValue" | "setChecked" => {
                            obj.insert("default".into(), json!(arg));
                        }
                        "addItem" if !lbl.is_empty() => {
                            let opts = obj
                                .entry("options")
                                .or_insert_with(|| Value::Array(Vec::new()));
                            if let Some(arr) = opts.as_array_mut() {
                                if arr.len() < 40 {
                                    arr.push(json!(lbl));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        // 5. Qt connect(sender, signal, receiver, slot)
        if let Some(c) = connect_re.captures(trimmed) {
            let sender = c.get(1).unwrap().as_str().trim().trim_start_matches("ui->");
            let sig = c.get(2).unwrap().as_str().trim();
            let recv = c.get(3).unwrap().as_str().trim();
            let slot = c.get(4).unwrap().as_str().trim();
            let clean_slot = slot
                .trim_start_matches('&')
                .trim_start_matches("SLOT(")
                .trim_end_matches(')')
                .trim();
            out.call_edges.push(CallEdgeRow {
                caller_qual: current_owner.clone(),
                kind: "connect".to_string(),
                callee: clean_slot.chars().take(100).collect(),
                receiver: recv.chars().take(80).collect(),
                event_name: sig.chars().take(80).collect(),
                handler: clean_slot.chars().take(100).collect(),
                str_literals: vec![sender.to_string()],
                line_start: line_no,
                line_end: line_no,
            });
            if let Some(&pos) = widget_index.get(sender) {
                if let Some(arr) = out.ui_widgets[pos].bindings.as_array_mut() {
                    arr.push(json!({ "signal": sig, "target": clean_slot }));
                }
            }
        }

        // 6. 自研命令注册宏（REGISTER_* / ADD_*CMD*）
        if let Some(c) = register_macro_re.captures(trimmed) {
            let macro_name = c.get(1).unwrap().as_str();
            let args_raw = c.get(2).unwrap().as_str();
            let parts: Vec<&str> = args_raw.split(',').map(str::trim).collect();
            let label = extract_first_label(args_raw);
            let target_cls = parts
                .iter()
                .rev()
                .find(|p| {
                    let s = p.trim();
                    !s.is_empty() && !s.starts_with('"') && s.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == ':')
                })
                .copied()
                .unwrap_or("");
            let disp = if !label.is_empty() {
                label
            } else {
                parts.first().copied().unwrap_or(macro_name).trim_matches('"').to_string()
            };
            out.call_edges.push(CallEdgeRow {
                caller_qual: current_owner.clone(),
                kind: "command_reg".to_string(),
                callee: macro_name.to_string(),
                receiver: String::new(),
                event_name: String::new(),
                handler: target_cls.to_string(),
                str_literals: vec![disp.clone()],
                line_start: line_no,
                line_end: line_no,
            });
            out.entry_candidates.push(EntryCandidateRow {
                origin: "qt_cpp_code".to_string(),
                owner_class: current_owner.clone(),
                category: "command_reg".to_string(),
                display_text: disp,
                target_hint: target_cls.to_string(),
                target_file: String::new(),
                confidence: 0.75,
                line_start: line_no,
                line_end: line_no,
                snippet: trimmed.chars().take(160).collect(),
            });
        }
    }

    out
}

fn ensure_cpp_widget_slot(
    var: &str,
    owner: &str,
    line_no: usize,
    known_class_fields: &HashMap<String, HashMap<String, String>>,
    widget_index: &mut HashMap<String, usize>,
    widgets: &mut Vec<UiWidgetRow>,
) -> Option<usize> {
    if let Some(&pos) = widget_index.get(var) {
        return Some(pos);
    }
    let known_ty = known_class_fields
        .get(owner)
        .and_then(|m| m.get(var))
        .cloned()?;
    let pos = widgets.len();
    widgets.push(UiWidgetRow {
        source_kind: "qt_cpp_code".to_string(),
        owner_class: owner.to_string(),
        var_name: var.to_string(),
        widget_type: known_ty,
        parent_var: String::new(),
        label_raw: String::new(),
        label_zh: String::new(),
        properties: json!({}),
        bindings: json!([]),
        line_start: line_no,
        line_end: line_no,
    });
    widget_index.insert(var.to_string(), pos);
    Some(pos)
}
