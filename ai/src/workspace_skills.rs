//! 远程工作目录临时技能（Workspace Skills）扫描与按需加载模块。
//!
//! 设计约束：
//! - 复用 `testx-ng` 代理的现有 PZAgent 文件只读接口（`/files/list` + `/files/read`），零 Agent 升级；
//! - 扫描期（Level 1）仅探测工作目录下的 4 个标准约定路径（`.agents/skills` > `.claude/skills` >
//!   `.codex/skills` > `skills`），并发只读各 `SKILL.md` 头部解析 frontmatter；
//! - 对话中（Level 2 / Level 3）经 `load_skill` 按需实时读取目标机上的 `SKILL.md` 与附属文本/脚本源码；
//! - 平台侧严格只读文本，绝不在平台执行任何脚本，所有工作区写操作与脚本运行均须发生在对应目标机上。

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use chrono::Utc;
use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Semaphore;

use crate::domain::{SkillRecord, WorkspaceSkillLocation, WorkspaceSkillsSnapshot};
use crate::skills::{parse_frontmatter, sanitize_slug};
use crate::testx_client::TestXCoreClient;

/// 标准目录扫描优先级（同工作目录内同名 slug 按此顺序去重）。
pub const WORKSPACE_SKILL_ROOTS: &[&str] = &[
    ".agents/skills",
    ".claude/skills",
    ".codex/skills",
    "skills",
];

pub const MAX_WORKSPACE_SKILLS: usize = 64;
const FRONTMATTER_READ_LINES: usize = 80;
const FRONTMATTER_READ_MAX_BYTES: usize = 8 * 1024;
const FULL_DOC_CHUNK_LINES: usize = 1000;
const MAX_REMOTE_DOC_BYTES: usize = 256 * 1024;
const MAX_SCAN_CONCURRENCY: usize = 8;
const MAX_SUBDIR_FILES_LISTED: usize = 64;

#[derive(Debug, Clone)]
struct RemoteDirEntry {
    name: String,
    path: String,
    is_dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadedRemoteSkillDoc {
    pub file: String,
    pub remote_path: String,
    pub content: String,
    pub truncated: bool,
    pub references: Vec<String>,
    pub scripts: Vec<String>,
    pub other_files: Vec<String>,
}

fn parse_list_entries(val: &Value) -> Vec<RemoteDirEntry> {
    val.get("entries")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|e| {
                    let name = e.get("name").and_then(Value::as_str)?.trim().to_string();
                    let path = e.get("path").and_then(Value::as_str)?.trim().to_string();
                    if name.is_empty() || path.is_empty() {
                        return None;
                    }
                    let is_dir = e.get("is_dir").and_then(Value::as_bool).unwrap_or(false);
                    Some(RemoteDirEntry { name, path, is_dir })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn find_dir_entry<'a>(entries: &'a [RemoteDirEntry], target_name: &str) -> Option<&'a RemoteDirEntry> {
    entries
        .iter()
        .find(|e| e.is_dir && e.name == target_name)
        .or_else(|| {
            entries
                .iter()
                .find(|e| e.is_dir && e.name.eq_ignore_ascii_case(target_name))
        })
}

fn find_skill_md_entry(entries: &[RemoteDirEntry]) -> Option<&RemoteDirEntry> {
    entries
        .iter()
        .find(|e| !e.is_dir && e.name == "SKILL.md")
        .or_else(|| {
            entries
                .iter()
                .find(|e| !e.is_dir && e.name.eq_ignore_ascii_case("SKILL.md"))
        })
}

fn should_skip_dir_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.starts_with('.')
        || matches!(
            lower.as_str(),
            "node_modules" | "__pycache__" | ".git" | "target" | "venv" | ".venv"
        )
}

