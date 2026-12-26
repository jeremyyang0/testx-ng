use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};
use url::Url;
use utoipa::ToSchema;

use crate::domain;
use crate::service::{CredentialService, ServiceError, ServiceResult};

const GIT_BRANCH_QUERY_TIMEOUT: Duration = Duration::from_secs(30);
const GIT_COMMIT_RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);
const BRANCH_CACHE_TTL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct GitBranchQueryResult {
    /// 项目是否已配置代码仓库地址
    pub configured: bool,
    /// 远端可选分支列表（默认分支排在首位）
    #[serde(default)]
    pub branches: Vec<String>,
    /// 远端 HEAD 指向的默认分支
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_branch: Option<String>,
    /// 本次查询是否命中服务端短期缓存
    #[serde(default)]
    pub cached: bool,
}

#[derive(Debug, Clone)]
struct CachedBranches {
    expires_at: Instant,
    branches: Vec<String>,
    default_branch: Option<String>,
}

fn branch_cache() -> &'static RwLock<HashMap<String, CachedBranches>> {
    static CACHE: OnceLock<RwLock<HashMap<String, CachedBranches>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn scp_like_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[^/@:\s]+@[^/:\s]+:.+$").unwrap())
}

fn windows_abs_path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z]:[\\/]").unwrap())
}

fn scheme_prefix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z][A-Za-z0-9+.-]*:").unwrap())
}

fn url_userinfo_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(https?://)[^/@\s]+@").unwrap())
}

/// 校验仓库地址，阻止 Git `ext::` 协议与命令行选项注入。
pub fn validate_repository_address(repository: &str) -> Result<String, String> {
    let value = repository.trim();
    if value.is_empty() {
        return Err("项目未配置代码仓库地址".to_string());
    }
    if value.starts_with('-')
        || value.contains('\0')
        || value.to_ascii_lowercase().starts_with("ext::")
    {
        return Err("项目代码仓库地址不合法".to_string());
    }

    if windows_abs_path_re().is_match(value) || value.starts_with(r"\\") {
        return Ok(value.to_string());
    }
    if scp_like_re().is_match(value) {
        return Ok(value.to_string());
    }

    if let Ok(parsed) = Url::parse(value) {
        let scheme = parsed.scheme().to_ascii_lowercase();
        if matches!(scheme.as_str(), "http" | "https" | "ssh" | "git" | "file") {
            return Ok(value.to_string());
        }
        return Err("项目代码仓库协议不受支持".to_string());
    }

    // 支持部署机上的本地绝对仓库路径，便于离线环境与自动化测试
    if Path::new(value).is_absolute() || !scheme_prefix_re().is_match(value) {
        return Ok(value.to_string());
    }
    Err("项目代码仓库地址不合法".to_string())
}

/// 解析 `git ls-remote --symref <repo> HEAD refs/heads/*` 输出，并将默认分支排在首位。
pub fn parse_ls_remote_output(
    stdout: &str,
) -> (Vec<String>, Option<String>, BTreeMap<String, String>) {
    let mut branches = HashSet::new();
    let mut commits = BTreeMap::new();
    let mut default_branch: Option<String> = None;

    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("ref: ") {
            if let Some((ref_name, target)) = rest.split_once('\t') {
                if target.trim() == "HEAD" {
                    if let Some(branch) = ref_name.strip_prefix("refs/heads/") {
                        if !branch.is_empty() {
                            default_branch = Some(branch.to_string());
                        }
                    }
                }
            }
            continue;
        }

        if let Some((oid, ref_name)) = line.split_once('\t') {
            if let Some(branch) = ref_name.strip_prefix("refs/heads/") {
                if !branch.is_empty() {
                    branches.insert(branch.to_string());
                    if oid.len() == 40 && oid.chars().all(|c| c.is_ascii_hexdigit()) {
                        commits.insert(branch.to_string(), oid.to_string());
                    }
                }
            }
        }
    }

    let mut ordered: Vec<String> = branches.iter().cloned().collect();
    ordered.sort_by(|a, b| {
        a.to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    if let Some(ref def) = default_branch {
        if let Some(pos) = ordered.iter().position(|b| b == def) {
            let item = ordered.remove(pos);
            ordered.insert(0, item);
        }
    }

    (ordered, default_branch, commits)
}

/// 提取 HTTP(S) 仓库的目标 origin（`http://host` 或 `https://host:port`），仅在 URL 未自带凭据时返回。
fn http_origin_for_credential(repository: &str) -> Option<String> {
    let parsed = Url::parse(repository.trim()).ok()?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    let host_formatted = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host
    };
    let default_port = if scheme == "https" { 443 } else { 80 };
    match parsed.port() {
        Some(p) if p != default_port => Some(format!("{scheme}://{host_formatted}:{p}")),
        _ => Some(format!("{scheme}://{host_formatted}")),
    }
}

