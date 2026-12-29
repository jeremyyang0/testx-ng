//! 会话绑定目标测试机与工作目录时的后端硬护栏。
//!
//! 当会话同时绑定了 `target_machine_code` 与 `target_work_dir`：
//! 1. 平台侧绝不执行任何脚本；
//! 2. 所有 `machine.*` 写操作、远程终端与命令执行强绑定至 `target_machine_code`（未传自动补全，跨机直接拦截）；
//! 3. `machine.file_write` / `machine.file_edit` 的 `path` 以及 `machine.terminal_open` / `machine.exec` 的初始 `cwd`
//!    必须严格落在 `target_work_dir` 子树内（相对路径自动基于 `target_work_dir` 解析，缺省 `cwd` 自动补全，拦截 `..` 逃逸与跨盘/越界路径）；
//! 4. 只读诊断工具（`machine.file_list` / `file_glob` / `file_grep` / `file_read` / `screenshot` 等）默认补全目标机与工作目录，
//!    同时保留读取工作目录外绝对路径（如虚拟环境、系统日志）的排查能力。

use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
enum PathAnchor {
    WindowsDrive(char),
    WindowsUnc(String, String),
    PosixRoot,
    Relative,
}

#[derive(Debug, Clone)]
struct ParsedPath {
    anchor: PathAnchor,
    segments: Vec<String>,
    windows_style: bool,
}

fn is_windows_drive_prefix(s: &str) -> Option<(char, &str)> {
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(((bytes[0] as char).to_ascii_uppercase(), &s[2..]))
    } else {
        None
    }
}

fn parse_lexical_path(raw: &str, default_windows_style: bool) -> Result<ParsedPath, String> {
    let trimmed = raw.trim();
    if trimmed.contains('\0') {
        return Err("路径包含非法空字节".to_string());
    }
    if trimmed.is_empty() {
        return Ok(ParsedPath {
            anchor: PathAnchor::Relative,
            segments: Vec::new(),
            windows_style: default_windows_style,
        });
    }

    let (anchor, rest, windows_style) = if let Some((drive, tail)) = is_windows_drive_prefix(trimmed)
    {
        if tail.is_empty() {
            (PathAnchor::WindowsDrive(drive), "", true)
        } else if tail.starts_with('\\') || tail.starts_with('/') {
            (
                PathAnchor::WindowsDrive(drive),
                tail.trim_start_matches(['\\', '/']),
                true,
            )
        } else {
            return Err(format!(
                "不支持驱动器相对路径 `{trimmed}`，请提供完整路径或相对于工作目录的路径"
            ));
        }
    } else if let Some(unc_tail) = trimmed.strip_prefix("\\\\") {
        let mut parts = unc_tail.split(['\\', '/']).filter(|s| !s.is_empty());
        let server = parts
            .next()
            .ok_or_else(|| format!("无效的 UNC 路径 `{trimmed}`"))?
            .to_ascii_lowercase();
        let share = parts
            .next()
            .ok_or_else(|| format!("无效的 UNC 路径 `{trimmed}`"))?
            .to_ascii_lowercase();
        let rem: Vec<&str> = parts.collect();
        let mut segments = Vec::new();
        for seg in rem {
            if seg == "." {
                continue;
            }
            if seg == ".." {
                segments.pop();
            } else {
                segments.push(seg.to_string());
            }
        }
        return Ok(ParsedPath {
            anchor: PathAnchor::WindowsUnc(server, share),
            segments,
            windows_style: true,
        });
    } else if trimmed.starts_with('/') {
        (PathAnchor::PosixRoot, trimmed.trim_start_matches('/'), false)
    } else if trimmed.starts_with('\\') {
        return Err(format!(
            "不支持无盘符的根相对路径 `{trimmed}`，请提供完整路径或工作目录内相对路径"
        ));
    } else {
        (
            PathAnchor::Relative,
            trimmed,
            default_windows_style || trimmed.contains('\\'),
        )
    };

    let mut segments: Vec<String> = Vec::new();
    for seg in rest.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            if anchor == PathAnchor::Relative {
                if segments.last().is_some_and(|last| last != "..") {
                    segments.pop();
                } else {
                    segments.push("..".to_string());
                }
            } else {
                segments.pop();
            }
        } else {
            segments.push(seg.to_string());
        }
    }

    Ok(ParsedPath {
        anchor,
        segments,
        windows_style,
    })
}

