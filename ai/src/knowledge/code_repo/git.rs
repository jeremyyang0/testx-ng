//! 代码知识库 Git 裸仓库缓存、只读快照导出与任意版本 Diff 引擎：
//! - 借鉴老版 `repo.py` 共享裸仓库 `mirror.git` + 跨进程文件锁 + 只读快照隔离 + 凭据脱敏；
//! - 优先 `--filter=blob:none` 局部克隆并自动兼容回退，支持任意 Commit/Tag/Branch 按需拉取做 `code_diff`；
//! - 纯 Rust 流式 USTAR/PAX/GNU Tar 解包 `git archive`，零中间压缩包落盘，杜绝路径穿越与符号链接。

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::knowledge::domain::compute_repo_key;

const GIT_DEFAULT_TIMEOUT: Duration = Duration::from_secs(600);
const GIT_DIFF_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Default)]
pub struct GitCredentialPair {
    pub username: String,
    pub secret: String,
}

#[derive(Debug, Clone)]
pub struct PreparedSnapshot {
    pub repo_url: String,
    pub repo_key: String,
    pub commit: String,
    pub snapshot_dir: PathBuf,
    pub mirror_dir: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitFileChange {
    /// `A` | `M` | `D` | `R`
    pub status: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    #[serde(default)]
    pub additions: usize,
    #[serde(default)]
    pub deletions: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitDiffResult {
    pub base_ref: String,
    pub head_ref: String,
    pub base_commit: String,
    pub head_commit: String,
    pub total_files: usize,
    pub total_additions: usize,
    pub total_deletions: usize,
    pub files: Vec<GitFileChange>,
    pub patch: String,
    pub patch_truncated: bool,
}

pub fn validate_repo_url(raw: &str) -> Result<String, String> {
    let value = raw.trim();
    if value.is_empty() {
        return Err("代码仓库地址不能为空".to_string());
    }
    if value.starts_with('-')
        || value.contains('\0')
        || value.to_ascii_lowercase().starts_with("ext::")
    {
        return Err("代码仓库地址不合法".to_string());
    }
    Ok(value.to_string())
}

pub fn validate_git_ref(raw: &str) -> Result<String, String> {
    let r = raw.trim();
    if r.is_empty() || r.len() > 200 || r.starts_with('-') || r.contains('\0') {
        return Err("Git 分支/标签/提交标识不合法".to_string());
    }
    if !r
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '@' | '{' | '}' | '^' | '~' | '-'))
    {
        return Err("Git 分支/标签/提交标识包含非法字符".to_string());
    }
    Ok(r.to_string())
}

pub fn is_full_sha(raw: &str) -> bool {
    raw.len() == 40 && raw.chars().all(|c| c.is_ascii_hexdigit())
}

pub fn repo_base_dir(repo_root: &Path, repo_key: &str) -> PathBuf {
    repo_root.join("repos").join(repo_key)
}

pub fn mirror_dir_for(repo_root: &Path, repo_key: &str) -> PathBuf {
    repo_base_dir(repo_root, repo_key).join("mirror.git")
}

pub fn snapshot_dir_for(repo_root: &Path, repo_key: &str, commit: &str) -> PathBuf {
    repo_base_dir(repo_root, repo_key)
        .join("snapshots")
        .join(commit)
}

fn lock_file_for(repo_root: &Path, repo_key: &str) -> Result<File, String> {
    let lock_dir = repo_root.join("locks");
    fs::create_dir_all(&lock_dir).map_err(|e| format!("创建仓库锁目录失败: {e}"))?;
    let lock_path = lock_dir.join(format!("repo.{repo_key}.lock"));
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&lock_path)
        .map_err(|e| format!("打开仓库锁文件失败: {e}"))?;
    file.lock_exclusive()
        .map_err(|e| format!("获取仓库独占锁失败: {e}"))?;
    Ok(file)
}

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
    let host_fmt = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host
    };
    let default_port = if scheme == "https" { 443 } else { 80 };
    match parsed.port() {
        Some(p) if p != default_port => Some(format!("{scheme}://{host_fmt}:{p}")),
        _ => Some(format!("{scheme}://{host_fmt}")),
    }
}

