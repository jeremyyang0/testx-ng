//! 基于 `tree-sitter` 的多语言 AST 精准提取器：
//! 覆盖 C、C++、TypeScript、TSX、JavaScript/JSX、Python、Rust、Java、C#；
//! 提取类/结构体/接口/Trait/枚举/组件/函数/方法符号、基类继承列表、方法签名、精确 1-based 行号及常见调用边。

use tree_sitter::{Language, Node, Parser};

use super::{CallEdgeRow, ParsedFile, SymbolRow};

fn language_for(lang: &str) -> Option<Language> {
    match lang {
        "c" => Some(tree_sitter_c::LANGUAGE.into()),
        "cpp" => Some(tree_sitter_cpp::LANGUAGE.into()),
        "ts" => Some(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
        "tsx" => Some(tree_sitter_typescript::LANGUAGE_TSX.into()),
        "js" | "jsx" => Some(tree_sitter_javascript::LANGUAGE.into()),
        "python" => Some(tree_sitter_python::LANGUAGE.into()),
        "rust" => Some(tree_sitter_rust::LANGUAGE.into()),
        "java" => Some(tree_sitter_java::LANGUAGE.into()),
        "csharp" => Some(tree_sitter_c_sharp::LANGUAGE.into()),
        _ => None,
    }
}

/// C++/Qt 预处理：等长擦除 `Q_OBJECT`、`slots:`、`signals:`、`Q_PROPERTY(...)` 与 DLL 导出宏，
/// 让 `tree-sitter-cpp` 解析 Qt 头文件时零语法错误且所有字节偏移和行号保持 1:1 精确对齐。
pub fn normalize_qt_cpp_for_ts(src: &str) -> String {
    use regex::Regex;
    use std::sync::OnceLock;

    static SLOTS_RE: OnceLock<Regex> = OnceLock::new();
    static SIGNALS_RE: OnceLock<Regex> = OnceLock::new();
    static LINE_MACRO_RE: OnceLock<Regex> = OnceLock::new();
    static NOISE_KW_RE: OnceLock<Regex> = OnceLock::new();

    let slots_re = SLOTS_RE
        .get_or_init(|| Regex::new(r"\b(public|protected|private)\s+(?:slots|Q_SLOTS)\s*:").unwrap());
    let signals_re = SIGNALS_RE.get_or_init(|| Regex::new(r"\b(?:signals|Q_SIGNALS)\s*:").unwrap());
    let line_macro_re = LINE_MACRO_RE.get_or_init(|| {
        Regex::new(r"\b(?:Q_PROPERTY|Q_INTERFACES|Q_ENUM|Q_ENUMS|Q_FLAG|Q_FLAGS|Q_DECLARE_FLAGS)\s*\([^;\n]*\)").unwrap()
    });
    let noise_kw_re = NOISE_KW_RE.get_or_init(|| {
        Regex::new(r"\b(?:Q_OBJECT|Q_GADGET|Q_INVOKABLE|Q_SLOT|Q_SIGNAL|Q_DECL_EXPORT|Q_DECL_IMPORT|Q_DECL_OVERRIDE)\b").unwrap()
    });

    let blank_same_len = |s: &str| -> String {
        s.chars()
            .map(|c| if c == '\n' { '\n' } else { ' ' })
            .collect()
    };

    let s1 = slots_re.replace_all(src, |caps: &regex::Captures| {
        let full = caps.get(0).unwrap().as_str();
        let vis = caps.get(1).unwrap().as_str();
        let pad = full.len().saturating_sub(vis.len() + 1);
        format!("{vis}:{}", " ".repeat(pad))
    });
    let s2 = signals_re.replace_all(&s1, |caps: &regex::Captures| {
        let full = caps.get(0).unwrap().as_str();
        let pad = full.len().saturating_sub(7);
        format!("public:{}", " ".repeat(pad))
    });
    let s3 = line_macro_re.replace_all(&s2, |caps: &regex::Captures| {
        blank_same_len(caps.get(0).unwrap().as_str())
    });
    let s4 = noise_kw_re.replace_all(&s3, |caps: &regex::Captures| {
        " ".repeat(caps.get(0).unwrap().as_str().len())
    });
    s4.into_owned()
}

pub fn parse_with_treesitter(lang: &str, source: &str) -> ParsedFile {
    let mut out = ParsedFile::default();
    let Some(ts_lang) = language_for(lang) else {
        return out;
    };
    let normalized;
    let parse_src = if lang == "cpp" {
        normalized = normalize_qt_cpp_for_ts(source);
        normalized.as_str()
    } else {
        source
    };

    let mut parser = Parser::new();
    if parser.set_language(&ts_lang).is_err() {
        return out;
    }
    let Some(tree) = parser.parse(parse_src, None) else {
        return out;
    };

    let bytes = parse_src.as_bytes();
    let mut ctx = WalkCtx {
        lang,
        bytes,
        scope_stack: Vec::new(),
        out: &mut out,
    };
    walk_node(tree.root_node(), &mut ctx);
    out
}

struct WalkCtx<'a> {
    lang: &'a str,
    bytes: &'a [u8],
    scope_stack: Vec<String>,
    out: &'a mut ParsedFile,
}

