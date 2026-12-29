use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::domain::{is_terminal_task_status, Task};
use crate::serde_helpers::deserialize_null_default;

/// 失败/异常测试任务的归因分类与处理闭环。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct FailureAnalysis {
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub category: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub root_cause: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resolution: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub issue_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_by: String,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}

/// 聚合失败任务基础信息与其当前处理记录。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct FailureTriageItem {
    pub task: Task,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysis: Option<FailureAnalysis>,
}

/// 单日任务执行与用例通过率分布。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct DailyTrendPoint {
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub total: i32,
    #[serde(default)]
    pub passed: i32,
    #[serde(default)]
    pub failed: i32,
    #[serde(default)]
    pub errored: i32,
    /// 当日主通过率（%）：存在有效用例时为纯用例通过率 `case_pass_rate`，否则回退为任务完成率。
    #[serde(default)]
    pub pass_rate: f64,
    #[serde(default)]
    pub case_total: i32,
    #[serde(default)]
    pub case_passed: i32,
    #[serde(default)]
    pub case_failed: i32,
    #[serde(default)]
    pub case_skipped: i32,
    #[serde(default)]
    pub case_pass_rate: f64,
}

/// 近一段时间内跨任务出现过“既通过又失败”的不稳定用例。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct FlakyCaseStat {
    #[serde(default)]
    pub case_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[serde(default)]
    pub total_runs: i32,
    #[serde(default)]
    pub passed_runs: i32,
    #[serde(default)]
    pub failed_runs: i32,
    #[serde(default)]
    pub failure_rate: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_task_id: String,
}

/// 各测试框架在时间窗口内的执行占比与用例通过率。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct FrameworkUsageStat {
    #[serde(default)]
    pub framework_name: String,
    #[serde(default)]
    pub total_tasks: i32,
    #[serde(default)]
    pub passed_tasks: i32,
    /// 存在有效用例时为纯用例通过率 `case_pass_rate`，否则回退为任务完成率。
    #[serde(default)]
    pub pass_rate: f64,
    #[serde(default)]
    pub total_cases: i64,
    #[serde(default)]
    pub passed_cases: i64,
    #[serde(default)]
    pub failed_cases: i64,
    #[serde(default)]
    pub skipped_cases: i64,
    #[serde(default)]
    pub case_pass_rate: f64,
}

/// 工作台质量度量与趋势数据汇总。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct AnalyticsOverview {
    #[serde(default)]
    pub window_days: i32,
    #[serde(default)]
    pub total_tasks: i32,
    #[serde(default)]
    pub completed_tasks: i32,
    #[serde(default)]
    pub passed_tasks: i32,
    #[serde(default)]
    pub failed_tasks: i32,
    #[serde(default)]
    pub pending_failures: i32,
    /// 兼容字段：存在有效用例时等于纯用例通过率 `case_pass_rate`，否则回退为任务完成率。
    #[serde(default)]
    pub task_pass_rate: f64,
    #[serde(default)]
    pub total_cases: i64,
    #[serde(default)]
    pub passed_cases: i64,
    #[serde(default)]
    pub failed_cases: i64,
    #[serde(default)]
    pub skipped_cases: i64,
    /// 纯用例通过率（%）：`passed_cases / (total_cases - skipped_cases)`，保留 1 位小数，非全通过时封顶 99.9%。
    #[serde(default)]
    pub case_pass_rate: f64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub daily_trends: Vec<DailyTrendPoint>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub flaky_cases: Vec<FlakyCaseStat>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub framework_breakdown: Vec<FrameworkUsageStat>,
}

/// 计算纯用例通过率（%）：`passed / (total - skipped)`，保留 1 位小数。
/// 非全通过时上限封顶 99.9%，避免大批量用例四舍五入后被误显为 100.0%。
pub fn compute_case_pass_rate(total: i64, passed: i64, skipped: i64) -> f64 {
    let eligible = (total - skipped).max(0);
    if eligible <= 0 {
        return 0.0;
    }
    let raw = ((passed as f64 * 100.0 / eligible as f64) * 10.0).round() / 10.0;
    if passed < eligible {
        raw.clamp(0.0, 99.9)
    } else {
        raw.clamp(0.0, 100.0)
    }
}

/// 计算任务用例通过率（无有效用例时返回 `None`）。
pub fn optional_case_pass_rate(total: i32, passed: i32, skipped: i32) -> Option<f64> {
    let eligible = (total as i64 - skipped as i64).max(0);
    if eligible <= 0 {
        None
    } else {
        Some(compute_case_pass_rate(
            total as i64,
            passed as i64,
            skipped as i64,
        ))
    }
}

/// 纯通过率驱动下，正常执行完结（`status = "completed"`）的用例级任务结果值：
/// - 0 失败且 0 错误：`"passed"`（兼容历史全绿语义）
/// - 存在失败/错误用例：`"completed"`（不标记整任务 `"failed"`，质量指标由用例通过率表达；失败归因仍由 `failed_cases/error_cases > 0` 触发）
pub fn completed_case_task_result(failed_cases: i32, error_cases: i32) -> String {
    if failed_cases > 0 || error_cases > 0 {
        "completed".to_string()
    } else {
        "passed".to_string()
    }
}