fn sanitize_git_error(stderr: &str, repo_url: &str, cred: Option<&GitCredentialPair>) -> String {
    let last_line = stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("未知 Git 错误");
    let mut s = last_line.replace(repo_url, "<repository>");
    if let Some(c) = cred {
        if !c.secret.is_empty() {
            s = s.replace(&c.secret, "***");
        }
        if !c.username.is_empty() {
            s = s.replace(&c.username, "***");
        }
    }
    s.chars().take(320).collect()
}

fn build_git_command(
    args: &[&str],
    repo_url: &str,
    cred: Option<&GitCredentialPair>,
    cwd: Option<&Path>,
) -> Command {
    let mut cmd = Command::new("git");
    cmd.args([
        "-c",
        "protocol.ext.allow=never",
        "-c",
        "core.autocrlf=false",
        "-c",
        "core.symlinks=false",
    ]);
    if let Some(c) = cred {
        if !c.secret.is_empty() {
            if let Some(origin) = http_origin_for_credential(repo_url) {
                let user = if c.username.trim().is_empty() {
                    "oauth2"
                } else {
                    c.username.trim()
                };
                let encoded = BASE64_STANDARD.encode(format!("{user}:{}", c.secret));
                cmd.args([
                    "-c",
                    &format!("http.{origin}.extraHeader=Authorization: Basic {encoded}"),
                ]);
            }
        }
    }
    cmd.args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    cmd
}

fn run_git_capture(
    args: &[&str],
    repo_url: &str,
    cred: Option<&GitCredentialPair>,
    cwd: Option<&Path>,
    timeout: Duration,
    cancel: Option<&CancellationToken>,
) -> Result<Vec<u8>, String> {
    let mut cmd = build_git_command(args, repo_url, cred, cwd);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 git 失败（请确认运行环境已安装 git）: {e}"))?;

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut s) = stdout_pipe {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut s) = stderr_pipe {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });

    let started = Instant::now();
    let status = loop {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("操作已取消".to_string());
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if started.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("Git 操作超时（超过 {} 秒）", timeout.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(60));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(format!("等待 Git 进程失败: {e}"));
            }
        }
    };

    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    if !status.success() {
        let stderr_str = String::from_utf8_lossy(&stderr);
        return Err(format!(
            "Git 操作失败: {}",
            sanitize_git_error(&stderr_str, repo_url, cred)
        ));
    }
    Ok(stdout)
}

fn ensure_bare_mirror(
    repo_url: &str,
    mirror: &Path,
    cancel: Option<&CancellationToken>,
) -> Result<(), String> {
    if mirror.join("HEAD").is_file() {
        return Ok(());
    }
    if mirror.exists() {
        let _ = fs::remove_dir_all(mirror);
    }
    if let Some(parent) = mirror.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建裸仓库目录失败: {e}"))?;
    }
    let mirror_str = mirror.to_string_lossy().to_string();
    run_git_capture(
        &["init", "--bare", "--quiet", &mirror_str],
        repo_url,
        None,
        None,
        Duration::from_secs(30),
        cancel,
    )?;
    Ok(())
}

fn local_commit(
    repo_url: &str,
    mirror: &Path,
    git_ref: &str,
    cancel: Option<&CancellationToken>,
) -> Option<String> {
    let rev = format!("{git_ref}^{{commit}}");
    let out = run_git_capture(
        &["rev-parse", "--verify", "--quiet", "--end-of-options", &rev],
        repo_url,
        None,
        Some(mirror),
        Duration::from_secs(15),
        cancel,
    )
    .ok()?;
    let sha = String::from_utf8_lossy(&out).trim().to_string();
    if is_full_sha(&sha) {
        Some(sha)
    } else {
        None
    }
}

