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

/// 单日任务执行通过/失败/异常分布。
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
    #[serde(default)]
    pub pass_rate: f64,
    #[serde(default)]
    pub case_total: i32,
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

/// 各测试框架在时间窗口内的执行占比与通过率。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct FrameworkUsageStat {
    #[serde(default)]
    pub framework_name: String,
    #[serde(default)]
    pub total_tasks: i32,
    #[serde(default)]
    pub passed_tasks: i32,
    #[serde(default)]
    pub pass_rate: f64,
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
    #[serde(default)]
    pub task_pass_rate: f64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub daily_trends: Vec<DailyTrendPoint>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub flaky_cases: Vec<FlakyCaseStat>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub framework_breakdown: Vec<FrameworkUsageStat>,
}

/// 判断一个已终态任务是否需要进入失败分析闭环。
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
    /// 统一视觉状态：`running` | `queued` | `passed` | `failed` | `cancelled` | `planned` | `op_running` | `op_ok` | `op_failed`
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
    pub total_cases: i32,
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