/// 判断终态非取消任务是否属于执行层面异常/中止（区分于正常跑完但含失败用例的 `completed` 任务）。
pub fn is_task_execution_failed(status: &str, result: &str, total_cases: i32) -> bool {
    if matches!(status, "failed" | "error" | "timeout") {
        return true;
    }
    total_cases <= 0 && matches!(result, "failed" | "error")
}

/// 生成包含用例通过率的标准化任务摘要文本。
pub fn format_case_summary(
    total: i32,
    passed: i32,
    failed: i32,
    errored: i32,
    skipped: i32,
) -> String {
    let base = format!("共 {total} 条用例：通过 {passed}，失败 {failed}，错误 {errored}，跳过 {skipped}");
    if let Some(rate) = optional_case_pass_rate(total, passed, skipped) {
        format!("{base}（通过率 {rate:.1}%）")
    } else {
        base
    }
}

/// 判断一个已终态任务是否需要进入失败分析闭环。
/// 纯通过率模式下，只要任务存在失败/错误用例或执行异常，仍必须进入失败归因闭环。
pub fn task_needs_failure_triage(t: &Task) -> bool {
    if !is_terminal_task_status(&t.status) || t.status == "cancelled" {
        return false;
    }
    if matches!(t.status.as_str(), "failed" | "error" | "timeout") {
        return true;
    }
    if matches!(t.result.as_str(), "failed" | "error") {
        return true;
    }
    t.failed_cases > 0 || t.error_cases > 0
}

/// 工作台甘特图看板上的单条时间轴条目（覆盖最近执行的测试任务、定时模板计划与机器自动化运维操作）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct WorkbenchTimelineItem {
    #[serde(default)]
    pub id: String,
    /// `task` | `scheduled` | `machine_op`
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subtitle: String,
    /// 统一视觉状态：`running` | `queued` | `passed` | `partial` | `failed` | `cancelled` | `planned` | `op_running` | `op_ok` | `op_failed`
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub raw_status: String,
    #[serde(default)]
    pub start_at: DateTime<Utc>,
    #[serde(default)]
    pub end_at: DateTime<Utc>,
    #[serde(default)]
    pub is_ongoing: bool,
    #[serde(default)]
    pub is_point: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub task_id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub machine_codes: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub machine_label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub trigger_label: String,
    #[serde(default)]
    pub progress: i32,
    #[serde(default)]
    pub passed_cases: i32,
    #[serde(default)]
    pub failed_cases: i32,
    #[serde(default)]
    pub skipped_cases: i32,
    #[serde(default)]
    pub total_cases: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_rate: Option<f64>,
}

/// 工作台甘特图看板分类汇总计数。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct WorkbenchTimelineCounts {
    pub total: usize,
    pub tasks: usize,
    pub running: usize,
    pub scheduled_upcoming: usize,
    pub machine_ops: usize,
    pub failed: usize,
}

/// 工作台甘特图时间轴响应。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct WorkbenchTimelineResponse {
    pub now: DateTime<Utc>,
    pub window_start: DateTime<Utc>,
    pub window_end: DateTime<Utc>,
    pub window: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub items: Vec<WorkbenchTimelineItem>,
    pub counts: WorkbenchTimelineCounts,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_case_pass_rate_rules() {
        assert_eq!(compute_case_pass_rate(0, 0, 0), 0.0);
        assert_eq!(compute_case_pass_rate(5, 0, 5), 0.0);
        assert_eq!(compute_case_pass_rate(10, 10, 0), 100.0);
        assert_eq!(compute_case_pass_rate(10, 8, 2), 100.0);
        assert_eq!(compute_case_pass_rate(4, 3, 0), 75.0);
        // 9999/10000 不得四舍五入显示为 100.0%
        assert_eq!(compute_case_pass_rate(10_000, 9_999, 0), 99.9);
        assert_eq!(optional_case_pass_rate(5, 0, 5), None);
        assert_eq!(optional_case_pass_rate(10, 9, 0), Some(90.0));
    }

    #[test]
    fn test_completed_case_result_and_triage_preserved() {
        assert_eq!(completed_case_task_result(0, 0), "passed");
        assert_eq!(completed_case_task_result(1, 0), "completed");
        assert_eq!(completed_case_task_result(0, 2), "completed");

        let t = Task {
            status: "completed".into(),
            result: completed_case_task_result(1, 0),
            total_cases: 100,
            passed_cases: 99,
            failed_cases: 1,
            ..Default::default()
        };
        assert!(!is_task_execution_failed(&t.status, &t.result, t.total_cases));
        // 即使任务不再被标记为 result="failed"，只要存在失败用例仍须进入失败分析闭环
        assert!(task_needs_failure_triage(&t));
    }
}