fn fetch_ref_into_mirror(
    repo_url: &str,
    mirror: &Path,
    git_ref: &str,
    cred: Option<&GitCredentialPair>,
    cancel: Option<&CancellationToken>,
) -> Result<String, String> {
    let git_ref = validate_git_ref(git_ref)?;
    if is_full_sha(&git_ref) {
        if let Some(sha) = local_commit(repo_url, mirror, &git_ref, cancel) {
            return Ok(sha);
        }
        // 优先尝试按 SHA 局部浅拉取
        let res = run_git_capture(
            &[
                "fetch",
                "--quiet",
                "--filter=blob:none",
                "--depth=1",
                "--no-tags",
                "--",
                repo_url,
                &git_ref,
            ],
            repo_url,
            cred,
            Some(mirror),
            GIT_DEFAULT_TIMEOUT,
            cancel,
        )
        .or_else(|_| {
            run_git_capture(
                &[
                    "fetch",
                    "--quiet",
                    "--depth=1",
                    "--no-tags",
                    "--",
                    repo_url,
                    &git_ref,
                ],
                repo_url,
                cred,
                Some(mirror),
                GIT_DEFAULT_TIMEOUT,
                cancel,
            )
        })
        .or_else(|_| {
            run_git_capture(
                &[
                    "fetch",
                    "--quiet",
                    "--force",
                    "--tags",
                    "--",
                    repo_url,
                    "+refs/heads/*:refs/heads/*",
                ],
                repo_url,
                cred,
                Some(mirror),
                GIT_DEFAULT_TIMEOUT,
                cancel,
            )
        });
        res?;
        let sha = local_commit(repo_url, mirror, &git_ref, cancel)
            .ok_or_else(|| format!("仓库中不存在提交 `{git_ref}`"))?;
        let anchor = format!("refs/kb/{sha}");
        let _ = run_git_capture(
            &["update-ref", &anchor, &sha],
            repo_url,
            None,
            Some(mirror),
            Duration::from_secs(15),
            cancel,
        );
        return Ok(sha);
    }

    let tmp_ref = format!("refs/kb-tmp/{}", uuid::Uuid::new_v4().simple());
    let refspec = format!("+{git_ref}:{tmp_ref}");
    // 优先使用 `--filter=blob:none` 局部克隆（支持保留提交历史用于快速 diff，同时不下载历史旧 blob）
    let fetch_res = run_git_capture(
        &[
            "fetch",
            "--quiet",
            "--filter=blob:none",
            "--no-tags",
            "--force",
            "--",
            repo_url,
            &refspec,
        ],
        repo_url,
        cred,
        Some(mirror),
        GIT_DEFAULT_TIMEOUT,
        cancel,
    )
    .or_else(|_| {
        // 兼容老版 Git 服务端不支持 partial clone：回退为浅拉取最近 50 层或 1 层
        run_git_capture(
            &[
                "fetch",
                "--quiet",
                "--depth=50",
                "--no-tags",
                "--force",
                "--",
                repo_url,
                &refspec,
            ],
            repo_url,
            cred,
            Some(mirror),
            GIT_DEFAULT_TIMEOUT,
            cancel,
        )
    })
    .or_else(|_| {
        run_git_capture(
            &[
                "fetch",
                "--quiet",
                "--depth=1",
                "--no-tags",
                "--force",
                "--",
                repo_url,
                &refspec,
            ],
            repo_url,
            cred,
            Some(mirror),
            GIT_DEFAULT_TIMEOUT,
            cancel,
        )
    });

    let commit_opt = if fetch_res.is_ok() {
        local_commit(repo_url, mirror, &tmp_ref, cancel)
    } else {
        None
    };
    let _ = run_git_capture(
        &["update-ref", "-d", &tmp_ref],
        repo_url,
        None,
        Some(mirror),
        Duration::from_secs(15),
        None,
    );

    if let Err(err) = fetch_res {
        // 也允许直接解析已有本地引用表达式（如 HEAD~1 / refs/heads/...）
        if let Some(local_sha) = local_commit(repo_url, mirror, &git_ref, cancel) {
            return Ok(local_sha);
        }
        return Err(format!("拉取分支或引用 `{git_ref}` 失败: {err}"));
    }
    let sha = commit_opt.ok_or_else(|| format!("仓库中不存在分支或引用 `{git_ref}`"))?;
    let anchor = format!("refs/kb/{sha}");
    let _ = run_git_capture(
        &["update-ref", &anchor, &sha],
        repo_url,
        None,
        Some(mirror),
        Duration::from_secs(15),
        cancel,
    );
    Ok(sha)
}

/// 校验并拼接安全的快照目标相对路径（阻断 `..`、盘符与绝对路径）。
fn safe_join_rel(root: &Path, raw_rel: &str) -> Option<PathBuf> {
    let cleaned = raw_rel.replace('\\', "/");
    let mut out = root.to_path_buf();
    let mut any = false;
    for comp in Path::new(&cleaned).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.is_empty() || s.contains('\0') {
                    return None;
                }
                out.push(seg);
                any = true;
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if any {
        Some(out)
    } else {
        None
    }
}

