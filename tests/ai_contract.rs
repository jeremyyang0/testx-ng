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

#[tokio::test]
async fn internal_ai_git_bridge_enforces_token_and_returns_expected_schema() {
    use std::process::Command;
    use testx::domain::Project;
    use testx::httpapi::{build_router, Dependencies};
    use testx::service::AuthService;
    use tokio::net::TcpListener;

    // 1. 构造本地临时 Git 仓库供 /internal/ai/git/branches 真实探测
    let tmp = tempfile::tempdir().unwrap();
    let repo_dir = tmp.path().join("bridge-repo");
    fs::create_dir_all(&repo_dir).unwrap();
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(&repo_dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.name", "TestX"]);
    run_git(&["config", "user.email", "testx@local"]);
    fs::write(repo_dir.join("README.md"), "hello\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "init"]);
    run_git(&["checkout", "-b", "release/2.0"]);
    run_git(&["checkout", "main"]);

    // 2. 启动开启强制 JWT 鉴权的真实 testx-ng 路由器，验证 /internal/ai/git/* 仅受内部令牌保护且不被 JWT 拦截
    let store: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&store)));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&store), Arc::clone(&tokens)));
    let credentials = Arc::new(CredentialService::new(Arc::clone(&store), "bridge-secret"));
    let rbac = Arc::new(RBACService::new(Arc::clone(&store)).await.unwrap());
    let auth = Arc::new(AuthService::new(true, "admin", "admin123", "jwt-secret"));
    auth.set_rbac(Arc::clone(&rbac));

    let cred = credentials
        .create(
            "企业 GitLab",
            "git.example.com",
            "token",
            "oauth2",
            "glpat-super-secret",
        )
        .await
        .unwrap();
    let mut proj = Project::default();
    proj.id = "proj-1".to_string();
    proj.name = "仿真测试项目".to_string();
    proj.repository = "https://git.example.com/team/sim-app.git".to_string();
    proj.git_credential_id = cred.id.clone();
    proj.framework_name = "markrunner".to_string();
    store.create_project(proj).await.unwrap();

    let internal_token = "internal-git-bridge-token".to_string();
    let app = build_router(Dependencies {
        bridge: Some(bridge),
        tokens: Some(tokens),
        auth: Some(auth),
        rbac: Some(rbac),
        credentials: Some(credentials),
        ai_internal_token: internal_token.clone(),
        ..Default::default()
    })
    .await;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 3. 无令牌 / 错误令牌必须返回 401
    let no_tok = client
        .get(format!("{base}/internal/ai/git/projects"))
        .send()
        .await
        .unwrap();
    assert_eq!(no_tok.status(), reqwest::StatusCode::UNAUTHORIZED);

    let bad_tok = client
        .get(format!("{base}/internal/ai/git/credentials"))
        .header("X-TestX-Internal-Token", "wrong-token")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_tok.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 4. 正确令牌返回完整项目与凭据元信息（且绝不泄露明文密钥或密文）
    let projs: Value = client
        .get(format!("{base}/internal/ai/git/projects"))
        .header("X-TestX-Internal-Token", &internal_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(projs["items"][0]["id"].as_str(), Some("proj-1"));
    assert_eq!(
        projs["items"][0]["repository"].as_str(),
        Some("https://git.example.com/team/sim-app.git")
    );

    let creds_val: Value = client
        .get(format!("{base}/internal/ai/git/credentials"))
        .header("X-TestX-Internal-Token", &internal_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(creds_val["items"][0]["host_pattern"].as_str(), Some("git.example.com"));
    assert_eq!(creds_val["items"][0]["auth_type"].as_str(), Some("token"));
    assert!(!creds_val.to_string().contains("glpat-super-secret"));

    // 5. 按项目/仓库解析解密后的凭据
    let resolved: Value = client
        .post(format!("{base}/internal/ai/git/resolve-credential"))
        .header("X-TestX-Internal-Token", &internal_token)
        .json(&serde_json::json!({ "project_id": "proj-1" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(resolved["found"].as_bool(), Some(true));
    assert_eq!(resolved["username"].as_str(), Some("oauth2"));
    assert_eq!(resolved["secret"].as_str(), Some("glpat-super-secret"));

    // 6. 真实探测本地仓库分支列表
    let branches: Value = client
        .post(format!("{base}/internal/ai/git/branches"))
        .header("X-TestX-Internal-Token", &internal_token)
        .json(&serde_json::json!({ "repo_url": repo_dir.to_string_lossy().to_string() }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let list: Vec<&str> = branches["branches"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(list.contains(&"main") && list.contains(&"release/2.0"));
}