/// 校验并拼接远程技能目录内的相对路径，严格禁止绝对路径、盘符、NUL 与 `..` 路径穿越。
pub fn join_remote_skill_relative_path(
    remote_dir: &str,
    relative_file: &str,
) -> Result<(String, String), String> {
    let raw = relative_file.trim();
    if raw.is_empty() {
        return Err("相对文件路径不能为空".to_string());
    }
    if raw.contains('\0') {
        return Err("文件路径包含非法空字节".to_string());
    }
    let normalized_rel = raw.replace('\\', "/");
    if normalized_rel.starts_with('/') {
        return Err(format!("仅允许读取技能目录内的相对路径，拒绝绝对路径 `{raw}`"));
    }

    let mut clean_segments: Vec<&str> = Vec::new();
    for seg in normalized_rel.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(format!("拒绝越界路径 `{raw}`（禁止使用 `..` 跳出技能目录）"));
        }
        if seg.contains(':') {
            return Err(format!("拒绝包含盘符或非法字符的路径 `{raw}`"));
        }
        clean_segments.push(seg);
    }
    if clean_segments.is_empty() {
        return Err("相对文件路径不能为空".to_string());
    }

    let is_windows = is_windows_style_path(remote_dir);
    let sep = if is_windows { "\\" } else { "/" };
    let base = remote_dir.trim_end_matches(['/', '\\']);
    let joined = format!("{base}{sep}{}", clean_segments.join(sep));
    let canonical_rel = clean_segments.join("/");
    Ok((canonical_rel, joined))
}

fn is_windows_style_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || path.starts_with("\\\\")
        || path.contains('\\')
}

