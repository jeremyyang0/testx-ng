use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;
use utoipa::ToSchema;

use crate::domain::FrameworkSnapshot;
use crate::serde_helpers::{deserialize_null_default, is_false, is_zero_i32, is_zero_i64};

/// 校验并归一化 Git Commit SHA（接受 7~64 位十六进制，去除空白并转小写；非法值返回空串）。
pub fn normalize_git_commit(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 7
        && trimmed.len() <= 64
        && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
    {
        trimmed.to_ascii_lowercase()
    } else {
        String::new()
    }
}

/// 选中重跑的目标用例。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct RetryTarget {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub case_id: String,
    #[serde(default)]
    pub case_key: String,
}

/// 自定义分布式（`custom_coordinator`）Master 节点上报的接入地址与扩容余量状态。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct CoordinatorInfo {
    #[serde(default)]
    pub ready: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub endpoint_url: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub metadata: BTreeMap<String, Value>,
    #[serde(default)]
    pub accept_more_workers: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_work: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
}

/// 平台核心执行任务聚合根。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Task {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template_id: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub framework_name: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub framework_snapshot: FrameworkSnapshot,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub queue_state: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub result: String,
    #[serde(default)]
    pub progress: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error_message: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub result_url: String,
    #[serde(default)]
    pub framework_finalized: bool,
    #[serde(default)]
    pub execution_mode: String,
    #[serde(default)]
    pub parallelism: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preferred_machine_code: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub target_os_types: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub git_commit: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub params: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub extra_cli_args: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template_pre_clone_script: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template_pre_clone_shell: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template_pre_clone_status: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub template_pre_clone_done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_pre_clone_executed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template_pre_clone_output: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub setup_script: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub setup_shell: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub setup_env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub teardown_script: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub teardown_shell: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub teardown_env: BTreeMap<String, String>,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub retry_targets: Vec<RetryTarget>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub coordinator_info: CoordinatorInfo,
    #[serde(default)]
    pub timeout_seconds: i32,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub total_cases: i32,
    #[serde(default)]
    pub passed_cases: i32,
    #[serde(default)]
    pub failed_cases: i32,
    #[serde(default)]
    pub error_cases: i32,
    #[serde(default)]
    pub skipped_cases: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}

/// 单条用例执行与平台原生 xrun 队列租约状态。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct CaseResult {
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub case_id: String,
    #[serde(default)]
    pub case_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lease_batch_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lease_allocation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_claimed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub attempt: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_duration_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_time: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error_message: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stack_trace: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub machine_code: String,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}

impl CaseResult {
    /// 依据 `started_at` 与 `completed_at` 计算真实执行耗时（秒，保留 4 位小数）；
    /// 若缺少任一时间戳或出现时钟倒挂（`completed_at < started_at`），回退到上报的 `execution_time`。
    pub fn effective_execution_time(&self) -> Option<f64> {
        if let (Some(start), Some(end)) = (self.started_at, self.completed_at) {
            if end >= start {
                let secs = (end - start)
                    .num_microseconds()
                    .map(|us| us as f64 / 1_000_000.0)
                    .unwrap_or_else(|| (end - start).num_milliseconds() as f64 / 1000.0);
                return Some((secs * 10_000.0).round() / 10_000.0);
            }
        }
        self.execution_time.filter(|v| v.is_finite() && *v >= 0.0)
    }

    /// 将 `execution_time` 归一化为与 `started_at`/`completed_at` 一致的真实耗时。
    pub fn normalize_execution_time(&mut self) {
        self.execution_time = self.effective_execution_time();
    }
}

/// 返回给 Worker 的已认领用例条目。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ClaimedCaseItem {
    #[serde(default)]
    pub case_id: String,
    #[serde(default)]
    pub case_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[serde(default)]
    pub attempt: i32,
}

/// 对应 `POST /runs/{task_id}/batches:claim` 的响应结构。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct BatchClaimResult {
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub state: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub batch_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_expires_at: Option<DateTime<Utc>>,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub cases: Vec<ClaimedCaseItem>,
    #[serde(default)]
    pub remaining_pending: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub retry_after_ms: i32,
}

/// 服务端三层无进展看门狗阈值。
#[derive(Debug, Clone, Copy, Default)]
pub struct BatchWatchdogLimits {
    pub active_case_stall: Duration,
    pub between_cases_stall: Duration,
    pub batch_hard_limit: Duration,
}

/// 批次续期与服务端三层看门狗检测结论。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct BatchHeartbeatResult {
    #[serde(default)]
    pub batch_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub revoked: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub revoke_reason: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub revoke_message: String,
}

/// 批次进程退出后的定责入参。
#[derive(Debug, Clone, Default)]
pub struct BatchSettleInput {
    pub exit_code: Option<i32>,
    pub error_type: String,
    pub error_message: String,
    pub killed_by_watchdog: bool,
    pub timed_out: bool,
}

/// 批次精准定责与无损续跑归还结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct BatchSettleResult {
    #[serde(default)]
    pub batch_id: String,
    #[serde(default)]
    pub errored_cases: i32,
    #[serde(default)]
    pub requeued_cases: i32,
    #[serde(default)]
    pub completed_cases: i32,
}