fn parse_tar_octal(field: &[u8]) -> usize {
    let trimmed = field
        .iter()
        .copied()
        .take_while(|&b| b != 0)
        .collect::<Vec<u8>>();
    let s = String::from_utf8_lossy(&trimmed).trim().to_string();
    usize::from_str_radix(&s, 8).unwrap_or(0)
}

fn parse_tar_cstr(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).to_string()
}

fn parse_pax_path(data: &[u8]) -> Option<String> {
    let mut i = 0;
    while i < data.len() {
        let sp = data[i..].iter().position(|&b| b == b' ')?;
        let len_str = std::str::from_utf8(&data[i..i + sp]).ok()?;
        let rec_len: usize = len_str.trim().parse().ok()?;
        if rec_len == 0 || i + rec_len > data.len() {
            break;
        }
        let rec = &data[i + sp + 1..i + rec_len];
        let rec = rec.strip_suffix(b"\n").unwrap_or(rec);
        if let Some(rest) = rec.strip_prefix(b"path=") {
            return Some(String::from_utf8_lossy(rest).to_string());
        }
        i += rec_len;
    }
    None
}

/// 纯 Rust 流式解包 `git archive --format=tar`（支持 USTAR、PAX `'x'` 长路径与 GNU `'L'` 长路径，跳过符号链接）。
fn extract_tar_stream<R: Read>(mut reader: R, target_root: &Path) -> Result<(), String> {
    fs::create_dir_all(target_root).map_err(|e| format!("创建快照目录失败: {e}"))?;
    let mut hdr = [0u8; 512];
    let mut next_pax_path: Option<String> = None;
    let mut next_gnu_longname: Option<String> = None;

    loop {
        match reader.read_exact(&mut hdr) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(format!("读取 git archive 流失败: {e}")),
        }
        if hdr.iter().all(|&b| b == 0) {
            break;
        }

        let size = parse_tar_octal(&hdr[124..136]);
        let typeflag = hdr[156];
        let name_part = parse_tar_cstr(&hdr[0..100]);
        let prefix_part = parse_tar_cstr(&hdr[345..500]);
        let default_name = if prefix_part.is_empty() {
            name_part
        } else {
            format!("{prefix_part}/{name_part}")
        };
        let pad = (512 - (size % 512)) % 512;

        match typeflag {
            b'x' => {
                let mut payload = vec![0u8; size];
                reader
                    .read_exact(&mut payload)
                    .map_err(|e| format!("读取 PAX 头失败: {e}"))?;
                if pad > 0 {
                    io::copy(&mut (&mut reader).take(pad as u64), &mut io::sink())
                        .map_err(|e| format!("跳过 tar 对齐失败: {e}"))?;
                }
                next_pax_path = parse_pax_path(&payload);
                continue;
            }
            b'g' => {
                io::copy(&mut (&mut reader).take((size + pad) as u64), &mut io::sink())
                    .map_err(|e| format!("跳过全局 PAX 头失败: {e}"))?;
                continue;
            }
            b'L' => {
                let mut payload = vec![0u8; size];
                reader
                    .read_exact(&mut payload)
                    .map_err(|e| format!("读取 GNU 长路径失败: {e}"))?;
                if pad > 0 {
                    io::copy(&mut (&mut reader).take(pad as u64), &mut io::sink())
                        .map_err(|e| format!("跳过 tar 对齐失败: {e}"))?;
                }
                next_gnu_longname = Some(parse_tar_cstr(&payload));
                continue;
            }
            _ => {}
        }

        let entry_path = next_pax_path
            .take()
            .or_else(|| next_gnu_longname.take())
            .unwrap_or(default_name);

        let is_regular = typeflag == b'0' || typeflag == 0;
        let is_dir = typeflag == b'5';

        if is_dir {
            if let Some(dest) = safe_join_rel(target_root, &entry_path) {
                let _ = fs::create_dir_all(&dest);
            }
            if size + pad > 0 {
                let _ = io::copy(&mut (&mut reader).take((size + pad) as u64), &mut io::sink());
            }
        } else if is_regular {
            if let Some(dest) = safe_join_rel(target_root, &entry_path) {
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent).map_err(|e| format!("创建快照父目录失败: {e}"))?;
                }
                let mut out =
                    File::create(&dest).map_err(|e| format!("写入快照文件失败: {e}"))?;
                io::copy(&mut (&mut reader).take(size as u64), &mut out)
                    .map_err(|e| format!("复制快照文件内容失败: {e}"))?;
                let _ = out.flush();
            } else if size > 0 {
                let _ = io::copy(&mut (&mut reader).take(size as u64), &mut io::sink());
            }
            if pad > 0 {
                let _ = io::copy(&mut (&mut reader).take(pad as u64), &mut io::sink());
            }
        } else {
            // 跳过符号链接、硬链接、FIFO 等非普通文件
            if size + pad > 0 {
                let _ = io::copy(&mut (&mut reader).take((size + pad) as u64), &mut io::sink());
            }
        }
    }
    Ok(())
}