/// 扫描目标测试机工作目录下的标准技能目录，仅解析 `SKILL.md` 头部 frontmatter 注册为临时目录技能索引。
pub async fn scan_workspace_skills(
    core_client: &TestXCoreClient,
    auth: Option<&str>,
    machine_code: &str,
    work_dir: &str,
) -> WorkspaceSkillsSnapshot {
    let mc = machine_code.trim().to_string();
    let wd = work_dir.trim().to_string();
    let now = Utc::now();

    if mc.is_empty() || wd.is_empty() {
        return WorkspaceSkillsSnapshot {
            machine_code: (!mc.is_empty()).then_some(mc),
            work_dir: (!wd.is_empty()).then_some(wd),
            skills: Vec::new(),
            disabled_skill_ids: Vec::new(),
            scanned: false,
            scanned_at: None,
            error: None,
            warnings: Vec::new(),
        };
    }

    let root_listing = match core_client.list_machine_files(auth, &mc, Some(&wd)).await {
        Ok(val) => val,
        Err((code, msg)) => {
            return WorkspaceSkillsSnapshot {
                machine_code: Some(mc),
                work_dir: Some(wd),
                skills: Vec::new(),
                disabled_skill_ids: Vec::new(),
                scanned: true,
                scanned_at: Some(now),
                error: Some(format!("扫描工作目录技能失败 (HTTP {code}): {msg}")),
                warnings: Vec::new(),
            };
        }
    };
    let root_entries = parse_list_entries(&root_listing);

    // 1) 按标准优先级定位当前工作目录内真实存在的技能根目录
    let mut existing_roots: Vec<(usize, String, String)> = Vec::new();
    for (prio, &spec) in WORKSPACE_SKILL_ROOTS.iter().enumerate() {
        if let Some((parent_name, child_name)) = spec.split_once('/') {
            let Some(parent_entry) = find_dir_entry(&root_entries, parent_name) else {
                continue;
            };
            let Ok(parent_listing) = core_client
                .list_machine_files(auth, &mc, Some(&parent_entry.path))
                .await
            else {
                continue;
            };
            let parent_entries = parse_list_entries(&parent_listing);
            if let Some(child_entry) = find_dir_entry(&parent_entries, child_name) {
                existing_roots.push((prio, spec.to_string(), child_entry.path.clone()));
            }
        } else if let Some(entry) = find_dir_entry(&root_entries, spec) {
            existing_roots.push((prio, spec.to_string(), entry.path.clone()));
        }
    }

    if existing_roots.is_empty() {
        return WorkspaceSkillsSnapshot {
            machine_code: Some(mc),
            work_dir: Some(wd),
            skills: Vec::new(),
            disabled_skill_ids: Vec::new(),
            scanned: true,
            scanned_at: Some(now),
            error: None,
            warnings: Vec::new(),
        };
    }

    // 2) 列出各标准根目录下的技能子目录候选
    #[derive(Clone)]
    struct SkillDirCandidate {
        priority: usize,
        source_root: String,
        subdir_name: String,
        remote_dir: String,
    }

    let mut candidates: Vec<SkillDirCandidate> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let candidate_cap = MAX_WORKSPACE_SKILLS * 2;

    for (prio, source_root, root_path) in existing_roots {
        match core_client.list_machine_files(auth, &mc, Some(&root_path)).await {
            Ok(listing) => {
                let mut subdirs: Vec<RemoteDirEntry> = parse_list_entries(&listing)
                    .into_iter()
                    .filter(|e| e.is_dir && !should_skip_dir_name(&e.name))
                    .collect();
                subdirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                for sub in subdirs {
                    if candidates.len() >= candidate_cap {
                        warnings.push(format!(
                            "目录技能候选超过上限（{MAX_WORKSPACE_SKILLS}），已截断部分目录"
                        ));
                        break;
                    }
                    candidates.push(SkillDirCandidate {
                        priority: prio,
                        source_root: source_root.clone(),
                        subdir_name: sub.name,
                        remote_dir: sub.path,
                    });
                }
            }
            Err((_, msg)) => {
                warnings.push(format!("读取 `{source_root}` 目录失败：{msg}"));
            }
        }
        if candidates.len() >= candidate_cap {
            break;
        }
    }

    // 3) 并发探测每个候选子目录中的 `SKILL.md` 并仅读取头部 frontmatter（Level 1）
    let sem = Arc::new(Semaphore::new(MAX_SCAN_CONCURRENCY));
    let auth_owned = auth.map(str::to_string);
    let mut discovered: Vec<(usize, String, SkillRecord)> = stream::iter(candidates.into_iter())
        .map(|cand| {
            let client = core_client.clone();
            let auth_ref = auth_owned.clone();
            let mc_ref = mc.clone();
            let wd_ref = wd.clone();
            let sem_ref = Arc::clone(&sem);
            async move {
                let _permit = sem_ref.acquire_owned().await.ok()?;
                let listing = client
                    .list_machine_files(auth_ref.as_deref(), &mc_ref, Some(&cand.remote_dir))
                    .await
                    .ok()?;
                let entries = parse_list_entries(&listing);
                let skill_md = find_skill_md_entry(&entries)?.clone();

                let read_resp = client
                    .read_machine_file(
                        auth_ref.as_deref(),
                        &mc_ref,
                        &skill_md.path,
                        Some(1),
                        Some(FRONTMATTER_READ_LINES),
                        Some(FRONTMATTER_READ_MAX_BYTES),
                    )
                    .await
                    .ok()?;

                if read_resp
                    .get("is_binary")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    return None;
                }
                let head_text = read_resp
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let (fm_name, fm_desc, body_head) = parse_frontmatter(head_text);
                let slug = sanitize_slug(if !fm_name.is_empty() {
                    &fm_name
                } else {
                    &cand.subdir_name
                });
                let display_name = if fm_name.is_empty() {
                    cand.subdir_name.clone()
                } else {
                    fm_name
                };
                let description = if !fm_desc.is_empty() {
                    fm_desc
                } else {
                    body_head
                        .lines()
                        .find(|l| !l.trim().is_empty())
                        .unwrap_or("远程工作目录技能")
                        .trim_start_matches('#')
                        .trim()
                        .chars()
                        .take(160)
                        .collect()
                };
                let relative_dir = format!("{}/{}", cand.source_root, cand.subdir_name);
                let stable_id = format!(
                    "ws:{}:{}",
                    sanitize_slug(&cand.source_root),
                    sanitize_slug(&cand.subdir_name)
                );
                let rec = SkillRecord {
                    id: stable_id,
                    user_id: None,
                    slug,
                    name: display_name,
                    description,
                    // Level 1 仅注册目录元数据，正文保持为空、对话时按需通过 load_skill 实时读取
                    content: String::new(),
                    files: BTreeMap::new(),
                    is_builtin: false,
                    is_enabled: true,
                    scope: "workspace".to_string(),
                    workspace: Some(WorkspaceSkillLocation {
                        machine_code: mc_ref,
                        work_dir: wd_ref,
                        source_root: cand.source_root,
                        relative_dir,
                        remote_dir: cand.remote_dir,
                        remote_skill_md: skill_md.path,
                    }),
                    created_at: now,
                    updated_at: now,
                };
                Some((cand.priority, cand.subdir_name.to_lowercase(), rec))
            }
        })
        .buffer_unordered(MAX_SCAN_CONCURRENCY)
        .filter_map(|x| async move { x })
        .collect()
        .await;

    // 4) 按约定目录优先级 + 目录名稳定排序并按 slug 去重
    discovered.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut seen_slugs: HashSet<String> = HashSet::new();
    let mut skills: Vec<SkillRecord> = Vec::new();
    for (_, _, rec) in discovered {
        if skills.len() >= MAX_WORKSPACE_SKILLS {
            warnings.push(format!(
                "当前工作目录技能数已达上限（{MAX_WORKSPACE_SKILLS}），其余技能未注册"
            ));
            break;
        }
        let key = rec.slug.to_ascii_lowercase();
        if !seen_slugs.insert(key) {
            if let Some(ws) = rec.workspace.as_ref() {
                warnings.push(format!(
                    "忽略低优先级同名目录技能 `{}`（{}）",
                    rec.slug, ws.relative_dir
                ));
            }
            continue;
        }
        skills.push(rec);
    }

    WorkspaceSkillsSnapshot {
        machine_code: Some(mc),
        work_dir: Some(wd),
        skills,
        disabled_skill_ids: Vec::new(),
        scanned: true,
        scanned_at: Some(now),
        error: None,
        warnings,
    }
}