/// 压缩并脱敏 Git 错误输出，避免仓库地址、URL 内嵌账号或 Token 随错误响应泄漏。
pub fn short_git_error(
    stderr: &str,
    repository: &str,
    credential: Option<&(String, String)>,
) -> String {
    let last_line = stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("未知 Git 错误");
    let mut sanitized = last_line.replace(repository, "<repository>");
    sanitized = url_userinfo_re()
        .replace_all(&sanitized, "${1}***@")
        .into_owned();
    if let Some((user, secret)) = credential {
        if !secret.is_empty() {
            sanitized = sanitized.replace(secret, "***");
        }
        if !user.is_empty() {
            sanitized = sanitized.replace(user, "***");
        }
    }
    sanitized.chars().take(300).collect()
}

/// 查询指定项目的远端 Git 分支列表（支持 60s 内存缓存与 `refresh=true` 强制实时查询）。
pub async fn query_project_branches(
    proj: &domain::Project,
    credentials: Option<&CredentialService>,
    refresh: bool,
) -> ServiceResult<GitBranchQueryResult> {
    let repo = proj.repository.trim();
    if repo.is_empty() {
        return Ok(GitBranchQueryResult {
            configured: false,
            branches: Vec::new(),
            default_branch: None,
            cached: false,
        });
    }

    let validated_repo = validate_repository_address(repo).map_err(ServiceError::InvalidInput)?;
    let cache_key = format!("{}::{}", validated_repo, proj.git_credential_id.trim());

    if !refresh {
        if let Some(entry) = branch_cache()
            .read()
            .ok()
            .and_then(|guard| guard.get(&cache_key).cloned())
        {
            if entry.expires_at > Instant::now() {
                return Ok(GitBranchQueryResult {
                    configured: true,
                    branches: entry.branches,
                    default_branch: entry.default_branch,
                    cached: true,
                });
            }
        }
    }

    let cred = match credentials {
        Some(svc) => svc.resolve_for_project(proj).await,
        None => None,
    };

    let (branches, default_branch) = query_remote_branches_uncached(validated_repo, cred)
        .await
        .map_err(ServiceError::InvalidInput)?;

    if let Ok(mut guard) = branch_cache().write() {
        guard.insert(
            cache_key,
            CachedBranches {
                expires_at: Instant::now() + BRANCH_CACHE_TTL,
                branches: branches.clone(),
                default_branch: default_branch.clone(),
            },
        );
    }

    Ok(GitBranchQueryResult {
        configured: true,
        branches,
        default_branch,
        cached: false,
    })
}

/// 实时执行非交互式 `git ls-remote --symref` 获取远端分支，带 30 秒超时与凭据环境变量注入。
pub async fn query_remote_branches_uncached(
    repository: String,
    credential: Option<(String, String)>,
) -> Result<(Vec<String>, Option<String>), String> {
    let repo_addr = validate_repository_address(&repository)?;
    tokio::task::spawn_blocking(move || run_ls_remote_blocking(&repo_addr, credential.as_ref()))
        .await
        .map_err(|e| format!("查询分支任务异常终止: {e}"))?
}