/// 多机分片产物元数据。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ShardMeta {
    #[serde(default)]
    pub shard_id: String,
    #[serde(default)]
    pub task_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub batch_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub machine_code: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub shard_name: String,
    #[serde(default)]
    pub size_bytes: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha256: String,
    #[serde(default)]
    pub download_path: String,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
}

/// 绑定单次派发角色，仅持久化 SHA-256 哈希。
#[derive(Debug, Clone, Default)]
pub struct RunToken {
    pub id: String,
    pub token_hash: String,
    pub task_id: String,
    pub allocation_id: String,
    pub machine_code: String,
    pub role: String,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub revoke_reason: String,
    pub created_at: DateTime<Utc>,
}

/// 日志条目。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct LogItem {
    #[serde(default)]
    pub sequence: i64,
    #[serde(default)]
    pub stream: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub timestamp: DateTime<Utc>,
}

/// PZAgent 批量直传的执行日志。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct LogBatch {
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub id: i64,
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub execution_id: String,
    #[serde(default)]
    pub machine_code: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub items: Vec<LogItem>,
}

/// 任务列表真分页查询参数。
#[derive(Debug, Clone, Default)]
pub struct TaskPageQuery {
    pub page: usize,
    pub page_size: usize,
    pub project_id: String,
    pub template_id: String,
    pub status: String,
    pub failure_status: String,
    pub keyword: String,
    pub compact: bool,
}

/// 任务列表真分页响应结果。
#[derive(Debug, Clone, Default)]
pub struct TaskPageResult {
    pub items: Vec<Task>,
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
    pub active_count: usize,
    pub failure_analyses: std::collections::HashMap<String, crate::domain::FailureAnalysis>,
}

/// 任务用例结果真分页查询参数。
#[derive(Debug, Clone, Default)]
pub struct CasePageQuery {
    pub page: usize,
    pub page_size: usize,
    pub machine_code: String,
    pub status: String,
    pub keyword: String,
}

/// 任务用例结果真分页响应结果。
#[derive(Debug, Clone, Default)]
pub struct CasePageResult {
    pub items: Vec<CaseResult>,
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
    pub machine_codes: Vec<String>,
}

/// 任务执行日志增量/尾读/前翻查询参数。
#[derive(Debug, Clone, Default)]
pub struct LogQuery {
    pub after_id: Option<i64>,
    pub before_id: Option<i64>,
    pub tail: Option<usize>,
    pub limit: Option<usize>,
    pub machine_code: String,
}

/// 单任务的用例计数摘要（由数据库聚合返回，避免全量加载 `task_cases` 明细行）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TaskCaseSummary {
    pub total: i32,
    pub passed: i32,
    pub failed: i32,
    pub errored: i32,
    pub skipped: i32,
    pub terminal: i32,
    pub unclaimed_pending: i32,
}

impl TaskCaseSummary {
    pub fn progress(&self) -> i32 {
        if self.total > 0 {
            ((self.terminal as f64 / self.total as f64) * 100.0).floor() as i32
        } else {
            0
        }
    }

    pub fn all_terminal(&self) -> bool {
        self.total > 0 && self.terminal >= self.total
    }
}

/// 任务执行日志分段查询结果。
#[derive(Debug, Clone, Default)]
pub struct LogPageResult {
    pub items: Vec<LogBatch>,
    pub total_batches: usize,
    pub first_id: Option<i64>,
    pub last_id: Option<i64>,
    pub has_more_before: bool,
    pub machine_codes: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration as ChronoDuration;

    #[test]
    fn case_effective_execution_time_prefers_wall_clock_interval_and_falls_back_cleanly() {
        let t0 = Utc::now();
        let t1 = t0 + ChronoDuration::milliseconds(42_350);

        // Both started_at & completed_at present: overrides phase-only execution_time
        let mut c = CaseResult {
            started_at: Some(t0),
            completed_at: Some(t1),
            execution_time: Some(5.12),
            ..Default::default()
        };
        assert_eq!(c.effective_execution_time(), Some(42.35));
        c.normalize_execution_time();
        assert_eq!(c.execution_time, Some(42.35));

        // Missing started_at: falls back to reported execution_time
        let c_no_start = CaseResult {
            started_at: None,
            completed_at: Some(t1),
            execution_time: Some(3.25),
            ..Default::default()
        };
        assert_eq!(c_no_start.effective_execution_time(), Some(3.25));

        // Clock skew (completed_at < started_at): falls back to reported execution_time
        let c_skew = CaseResult {
            started_at: Some(t1),
            completed_at: Some(t0),
            execution_time: Some(7.5),
            ..Default::default()
        };
        assert_eq!(c_skew.effective_execution_time(), Some(7.5));

        // Running case with no completed_at and no execution_time -> None
        let c_running = CaseResult {
            started_at: Some(t0),
            completed_at: None,
            execution_time: None,
            ..Default::default()
        };
        assert_eq!(c_running.effective_execution_time(), None);
    }
}