/// 分页读取目标测试机上的 UTF-8 文本文件（上限 256 KiB，拦截二进制）。
async fn read_remote_text_full(
    core_client: &TestXCoreClient,
    auth: Option<&str>,
    machine_code: &str,
    remote_path: &str,
) -> Result<(String, bool), String> {
    let mut combined = String::new();
    let mut offset_line = 1usize;
    let mut truncated = false;

    for _ in 0..8 {
        let remaining = MAX_REMOTE_DOC_BYTES.saturating_sub(combined.len());
        if remaining < 512 {
            truncated = true;
            break;
        }
        let resp = core_client
            .read_machine_file(
                auth,
                machine_code,
                remote_path,
                Some(offset_line),
                Some(FULL_DOC_CHUNK_LINES),
                Some(remaining.min(MAX_REMOTE_DOC_BYTES)),
            )
            .await
            .map_err(|(code, msg)| {
                format!("从目标测试机 `{machine_code}` 读取 `{remote_path}` 失败 (HTTP {code}): {msg}")
            })?;

        if resp.get("is_binary").and_then(Value::as_bool).unwrap_or(false) {
            return Err(format!("文件 `{remote_path}` 为二进制文件，无法作为文本技能文档读取"));
        }
        let chunk = resp.get("content").and_then(Value::as_str).unwrap_or("");
        if !combined.is_empty() && !chunk.is_empty() {
            combined.push('\n');
        }
        combined.push_str(chunk);

        let chunk_truncated = resp
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let end_line = resp.get("end_line").and_then(Value::as_u64).unwrap_or(0) as usize;
        let total_lines = resp.get("total_lines").and_then(Value::as_u64).unwrap_or(0) as usize;
        if !chunk_truncated || end_line == 0 || (total_lines > 0 && end_line >= total_lines) {
            truncated = chunk_truncated && (total_lines == 0 || end_line < total_lines);
            break;
        }
        offset_line = end_line + 1;
        truncated = true;
    }

    Ok((combined, truncated))
}