fn export_snapshot_from_mirror(
    repo_url: &str,
    mirror: &Path,
    commit: &str,
    snapshots_root: &Path,
    cred: Option<&GitCredentialPair>,
    cancel: Option<&CancellationToken>,
) -> Result<PathBuf, String> {
    let target = snapshots_root.join(commit);
    let ready = snapshots_root.join(format!("{commit}.ready"));
    if ready.is_file() && target.is_dir() {
        return Ok(target);
    }

    fs::create_dir_all(snapshots_root).map_err(|e| format!("创建 snapshots 目录失败: {e}"))?;
    let _ = fs::remove_file(&ready);
    if target.exists() {
        let _ = fs::remove_dir_all(&target);
    }

    let staging = snapshots_root.join(format!(".staging-{}-{}", &commit[..8.min(commit.len())], uuid::Uuid::new_v4().simple()));
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }

    let mut cmd = build_git_command(&["archive", "--format=tar", commit], repo_url, cred, Some(mirror));
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 git archive 失败: {e}"))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "无法读取 git archive 标准输出".to_string())?;
    let mut stderr = child.stderr.take();
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut s) = stderr {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });

    let extract_res = extract_tar_stream(BufReader::with_capacity(256 * 1024, stdout), &staging);
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_dir_all(&staging);
        return Err("操作已取消".to_string());
    }
    let status = child
        .wait()
        .map_err(|e| format!("等待 git archive 失败: {e}"))?;
    let stderr_bytes = err_handle.join().unwrap_or_default();

    if let Err(e) = extract_res {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    if !status.success() {
        let _ = fs::remove_dir_all(&staging);
        let msg = sanitize_git_error(&String::from_utf8_lossy(&stderr_bytes), repo_url, cred);
        return Err(format!("导出源码快照失败: {msg}"));
    }

    fs::rename(&staging, &target).map_err(|e| {
        let _ = fs::remove_dir_all(&staging);
        format!("发布源码快照失败: {e}")
    })?;
    fs::write(&ready, commit).map_err(|e| format!("写入快照就绪标记失败: {e}"))?;
    Ok(target)
}

/// 同步指定分支/引用到共享裸仓库，并导出对应 Commit 的只读快照。
pub fn prepare_branch_snapshot(
    repo_root: &Path,
    repo_url: &str,
    git_ref: &str,
    cred: Option<&GitCredentialPair>,
    cancel: Option<&CancellationToken>,
    on_stage: impl Fn(&str),
) -> Result<PreparedSnapshot, String> {
    let repo_url = validate_repo_url(repo_url)?;
    let git_ref = validate_git_ref(git_ref)?;
    let key = compute_repo_key(&repo_url);
    let _lock = lock_file_for(repo_root, &key)?;

    let mirror = mirror_dir_for(repo_root, &key);
    let snapshots = repo_base_dir(repo_root, &key).join("snapshots");

    on_stage("拉取远端仓库更新");
    ensure_bare_mirror(&repo_url, &mirror, cancel)?;
    let commit = fetch_ref_into_mirror(&repo_url, &mirror, &git_ref, cred, cancel)?;

    on_stage("导出只读源码快照");
    let snapshot_dir =
        export_snapshot_from_mirror(&repo_url, &mirror, &commit, &snapshots, cred, cancel)?;

    Ok(PreparedSnapshot {
        repo_url,
        repo_key: key,
        commit,
        snapshot_dir,
        mirror_dir: mirror,
    })
}

