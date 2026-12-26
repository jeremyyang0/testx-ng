//! testx 与同仓 `ai/`（testx-ai Sidecar）之间的契约校验。
//!
//! testx-ai 的提示词、内置技能与工具逻辑以字符串引用 CommandBus 命令 ID，编译器无法发现改名或删除，
//! 因此在此用真实注册表逐一核对。

use regex::Regex;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use testx::command::{Bus, Deps};
use testx::service::{
    AnalyticsService, BridgeService, CredentialService, FrameworkService, HCIService, RBACService,
    SemanticAnalyticsService, TemplateService, TokenService,
};
use testx::store::memory::MemoryStore;
use testx::store::Store;

/// 与注册表中的领域取并集：即使某个领域被整体改名或移除，AI 侧的旧引用仍会被检出。
const AI_COMMAND_DOMAINS: &[&str] = &[
    "analytics",
    "execution",
    "failure",
    "framework",
    "knowledge",
    "machine",
    "project",
    "template",
];

fn repo_path(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn read(rel: &str) -> String {
    let path = repo_path(rel);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("读取 {} 失败: {e}", path.display()))
}

async fn registered_command_ids() -> BTreeSet<String> {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), tokens));
    let bus = Bus::new_registry(Deps {
        frameworks: Some(Arc::new(FrameworkService::new(Arc::clone(&repo)))),
        templates: Some(Arc::new(TemplateService::new(
            Arc::clone(&repo),
            Arc::clone(&bridge),
        ))),
        bridge: Some(bridge),
        analytics: Some(Arc::new(AnalyticsService::new(Arc::clone(&repo)))),
        semantic_analytics: Some(Arc::new(SemanticAnalyticsService::new(Arc::clone(&repo)))),
        rbac: Some(Arc::new(RBACService::new(Arc::clone(&repo)).await.unwrap())),
        hci: Some(Arc::new(HCIService::new(
            Arc::clone(&repo),
            "contract-test",
            None,
            Duration::from_secs(60),
        ))),
        credentials: Some(Arc::new(CredentialService::new(repo, "contract-test"))),
        ai_service_url: "http://testx-ai:8091".to_string(),
        ..Default::default()
    })
    .unwrap();
    bus.all().iter().map(|cmd| cmd.meta().id).collect()
}

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("读取 {} 失败: {e}", dir.display()))
    {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// 提取 Rust 源码中的字符串字面量及其起始行号。
///
/// 只看字面量是为了排除 `project.is_empty()` 这类与命令 ID 同形的代码；转义序列替换为空格，
/// 否则 `\nmachine.exec` 会被读成 `nmachine.exec` 而漏检。
fn string_literals(src: &str) -> Vec<(usize, String)> {
    let chars: Vec<char> = src.chars().collect();
    let at = |i: usize| chars.get(i).copied().unwrap_or('\0');
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1;
    while i < chars.len() {
        match chars[i] {
            '/' if at(i + 1) == '/' => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if at(i + 1) == '*' => {
                let mut depth = 1;
                i += 2;
                while i < chars.len() && depth > 0 {
                    match (chars[i], at(i + 1)) {
                        ('/', '*') => {
                            depth += 1;
                            i += 2;
                        }
                        ('*', '/') => {
                            depth -= 1;
                            i += 2;
                        }
                        (ch, _) => {
                            line += usize::from(ch == '\n');
                            i += 1;
                        }
                    }
                }
            }
            '\'' if at(i + 1) == '\\' => {
                i += 3;
                while i < chars.len() && chars[i] != '\'' {
                    i += 1;
                }
                i += 1;
            }
            '\'' if at(i + 2) == '\'' => i += 3,
            'r' if matches!(at(i + 1), '"' | '#') => {
                let hashes = chars[i + 1..].iter().take_while(|c| **c == '#').count();
                if at(i + 1 + hashes) != '"' {
                    i += 1;
                    continue;
                }
                let start_line = line;
                let mut text = String::new();
                i += hashes + 2;
                while i < chars.len()
                    && !(chars[i] == '"' && (1..=hashes).all(|n| at(i + n) == '#'))
                {
                    line += usize::from(chars[i] == '\n');
                    text.push(chars[i]);
                    i += 1;
                }
                i += hashes + 1;
                out.push((start_line, text));
            }
            '"' => {
                let start_line = line;
                let mut text = String::new();
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' {
                        text.push(' ');
                        i += 1;
                    } else {
                        text.push(chars[i]);
                    }
                    line += usize::from(at(i) == '\n');
                    i += 1;
                }
                i += 1;
                out.push((start_line, text));
            }
            ch => {
                line += usize::from(ch == '\n');
                i += 1;
            }
        }
    }
    out
}