/// 列出远程技能目录下的附属文件清单（最多向下探测 2 层，自动分类 references / scripts / other）。
async fn list_remote_skill_manifest(
    core_client: &TestXCoreClient,
    auth: Option<&str>,
    machine_code: &str,
    remote_dir: &str,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut references = Vec::new();
    let mut scripts = Vec::new();
    let mut other_files = Vec::new();

    let Ok(root_listing) = core_client
        .list_machine_files(auth, machine_code, Some(remote_dir))
        .await
    else {
        return (references, scripts, other_files);
    };

    let mut total = 0usize;
    let mut subdirs: Vec<(String, String)> = Vec::new();
    for entry in parse_list_entries(&root_listing) {
        if entry.is_dir {
            if !should_skip_dir_name(&entry.name) {
                subdirs.push((entry.name, entry.path));
            }
            continue;
        }
        if entry.name.eq_ignore_ascii_case("SKILL.md") {
            continue;
        }
        if total >= MAX_SUBDIR_FILES_LISTED {
            break;
        }
        total += 1;
        classify_skill_file(&entry.name, &mut references, &mut scripts, &mut other_files);
    }

    // 探测第一层子目录（例如 references/、scripts/、assets/）
    for (dir_name, dir_path) in subdirs.into_iter().take(8) {
        if total >= MAX_SUBDIR_FILES_LISTED {
            break;
        }
        let Ok(sub_listing) = core_client
            .list_machine_files(auth, machine_code, Some(&dir_path))
            .await
        else {
            continue;
        };
        for entry in parse_list_entries(&sub_listing) {
            if total >= MAX_SUBDIR_FILES_LISTED {
                break;
            }
            if entry.is_dir {
                if !should_skip_dir_name(&entry.name) {
                    other_files.push(format!("{dir_name}/{}/", entry.name));
                    total += 1;
                }
                continue;
            }
            let rel = format!("{dir_name}/{}", entry.name);
            total += 1;
            classify_skill_file(&rel, &mut references, &mut scripts, &mut other_files);
        }
    }

    references.sort();
    scripts.sort();
    other_files.sort();
    (references, scripts, other_files)
}

fn classify_skill_file(
    rel_path: &str,
    references: &mut Vec<String>,
    scripts: &mut Vec<String>,
    other_files: &mut Vec<String>,
) {
    let lower = rel_path.to_ascii_lowercase();
    if lower.starts_with("scripts/")
        || lower.ends_with(".py")
        || lower.ends_with(".sh")
        || lower.ends_with(".ps1")
        || lower.ends_with(".bat")
        || lower.ends_with(".cmd")
        || lower.ends_with(".js")
        || lower.ends_with(".mjs")
        || lower.ends_with(".ts")
    {
        scripts.push(rel_path.to_string());
    } else if lower.starts_with("references/")
        || lower.starts_with("reference/")
        || lower.ends_with(".md")
        || lower.ends_with(".txt")
    {
        references.push(rel_path.to_string());
    } else {
        other_files.push(rel_path.to_string());
    }
}

/// Level 2 / Level 3：按需从目标测试机只读加载 `SKILL.md` 全文（含附属文件清单）或指定相对文件。
pub async fn load_remote_skill_doc(
    core_client: &TestXCoreClient,
    auth: Option<&str>,
    skill: &SkillRecord,
    file: &str,
) -> Result<LoadedRemoteSkillDoc, String> {
    let ws = skill
        .workspace
        .as_ref()
        .ok_or_else(|| format!("技能 `{}` 不是远程工作目录技能", skill.slug))?;

    let trimmed_file = file.trim();
    if trimmed_file.is_empty() || trimmed_file.eq_ignore_ascii_case("SKILL.md") {
        let (read_res, (references, scripts, other_files)) = tokio::join!(
            read_remote_text_full(core_client, auth, &ws.machine_code, &ws.remote_skill_md),
            list_remote_skill_manifest(core_client, auth, &ws.machine_code, &ws.remote_dir),
        );
        let (content, truncated) = read_res?;
        return Ok(LoadedRemoteSkillDoc {
            file: "SKILL.md".to_string(),
            remote_path: ws.remote_skill_md.clone(),
            content,
            truncated,
            references,
            scripts,
            other_files,
        });
    }

    let (canonical_rel, remote_path) =
        join_remote_skill_relative_path(&ws.remote_dir, trimmed_file)?;
    let (content, truncated) =
        read_remote_text_full(core_client, auth, &ws.machine_code, &remote_path).await?;
    Ok(LoadedRemoteSkillDoc {
        file: canonical_rel,
        remote_path,
        content,
        truncated,
        references: Vec::new(),
        scripts: Vec::new(),
        other_files: Vec::new(),
    })
}