impl<'a> WalkCtx<'a> {
    fn text(&self, node: Node) -> String {
        node.utf8_text(self.bytes).unwrap_or("").to_string()
    }

    fn first_line_sig(&self, node: Node) -> String {
        let raw = self.text(node);
        let first = raw
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .trim_end_matches('{')
            .trim();
        first.chars().take(180).collect()
    }

    fn current_parent(&self) -> String {
        self.scope_stack.join("::")
    }

    fn qualify(&self, name: &str) -> String {
        if self.scope_stack.is_empty() || name.contains("::") || name.contains('.') {
            name.to_string()
        } else {
            let sep = match self.lang {
                "cpp" | "c" | "rust" => "::",
                _ => ".",
            };
            format!("{}{sep}{name}", self.scope_stack.join(sep))
        }
    }

    fn push_symbol(
        &mut self,
        name: String,
        kind: &str,
        base_classes: Vec<String>,
        node: Node,
    ) {
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() || trimmed.len() > 160 {
            return;
        }
        let simple_name = trimmed
            .rsplit("::")
            .next()
            .unwrap_or(&trimmed)
            .rsplit('.')
            .next()
            .unwrap_or(&trimmed)
            .to_string();
        let parent_name = if trimmed.contains("::") {
            trimmed
                .rsplit_once("::")
                .map(|(p, _)| p.to_string())
                .unwrap_or_default()
        } else {
            self.current_parent()
        };
        let qualified_name = if trimmed.contains("::") || trimmed.contains('.') {
            trimmed
        } else {
            self.qualify(&simple_name)
        };
        let line_start = node.start_position().row + 1;
        let line_end = (node.end_position().row + 1).max(line_start);
        let signature = self.first_line_sig(node);
        self.out.symbols.push(SymbolRow {
            name: simple_name,
            qualified_name,
            kind: kind.to_string(),
            parent_name,
            base_classes,
            specifiers: Vec::new(),
            signature,
            line_start,
            line_end,
        });
    }
}

fn find_child_by_kinds<'a>(node: Node<'a>, kinds: &[&str]) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if kinds.contains(&child.kind()) {
            return Some(child);
        }
    }
    None
}

fn extract_ident_in_declarator(node: Node, bytes: &[u8]) -> String {
    match node.kind() {
        "identifier" | "field_identifier" | "type_identifier" | "destructor_name"
        | "qualified_identifier" | "operator_name" => {
            node.utf8_text(bytes).unwrap_or("").trim().to_string()
        }
        _ => {
            if let Some(decl) = node.child_by_field_name("declarator") {
                let s = extract_ident_in_declarator(decl, bytes);
                if !s.is_empty() {
                    return s;
                }
            }
            if let Some(name) = node.child_by_field_name("name") {
                let s = extract_ident_in_declarator(name, bytes);
                if !s.is_empty() {
                    return s;
                }
            }
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                let s = extract_ident_in_declarator(child, bytes);
                if !s.is_empty() {
                    return s;
                }
            }
            String::new()
        }
    }
}