/// 计算两个 Commit 之间的文件变更列表（`git diff --name-status -M -z`），供增量索引与变动提示使用。
pub fn diff_commit_entries(
    repo_root: &Path,
    repo_url: &str,
    old_commit: &str,
    new_commit: &str,
) -> Result<Vec<GitFileChange>, String> {
    if !is_full_sha(old_commit) || !is_full_sha(new_commit) {
        return Err("提交标识必须是完整 40 位 SHA".to_string());
    }
    let key = compute_repo_key(repo_url);
    let mirror = mirror_dir_for(repo_root, &key);
    if !mirror.join("HEAD").is_file() {
        return Err("裸仓库尚未初始化".to_string());
    }
    let out = run_git_capture(
        &[
            "diff",
            "--name-status",
            "-M",
            "-z",
            old_commit,
            new_commit,
            "--",
        ],
        repo_url,
        None,
        Some(&mirror),
        GIT_DIFF_TIMEOUT,
        None,
    )?;
    Ok(parse_name_status_z(&out))
}

/// 对比任意两个分支/标签/提交，返回文件变更统计与裁剪后的局部统一 diff patch。
#[allow(clippy::too_many_arguments)]
pub fn diff_repo_refs(
    repo_root: &Path,
    repo_url: &str,
    base_ref: &str,
    head_ref: &str,
    cred: Option<&GitCredentialPair>,
    path_filters: &[String],
    include_patch: bool,
    max_patch_bytes: usize,
) -> Result<GitDiffResult, String> {
    let repo_url = validate_repo_url(repo_url)?;
    let base_ref = validate_git_ref(base_ref)?;
    let head_ref = validate_git_ref(head_ref)?;
    let key = compute_repo_key(&repo_url);
    let _lock = lock_file_for(repo_root, &key)?;
    let mirror = mirror_dir_for(repo_root, &key);
    ensure_bare_mirror(&repo_url, &mirror, None)?;

    let base_commit = local_commit(&repo_url, &mirror, &base_ref, None)
        .or_else(|| fetch_ref_into_mirror(&repo_url, &mirror, &base_ref, cred, None).ok())
        .ok_or_else(|| format!("无法解析基线版本 `{base_ref}`"))?;
    let head_commit = local_commit(&repo_url, &mirror, &head_ref, None)
        .or_else(|| fetch_ref_into_mirror(&repo_url, &mirror, &head_ref, cred, None).ok())
        .ok_or_else(|| format!("无法解析目标版本 `{head_ref}`"))?;

    let mut clean_paths: Vec<String> = path_filters
        .iter()
        .map(|p| p.trim().replace('\\', "/").trim_start_matches('/').to_string())
        .filter(|p| !p.is_empty() && !p.starts_with('-') && !p.contains(".."))
        .collect();
    clean_paths.truncate(30);

    // 1. name-status -M -z
    let mut ns_args: Vec<String> = vec![
        "diff".into(),
        "--name-status".into(),
        "-M".into(),
        "-z".into(),
        base_commit.clone(),
        head_commit.clone(),
        "--".into(),
    ];
    ns_args.extend(clean_paths.iter().cloned());
    let ns_refs: Vec<&str> = ns_args.iter().map(String::as_str).collect();
    let ns_out = run_git_capture(
        &ns_refs,
        &repo_url,
        cred,
        Some(&mirror),
        GIT_DIFF_TIMEOUT,
        None,
    )?;
    let mut files = parse_name_status_z(&ns_out);

    // 2. numstat -M -z 补充每个文件增删行数
    let mut num_args: Vec<String> = vec![
        "diff".into(),
        "--numstat".into(),
        "-M".into(),
        "-z".into(),
        base_commit.clone(),
        head_commit.clone(),
        "--".into(),
    ];
    num_args.extend(clean_paths.iter().cloned());
    let num_refs: Vec<&str> = num_args.iter().map(String::as_str).collect();
    if let Ok(num_out) = run_git_capture(
        &num_refs,
        &repo_url,
        cred,
        Some(&mirror),
        GIT_DIFF_TIMEOUT,
        None,
    ) {
        let stat_map = parse_numstat_z(&num_out);
        for f in &mut files {
            if let Some(&(add, del)) = stat_map.get(&f.path) {
                f.additions = add;
                f.deletions = del;
            }
        }
    }

    let total_files = files.len();
    let total_additions: usize = files.iter().map(|f| f.additions).sum();
    let total_deletions: usize = files.iter().map(|f| f.deletions).sum();

    // 3. 可选 unified diff patch（安全截断防爆上下文）
    let mut patch = String::new();
    let mut patch_truncated = false;
    if include_patch && total_files > 0 {
        let mut p_args: Vec<String> = vec![
            "diff".into(),
            "--no-color".into(),
            "--unified=3".into(),
            "-M".into(),
            base_commit.clone(),
            head_commit.clone(),
            "--".into(),
        ];
        if !clean_paths.is_empty() {
            p_args.extend(clean_paths.iter().cloned());
        }
        let p_refs: Vec<&str> = p_args.iter().map(String::as_str).collect();
        if let Ok(raw_patch) = run_git_capture(
            &p_refs,
            &repo_url,
            cred,
            Some(&mirror),
            GIT_DIFF_TIMEOUT,
            None,
        ) {
            let max_b = max_patch_bytes.clamp(4096, 200_000);
            if raw_patch.len() > max_b {
                patch_truncated = true;
                // 尽量回退到完整换行符或合法 UTF-8 字符边界，避免截断半个中文字符
                let mut end = max_b;
                while end > 0 && (raw_patch[end] & 0xC0) == 0x80 {
                    end -= 1;
                }
                if let Some(nl) = raw_patch[..end].iter().rposition(|&b| b == b'\n') {
                    if nl > end / 2 {
                        end = nl + 1;
                    }
                }
                patch = String::from_utf8_lossy(&raw_patch[..end]).to_string();
            } else {
                patch = String::from_utf8_lossy(&raw_patch).to_string();
            }
        }
    }

    Ok(GitDiffResult {
        base_ref,
        head_ref,
        base_commit,
        head_commit,
        total_files,
        total_additions,
        total_deletions,
        files,
        patch,
        patch_truncated,
    })
}