/// 渲染返回给 LLM 的远程目录技能正文（附带目标机位置、附属清单与执行边界提示）。
pub fn format_remote_skill_for_llm(skill: &SkillRecord, doc: &LoadedRemoteSkillDoc) -> String {
    let Some(ws) = skill.workspace.as_ref() else {
        return doc.content.clone();
    };
    let mut header = format!(
        "[远程工作目录技能只读上下文]\n\
         - 技能：`{}` ({})\n\
         - 目标测试机：`{}`\n\
         - 会话工作目录：`{}`\n\
         - 技能所在目录：`{}`\n\
         - 当前文档：`{}` (`{}`)\n",
        skill.slug,
        skill.name,
        ws.machine_code,
        ws.work_dir,
        ws.remote_dir,
        doc.file,
        doc.remote_path
    );
    if !doc.references.is_empty() {
        header.push_str(&format!(
            "- 可按需 `load_skill(slug=\"{}\", file=\"...\")` 读取的参考文档：{}\n",
            skill.slug,
            doc.references.join(", ")
        ));
    }
    if !doc.scripts.is_empty() {
        header.push_str(&format!(
            "- 技能附带脚本（仅限在目标测试机运行，不可在平台执行）：{}\n",
            doc.scripts.join(", ")
        ));
    }
    if !doc.other_files.is_empty() {
        header.push_str(&format!("- 其他文件：{}\n", doc.other_files.join(", ")));
    }
    header.push_str(&format!(
        "- 执行边界铁律：平台侧严禁执行任何脚本；如需运行技能脚本或写入/修改文件，必须通过 `machine.terminal_open`/`machine.terminal_exec`、`machine.exec` 或 `machine.file_write`/`machine.file_edit` 在目标测试机 `{}` 的工作目录 `{}` 内执行。\n\n---\n\n",
        ws.machine_code, ws.work_dir
    ));
    header.push_str(&doc.content);
    if doc.truncated {
        header.push_str("\n\n[提示：文档内容较长已按上限截断，如需精读后续内容请用 `machine.file_read` 分页查看]");
    }
    header
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Path, Query};
    use axum::http::StatusCode;
    use axum::routing::get;
    use axum::{Json, Router};
    use serde_json::json;
    use std::collections::HashMap;
    use tokio::net::TcpListener;

    #[test]
    fn join_remote_skill_relative_path_blocks_traversal_and_preserves_os_separator() {
        let (rel, win_path) = join_remote_skill_relative_path(
            r"D:\work\repo\.agents\skills\demo",
            "references/guide.md",
        )
        .unwrap();
        assert_eq!(rel, "references/guide.md");
        assert_eq!(
            win_path,
            r"D:\work\repo\.agents\skills\demo\references\guide.md"
        );

        let (rel2, posix_path) = join_remote_skill_relative_path(
            "/srv/work/repo/skills/demo/",
            "./scripts/check.py",
        )
        .unwrap();
        assert_eq!(rel2, "scripts/check.py");
        assert_eq!(posix_path, "/srv/work/repo/skills/demo/scripts/check.py");

        assert!(join_remote_skill_relative_path("/srv/skills/demo", "../secret.txt").is_err());
        assert!(join_remote_skill_relative_path("/srv/skills/demo", "/etc/passwd").is_err());
        assert!(
            join_remote_skill_relative_path(r"D:\skills\demo", r"C:\Windows\win.ini").is_err()
        );
        assert!(join_remote_skill_relative_path("/srv/skills/demo", "a\0b.md").is_err());
    }

    async fn spawn_mock_machine_fs() -> String {
        #[derive(Deserialize)]
        struct PathQ {
            path: Option<String>,
        }
        #[derive(Deserialize)]
        struct ReadQ {
            path: String,
            limit_lines: Option<usize>,
        }

        let app = Router::new()
            .route(
                "/api/v1/machines/{code}/files/list",
                get(|Path(_code): Path<String>, Query(q): Query<PathQ>| async move {
                    let p = q.path.unwrap_or_default();
                    let entries = match p.as_str() {
                        r"D:\repo" => vec![
                            json!({"name": ".agents", "path": r"D:\repo\.agents", "is_dir": true}),
                            json!({"name": ".claude", "path": r"D:\repo\.claude", "is_dir": true}),
                            json!({"name": "skills", "path": r"D:\repo\skills", "is_dir": true}),
                            json!({"name": "src", "path": r"D:\repo\src", "is_dir": true}),
                        ],
                        r"D:\repo\.agents" => vec![
                            json!({"name": "skills", "path": r"D:\repo\.agents\skills", "is_dir": true}),
                        ],
                        r"D:\repo\.claude" => vec![
                            json!({"name": "skills", "path": r"D:\repo\.claude\skills", "is_dir": true}),
                        ],
                        r"D:\repo\.agents\skills" => vec![
                            json!({"name": "shared-skill", "path": r"D:\repo\.agents\skills\shared-skill", "is_dir": true}),
                        ],
                        r"D:\repo\.claude\skills" => vec![
                            json!({"name": "shared-skill", "path": r"D:\repo\.claude\skills\shared-skill", "is_dir": true}),
                            json!({"name": "claude-only", "path": r"D:\repo\.claude\skills\claude-only", "is_dir": true}),
                        ],
                        r"D:\repo\skills" => vec![
                            json!({"name": "runner-helper", "path": r"D:\repo\skills\runner-helper", "is_dir": true}),
                            json!({"name": "no-md-dir", "path": r"D:\repo\skills\no-md-dir", "is_dir": true}),
                        ],
                        r"D:\repo\.agents\skills\shared-skill" => vec![
                            json!({"name": "SKILL.md", "path": r"D:\repo\.agents\skills\shared-skill\SKILL.md", "is_dir": false}),
                        ],
                        r"D:\repo\.claude\skills\shared-skill" => vec![
                            json!({"name": "SKILL.md", "path": r"D:\repo\.claude\skills\shared-skill\SKILL.md", "is_dir": false}),
                        ],
                        r"D:\repo\.claude\skills\claude-only" => vec![
                            json!({"name": "SKILL.md", "path": r"D:\repo\.claude\skills\claude-only\SKILL.md", "is_dir": false}),
                        ],
                        r"D:\repo\skills\runner-helper" => vec![
                            json!({"name": "SKILL.md", "path": r"D:\repo\skills\runner-helper\SKILL.md", "is_dir": false}),
                            json!({"name": "references", "path": r"D:\repo\skills\runner-helper\references", "is_dir": true}),
                            json!({"name": "scripts", "path": r"D:\repo\skills\runner-helper\scripts", "is_dir": true}),
                        ],
                        r"D:\repo\skills\runner-helper\references" => vec![
                            json!({"name": "usage.md", "path": r"D:\repo\skills\runner-helper\references\usage.md", "is_dir": false}),
                        ],
                        r"D:\repo\skills\runner-helper\scripts" => vec![
                            json!({"name": "run_check.py", "path": r"D:\repo\skills\runner-helper\scripts\run_check.py", "is_dir": false}),
                        ],
                        r"D:\repo\skills\no-md-dir" => vec![
                            json!({"name": "README.md", "path": r"D:\repo\skills\no-md-dir\README.md", "is_dir": false}),
                        ],
                        _ => return (StatusCode::NOT_FOUND, Json(json!({"detail": "not found"}))),
                    };
                    (StatusCode::OK, Json(json!({"path": p, "entries": entries})))
                }),
            )
            .route(
                "/api/v1/machines/{code}/files/read",
                get(|Path(_code): Path<String>, Query(q): Query<ReadQ>| async move {
                    let mut files: HashMap<&str, &str> = HashMap::new();
                    files.insert(
                        r"D:\repo\.agents\skills\shared-skill\SKILL.md",
                        "---\nname: shared-skill\ndescription: 来自 .agents 的高优先级技能\n---\n# Agents Version\n",
                    );
                    files.insert(
                        r"D:\repo\.claude\skills\shared-skill\SKILL.md",
                        "---\nname: shared-skill\ndescription: 来自 .claude 的低优先级重复技能\n---\n# Claude Version\n",
                    );
                    files.insert(
                        r"D:\repo\.claude\skills\claude-only\SKILL.md",
                        "---\nname: claude-only\ndescription: >\n  多行描述测试\n  支持折叠说明\n---\n# Claude Only\n",
                    );
                    files.insert(
                        r"D:\repo\skills\runner-helper\SKILL.md",
                        "---\nname: runner-helper\ndescription: 远程脚本运行助手\n---\n# Runner Helper\n运行 `python scripts/run_check.py`。\n",
                    );
                    files.insert(
                        r"D:\repo\skills\runner-helper\references\usage.md",
                        "# Usage Guide\n仅在目标测试机执行脚本。\n",
                    );
                    files.insert(
                        r"D:\repo\skills\runner-helper\scripts\run_check.py",
                        "print('hello from remote machine')\n",
                    );
                    let Some(content) = files.get(q.path.as_str()) else {
                        return (StatusCode::NOT_FOUND, Json(json!({"detail": "file not found"})));
                    };
                    let lines: Vec<&str> = content.lines().collect();
                    let take = q.limit_lines.unwrap_or(lines.len()).min(lines.len());
                    let slice = lines[..take].join("\n");
                    (
                        StatusCode::OK,
                        Json(json!({
                            "path": q.path,
                            "is_binary": false,
                            "total_lines": lines.len(),
                            "start_line": 1,
                            "end_line": take,
                            "truncated": take < lines.len(),
                            "content": slice,
                        })),
                    )
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn scan_and_progressive_load_respects_priority_and_on_demand_read() {
        let base_url = spawn_mock_machine_fs().await;
        let client = TestXCoreClient::new(base_url);

        let snap = scan_workspace_skills(&client, None, "WIN-01", r"D:\repo").await;
        assert!(snap.scanned);
        assert!(snap.error.is_none());
        assert_eq!(snap.skills.len(), 3);

        // 1) 同名去重：.agents/skills 优先于 .claude/skills
        assert_eq!(snap.skills[0].slug, "shared-skill");
        assert_eq!(snap.skills[0].description, "来自 .agents 的高优先级技能");
        assert!(
            snap.skills[0].content.is_empty(),
            "Level 1 scan must keep content empty for on-demand loading"
        );
        assert!(snap
            .warnings
            .iter()
            .any(|w| w.contains("shared-skill") && w.contains(".claude/skills")));

        // 2) 多行 YAML description 正确解析
        assert_eq!(snap.skills[1].slug, "claude-only");
        assert_eq!(snap.skills[1].description, "多行描述测试 支持折叠说明");

        // 3) Level 2 按需加载 SKILL.md + 清单（含 references & scripts）
        let runner = snap
            .skills
            .iter()
            .find(|s| s.slug == "runner-helper")
            .unwrap();
        let doc = load_remote_skill_doc(&client, None, runner, "").await.unwrap();
        assert_eq!(doc.file, "SKILL.md");
        assert!(doc.content.contains("python scripts/run_check.py"));
        assert_eq!(doc.references, vec!["references/usage.md"]);
        assert_eq!(doc.scripts, vec!["scripts/run_check.py"]);
        let formatted = format_remote_skill_for_llm(runner, &doc);
        assert!(formatted.contains("WIN-01"));
        assert!(formatted.contains(r"D:\repo\skills\runner-helper"));
        assert!(formatted.contains("平台侧严禁执行任何脚本"));

        // 4) Level 3 按需加载附属参考文档，同时拒绝路径穿越
        let ref_doc = load_remote_skill_doc(&client, None, runner, "references/usage.md")
            .await
            .unwrap();
        assert!(ref_doc.content.contains("仅在目标测试机执行脚本"));
        assert!(load_remote_skill_doc(&client, None, runner, "../secret.txt")
            .await
            .is_err());
    }
}