fn extract_base_classes(node: Node, bytes: &[u8], lang: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        let k = child.kind();
        let is_heritage = matches!(
            k,
            "base_class_clause"
                | "class_heritage"
                | "extends_clause"
                | "implements_clause"
                | "superclass"
                | "super_interfaces"
                | "base_list"
                | "argument_list"
        );
        if is_heritage && (k != "argument_list" || lang == "python") {
            let raw = child.utf8_text(bytes).unwrap_or("");
            for piece in raw.split([',', '(', ')']) {
                let mut cur = piece.trim().trim_start_matches(':').trim();
                loop {
                    let prev = cur;
                    for kw in [
                        "extends",
                        "implements",
                        "public",
                        "protected",
                        "private",
                        "virtual",
                    ] {
                        if let Some(rest) = cur.strip_prefix(kw) {
                            if rest.is_empty()
                                || rest.starts_with(|c: char| c.is_whitespace())
                            {
                                cur = rest.trim();
                            }
                        }
                    }
                    if cur == prev {
                        break;
                    }
                }
                let cleaned = cur;
                // 去掉泛型参数 <...> 并取最后一级类名
                let no_generic = cleaned.split('<').next().unwrap_or("").trim();
                let simple = no_generic
                    .rsplit("::")
                    .next()
                    .unwrap_or("")
                    .rsplit('.')
                    .next()
                    .unwrap_or("")
                    .trim();
                if !simple.is_empty()
                    && simple.len() <= 80
                    && simple
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && !matches!(simple, "object" | "ABC" | "Protocol")
                    && !out.contains(&simple.to_string())
                {
                    out.push(simple.to_string());
                }
            }
        }
    }
    out
}