/// 清理不再被任何代码知识库引用的过期提交快照（保留共享裸仓库缓存）。
pub fn prune_unused_snapshots(
    repo_root: &Path,
    repo_key: &str,
    keep_commits: &std::collections::HashSet<String>,
) {
    let snapshots_dir = repo_base_dir(repo_root, repo_key).join("snapshots");
    let Ok(rd) = fs::read_dir(&snapshots_dir) else {
        return;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if let Some(stem) = name.strip_suffix(".ready") {
            if is_full_sha(stem) && !keep_commits.contains(stem) {
                let _ = fs::remove_file(entry.path());
                let _ = fs::remove_dir_all(snapshots_dir.join(stem));
            }
        } else if is_full_sha(&name) && !keep_commits.contains(&name) {
            let _ = fs::remove_dir_all(entry.path());
            let _ = fs::remove_file(snapshots_dir.join(format!("{name}.ready")));
        }
    }
}

fn parse_name_status_z(bytes: &[u8]) -> Vec<GitFileChange> {
    let parts: Vec<String> = bytes
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).to_string())
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < parts.len() {
        let code = parts[i].chars().next().unwrap_or('M');
        if (code == 'R' || code == 'C') && i + 2 < parts.len() {
            let old_p = parts[i + 1].clone();
            let new_p = parts[i + 2].clone();
            out.push(GitFileChange {
                status: if code == 'R' { "R".into() } else { "A".into() },
                path: new_p,
                old_path: if code == 'R' { Some(old_p) } else { None },
                additions: 0,
                deletions: 0,
            });
            i += 3;
            continue;
        }
        if i + 1 >= parts.len() {
            break;
        }
        let norm_status = match code {
            'A' => "A",
            'D' => "D",
            _ => "M",
        };
        out.push(GitFileChange {
            status: norm_status.into(),
            path: parts[i + 1].clone(),
            old_path: None,
            additions: 0,
            deletions: 0,
        });
        i += 2;
    }
    out
}

fn parse_numstat_z(bytes: &[u8]) -> HashMap<String, (usize, usize)> {
    let mut map = HashMap::new();
    let mut parts = bytes.split(|&b| b == 0);
    while let Some(chunk) = parts.next() {
        if chunk.is_empty() {
            continue;
        }
        let s = String::from_utf8_lossy(chunk);
        let mut fields = s.splitn(3, '\t');
        let add = fields.next().unwrap_or("0").parse::<usize>().unwrap_or(0);
        let del = fields.next().unwrap_or("0").parse::<usize>().unwrap_or(0);
        let path_field = fields.next().unwrap_or("");
        if path_field.is_empty() {
            // 重命名格式：`add\tdel\t\0old_path\0new_path\0`
            let _old = parts.next();
            if let Some(new_b) = parts.next() {
                let np = String::from_utf8_lossy(new_b).to_string();
                if !np.is_empty() {
                    map.insert(np, (add, del));
                }
            }
        } else {
            map.insert(path_field.to_string(), (add, del));
        }
    }
    map
}