fn format_parsed_path(p: &ParsedPath) -> String {
    let sep = if p.windows_style { "\\" } else { "/" };
    match &p.anchor {
        PathAnchor::WindowsDrive(drive) => {
            if p.segments.is_empty() {
                format!("{drive}:\\")
            } else {
                format!("{drive}:\\{}", p.segments.join("\\"))
            }
        }
        PathAnchor::WindowsUnc(server, share) => {
            if p.segments.is_empty() {
                format!("\\\\{server}\\{share}")
            } else {
                format!("\\\\{server}\\{share}\\{}", p.segments.join("\\"))
            }
        }
        PathAnchor::PosixRoot => {
            if p.segments.is_empty() {
                "/".to_string()
            } else {
                format!("/{}", p.segments.join("/"))
            }
        }
        PathAnchor::Relative => {
            if p.segments.is_empty() {
                ".".to_string()
            } else {
                p.segments.join(sep)
            }
        }
    }
}

fn is_within_base(base: &ParsedPath, candidate: &ParsedPath) -> bool {
    if base.anchor != candidate.anchor {
        return false;
    }
    if candidate.segments.len() < base.segments.len() {
        return false;
    }
    let case_insensitive = matches!(
        base.anchor,
        PathAnchor::WindowsDrive(_) | PathAnchor::WindowsUnc(_, _)
    );
    for (b, c) in base.segments.iter().zip(candidate.segments.iter()) {
        let eq = if case_insensitive {
            b.eq_ignore_ascii_case(c)
        } else {
            b == c
        };
        if !eq {
            return false;
        }
    }
    true
}

/// 将 `raw_path` 解析并严格校验其位于 `work_dir` 子树内（用于写文件、编辑文件与启动终端/执行命令的 `cwd`）。
pub fn resolve_and_check_within_work_dir(
    work_dir: &str,
    raw_path: &str,
) -> Result<String, String> {
    let wd_trimmed = work_dir.trim();
    if wd_trimmed.is_empty() {
        return Err("未指定会话工作目录".to_string());
    }
    let base = parse_lexical_path(wd_trimmed, false)?;
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Ok(format_parsed_path(&base));
    }

    let parsed = parse_lexical_path(trimmed, base.windows_style)?;
    let candidate = if parsed.anchor == PathAnchor::Relative {
        let mut merged = base.segments.clone();
        for seg in &parsed.segments {
            if seg == ".." {
                if merged.len() <= base.segments.len() {
                    return Err(format!(
                        "路径 `{raw_path}` 通过 `..` 越出了当前会话绑定的工作目录 `{wd_trimmed}`，已拦截"
                    ));
                }
                merged.pop();
            } else {
                merged.push(seg.clone());
            }
        }
        ParsedPath {
            anchor: base.anchor.clone(),
            segments: merged,
            windows_style: base.windows_style,
        }
    } else {
        parsed
    };

    if !is_within_base(&base, &candidate) {
        return Err(format!(
            "路径 `{raw_path}` 超出当前会话绑定的工作目录 `{wd_trimmed}`，为保障隔离仅允许在目标机器的指定工作目录内写入文件或启动执行"
        ));
    }

    let mut normalized = candidate;
    for (i, b) in base.segments.iter().enumerate() {
        normalized.segments[i] = b.clone();
    }

    Ok(format_parsed_path(&normalized))
}

/// 只读排查路径解析：空路径补全为 `work_dir`，相对路径基于 `work_dir` 解析，绝对路径原样放行（允许只读查看日志/虚拟环境等）。
pub fn resolve_readonly_path_for_work_dir(
    work_dir: &str,
    raw_path: &str,
) -> Result<String, String> {
    let wd_trimmed = work_dir.trim();
    let trimmed = raw_path.trim();
    if trimmed.contains('\0') {
        return Err("路径包含非法空字节".to_string());
    }
    if trimmed.is_empty() {
        let base = parse_lexical_path(wd_trimmed, false)?;
        return Ok(format_parsed_path(&base));
    }
    let base = parse_lexical_path(wd_trimmed, false)?;
    let parsed = parse_lexical_path(trimmed, base.windows_style)?;
    if parsed.anchor != PathAnchor::Relative {
        return Ok(trimmed.to_string());
    }

    let mut merged = base.segments.clone();
    for seg in &parsed.segments {
        if seg == ".." {
            if base.anchor == PathAnchor::Relative {
                if merged.last().is_some_and(|last| last != "..") {
                    merged.pop();
                } else {
                    merged.push("..".to_string());
                }
            } else {
                merged.pop();
            }
        } else {
            merged.push(seg.clone());
        }
    }
    Ok(format_parsed_path(&ParsedPath {
        anchor: base.anchor,
        segments: merged,
        windows_style: base.windows_style,
    }))
}