/// 返回文本中引用的命令 ID；`machine.terminal_*` 形式的通配引用保留结尾 `*`。
fn command_refs(text: &str, domains: &BTreeSet<String>) -> Vec<String> {
    // 必须用 ASCII 词边界：Unicode 模式下汉字也算单词字符，"调用machine.exec" 会漏检。
    let re = Regex::new(r"(?-u:\b)([a-z][a-z0-9_]*)\.([a-z][a-z0-9_]*)?(\*)?").unwrap();
    re.captures_iter(text)
        .filter(|c| domains.contains(&c[1]) && (c.get(2).is_some() || c.get(3).is_some()))
        .map(|c| c[0].to_string())
        .collect()
}

fn is_registered(reference: &str, registered: &BTreeSet<String>) -> bool {
    match reference.strip_suffix('*') {
        Some(prefix) => registered.iter().any(|id| id.starts_with(prefix)),
        None => registered.contains(reference),
    }
}

#[tokio::test]
async fn command_ids_referenced_by_ai_are_registered() {
    let registered = registered_command_ids().await;
    let domains: BTreeSet<String> = registered
        .iter()
        .filter_map(|id| id.split_once('.'))
        .map(|(domain, _)| domain.to_string())
        .chain(AI_COMMAND_DOMAINS.iter().map(|d| d.to_string()))
        .collect();

    let mut files = Vec::new();
    rust_sources(&repo_path("ai/src"), &mut files);

    let mut seen = BTreeSet::new();
    let mut missing = Vec::new();
    for file in &files {
        let src = fs::read_to_string(file).unwrap();
        for (line, text) in string_literals(&src) {
            for reference in command_refs(&text, &domains) {
                if !is_registered(&reference, &registered) {
                    let rel = file.strip_prefix(env!("CARGO_MANIFEST_DIR")).unwrap();
                    missing.push(format!("{}:{line} {reference}", rel.display()));
                }
                seen.insert(reference);
            }
        }
    }

    // 防止源码搬迁或提取逻辑失效后，测试因为什么都没扫到而一直通过
    for expected in [
        "execution.get",
        "machine.exec",
        "machine.diagnostic_acquire",
    ] {
        assert!(
            seen.contains(expected),
            "未在 ai/src 中扫描到 {expected}: {seen:?}"
        );
    }
    assert!(
        missing.is_empty(),
        "testx-ai 引用了 testx 未注册的命令 ID（行号为所在字符串的起始行）:\n{}",
        missing.join("\n")
    );
}

#[test]
fn ai_and_web_versions_match_platform() {
    let manifest = read("ai/Cargo.toml");
    let ai_version = manifest
        .split("[package]")
        .nth(1)
        .and_then(|section| section.lines().find_map(|l| l.strip_prefix("version = ")))
        .map(|v| v.trim().trim_matches('"'))
        .expect("ai/Cargo.toml 缺少 [package] version");
    let web: Value = serde_json::from_str(&read("web/package.json")).unwrap();

    assert_eq!(
        ai_version,
        env!("CARGO_PKG_VERSION"),
        "ai/Cargo.toml 版本需与 testx 一致"
    );
    assert_eq!(
        web["version"],
        env!("CARGO_PKG_VERSION"),
        "web/package.json 版本需与 testx 一致"
    );
}

#[test]
fn command_refs_are_extracted_only_from_string_literals() {
    let src = r###"
        // "machine.in_comment"
        /* "machine.in_block" */
        let q = '"'; let e = '\''; fn f<'a>(x: &'a str) {}
        if project.is_empty() { project.get(1); }
        let a = "先\nmachine.exec，再调用machine.file_read。execution_pipeline.setup";
        let b = r#"用 "machine.terminal_*" 或 `execution.get`"#;
        let c = "以 machine. 结尾";
    "###;
    let domains: BTreeSet<String> = ["machine", "execution", "project"]
        .map(str::to_string)
        .into();
    let refs: Vec<(usize, String)> = string_literals(src)
        .into_iter()
        .flat_map(|(line, text)| {
            command_refs(&text, &domains)
                .into_iter()
                .map(move |r| (line, r))
        })
        .collect();
    let expected = [
        (6, "machine.exec"),
        (6, "machine.file_read"),
        (7, "machine.terminal_*"),
        (7, "execution.get"),
    ]
    .map(|(line, r)| (line, r.to_string()));
    assert_eq!(refs, expected);
}