fn walk_node(node: Node, ctx: &mut WalkCtx) {
    let kind = node.kind();

    // 1. 收集字符串字面量（中文字面量与长错误码/标识，用于 Tantivy 搜索提权）
    if matches!(
        kind,
        "string_literal" | "string" | "string_fragment" | "template_string"
    ) {
        let raw = ctx.text(node);
        let unquoted = raw.trim_matches(|c| matches!(c, '"' | '\'' | '`')).trim();
        if unquoted.len() >= 3
            && unquoted.len() <= 200
            && (unquoted.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
                || unquoted.starts_with('/')
                || unquoted.contains('_'))
            && ctx.out.string_literals.len() < 400
        {
            ctx.out.string_literals.push(unquoted.to_string());
        }
    }

    // 2. 提取作用域符号（类 / 结构体 / 接口 / Trait / 枚举 / 命名空间 / impl）
    let mut pushed_scope = false;
    match kind {
        "class_specifier" | "struct_specifier" => {
            // 仅收录带花括号体 `{ ... }` 的定义，跳过前向声明 `class Foo;`
            let has_body = node.child_by_field_name("body").is_some();
            if has_body {
                if let Some(name_node) = node.child_by_field_name("name") {
                    let name = ctx.text(name_node);
                    let bases = extract_base_classes(node, ctx.bytes, ctx.lang);
                    let skind = if kind == "struct_specifier" {
                        "struct"
                    } else {
                        "class"
                    };
                    ctx.push_symbol(name.clone(), skind, bases, node);
                    ctx.scope_stack.push(name);
                    pushed_scope = true;
                }
            }
        }
        "namespace_definition" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                if !name.is_empty() {
                    ctx.scope_stack.push(name);
                    pushed_scope = true;
                }
            }
        }
        "class_declaration" | "class_definition" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let bases = extract_base_classes(node, ctx.bytes, ctx.lang);
                ctx.push_symbol(name.clone(), "class", bases, node);
                ctx.scope_stack.push(name);
                pushed_scope = true;
            }
        }
        "interface_declaration" | "trait_item" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let bases = extract_base_classes(node, ctx.bytes, ctx.lang);
                let skind = if kind == "trait_item" {
                    "trait"
                } else {
                    "interface"
                };
                ctx.push_symbol(name.clone(), skind, bases, node);
                ctx.scope_stack.push(name);
                pushed_scope = true;
            }
        }
        "struct_item" | "struct_declaration" | "record_declaration" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let bases = extract_base_classes(node, ctx.bytes, ctx.lang);
                ctx.push_symbol(name.clone(), "struct", bases, node);
                ctx.scope_stack.push(name);
                pushed_scope = true;
            }
        }
        "enum_item" | "enum_declaration" | "enum_specifier" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                if !name.is_empty() {
                    ctx.push_symbol(name, "enum", Vec::new(), node);
                }
            }
        }
        "impl_item" => {
            if let Some(ty_node) = node.child_by_field_name("type") {
                let raw_ty = ctx.text(ty_node);
                let simple = raw_ty.split('<').next().unwrap_or(&raw_ty).trim().to_string();
                if !simple.is_empty() {
                    ctx.scope_stack.push(simple);
                    pushed_scope = true;
                }
            }
        }
        "function_definition" | "function_declaration" | "function_item" | "method_definition"
        | "method_declaration" | "constructor_declaration" => {
            let name = node
                .child_by_field_name("name")
                .map(|n| ctx.text(n))
                .or_else(|| {
                    node.child_by_field_name("declarator")
                        .map(|d| extract_ident_in_declarator(d, ctx.bytes))
                })
                .unwrap_or_default();
            if !name.is_empty() {
                let skind = if !ctx.scope_stack.is_empty() || name.contains("::") {
                    "method"
                } else if matches!(ctx.lang, "tsx" | "jsx")
                    && name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                {
                    "component"
                } else {
                    "function"
                };
                ctx.push_symbol(name.clone(), skind, Vec::new(), node);
                ctx.scope_stack.push(name);
                pushed_scope = true;
            }
        }
        // TS/JS `const Foo = (...) => { ... }` 顶层函数/组件导出
        "variable_declarator" if matches!(ctx.lang, "ts" | "tsx" | "js" | "jsx") => {
            if let (Some(name_node), Some(val_node)) = (
                node.child_by_field_name("name"),
                node.child_by_field_name("value"),
            ) {
                if matches!(val_node.kind(), "arrow_function" | "function_expression") {
                    let name = ctx.text(name_node);
                    let skind = if matches!(ctx.lang, "tsx" | "jsx")
                        && name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    {
                        "component"
                    } else {
                        "function"
                    };
                    ctx.push_symbol(name.clone(), skind, Vec::new(), node);
                    ctx.scope_stack.push(name);
                    pushed_scope = true;
                }
            }
        }
        // 3. 提取常见调用边（限制每文件最多 500 条防止巨型文件膨胀）
        "call_expression" | "call" | "method_invocation" | "invocation_expression" => {
            if ctx.out.call_edges.len() < 500 {
                if let Some(callee_node) = node
                    .child_by_field_name("function")
                    .or_else(|| node.child_by_field_name("name"))
                    .or_else(|| {
                        find_child_by_kinds(
                            node,
                            &[
                                "identifier",
                                "field_expression",
                                "member_expression",
                                "scoped_identifier",
                                "attribute",
                            ],
                        )
                    })
                {
                    let raw_callee = ctx.text(callee_node);
                    let trimmed = raw_callee.trim();
                    let (receiver, callee) = if let Some((r, c)) = trimmed.rsplit_once("->") {
                        (r.trim().to_string(), c.trim().to_string())
                    } else if let Some((r, c)) = trimmed.rsplit_once('.') {
                        (r.trim().to_string(), c.trim().to_string())
                    } else if let Some((r, c)) = trimmed.rsplit_once("::") {
                        (r.trim().to_string(), c.trim().to_string())
                    } else {
                        (String::new(), trimmed.to_string())
                    };
                    if !callee.is_empty()
                        && callee.len() <= 100
                        && !is_noisy_callee(&callee)
                    {
                        let line_start = node.start_position().row + 1;
                        let line_end = (node.end_position().row + 1).max(line_start);
                        // 收集调用参数中的简短字符串字面量（如命令名、事件名、路由）
                        let mut lits = Vec::new();
                        if let Some(args) = node.child_by_field_name("arguments") {
                            let mut ac = args.walk();
                            for a in args.children(&mut ac) {
                                if matches!(a.kind(), "string_literal" | "string") {
                                    let s = ctx
                                        .text(a)
                                        .trim_matches(|c| matches!(c, '"' | '\'' | '`'))
                                        .to_string();
                                    if !s.is_empty() && s.len() <= 120 {
                                        lits.push(s);
                                        if lits.len() >= 4 {
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        ctx.out.call_edges.push(CallEdgeRow {
                            caller_qual: ctx.current_parent(),
                            kind: "call".to_string(),
                            callee,
                            receiver: receiver.chars().take(80).collect(),
                            event_name: String::new(),
                            handler: String::new(),
                            str_literals: lits,
                            line_start,
                            line_end,
                        });
                    }
                }
            }
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_node(child, ctx);
    }

    if pushed_scope {
        ctx.scope_stack.pop();
    }
}

fn is_noisy_callee(name: &str) -> bool {
    matches!(
        name,
        "len"
            | "size"
            | "empty"
            | "push"
            | "push_back"
            | "append"
            | "clone"
            | "to_string"
            | "toString"
            | "unwrap"
            | "unwrap_or"
            | "map"
            | "filter"
            | "collect"
            | "iter"
            | "into"
            | "from"
            | "trim"
            | "format"
            | "println"
            | "print"
            | "log"
            | "debug"
            | "info"
            | "warn"
            | "error"
            | "tr"
            | "QString"
            | "std"
            | "str"
            | "int"
            | "float"
            | "bool"
            | "list"
            | "dict"
            | "set"
            | "Some"
            | "None"
            | "Ok"
            | "Err"
    )
}
