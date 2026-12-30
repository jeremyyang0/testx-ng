use chrono::{DateTime, Duration, FixedOffset, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// 从 `testx-ng` 反向代理注入的已认证用户上下文。
#[derive(Debug, Clone, Default)]
pub struct RequestIdentity {
    pub user_id: String,
    pub username: String,
    pub is_superuser: bool,
    /// `Bearer <short-lived-jwt>`，用于回调 `testx-ng` 时实时继承 Casbin RBAC
    pub delegated_auth: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelEndpointConfig {
    pub url: String,
    #[serde(default)]
    pub weight: u32,
    #[serde(default, skip_serializing)]
    pub api_key_ciphertext: String,
    #[serde(default, skip_serializing)]
    pub api_key_nonce: String,
    /// 创建/更新入参使用的明文（绝不回传前端）
    #[serde(default, skip_serializing)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub has_api_key: bool,
    #[serde(default)]
    pub label: String,
}

pub const ALL_THINKING_LEVELS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh"];

pub fn default_thinking_levels() -> Vec<String> {
    vec![
        "off".to_string(),
        "low".to_string(),
        "medium".to_string(),
        "high".to_string(),
    ]
}

pub fn default_thinking_level() -> String {
    "medium".to_string()
}

pub fn default_permission_mode() -> String {
    "request_review".to_string()
}

pub fn normalize_thinking_levels(raw: &[String], supports_reasoning: bool) -> Vec<String> {
    if !supports_reasoning {
        return vec!["off".to_string()];
    }
    let lowered: Vec<String> = raw
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let mut out = Vec::new();
    for &lvl in ALL_THINKING_LEVELS {
        if lowered.iter().any(|x| x == lvl) {
            out.push(lvl.to_string());
        }
    }
    if out.is_empty() {
        default_thinking_levels()
    } else {
        out
    }
}

pub fn normalize_default_thinking_level(
    raw: &str,
    allowed: &[String],
    supports_reasoning: bool,
) -> String {
    if !supports_reasoning {
        return "off".to_string();
    }
    let cand = raw.trim().to_ascii_lowercase();
    if allowed.iter().any(|x| x == &cand) {
        return cand;
    }
    if allowed.iter().any(|x| x == "medium") {
        return "medium".to_string();
    }
    allowed
        .first()
        .cloned()
        .unwrap_or_else(|| "off".to_string())
}

pub fn normalize_permission_mode(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "bypass" => "bypass".to_string(),
        _ => "request_review".to_string(),
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AiModelRecord {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub model_type: String, // chat / embedding / rerank
    pub model_id: String,
    pub wire_api: String, // chat_completions / responses
    pub base_url: String,
    #[serde(skip_serializing)]
    pub api_key_ciphertext: String,
    #[serde(skip_serializing)]
    pub api_key_nonce: String,
    #[serde(default)]
    pub has_api_key: bool,
    #[serde(default)]
    pub endpoints: Vec<ModelEndpointConfig>,
    pub endpoint_strategy: String, // failover / balanced
    #[serde(default)]
    pub compat: Map<String, Value>,
    #[serde(default)]
    pub request_overrides: Map<String, Value>,
    pub supports_images: bool,
    pub supports_reasoning: bool,
    pub thinking_prefill: bool,
    #[serde(default = "default_thinking_levels")]
    pub thinking_levels: Vec<String>,
    #[serde(default = "default_thinking_level")]
    pub default_thinking_level: String,
    pub context_window: i32,
    pub max_tokens: i32,
    pub input_price_per_1m: f64,
    pub output_price_per_1m: f64,
    pub is_default: bool,
    pub is_enabled: bool,
    pub max_concurrency: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceAgentConfig {
    pub key: String,
    pub name: String,
    pub default_model_id: Option<String>,
    pub system_prompt: String,
    pub thinking_level: String,
    #[serde(default = "default_permission_mode")]
    pub default_permission_mode: String,
    pub max_tool_turns: i32,
    pub tool_timeout_secs: i32,
    pub allow_user_mcp: bool,
    pub allow_user_skills: bool,
    pub mcp_allowed_hosts: Vec<String>,
    pub updated_at: DateTime<Utc>,
}

pub const DEFAULT_MAX_TOOL_TURNS: i32 = 500;
pub const MAX_TOOL_TURNS_UPPER: i32 = 500;
pub const DEFAULT_TOOL_TIMEOUT_SECS: i32 = 3600;
pub const MAX_TOOL_TIMEOUT_SECS_UPPER: i32 = 3600;

impl Default for WorkspaceAgentConfig {
    fn default() -> Self {
        Self {
            key: "default".to_string(),
            name: "小测".to_string(),
            default_model_id: None,
            system_prompt: String::new(),
            thinking_level: "medium".to_string(),
            default_permission_mode: default_permission_mode(),
            max_tool_turns: DEFAULT_MAX_TOOL_TURNS,
            tool_timeout_secs: DEFAULT_TOOL_TIMEOUT_SECS,
            allow_user_mcp: true,
            allow_user_skills: true,
            mcp_allowed_hosts: Vec::new(),
            updated_at: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkspaceProject {
    pub id: String,
    pub user_id: String,
    pub name: String,
    pub description: String,
    pub testx_project_id: String,
    pub system_prompt: String,
    pub default_model_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AiSessionRecord {
    pub id: String,
    pub user_id: String,
    pub username: String,
    pub project_id: Option<String>,
    pub title: String,
    pub model_id: Option<String>,
    pub thinking_level: String,
    #[serde(default = "default_permission_mode")]
    pub permission_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_machine_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_work_dir: Option<String>,
    pub parent_session_id: Option<String>,
    pub is_archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_at: Option<DateTime<Utc>>,
    pub last_seq: i64,
    pub message_count: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceSkillLocation {
    pub machine_code: String,
    pub work_dir: String,
    pub source_root: String,
    pub relative_dir: String,
    pub remote_dir: String,
    pub remote_skill_md: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SkillRecord {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub content: String,
    /// 同目录附加参考文档（如 `reference/workflows.md` -> 正文），用于渐进式加载
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    pub is_builtin: bool,
    pub is_enabled: bool,
    pub scope: String, // "global" | "user" | "workspace"
    /// 临时工作目录技能（scope == "workspace"）在目标测试机上的位置元数据，仅存内存态、绝不落库
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<WorkspaceSkillLocation>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl SkillRecord {
    pub fn is_workspace(&self) -> bool {
        self.scope == "workspace" && self.workspace.is_some()
    }
}

/// 当前会话临时注册的远程工作目录技能快照（仅存活于内存态，随切换目录/删除会话清空）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkspaceSkillsSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_dir: Option<String>,
    #[serde(default)]
    pub skills: Vec<SkillRecord>,
    #[serde(default)]
    pub disabled_skill_ids: Vec<String>,
    #[serde(default)]
    pub scanned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scanned_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl WorkspaceSkillsSnapshot {
    pub fn matches_target(&self, machine_code: &str, work_dir: &str) -> bool {
        self.scanned
            && self.machine_code.as_deref() == Some(machine_code)
            && self.work_dir.as_deref() == Some(work_dir)
    }

    pub fn enabled_skills(&self) -> Vec<SkillRecord> {
        let disabled: std::collections::HashSet<&str> = self
            .disabled_skill_ids
            .iter()
            .map(String::as_str)
            .collect();
        self.skills
            .iter()
            .filter(|s| s.is_enabled && !disabled.contains(s.id.as_str()))
            .cloned()
            .collect()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct McpServerRecord {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    pub name: String,
    pub description: String,
    pub url: String,
    #[serde(skip_serializing)]
    pub headers_ciphertext: String,
    #[serde(skip_serializing)]
    pub headers_nonce: String,
    #[serde(default)]
    pub header_keys: Vec<String>,
    pub timeout_secs: i32,
    pub is_enabled: bool,
    pub scope: String, // "global" | "user"
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserWorkspacePrefs {
    pub user_id: String,
    pub preferred_model_id: Option<String>,
    #[serde(default)]
    pub disabled_skill_ids: Vec<String>,
    #[serde(default)]
    pub disabled_mcp_ids: Vec<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AttachmentRecord {
    pub id: String,
    pub user_id: String,
    pub session_id: String,
    pub filename: String,
    pub mime_type: String,
    pub kind: String, // image / text / document
    pub size_bytes: i64,
    #[serde(skip_serializing)]
    pub storage_path: String,
    pub text_preview: String,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageLedgerEntry {
    pub id: i64,
    pub user_id: String,
    pub username: String,
    pub session_id: String,
    pub project_id: String,
    pub model_id: String,
    pub model_name: String,
    pub provider: String,
    pub endpoint_url: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cached_tokens: i64,
    pub estimated_cost_usd: f64,
    pub latency_ms: i64,
    pub status: String,
    pub error_message: String,
    pub created_at: DateTime<Utc>,
}

/// 按自然日（Asia/Shanghai）聚合的每日用量热力图点。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageDailyPoint {
    pub date: String,
    pub requests: i64,
    pub error_requests: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cached_tokens: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub active_users: i64,
    #[serde(default)]
    pub top_model: String,
}

/// 成员行内近 14 天微型热力条的单个日期格。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageMiniDay {
    pub date: String,
    pub total_tokens: i64,
    pub requests: i64,
    pub cost_usd: f64,
}

/// 按成员聚合的 AI 使用统计。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageUserStat {
    pub user_id: String,
    pub username: String,
    pub requests: i64,
    pub error_requests: i64,
    pub sessions: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cached_tokens: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub active_days: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_active_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub top_model: String,
    #[serde(default)]
    pub recent_14d: Vec<UsageMiniDay>,
}

/// 按模型聚合的用量统计。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageModelStat {
    pub model_name: String,
    pub provider: String,
    pub requests: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cached_tokens: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageSummaryResponse {
    #[serde(default)]
    pub window_days: i64,
    pub total_requests: i64,
    pub error_requests: i64,
    pub total_input_tokens: i64,
    pub total_output_tokens: i64,
    pub total_cached_tokens: i64,
    pub total_cost_usd: f64,
    #[serde(default)]
    pub active_users: i64,
    #[serde(default)]
    pub active_days: i64,
    #[serde(default)]
    pub current_streak_days: i64,
    #[serde(default)]
    pub daily_heatmap: Vec<UsageDailyPoint>,
    #[serde(default)]
    pub by_user: Vec<UsageUserStat>,
    #[serde(default)]
    pub by_model: Vec<UsageModelStat>,
    #[serde(default)]
    pub recent_limit: usize,
    #[serde(default)]
    pub recent: Vec<UsageLedgerEntry>,
}

/// 东八区（Asia/Shanghai）固定偏移，用于热力图自然日对齐。
pub fn shanghai_offset() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).expect("valid UTC+8 offset")
}

/// 计算统计窗口对应的 UTC 起始时间（东八区起始日 00:00:00）以及连续 `YYYY-MM-DD` 日期序列。
pub fn usage_window_bounds(now: DateTime<Utc>, days: i64) -> (i64, DateTime<Utc>, Vec<String>) {
    let clamped = days.clamp(1, 365);
    let tz = shanghai_offset();
    let today = now.with_timezone(&tz).date_naive();
    let start_date = today - Duration::days(clamped - 1);
    let start_naive = start_date
        .and_hms_opt(0, 0, 0)
        .expect("midnight naive datetime");
    let cutoff_utc = tz
        .from_local_datetime(&start_naive)
        .single()
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|| now - Duration::days(clamped));
    let mut dates = Vec::with_capacity(clamped as usize);
    for i in 0..clamped {
        dates.push((start_date + Duration::days(i)).format("%Y-%m-%d").to_string());
    }
    (clamped, cutoff_utc, dates)
}

/// 计算当前连续活跃天数（若今日尚无调用，允许从昨日起向前连续计入）。
pub fn compute_usage_streak(daily: &[UsageDailyPoint]) -> i64 {
    if daily.is_empty() {
        return 0;
    }
    let mut idx = daily.len() - 1;
    if daily[idx].requests == 0 {
        if idx == 0 {
            return 0;
        }
        idx -= 1;
    }
    let mut streak = 0i64;
    loop {
        if daily[idx].requests > 0 {
            streak += 1;
            if idx == 0 {
                break;
            }
            idx -= 1;
        } else {
            break;
        }
    }
    streak
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn usage_window_bounds_clamps_and_aligns_to_shanghai_midnight() {
        // 2026-06-15 02:30 UTC == 2026-06-15 10:30 Asia/Shanghai
        let now = Utc.with_ymd_and_hms(2026, 6, 15, 2, 30, 0).unwrap();
        let (days, cutoff, dates) = usage_window_bounds(now, 30);
        assert_eq!(days, 30);
        assert_eq!(dates.len(), 30);
        assert_eq!(dates.first().unwrap(), "2026-05-17");
        assert_eq!(dates.last().unwrap(), "2026-06-15");
        // 2026-05-17 00:00:00 +08:00 == 2026-05-16 16:00:00 UTC
        assert_eq!(
            cutoff,
            Utc.with_ymd_and_hms(2026, 5, 16, 16, 0, 0).unwrap()
        );

        let (min_days, _, min_dates) = usage_window_bounds(now, 0);
        assert_eq!(min_days, 1);
        assert_eq!(min_dates, vec!["2026-06-15".to_string()]);

        let (max_days, _, max_dates) = usage_window_bounds(now, 999);
        assert_eq!(max_days, 365);
        assert_eq!(max_dates.len(), 365);
    }

    #[test]
    fn compute_usage_streak_counts_through_today_or_yesterday() {
        let pt = |date: &str, requests: i64| UsageDailyPoint {
            date: date.to_string(),
            requests,
            ..Default::default()
        };

        assert_eq!(compute_usage_streak(&[]), 0);
        assert_eq!(compute_usage_streak(&[pt("2026-06-15", 0)]), 0);
        // 今日有调用：连续 3 天
        assert_eq!(
            compute_usage_streak(&[
                pt("2026-06-12", 2),
                pt("2026-06-13", 0),
                pt("2026-06-14", 1),
                pt("2026-06-15", 4),
            ]),
            2
        );
        // 今日尚未调用，但昨日和前日连续活跃 -> 仍计为 2 天
        assert_eq!(
            compute_usage_streak(&[
                pt("2026-06-12", 0),
                pt("2026-06-13", 3),
                pt("2026-06-14", 1),
                pt("2026-06-15", 0),
            ]),
            2
        );
        // 今日与昨日都为 0 -> 连续中断
        assert_eq!(
            compute_usage_streak(&[
                pt("2026-06-13", 3),
                pt("2026-06-14", 0),
                pt("2026-06-15", 0),
            ]),
            0
        );
    }
}
