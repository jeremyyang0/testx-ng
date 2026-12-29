use chrono::{DateTime, Utc};
use std::time::Duration;

use crate::domain::{completed_case_task_result, BatchWatchdogLimits, CaseResult, Task};

/// 判断任务是否已进入终态。
pub fn is_terminal_task_status(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "completed" | "failed" | "error" | "cancelled" | "timeout"
    )
}

/// 判断任务是否因取消或异常终止而停止（区别于正常完成 `completed`）。
pub fn is_aborted_task_status(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "failed" | "error" | "cancelled" | "timeout"
    )
}

/// 返回任务状态的单调推进等级：
/// `queued(0) < preparing(1) < collecting(2) < running(3) < aggregating(4) < terminal(5)`。
pub fn task_status_rank(status: &str) -> i32 {
    match status.trim().to_ascii_lowercase().as_str() {
        "queued" => 0,
        "preparing" => 1,
        "collecting" => 2,
        "running" => 3,
        "aggregating" => 4,
        "completed" | "failed" | "error" | "cancelled" | "timeout" => 5,
        _ => -1,
    }
}

/// 判断任务状态是否允许从 `current` 迁移到 `incoming`：
/// - 终态严格不可逆（不允许退出终态，也不允许被另一种终态覆盖）；
/// - 非终态只能单调前进或保持当前阶段。
pub fn can_transition_task_status(current: &str, incoming: &str) -> bool {
    let in_rank = task_status_rank(incoming);
    if in_rank < 0 {
        return false;
    }
    if current.trim().is_empty() {
        return true;
    }
    if is_terminal_task_status(current) {
        return false;
    }
    let cur_rank = task_status_rank(current);
    in_rank >= cur_rank
}

/// 返回用例状态的单调收敛等级：`pending(0) < running(1) < terminal(2)`。
pub fn case_status_rank(status: &str) -> i32 {
    match status.trim().to_ascii_lowercase().as_str() {
        "pending" => 0,
        "running" => 1,
        "passed" | "failed" | "error" | "skipped" | "cancelled" => 2,
        _ => -1,
    }
}

/// 判断用例状态是否允许从 `current` 迁移到 `incoming`。
pub fn can_transition_case_status(current: &str, incoming: &str) -> bool {
    let in_rank = case_status_rank(incoming);
    if in_rank < 0 {
        return false;
    }
    if current.trim().is_empty() {
        return true;
    }
    let cur_rank = case_status_rank(current);
    in_rank >= cur_rank
}

/// 在框架未通过 Open HTTP 主动调用 `/finish` 时，按 PZAgent 退出码自动兜底收敛任务终态。
///
/// 报告聚合阶段（`stage == "aggregate"` 或任务处于 `aggregating`）失败/超时不算任务失败，
/// 仍按纯通过率语义收敛为 `completed`（仅手动取消时收敛为 `cancelled`）。
/// 用例级框架（如 pytest）在全部用例完整运行完毕但含失败用例时，退出码通常为非 0（如 1），
/// 此时亦按正常完结 `completed` 收敛，由用例通过率表达质量，由失败用例数驱动失败归因。
pub fn settle_from_process_exit(
    task: &Task,
    stage: &str,
    exit_code: Option<i32>,
    cancelled: bool,
    timed_out: bool,
    err_msg: &str,
) -> (String, String, String) {
    if cancelled {
        return ("cancelled".into(), "failed".into(), err_msg.into());
    }
    if stage.eq_ignore_ascii_case("aggregate") || task.status.eq_ignore_ascii_case("aggregating") {
        let result = completed_case_task_result(task.failed_cases, task.error_cases);
        return ("completed".into(), result, String::new());
    }
    if timed_out {
        return ("timeout".into(), "error".into(), err_msg.into());
    }
    if stage.eq_ignore_ascii_case("git")
        || stage.eq_ignore_ascii_case("setup")
        || stage.eq_ignore_ascii_case("collect")
    {
        return ("error".into(), "error".into(), err_msg.into());
    }
    if exit_code == Some(0) {
        if task.framework_snapshot.capabilities.case_results {
            return (
                "completed".into(),
                completed_case_task_result(task.failed_cases, task.error_cases),
                String::new(),
            );
        }
        return ("completed".into(), "passed".into(), String::new());
    }
    if task.framework_snapshot.capabilities.case_results && task.total_cases > 0 {
        let reported_terminal =
            task.passed_cases + task.failed_cases + task.error_cases + task.skipped_cases;
        if reported_terminal >= task.total_cases && (task.failed_cases > 0 || task.error_cases > 0)
        {
            return ("completed".into(), "completed".into(), String::new());
        }
    }
    ("failed".into(), "failed".into(), err_msg.into())
}

