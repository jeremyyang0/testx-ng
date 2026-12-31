//! Web 前端（React / Vue / JSX / TSX / i18n）与多语言后端 API 路由（Python / TS / Rust / Java / C#）静态提取器。

use regex::Regex;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::OnceLock;

use super::{CallEdgeRow, EntryCandidateRow, ParsedFile, TranslationRow, UiWidgetRow};

const JSX_ACTION_TAGS: &[&str] = &[
    "Button",
    "button",
    "IconButton",
    "ActionButton",
    "DropdownMenuItem",
    "ContextMenuItem",
    "MenuItem",
    "Popconfirm",
    "Link",
    "NavLink",
    "RouterLink",
    "router-link",
    "el-button",
    "a-button",
    "n-button",
    "el-menu-item",
    "el-dropdown-item",
    "a-menu-item",
    "v-btn",
];

const WEB_INPUT_TAGS: &[&str] = &[
    "input",
    "Input",
    "TextField",
    "el-input",
    "a-input",
    "n-input",
    "textarea",
    "Textarea",
    "TextArea",
    "select",
    "Select",
    "el-select",
    "a-select",
    "n-select",
    "Checkbox",
    "el-checkbox",
    "a-checkbox",
    "Switch",
    "el-switch",
    "a-switch",
    "Radio",
    "RadioGroup",
    "el-radio",
    "el-radio-group",
    "InputNumber",
    "el-input-number",
    "a-input-number",
    "Slider",
    "el-slider",
    "DatePicker",
    "el-date-picker",
    "a-date-picker",
    "TimePicker",
];

/// 归一化前后端 API URL，便于 `api_call` 与 `api_route` 跨端精确关联。
pub fn normalize_api_url(raw: &str) -> String {
    static SCHEME_HOST_RE: OnceLock<Regex> = OnceLock::new();
    static INTERP_RE: OnceLock<Regex> = OnceLock::new();
    static BRACE_RE: OnceLock<Regex> = OnceLock::new();
    static ANGLE_RE: OnceLock<Regex> = OnceLock::new();
    static COLON_RE: OnceLock<Regex> = OnceLock::new();
    static MULTI_SLASH_RE: OnceLock<Regex> = OnceLock::new();

    let s = raw.trim().trim_matches(|c| matches!(c, '"' | '\'' | '`'));
    if s.is_empty() {
        return String::new();
    }
    let s = SCHEME_HOST_RE
        .get_or_init(|| Regex::new(r"^https?://[^/]+").unwrap())
        .replace(s, "");
    let s = s.split(['?', '#']).next().unwrap_or("");
    let s = INTERP_RE
        .get_or_init(|| Regex::new(r"\$\{[^}]+\}").unwrap())
        .replace_all(s, ":*");
    let s = BRACE_RE
        .get_or_init(|| Regex::new(r"\{[^}]+\}").unwrap())
        .replace_all(&s, ":*");
    let s = ANGLE_RE
        .get_or_init(|| Regex::new(r"<[^>]+>").unwrap())
        .replace_all(&s, ":*");
    let s = COLON_RE
        .get_or_init(|| Regex::new(r":([A-Za-z_][A-Za-z0-9_]*)").unwrap())
        .replace_all(&s, ":*");
    let mut url = MULTI_SLASH_RE
        .get_or_init(|| Regex::new(r"/{2,}").unwrap())
        .replace_all(&s, "/")
        .into_owned();
    if url.len() > 1 && url.ends_with('/') {
        url.pop();
    }
    if !url.is_empty() && !url.starts_with('/') {
        url.insert(0, '/');
    }
    url
}

fn line_at_offset(src: &str, byte_offset: usize) -> usize {
    let end = byte_offset.min(src.len());
    memchr::memchr_iter(b'\n', &src.as_bytes()[..end]).count() + 1
}