fn is_mutating_or_exec_machine_command(command_id: &str, mode: &str) -> bool {
    mode != "read"
        || matches!(
            command_id,
            "machine.exec"
                | "machine.terminal_open"
                | "machine.terminal_exec"
                | "machine.terminal_send"
                | "machine.terminal_close"
                | "machine.file_write"
                | "machine.file_edit"
        )
}

/// 校验并规范化 `machine.*` 能力调用参数，落实目标测试机与工作目录硬护栏。
pub fn guard_machine_command(
    command_id: &str,
    mode: &str,
    mut values: Value,
    bound_machine: Option<&str>,
    bound_work_dir: Option<&str>,
) -> Result<Value, String> {
    if !command_id.starts_with("machine.") {
        return Ok(values);
    }
    let Some(mc) = bound_machine.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(values);
    };
    let wd_opt = bound_work_dir.map(str::trim).filter(|s| !s.is_empty());

    if values.is_null() {
        values = json!({});
    }
    let Some(obj) = values.as_object_mut() else {
        return Ok(values);
    };

    let existing_mc = obj
        .get("machine_code")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    // 仅绑定机器未限定工作目录时，为缺省 machine_code 自动补全，不破坏跨机排查
    let Some(wd) = wd_opt else {
        if command_id != "machine.list" && existing_mc.is_none() {
            obj.insert("machine_code".to_string(), json!(mc));
        }
        return Ok(values);
    };

    let is_mutating = is_mutating_or_exec_machine_command(command_id, mode);

    // 1) 目标机器强约束
    let effective_mc = match existing_mc {
        Some(other) if !other.eq_ignore_ascii_case(mc) => {
            if is_mutating {
                return Err(format!(
                    "当前会话已绑定目标测试机 `{mc}` 与工作目录 `{wd}`，禁止对其他测试机 `{other}` 执行 `{command_id}`"
                ));
            }
            other
        }
        Some(same) => same,
        None => {
            if command_id != "machine.list" {
                obj.insert("machine_code".to_string(), json!(mc));
                mc.to_string()
            } else {
                String::new()
            }
        }
    };

    if !effective_mc.eq_ignore_ascii_case(mc) {
        return Ok(values);
    }

    // 2) 目标工作目录硬约束（写/编辑/执行）与默认补全（只读）
    match command_id {
        "machine.file_write" | "machine.file_edit" => {
            let raw_path = obj
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if raw_path.is_empty() {
                return Err(format!("`{command_id}` 缺少目标文件路径 `path`"));
            }
            let safe_path = resolve_and_check_within_work_dir(wd, raw_path)?;
            obj.insert("path".to_string(), json!(safe_path));
        }
        "machine.terminal_open" | "machine.exec" => {
            let raw_cwd = obj
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let safe_cwd = resolve_and_check_within_work_dir(wd, raw_cwd)?;
            obj.insert("cwd".to_string(), json!(safe_cwd));
        }
        "machine.file_list" | "machine.file_glob" | "machine.file_grep" => {
            let raw_path = obj
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let resolved = resolve_readonly_path_for_work_dir(wd, raw_path)?;
            obj.insert("path".to_string(), json!(resolved));
        }
        "machine.file_read" => {
            let raw_path = obj
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if !raw_path.is_empty() {
                let resolved = resolve_readonly_path_for_work_dir(wd, raw_path)?;
                obj.insert("path".to_string(), json!(resolved));
            }
        }
        _ => {}
    }

    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_path_boundary_checks_block_escape_and_prefix_tricks() {
        let wd = r"D:\Work\MyApp";

        assert_eq!(
            resolve_and_check_within_work_dir(wd, "").unwrap(),
            r"D:\Work\MyApp"
        );
        assert_eq!(
            resolve_and_check_within_work_dir(wd, "scripts/run.py").unwrap(),
            r"D:\Work\MyApp\scripts\run.py"
        );
        assert_eq!(
            resolve_and_check_within_work_dir(wd, r"d:\work\myapp\sub\..\cfg.yaml").unwrap(),
            r"D:\Work\MyApp\cfg.yaml"
        );

        // 拦截 .. 逃逸、同前缀兄弟目录、跨盘符与 POSIX 路径
        assert!(resolve_and_check_within_work_dir(wd, r"..\OtherApp\a.py").is_err());
        assert!(resolve_and_check_within_work_dir(wd, r"D:\Work\MyApp2\a.py").is_err());
        assert!(resolve_and_check_within_work_dir(wd, r"C:\Windows\win.ini").is_err());
        assert!(resolve_and_check_within_work_dir(wd, "/etc/passwd").is_err());
        assert!(resolve_and_check_within_work_dir(wd, "D:relative.txt").is_err());
    }

    #[test]
    fn posix_path_boundary_checks_block_escape_and_prefix_tricks() {
        let wd = "/srv/work/repo/";

        assert_eq!(
            resolve_and_check_within_work_dir(wd, ".").unwrap(),
            "/srv/work/repo"
        );
        assert_eq!(
            resolve_and_check_within_work_dir(wd, "skills/demo/scripts/test.sh").unwrap(),
            "/srv/work/repo/skills/demo/scripts/test.sh"
        );
        assert!(resolve_and_check_within_work_dir(wd, "../repo2/a.sh").is_err());
        assert!(resolve_and_check_within_work_dir(wd, "/srv/work/repo2/a.sh").is_err());
        assert!(resolve_and_check_within_work_dir(wd, "/etc/hosts").is_err());
    }

    #[test]
    fn guard_machine_command_enforces_machine_and_workdir_on_writes_and_allows_readonly_outside() {
        let mc = Some("WIN-01");
        let wd = Some(r"D:\repo");

        // 1) 缺省 machine_code / cwd 自动补全到绑定机器与工作目录
        let exec_vals = guard_machine_command(
            "machine.exec",
            "write",
            json!({ "command": "python scripts/check.py" }),
            mc,
            wd,
        )
        .unwrap();
        assert_eq!(exec_vals["machine_code"], "WIN-01");
        assert_eq!(exec_vals["cwd"], r"D:\repo");

        // 2) 禁止跨机执行命令或写文件
        let cross_err = guard_machine_command(
            "machine.exec",
            "write",
            json!({ "machine_code": "WIN-02", "command": "whoami" }),
            mc,
            wd,
        )
        .unwrap_err();
        assert!(cross_err.contains("WIN-01") && cross_err.contains("WIN-02"));

        let cross_term = guard_machine_command(
            "machine.terminal_exec",
            "write",
            json!({ "machine_code": "WIN-02", "session_id": "t1", "command": "dir" }),
            mc,
            wd,
        )
        .unwrap_err();
        assert!(cross_term.contains("禁止对其他测试机"));

        // 3) 禁止写文件与终端启动目录逃逸 target_work_dir
        assert!(guard_machine_command(
            "machine.file_write",
            "write",
            json!({ "path": r"..\outside.py", "content": "x" }),
            mc,
            wd,
        )
        .is_err());
        assert!(guard_machine_command(
            "machine.terminal_open",
            "write",
            json!({ "cwd": r"C:\Windows" }),
            mc,
            wd,
        )
        .is_err());

        // 4) 合法相对路径自动归并到 target_work_dir 下
        let write_ok = guard_machine_command(
            "machine.file_edit",
            "write",
            json!({ "path": "tests/test_a.py", "old_text": "a", "new_text": "b" }),
            mc,
            wd,
        )
        .unwrap();
        assert_eq!(write_ok["machine_code"], "WIN-01");
        assert_eq!(write_ok["path"], r"D:\repo\tests\test_a.py");

        // 5) 只读排查默认落到 target_work_dir，但允许显式绝对路径查看虚拟环境/日志
        let list_default =
            guard_machine_command("machine.file_list", "read", json!({}), mc, wd).unwrap();
        assert_eq!(list_default["machine_code"], "WIN-01");
        assert_eq!(list_default["path"], r"D:\repo");

        let read_outside = guard_machine_command(
            "machine.file_read",
            "read",
            json!({ "path": r"C:\Python311\Lib\site-packages\pkg\cli.py" }),
            mc,
            wd,
        )
        .unwrap();
        assert_eq!(read_outside["machine_code"], "WIN-01");
        assert_eq!(
            read_outside["path"],
            r"C:\Python311\Lib\site-packages\pkg\cli.py"
        );
    }
}