fn run_ls_remote_blocking(
    repository: &str,
    credential: Option<&(String, String)>,
) -> Result<(Vec<String>, Option<String>), String> {
    let mut cmd = Command::new("git");
    cmd.args([
        "-c",
        "protocol.ext.allow=never",
        "ls-remote",
        "--symref",
        repository,
        "HEAD",
        "refs/heads/*",
    ])
    .env("GIT_TERMINAL_PROMPT", "0")
    .env("GIT_OPTIONAL_LOCKS", "0")
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    // 通过 Git 原生 GIT_CONFIG_* 环境变量按目标 origin 注入 Basic Auth 请求头，
    // 凭据绝不进入命令行参数与进程列表，也不随跨域名重定向泄漏。
    if let (Some(origin), Some((username, secret))) =
        (http_origin_for_credential(repository), credential)
    {
        if !secret.is_empty() {
            let user = if username.trim().is_empty() {
                "oauth2"
            } else {
                username.trim()
            };
            let encoded = BASE64_STANDARD.encode(format!("{user}:{secret}"));
            cmd.env("GIT_CONFIG_COUNT", "2")
                .env("GIT_CONFIG_KEY_0", "credential.helper")
                .env("GIT_CONFIG_VALUE_0", "")
                .env("GIT_CONFIG_KEY_1", format!("http.{origin}.extraHeader"))
                .env(
                    "GIT_CONFIG_VALUE_1",
                    format!("Authorization: Basic {encoded}"),
                );
        }
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err("服务端未安装 Git，无法获取分支".to_string());
        }
        Err(err) => {
            return Err(format!("启动 Git 获取分支失败: {err}"));
        }
    };

    let stdout_handle = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });

    let deadline = Instant::now() + GIT_BRANCH_QUERY_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("获取分支超时，请检查仓库网络或权限".to_string());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等待 Git 进程失败: {err}"));
            }
        }
    };

    let stdout_bytes = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr_bytes = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    if !status.success() {
        let stderr_text = String::from_utf8_lossy(&stderr_bytes);
        let short = short_git_error(&stderr_text, repository, credential);
        return Err(format!("获取分支失败: {short}"));
    }

    let stdout_text = String::from_utf8_lossy(&stdout_bytes);
    let (branches, default_branch, _) = parse_ls_remote_output(&stdout_text);
    if branches.is_empty() {
        return Err("仓库未返回任何远端分支".to_string());
    }
    Ok((branches, default_branch))
}

/// 解析 `git ls-remote --symref` 输出中目标分支/标签/默认 HEAD 对应的 40/64 位 Commit SHA。
pub fn parse_ls_remote_commit_for_ref(stdout: &str, branch: &str) -> Option<String> {
    let target = branch.trim();
    let mut head_oid: Option<String> = None;
    let mut default_branch_ref: Option<String> = None;
    let mut refs: HashMap<String, String> = HashMap::new();

    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("ref: ") {
            if let Some((ref_name, sym_target)) = rest.split_once('\t') {
                if sym_target.trim() == "HEAD" && !ref_name.trim().is_empty() {
                    default_branch_ref = Some(ref_name.trim().to_string());
                }
            }
            continue;
        }
        if let Some((oid, ref_name)) = line.split_once('\t') {
            let norm_oid = domain::normalize_git_commit(oid);
            if norm_oid.is_empty() {
                continue;
            }
            let r = ref_name.trim();
            if r == "HEAD" {
                head_oid = Some(norm_oid);
            } else if !r.is_empty() {
                refs.insert(r.to_string(), norm_oid);
            }
        }
    }

    if target.is_empty() {
        if let Some(oid) = head_oid {
            return Some(oid);
        }
        if let Some(def_ref) = default_branch_ref {
            if let Some(oid) = refs.get(&def_ref) {
                return Some(oid.clone());
            }
        }
        return None;
    }

    let stripped = target
        .strip_prefix("refs/heads/")
        .or_else(|| target.strip_prefix("refs/tags/"))
        .unwrap_or(target);

    for key in [
        format!("refs/heads/{stripped}"),
        format!("refs/tags/{stripped}^{{}}"),
        format!("refs/tags/{stripped}"),
        target.to_string(),
    ] {
        if let Some(oid) = refs.get(&key) {
            return Some(oid.clone());
        }
    }
    None
}

/// 实时解析项目代码仓库指定分支（或默认 HEAD）的最新 Commit SHA（不走分支列表缓存，超时 5 秒，失败不影响任务创建）。
pub async fn resolve_project_branch_commit(
    proj: &domain::Project,
    credentials: Option<&CredentialService>,
    branch: &str,
) -> Result<String, String> {
    let repo = proj.repository.trim();
    if repo.is_empty() {
        return Ok(String::new());
    }
    let trimmed_branch = branch.trim();
    // 若用户直接指定了完整 40/64 位十六进制 Commit SHA，无需联网解析
    if matches!(trimmed_branch.len(), 40 | 64)
        && trimmed_branch.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Ok(trimmed_branch.to_ascii_lowercase());
    }

    let validated_repo = validate_repository_address(repo)?;
    let cred = match credentials {
        Some(svc) => svc.resolve_for_project(proj).await,
        None => None,
    };
    let branch_owned = trimmed_branch.to_string();
    tokio::task::spawn_blocking(move || {
        run_ls_remote_commit_blocking(&validated_repo, cred.as_ref(), &branch_owned)
    })
    .await
    .map_err(|e| format!("解析分支 Commit 任务异常终止: {e}"))?
}