/// 扁平化 i18n JSON 翻译文件（如 `locales/zh-CN.json`）写入 `translations`。
pub fn parse_i18n_json(rel_path: &str, source: &str) -> ParsedFile {
    let mut out = ParsedFile::default();
    let Ok(val) = serde_json::from_str::<Value>(source) else {
        return out;
    };
    let locale = Path::new(rel_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("zh_CN")
        .to_string();
    let mut stack = vec![(String::new(), &val)];
    while let Some((prefix, cur)) = stack.pop() {
        match cur {
            Value::Object(map) => {
                for (k, v) in map {
                    let key = if prefix.is_empty() {
                        k.clone()
                    } else {
                        format!("{prefix}.{k}")
                    };
                    stack.push((key, v));
                }
            }
            Value::String(s) => {
                let trimmed = s.trim();
                if !trimmed.is_empty() && !prefix.is_empty() && out.translations.len() < 8000 {
                    out.string_literals.push(trimmed.to_string());
                    out.translations.push(TranslationRow {
                        context: "i18n_json".to_string(),
                        source_text: prefix,
                        translated: trimmed.to_string(),
                        locale: locale.clone(),
                        line: 1,
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// 解析 `.vue` 单文件组件（保留精确 1-based 行偏移）。
pub fn parse_vue_file(rel_path: &str, source: &str) -> ParsedFile {
    static BLOCK_RE: OnceLock<Regex> = OnceLock::new();
    let block_re = BLOCK_RE
        .get_or_init(|| Regex::new(r"(?is)<(template|script)\b[^>]*>(.*?)</(?:template|script)>").unwrap());

    let mut merged = ParsedFile::default();
    for caps in block_re.captures_iter(source) {
        let tag = caps
            .get(1)
            .map(|m| m.as_str().to_ascii_lowercase())
            .unwrap_or_default();
        let Some(body_m) = caps.get(2) else {
            continue;
        };
        let line_offset = line_at_offset(source, body_m.start()).saturating_sub(1);
        let body = body_m.as_str();
        if tag == "template" {
            let part = parse_markup_widgets_and_entries(rel_path, body, line_offset, "vue");
            merge_parsed(&mut merged, part);
        } else if tag == "script" {
            let ts_part = super::treesitter_ast::parse_with_treesitter("ts", body);
            merge_parsed_with_offset(&mut merged, ts_part, line_offset);
            let api_part = parse_js_api_calls_and_routes(rel_path, body, line_offset);
            merge_parsed(&mut merged, api_part);
        }
    }
    merged
}

fn merge_parsed(dst: &mut ParsedFile, src: ParsedFile) {
    dst.symbols.extend(src.symbols);
    dst.call_edges.extend(src.call_edges);
    dst.ui_widgets.extend(src.ui_widgets);
    dst.translations.extend(src.translations);
    dst.entry_candidates.extend(src.entry_candidates);
    dst.string_literals.extend(src.string_literals);
}

fn merge_parsed_with_offset(dst: &mut ParsedFile, mut src: ParsedFile, offset: usize) {
    for s in &mut src.symbols {
        s.line_start += offset;
        s.line_end += offset;
    }
    for e in &mut src.call_edges {
        e.line_start += offset;
        e.line_end += offset;
    }
    for w in &mut src.ui_widgets {
        w.line_start += offset;
        w.line_end += offset;
    }
    for c in &mut src.entry_candidates {
        c.line_start += offset;
        c.line_end += offset;
    }
    merge_parsed(dst, src);
}

/// 解析 TS/TSX/JS/JSX 中的页面控件、路由、动作入口与前后端 API 调用/路由。
pub fn parse_ts_js_domain(rel_path: &str, source: &str, is_markup: bool) -> ParsedFile {
    let mut out = parse_js_api_calls_and_routes(rel_path, source, 0);
    if is_markup {
        let m = parse_markup_widgets_and_entries(rel_path, source, 0, "jsx");
        merge_parsed(&mut out, m);
    }
    out
}

fn parse_markup_widgets_and_entries(
    rel_path: &str,
    source: &str,
    line_offset: usize,
    source_kind: &str,
) -> ParsedFile {
    static TAG_START_RE: OnceLock<Regex> = OnceLock::new();
    static ATTR_RE: OnceLock<Regex> = OnceLock::new();
    static STRIP_TAGS_RE: OnceLock<Regex> = OnceLock::new();

    let tag_re = TAG_START_RE.get_or_init(|| Regex::new(r"<([A-Za-z][A-Za-z0-9_.-]*)[\s/>]").unwrap());
    let attr_re = ATTR_RE.get_or_init(|| {
        Regex::new(r#"([:@v\-A-Za-z0-9_.]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|\{([^{}]{1,120})\})"#)
            .unwrap()
    });
    let strip_tags_re = STRIP_TAGS_RE.get_or_init(|| Regex::new(r"<[^>]+>|\{[^{}]*\}").unwrap());

    let mut out = ParsedFile::default();
    let owner = Path::new(rel_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("View")
        .to_string();

    let bytes = source.as_bytes();
    for caps in tag_re.captures_iter(source) {
        let full = caps.get(0).unwrap();
        let tag = caps.get(1).unwrap().as_str();
        let is_action = JSX_ACTION_TAGS.contains(&tag);
        let is_input = WEB_INPUT_TAGS.contains(&tag);
        let is_route = tag == "Route";
        if !is_action && !is_input && !is_route {
            continue;
        }
        // O(N) 向前找闭合 `>`（跳过字符串与 `{...}`，避免被 TS 泛型误导）
        let mut i = full.start() + 1 + tag.len();
        let limit = (i + 1500).min(bytes.len());
        let mut brace = 0usize;
        let mut in_q: Option<u8> = None;
        let mut end_gt = None;
        while i < limit {
            let b = bytes[i];
            if let Some(q) = in_q {
                if b == b'\\' && i + 1 < limit {
                    i += 2;
                    continue;
                }
                if b == q {
                    in_q = None;
                }
            } else {
                match b {
                    b'"' | b'\'' | b'`' => in_q = Some(b),
                    b'{' => brace += 1,
                    b'}' => brace = brace.saturating_sub(1),
                    b'>' if brace == 0 => {
                        if i > 0 && bytes[i - 1] == b'=' {
                            i += 1;
                            continue;
                        }
                        end_gt = Some(i);
                        break;
                    }
                    b'<' if brace == 0 => break,
                    _ => {}
                }
            }
            i += 1;
        }
        let Some(gt) = end_gt else { continue };
        let attrs_raw = &source[full.start() + 1 + tag.len()..gt];
        let line_no = line_at_offset(source, full.start()) + line_offset;

        let mut attrs = std::collections::HashMap::new();
        for ac in attr_re.captures_iter(attrs_raw) {
            let k = ac.get(1).unwrap().as_str();
            let v = ac
                .get(2)
                .or_else(|| ac.get(3))
                .or_else(|| ac.get(4))
                .map(|m| m.as_str().trim().trim_matches(|c| matches!(c, '"' | '\'')))
                .unwrap_or("");
            attrs.insert(k.to_string(), v.to_string());
        }

        if is_route {
            if let Some(rpath) = attrs.get("path").filter(|s| !s.is_empty()) {
                out.entry_candidates.push(EntryCandidateRow {
                    origin: "web".to_string(),
                    owner_class: owner.clone(),
                    category: "web_route".to_string(),
                    display_text: rpath.clone(),
                    target_hint: attrs.get("element").cloned().unwrap_or_default(),
                    target_file: String::new(),
                    confidence: 0.9,
                    line_start: line_no,
                    line_end: line_no,
                    snippet: format!("<Route path=\"{rpath}\">"),
                });
            }
            continue;
        }

        let mut label = attrs
            .get("aria-label")
            .or_else(|| attrs.get("title"))
            .or_else(|| attrs.get("label"))
            .or_else(|| attrs.get("placeholder"))
            .cloned()
            .unwrap_or_default();

        if label.is_empty() && !attrs_raw.trim_end().ends_with('/') {
            let tail_end = (gt + 1 + 200).min(source.len());
            if let Some(slice) = source.get(gt + 1..tail_end) {
                let close_pat = format!("</{tag}");
                if let Some(pos) = slice.find(&close_pat) {
                    let inner = strip_tags_re.replace_all(&slice[..pos], " ");
                    let collapsed = inner.split_whitespace().collect::<Vec<_>>().join(" ");
                    label = collapsed.chars().take(60).collect();
                }
            }
        }

        let handler = attrs
            .get("onClick")
            .or_else(|| attrs.get("@click"))
            .or_else(|| attrs.get("v-on:click"))
            .or_else(|| attrs.get("to"))
            .cloned()
            .unwrap_or_default();

        if !label.is_empty() {
            out.string_literals.push(label.clone());
        }

        if is_input {
            let mut props = serde_json::Map::new();
            for k in ["min", "max", "step", "maxLength", "minLength", "placeholder", "required", "type"] {
                if let Some(v) = attrs.get(k) {
                    props.insert(k.to_string(), json!(v));
                }
            }
            out.ui_widgets.push(UiWidgetRow {
                source_kind: source_kind.to_string(),
                owner_class: owner.clone(),
                var_name: attrs
                    .get("name")
                    .or_else(|| attrs.get("id"))
                    .or_else(|| attrs.get("data-testid"))
                    .cloned()
                    .unwrap_or_default(),
                widget_type: tag.to_string(),
                parent_var: String::new(),
                label_raw: label.clone(),
                label_zh: if label.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)) {
                    label
                } else {
                    String::new()
                },
                properties: Value::Object(props),
                bindings: if handler.is_empty() {
                    json!([])
                } else {
                    json!([{ "target": handler }])
                },
                line_start: line_no,
                line_end: line_no,
            });
        } else if is_action && (!label.is_empty() || !handler.is_empty()) {
            out.entry_candidates.push(EntryCandidateRow {
                origin: "web".to_string(),
                owner_class: owner.clone(),
                category: "web_action".to_string(),
                display_text: if label.is_empty() {
                    handler.clone()
                } else {
                    label
                },
                target_hint: handler,
                target_file: String::new(),
                confidence: 0.75,
                line_start: line_no,
                line_end: line_no,
                snippet: format!("<{tag} ...>"),
            });
        }
    }

    out
}

fn parse_js_api_calls_and_routes(rel_path: &str, source: &str, line_offset: usize) -> ParsedFile {
    static API_CALL_RE: OnceLock<Regex> = OnceLock::new();
    static EXPRESS_ROUTE_RE: OnceLock<Regex> = OnceLock::new();

    let api_call_re = API_CALL_RE.get_or_init(|| {
        Regex::new(r#"\b(?:fetch|request|axios\.(get|post|put|delete|patch)|http\.(get|post|put|delete|patch))\s*(?:<[^>\n]+>)?\s*\(\s*[`"']((?:/api/|https?://[^`"']+/api/)[^`"']+)[`"']"#).unwrap()
    });
    let express_route_re = EXPRESS_ROUTE_RE.get_or_init(|| {
        Regex::new(r#"\b(?:router|app)\.(get|post|put|delete|patch)\s*\(\s*["'](/[^"']+)["']"#).unwrap()
    });

    let mut out = ParsedFile::default();
    let owner = Path::new(rel_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();

    for caps in api_call_re.captures_iter(source) {
        let m = caps.get(0).unwrap();
        let method = caps
            .get(1)
            .or_else(|| caps.get(2))
            .map(|x| x.as_str().to_ascii_uppercase())
            .unwrap_or_else(|| "REQUEST".to_string());
        let raw_url = caps.get(3).unwrap().as_str();
        let norm = normalize_api_url(raw_url);
        if norm.is_empty() {
            continue;
        }
        let line_no = line_at_offset(source, m.start()) + line_offset;
        out.call_edges.push(CallEdgeRow {
            caller_qual: owner.clone(),
            kind: "api_call".to_string(),
            callee: format!("{method} {norm}"),
            receiver: String::new(),
            event_name: method,
            handler: norm.clone(),
            str_literals: vec![norm],
            line_start: line_no,
            line_end: line_no,
        });
    }

    for caps in express_route_re.captures_iter(source) {
        let m = caps.get(0).unwrap();
        let method = caps.get(1).unwrap().as_str().to_ascii_uppercase();
        let norm = normalize_api_url(caps.get(2).unwrap().as_str());
        if norm.is_empty() {
            continue;
        }
        let line_no = line_at_offset(source, m.start()) + line_offset;
        push_backend_route(&mut out, &owner, &method, &norm, "", line_no);
    }

    out
}

/// 解析 Python（FastAPI / Flask）、Rust（Axum / Actix）、Java（Spring）、C#（ASP.NET）后端 API 路由。
pub fn parse_backend_routes(rel_path: &str, lang: &str, source: &str) -> ParsedFile {
    static PY_ROUTE_RE: OnceLock<Regex> = OnceLock::new();
    static RUST_AXUM_RE: OnceLock<Regex> = OnceLock::new();
    static RUST_UTOIPA_RE: OnceLock<Regex> = OnceLock::new();
    static JAVA_SPRING_RE: OnceLock<Regex> = OnceLock::new();
    static CSHARP_ROUTE_RE: OnceLock<Regex> = OnceLock::new();

    let mut out = ParsedFile::default();
    let owner = Path::new(rel_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();

    match lang {
        "python" => {
            let re = PY_ROUTE_RE.get_or_init(|| {
                Regex::new(r#"@[A-Za-z0-9_.]+\.(get|post|put|delete|patch|route)\s*\(\s*["'](/[^"']*)["']"#).unwrap()
            });
            for caps in re.captures_iter(source) {
                let m = caps.get(0).unwrap();
                let method = caps.get(1).unwrap().as_str().to_ascii_uppercase();
                let norm = normalize_api_url(caps.get(2).unwrap().as_str());
                let line_no = line_at_offset(source, m.start());
                push_backend_route(&mut out, &owner, &method, &norm, "", line_no);
            }
        }
        "rust" => {
            let axum_re = RUST_AXUM_RE.get_or_init(|| {
                Regex::new(r#"\.route\s*\(\s*"(/[^"]+)"\s*,\s*(get|post|put|delete|patch|any)\s*\(\s*([A-Za-z0-9_:]+)"#).unwrap()
            });
            let utoipa_re = RUST_UTOIPA_RE.get_or_init(|| {
                Regex::new(r#"(?s)#\[utoipa::path\s*\(\s*(get|post|put|delete|patch)\s*,[^)]*path\s*=\s*"(/[^"]+)""#).unwrap()
            });
            for caps in axum_re.captures_iter(source) {
                let m = caps.get(0).unwrap();
                let norm = normalize_api_url(caps.get(1).unwrap().as_str());
                let method = caps.get(2).unwrap().as_str().to_ascii_uppercase();
                let handler = caps.get(3).unwrap().as_str();
                let line_no = line_at_offset(source, m.start());
                push_backend_route(&mut out, &owner, &method, &norm, handler, line_no);
            }
            for caps in utoipa_re.captures_iter(source) {
                let m = caps.get(0).unwrap();
                let method = caps.get(1).unwrap().as_str().to_ascii_uppercase();
                let norm = normalize_api_url(caps.get(2).unwrap().as_str());
                let line_no = line_at_offset(source, m.start());
                push_backend_route(&mut out, &owner, &method, &norm, "", line_no);
            }
        }
        "java" => {
            let re = JAVA_SPRING_RE.get_or_init(|| {
                Regex::new(r#"@(Get|Post|Put|Delete|Patch|Request)Mapping\s*\(\s*(?:value\s*=\s*|path\s*=\s*)?["']([^"']+)["']"#).unwrap()
            });
            for caps in re.captures_iter(source) {
                let m = caps.get(0).unwrap();
                let method = caps.get(1).unwrap().as_str().to_ascii_uppercase();
                let norm = normalize_api_url(caps.get(2).unwrap().as_str());
                let line_no = line_at_offset(source, m.start());
                push_backend_route(&mut out, &owner, &method, &norm, "", line_no);
            }
        }
        "csharp" => {
            let re = CSHARP_ROUTE_RE.get_or_init(|| {
                Regex::new(r#"\[(HttpGet|HttpPost|HttpPut|HttpDelete|HttpPatch|Route)\s*\(\s*"([^"]+)"\s*\)\]"#).unwrap()
            });
            for caps in re.captures_iter(source) {
                let m = caps.get(0).unwrap();
                let method = caps
                    .get(1)
                    .unwrap()
                    .as_str()
                    .trim_start_matches("Http")
                    .to_ascii_uppercase();
                let norm = normalize_api_url(caps.get(2).unwrap().as_str());
                let line_no = line_at_offset(source, m.start());
                push_backend_route(&mut out, &owner, &method, &norm, "", line_no);
            }
        }
        _ => {}
    }

    out
}

fn push_backend_route(
    out: &mut ParsedFile,
    owner: &str,
    method: &str,
    norm_url: &str,
    handler: &str,
    line_no: usize,
) {
    if norm_url.is_empty() {
        return;
    }
    let key = format!("{method} {norm_url}");
    out.call_edges.push(CallEdgeRow {
        caller_qual: owner.to_string(),
        kind: "api_route".to_string(),
        callee: key.clone(),
        receiver: String::new(),
        event_name: method.to_string(),
        handler: handler.to_string(),
        str_literals: vec![norm_url.to_string()],
        line_start: line_no,
        line_end: line_no,
    });
    out.entry_candidates.push(EntryCandidateRow {
        origin: "backend_route".to_string(),
        owner_class: owner.to_string(),
        category: "api_route".to_string(),
        display_text: key,
        target_hint: handler.to_string(),
        target_file: String::new(),
        confidence: 0.9,
        line_start: line_no,
        line_end: line_no,
        snippet: format!("{method} {norm_url}"),
    });
}