/// 评估服务端三层无进展看门狗。
pub fn evaluate_batch_watchdog(
    now: DateTime<Utc>,
    batch_cases: &[CaseResult],
    limits: BatchWatchdogLimits,
) -> (bool, String, String) {
    if batch_cases.is_empty() {
        return (false, String::new(), String::new());
    }
    if limits.active_case_stall.is_zero()
        && limits.between_cases_stall.is_zero()
        && limits.batch_hard_limit.is_zero()
    {
        return (false, String::new(), String::new());
    }

    let mut batch_started_at: Option<DateTime<Utc>> = None;
    let mut last_progress_at: Option<DateTime<Utc>> = None;
    let mut running_case: Option<&CaseResult> = None;
    let mut pending_case: Option<&CaseResult> = None;
    let mut has_terminal = false;

    for c in batch_cases {
        if let Some(claimed) = c.lease_claimed_at {
            if batch_started_at.is_none_or(|cur| claimed < cur) {
                batch_started_at = Some(claimed);
            }
        }
        if c.status != "pending" && last_progress_at.is_none_or(|cur| c.updated_at > cur) {
            last_progress_at = Some(c.updated_at);
        }
        if c.status == "running" && running_case.is_none() {
            running_case = Some(c);
        } else if c.status == "pending" && pending_case.is_none() {
            pending_case = Some(c);
        } else if case_status_rank(&c.status) >= 2 {
            has_terminal = true;
        }
    }

    let batch_started_at = batch_started_at.unwrap_or(now);
    let last_progress_at = match last_progress_at {
        Some(lp) if lp >= batch_started_at => lp,
        _ => batch_started_at,
    };

    if running_case.is_none() && pending_case.is_none() {
        return (false, String::new(), String::new());
    }

    let stalled_for = (now - last_progress_at).to_std().unwrap_or(Duration::ZERO);
    let total_elapsed = (now - batch_started_at).to_std().unwrap_or(Duration::ZERO);

    if !limits.batch_hard_limit.is_zero() && total_elapsed >= limits.batch_hard_limit {
        let target_key = first_case_key(running_case, pending_case, batch_cases.first());
        return (
            true,
            "batch_hard_timeout".into(),
            format!(
                "批次执行总超时（{}），总耗时已达 {}s（上限 {}s），强制终止测试进程树",
                target_key,
                total_elapsed.as_secs(),
                limits.batch_hard_limit.as_secs()
            ),
        );
    }

    if !limits.between_cases_stall.is_zero()
        && running_case.is_none()
        && has_terminal
        && pending_case.is_some()
        && stalled_for >= limits.between_cases_stall
    {
        let next_key = pending_case
            .map(|c| c.case_key.as_str())
            .unwrap_or("unknown");
        return (
            true,
            "worker_between_cases_timeout".into(),
            format!(
                "用例切换卡死（下一条: {}），无进展已达 {}s（看门狗上限 {}s），强制终止测试进程树",
                next_key,
                stalled_for.as_secs(),
                limits.between_cases_stall.as_secs()
            ),
        );
    }

    if !limits.active_case_stall.is_zero() && stalled_for >= limits.active_case_stall {
        let target_key = first_case_key(running_case, pending_case, batch_cases.first());
        return (
            true,
            "worker_watchdog_timeout".into(),
            format!(
                "用例执行超时（{}），无进展已达 {}s（看门狗上限 {}s），强制终止测试进程树",
                target_key,
                stalled_for.as_secs(),
                limits.active_case_stall.as_secs()
            ),
        );
    }

    (false, String::new(), String::new())
}