fn run_ls_remote_commit_blocking(
    repository: &str,
    credential: Option<&(String, String)>,
    branch: &str,
) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.args([
        "-c",
        "protocol.ext.allow=never",
        "ls-remote",
        "--symref",
        repository,
    ]);
    let trimmed = branch.trim();
    if trimmed.is_empty() {
        cmd.arg("HEAD");
    } else if trimmed.starts_with("refs/") {
        cmd.args([trimmed, &format!("{trimmed}^{{}}")]);
    } else {
        cmd.args([
            &format!("refs/heads/{trimmed}"),
            &format!("refs/tags/{trimmed}"),
            &format!("refs/tags/{trimmed}^{{}}"),
        ]);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    if let (Some(origin), Some((username, secret))) =
        (http_origin_for_credential(repository), credential)
    {
        if !secret.is_empty() {
            let user = if username.trim().is_empty() {
                "oauth2"
            } else {
                username.trim()
            };
            let encoded = BASE64_STANDARD.encode(format!("{user}:{secret}"));
            cmd.env("GIT_CONFIG_COUNT", "2")
                .env("GIT_CONFIG_KEY_0", "credential.helper")
                .env("GIT_CONFIG_VALUE_0", "")
                .env("GIT_CONFIG_KEY_1", format!("http.{origin}.extraHeader"))
                .env(
                    "GIT_CONFIG_VALUE_1",
                    format!("Authorization: Basic {encoded}"),
                );
        }
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err("服务端未安装 Git，无法解析分支 Commit".to_string());
        }
        Err(err) => {
            return Err(format!("启动 Git 解析分支 Commit 失败: {err}"));
        }
    };

    let stdout_handle = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });

    let deadline = Instant::now() + GIT_COMMIT_RESOLVE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("解析分支 Commit 超时".to_string());
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等待 Git 进程失败: {err}"));
            }
        }
    };

    let stdout_bytes = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr_bytes = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    if !status.success() {
        let stderr_text = String::from_utf8_lossy(&stderr_bytes);
        let short = short_git_error(&stderr_text, repository, credential);
        return Err(format!("解析分支 Commit 失败: {short}"));
    }

    let stdout_text = String::from_utf8_lossy(&stdout_bytes);
    parse_ls_remote_commit_for_ref(&stdout_text, trimmed)
        .ok_or_else(|| format!("未在远端仓库找到目标引用 `{trimmed}` 对应的 Commit"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn validates_repository_addresses_and_blocks_injection() {
        assert!(validate_repository_address("https://git.example.com/team/repo.git").is_ok());
        assert!(validate_repository_address("http://10.0.0.5:8080/qa/demo.git").is_ok());
        assert!(validate_repository_address("git@git.example.com:team/repo.git").is_ok());
        assert!(validate_repository_address("ssh://git@git.example.com/team/repo.git").is_ok());

        assert!(validate_repository_address("").is_err());
        assert!(validate_repository_address("--upload-pack=evil").is_err());
        assert!(validate_repository_address("ext::sh -c whoami").is_err());
        assert!(validate_repository_address("ftp://example.com/repo.git").is_err());
    }

    #[test]
    fn parses_ls_remote_output_with_default_branch_first() {
        let sample = "\
ref: refs/heads/develop\tHEAD\n\
1111111111111111111111111111111111111111\tHEAD\n\
2222222222222222222222222222222222222222\trefs/heads/release/2.0\n\
3333333333333333333333333333333333333333\trefs/heads/alpha\n\
1111111111111111111111111111111111111111\trefs/heads/develop\n\
4444444444444444444444444444444444444444\trefs/heads/Main\n";
        let (branches, def, commits) = parse_ls_remote_output(sample);
        assert_eq!(def.as_deref(), Some("develop"));
        assert_eq!(branches, vec!["develop", "alpha", "Main", "release/2.0"]);
        assert_eq!(
            commits.get("develop").map(String::as_str),
            Some("1111111111111111111111111111111111111111")
        );
    }

    #[test]
    fn redacts_secrets_and_url_userinfo_in_errors() {
        let cred = ("ci-bot".to_string(), "glpat-top-secret-999".to_string());
        let raw = "fatal: Authentication failed for 'https://ci-bot:glpat-top-secret-999@git.internal/team/repo.git/'";
        let clean = short_git_error(raw, "https://git.internal/team/repo.git", Some(&cred));
        assert!(!clean.contains("glpat-top-secret-999"));
        assert!(!clean.contains("ci-bot"));
        assert!(clean.contains("***"));
    }

    #[tokio::test]
    async fn queries_branches_from_real_local_git_repository_with_cache() {
        let dir = tempdir().unwrap();
        let repo = dir.path().join("sample-repo");
        std::fs::create_dir_all(&repo).unwrap();

        let run_git = |args: &[&str]| {
            let st = Command::new("git")
                .args(args)
                .current_dir(&repo)
                .status()
                .expect("git should be installed");
            assert!(st.success(), "git {args:?} failed");
        };
        run_git(&["init", "-b", "master"]);
        run_git(&["config", "user.email", "qa@example.com"]);
        run_git(&["config", "user.name", "QA"]);
        std::fs::write(repo.join("README.md"), "ok").unwrap();
        run_git(&["add", "README.md"]);
        run_git(&["commit", "-m", "init"]);
        run_git(&["checkout", "-b", "release/1.0"]);
        run_git(&["checkout", "-b", "feat/demo"]);
        run_git(&["checkout", "master"]);

        let proj = domain::Project {
            id: "proj-branch-test".to_string(),
            name: "branch-demo".to_string(),
            repository: repo.to_string_lossy().into_owned(),
            ..Default::default()
        };

        let first = query_project_branches(&proj, None, false).await.unwrap();
        assert!(first.configured);
        assert!(!first.cached);
        assert_eq!(first.default_branch.as_deref(), Some("master"));
        assert_eq!(first.branches, vec!["master", "feat/demo", "release/1.0"]);

        // 命中 60s 缓存
        let second = query_project_branches(&proj, None, false).await.unwrap();
        assert!(second.cached);
        assert_eq!(second.branches, first.branches);

        // 新建分支后 refresh=true 实时绕过缓存
        run_git(&["branch", "hotfix/urgent"]);
        let refreshed = query_project_branches(&proj, None, true).await.unwrap();
        assert!(!refreshed.cached);
        assert!(refreshed.branches.contains(&"hotfix/urgent".to_string()));

        // 验证实时解析默认分支、指定分支与直接传 40 位 Commit SHA
        let expected_master = String::from_utf8(
            Command::new("git")
                .args(["rev-parse", "master"])
                .current_dir(&repo)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_string();
        let resolved_default = resolve_project_branch_commit(&proj, None, "")
            .await
            .unwrap();
        assert_eq!(resolved_default, expected_master);

        run_git(&["checkout", "feat/demo"]);
        std::fs::write(repo.join("README.md"), "feat-change").unwrap();
        run_git(&["add", "README.md"]);
        run_git(&["commit", "-m", "feat commit"]);
        let expected_feat = String::from_utf8(
            Command::new("git")
                .args(["rev-parse", "feat/demo"])
                .current_dir(&repo)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_string();
        assert_ne!(expected_feat, expected_master);

        let resolved_feat = resolve_project_branch_commit(&proj, None, "feat/demo")
            .await
            .unwrap();
        assert_eq!(resolved_feat, expected_feat);

        // 直接传入完整 40 位 SHA（大小写不敏感）直接透传归一化
        let resolved_direct =
            resolve_project_branch_commit(&proj, None, &expected_master.to_ascii_uppercase())
                .await
                .unwrap();
        assert_eq!(resolved_direct, expected_master);
    }

    #[test]
    fn parses_ls_remote_commit_for_branch_tag_and_head() {
        let sample = "\
ref: refs/heads/main\tHEAD\n\
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\tHEAD\n\
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\trefs/heads/main\n\
bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\trefs/heads/release/1.0\n\
cccccccccccccccccccccccccccccccccccccccc\trefs/tags/v1.0.0\n\
dddddddddddddddddddddddddddddddddddddddd\trefs/tags/v1.0.0^{}\n";
        assert_eq!(
            parse_ls_remote_commit_for_ref(sample, "").as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert_eq!(
            parse_ls_remote_commit_for_ref(sample, "release/1.0").as_deref(),
            Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
        );
        // 附注标签优先解析解引用后的目标提交 ^{}
        assert_eq!(
            parse_ls_remote_commit_for_ref(sample, "v1.0.0").as_deref(),
            Some("dddddddddddddddddddddddddddddddddddddddd")
        );
    }
}