/// 精准定责规则拆分批次用例：`(completed, blame_error, requeue_pending)`。
pub fn split_batch_for_settle(
    batch_cases: &[CaseResult],
    error_type: &str,
) -> (Vec<CaseResult>, Vec<CaseResult>, Vec<CaseResult>) {
    let mut completed = Vec::new();
    let mut running = Vec::new();
    let mut pending = Vec::new();
    for c in batch_cases {
        if case_status_rank(&c.status) >= 2 {
            completed.push(c.clone());
        } else if c.status == "running" {
            running.push(c.clone());
        } else {
            pending.push(c.clone());
        }
    }

    let mut blame_error = running;
    let skip_pending_blame = error_type == "worker_between_cases_timeout" && !completed.is_empty();
    if blame_error.is_empty() && !pending.is_empty() && !skip_pending_blame {
        blame_error.push(pending.remove(0));
    }
    (completed, blame_error, pending)
}

fn first_case_key<'a>(
    a: Option<&'a CaseResult>,
    b: Option<&'a CaseResult>,
    c: Option<&'a CaseResult>,
) -> &'a str {
    a.or(b)
        .or(c)
        .map(|item| item.case_key.as_str())
        .unwrap_or("unknown")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{FrameworkCapabilities, FrameworkSnapshot};
    use chrono::Duration as ChronoDuration;

    #[test]
    fn test_task_status_monotonicity() {
        assert!(can_transition_task_status("", "queued"));
        assert!(can_transition_task_status("queued", "preparing"));
        assert!(can_transition_task_status("preparing", "collecting"));
        assert!(can_transition_task_status("collecting", "running"));
        assert!(can_transition_task_status("running", "running"));
        assert!(can_transition_task_status("running", "aggregating"));
        assert!(can_transition_task_status("queued", "cancelled"));
        assert!(can_transition_task_status("aggregating", "completed"));
        // 非终态不可回退
        assert!(!can_transition_task_status("running", "preparing"));
        assert!(!can_transition_task_status("aggregating", "running"));
        // 终态严格不可逆，也不能被其他终态覆盖
        assert!(!can_transition_task_status("cancelled", "preparing"));
        assert!(!can_transition_task_status("cancelled", "running"));
        assert!(!can_transition_task_status("cancelled", "completed"));
        assert!(!can_transition_task_status("completed", "cancelled"));
        assert!(!can_transition_task_status("failed", "error"));
    }

    #[test]
    fn test_case_status_monotonicity() {
        assert!(can_transition_case_status("", "pending"));
        assert!(can_transition_case_status("pending", "running"));
        assert!(can_transition_case_status("running", "passed"));
        assert!(!can_transition_case_status("passed", "running"));
        assert!(!can_transition_case_status("failed", "pending"));
        assert!(can_transition_case_status("failed", "passed"));
    }

    #[test]
    fn test_settle_from_process_exit_fallback() {
        let bare_task = Task {
            framework_snapshot: FrameworkSnapshot {
                capabilities: FrameworkCapabilities {
                    case_results: false,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        };

        let (st, res, _) = settle_from_process_exit(&bare_task, "run", Some(0), false, false, "");
        assert_eq!((st.as_str(), res.as_str()), ("completed", "passed"));

        let (st, res, _) =
            settle_from_process_exit(&bare_task, "run", Some(1), false, false, "exit 1");
        assert_eq!((st.as_str(), res.as_str()), ("failed", "failed"));

        let (st, res, _) =
            settle_from_process_exit(&bare_task, "setup", Some(1), false, false, "pip failed");
        assert_eq!((st.as_str(), res.as_str()), ("error", "error"));

        // 用例级框架：全部用例均已跑完且含失败用例时，无论退出码 0 还是 1（pytest 失败退出码）均收敛为 completed
        let case_task_partial = Task {
            total_cases: 10,
            passed_cases: 9,
            failed_cases: 1,
            framework_snapshot: FrameworkSnapshot {
                capabilities: FrameworkCapabilities {
                    case_results: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let (st, res, _) =
            settle_from_process_exit(&case_task_partial, "run", Some(0), false, false, "");
        assert_eq!((st.as_str(), res.as_str()), ("completed", "completed"));
        let (st, res, _) =
            settle_from_process_exit(&case_task_partial, "run", Some(1), false, false, "exit 1");
        assert_eq!((st.as_str(), res.as_str()), ("completed", "completed"));
        let (st, res, _) = settle_from_process_exit(
            &case_task_partial,
            "aggregate",
            Some(1),
            false,
            false,
            "agg err",
        );
        assert_eq!((st.as_str(), res.as_str()), ("completed", "completed"));

        // 若进程中途崩溃（仍有未出结果的用例），非 0 退出码仍判定为执行失败
        let case_task_crashed = Task {
            total_cases: 10,
            passed_cases: 2,
            failed_cases: 1,
            framework_snapshot: FrameworkSnapshot {
                capabilities: FrameworkCapabilities {
                    case_results: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let (st, res, _) =
            settle_from_process_exit(&case_task_crashed, "run", Some(2), false, false, "segfault");
        assert_eq!((st.as_str(), res.as_str()), ("failed", "failed"));
    }

    #[test]
    fn test_batch_watchdog_and_settle_precision() {
        let now = Utc::now();
        let base = now - ChronoDuration::seconds(200);
        let t_done = base + ChronoDuration::seconds(10);

        let mut cases = vec![
            CaseResult {
                case_id: "c1".into(),
                case_key: "test.py::c1".into(),
                status: "passed".into(),
                lease_claimed_at: Some(base),
                updated_at: t_done,
                ..Default::default()
            },
            CaseResult {
                case_id: "c2".into(),
                case_key: "test.py::c2".into(),
                status: "pending".into(),
                lease_claimed_at: Some(base),
                updated_at: base,
                ..Default::default()
            },
            CaseResult {
                case_id: "c3".into(),
                case_key: "test.py::c3".into(),
                status: "pending".into(),
                lease_claimed_at: Some(base),
                updated_at: base,
                ..Default::default()
            },
        ];

        let (triggered, reason, _) = evaluate_batch_watchdog(
            now,
            &cases,
            BatchWatchdogLimits {
                active_case_stall: Duration::from_secs(300),
                between_cases_stall: Duration::from_secs(180),
                batch_hard_limit: Duration::ZERO,
            },
        );
        assert!(triggered);
        assert_eq!(reason, "worker_between_cases_timeout");

        let (done, blamed, requeued) = split_batch_for_settle(&cases, &reason);
        assert_eq!((done.len(), blamed.len(), requeued.len()), (1, 0, 2));

        cases[1].status = "running".into();
        let (done, blamed, requeued) = split_batch_for_settle(&cases, "worker_process_failed");
        assert_eq!(done.len(), 1);
        assert_eq!(blamed.len(), 1);
        assert_eq!(blamed[0].case_id, "c2");
        assert_eq!(requeued.len(), 1);
        assert_eq!(requeued[0].case_id, "c3");

        cases[1].status = "pending".into();
        let (_, blamed, requeued) = split_batch_for_settle(&cases, "worker_process_failed");
        assert_eq!(blamed.len(), 1);
        assert_eq!(blamed[0].case_id, "c2");
        assert_eq!(requeued.len(), 1);
        assert_eq!(requeued[0].case_id, "c3");
    }
}
