//! 轻量声明式语义数据分析引擎（替代旧版 Cube Core 容器）。
//!
//! - 模型仅传递结构化 JSON（dataset / measures / dimensions / filters / time_range / order / limit），绝不拼接自由 SQL；
//! - 所有表名、列与度量表达式均由 Rust 编译期白名单注册，值全部经 `$N` 参数化绑定；
//! - PostgreSQL 下在 `SET TRANSACTION READ ONLY` + `SET LOCAL statement_timeout = '15000'` 只读事务中执行；
//! - 无 PostgreSQL（内存仓储）时自动降级为内存聚合求值，保障本地开发与自动化测试行为一致。

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::{Column, Row};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use utoipa::ToSchema;

use crate::service::{ServiceError, ServiceResult};
use crate::store::Store;

const MAX_MEASURES: usize = 10;
const MAX_DIMENSIONS: usize = 5;
const MAX_FILTERS: usize = 10;
const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;
const DEFAULT_LARGE_DAYS: i64 = 30;
const MAX_RANGE_DAYS: i64 = 366;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SemanticMemberMeta {
    pub name: String,
    pub label: String,
    pub description: String,
    pub value_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SemanticDatasetMeta {
    pub name: String,
    pub label: String,
    pub description: String,
    pub default_time_dimension: Option<String>,
    pub large: bool,
    pub measures: Vec<SemanticMemberMeta>,
    pub dimensions: Vec<SemanticMemberMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SemanticMetaResponse {
    pub datasets: Vec<SemanticDatasetMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SemanticFilter {
    pub member: String,
    /// `equals` | `not_equals` | `in` | `contains` | `gt` | `gte` | `lt` | `lte`
    pub operator: String,
    #[serde(default)]
    pub values: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SemanticTimeRange {
    #[serde(default)]
    pub dimension: Option<String>,
    /// `YYYY-MM-DD` 或 RFC3339
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    /// 快捷近 N 天（1..=366）
    #[serde(default)]
    pub last_days: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SemanticOrder {
    pub member: String,
    /// `asc` | `desc`
    #[serde(default = "default_desc")]
    pub direction: String,
}

fn default_desc() -> String {
    "desc".to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SemanticQueryRequest {
    pub dataset: String,
    #[serde(default)]
    pub measures: Vec<String>,
    #[serde(default)]
    pub dimensions: Vec<String>,
    #[serde(default)]
    pub filters: Vec<SemanticFilter>,
    #[serde(default)]
    pub time_range: Option<SemanticTimeRange>,
    #[serde(default)]
    pub order: Vec<SemanticOrder>,
    #[serde(default)]
    pub limit: Option<usize>,
    /// 由调用方注入的项目范围白名单（空表示不过滤；后续扩展行级隔离直接透传）
    #[serde(skip)]
    pub allowed_project_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SemanticColumn {
    pub key: String,
    pub label: String,
    pub kind: String,
    pub value_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SemanticQueryResponse {
    pub dataset: String,
    pub columns: Vec<SemanticColumn>,
    #[schema(value_type = Vec<Object>)]
    pub rows: Vec<Map<String, Value>>,
    pub truncated: bool,
    /// `line` | `bar` | `table`
    pub chart_hint: String,
    pub query: SemanticQueryRequest,
}

struct MeasureDef {
    name: &'static str,
    label: &'static str,
    description: &'static str,
    sql_expr: &'static str,
    value_type: &'static str,
}

struct DimensionDef {
    name: &'static str,
    label: &'static str,
    description: &'static str,
    sql_expr: &'static str,
    value_type: &'static str,
    is_time: bool,
}

struct DatasetDef {
    name: &'static str,
    label: &'static str,
    description: &'static str,
    from_sql: &'static str,
    project_col: Option<&'static str>,
    default_time_col: Option<&'static str>,
    large: bool,
    measures: &'static [MeasureDef],
    dimensions: &'static [DimensionDef],
}

const DATASETS: &[DatasetDef] = &[
    DatasetDef {
        name: "tasks",
        label: "测试执行任务",
        description: "统计各项目、框架与分支的测试任务数、通过率、失败数及执行耗时",
        from_sql: "tasks t",
        project_col: Some("t.project_id"),
        default_time_col: Some("t.created_at"),
        large: true,
        measures: &[
            MeasureDef {
                name: "count",
                label: "任务数",
                description: "执行任务总数",
                sql_expr: "COUNT(*)::bigint",
                value_type: "integer",
            },
            MeasureDef {
                name: "passed_tasks",
                label: "正常完结任务数",
                description: "正常执行完成（status='completed' 且非执行异常）的任务数",
                sql_expr: "COUNT(*) FILTER (WHERE t.status = 'completed' AND NOT (t.total_cases <= 0 AND t.result IN ('failed','error')))::bigint",
                value_type: "integer",
            },
            MeasureDef {
                name: "failed_tasks",
                label: "执行异常任务数",
                description: "执行异常/超时的任务数（status IN ('failed','error','timeout')）",
                sql_expr: "COUNT(*) FILTER (WHERE t.status IN ('failed','error','timeout') OR (t.total_cases <= 0 AND t.result IN ('failed','error')))::bigint",
                value_type: "integer",
            },
            MeasureDef {
                name: "pass_rate",
                label: "用例通过率(%)",
                description: "终态非取消任务的纯用例通过率（passed_cases / (total_cases - skipped_cases)，0~100）",
                sql_expr: "CASE WHEN COALESCE(SUM(GREATEST(t.total_cases - t.skipped_cases, 0)) FILTER (WHERE t.status IN ('completed','failed','error','timeout')), 0) > 0 THEN LEAST(CASE WHEN COALESCE(SUM(t.passed_cases) FILTER (WHERE t.status IN ('completed','failed','error','timeout')), 0) < COALESCE(SUM(GREATEST(t.total_cases - t.skipped_cases, 0)) FILTER (WHERE t.status IN ('completed','failed','error','timeout')), 0) THEN 99.9::numeric ELSE 100.0::numeric END, ROUND((100.0 * COALESCE(SUM(t.passed_cases) FILTER (WHERE t.status IN ('completed','failed','error','timeout')), 0) / NULLIF(SUM(GREATEST(t.total_cases - t.skipped_cases, 0)) FILTER (WHERE t.status IN ('completed','failed','error','timeout')), 0))::numeric, 1))::double precision ELSE 0.0::double precision END",
                value_type: "number",
            },
            MeasureDef {
                name: "total_cases_sum",
                label: "总用例数",
                description: "任务累计用例总数",
                sql_expr: "COALESCE(SUM(t.total_cases), 0)::bigint",
                value_type: "integer",
            },
            MeasureDef {
                name: "passed_cases_sum",
                label: "通过用例数",
                description: "任务累计通过用例总数",
                sql_expr: "COALESCE(SUM(t.passed_cases), 0)::bigint",
                value_type: "integer",
            },
            MeasureDef {
                name: "failed_cases_sum",
                label: "失败用例数",
                description: "任务累计失败+报错用例总数",
                sql_expr: "COALESCE(SUM(t.failed_cases + t.error_cases), 0)::bigint",
                value_type: "integer",
            },
            MeasureDef {
                name: "skipped_cases_sum",
                label: "跳过用例数",
                description: "任务累计跳过用例总数",
                sql_expr: "COALESCE(SUM(t.skipped_cases), 0)::bigint",
                value_type: "integer",
            },
            MeasureDef {
                name: "avg_duration_secs",
                label: "平均耗时(秒)",
                description: "已完成任务的平均运行时长（秒）",
                sql_expr: "ROUND(COALESCE(AVG(EXTRACT(EPOCH FROM (t.completed_at - t.started_at))) FILTER (WHERE t.started_at IS NOT NULL AND t.completed_at IS NOT NULL), 0)::numeric, 1)::double precision",
                value_type: "number",
            },
        ],
        dimensions: &[
            DimensionDef {
                name: "project_id",
                label: "项目 ID",
                description: "所属测试项目 ID",
                sql_expr: "t.project_id",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "framework_name",
                label: "测试框架",
                description: "绑定的测试框架名称（如 pytest、markrunner）",
                sql_expr: "t.framework_name",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "status",
                label: "任务状态",
                description: "pending / running / aggregating / completed / failed / cancelled",
                sql_expr: "t.status",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "result",
                label: "任务结果",
                description: "passed / failed / error / cancelled / unknown",
                sql_expr: "t.result",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "branch",
                label: "Git 分支",
                description: "执行所使用的代码分支",
                sql_expr: "t.branch",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "git_commit",
                label: "Git Commit",
                description: "执行任务时锁定的 Git Commit SHA",
                sql_expr: "t.git_commit",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "priority",
                label: "优先级",
                description: "数字优先级（1=普通，越高越优先）",
                sql_expr: "t.priority::text",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "created_day",
                label: "创建日期(天)",
                description: "按天聚合任务创建时间（YYYY-MM-DD）",
                sql_expr: "TO_CHAR(t.created_at AT TIME ZONE 'Asia/Shanghai', 'YYYY-MM-DD')",
                value_type: "string",
                is_time: true,
            },
            DimensionDef {
                name: "created_week",
                label: "创建周",
                description: "按 ISO 周聚合任务创建时间（IYYY-\"W\"IW）",
                sql_expr: "TO_CHAR(t.created_at AT TIME ZONE 'Asia/Shanghai', 'IYYY-\"W\"IW')",
                value_type: "string",
                is_time: true,
            },
        ],
    },
    DatasetDef {
        name: "task_cases",
        label: "用例执行结果",
        description: "统计单条用例的失败率、报错类型、机器分布及平均耗时（不含堆栈/日志敏感列）",
        from_sql: "task_cases tc JOIN tasks t ON t.id = tc.task_id",
        project_col: Some("t.project_id"),
        default_time_col: Some("tc.updated_at"),
        large: true,
        measures: &[
            MeasureDef {
                name: "count",
                label: "执行次数",
                description: "用例执行记录总数",
                sql_expr: "COUNT(*)::bigint",
                value_type: "integer",
            },
            MeasureDef {
                name: "passed_count",
                label: "通过数",
                description: "status='passed' 次数",
                sql_expr: "COUNT(*) FILTER (WHERE tc.status = 'passed')::bigint",
                value_type: "integer",
            },
            MeasureDef {
                name: "failed_count",
                label: "失败数",
                description: "status IN ('failed','error') 次数",
                sql_expr: "COUNT(*) FILTER (WHERE tc.status IN ('failed','error'))::bigint",
                value_type: "integer",
            },
            MeasureDef {
                name: "fail_rate",
                label: "失败率(%)",
                description: "失败/报错占比（0~100）",
                sql_expr: "ROUND(COALESCE(100.0 * COUNT(*) FILTER (WHERE tc.status IN ('failed','error')) / NULLIF(COUNT(*), 0), 0)::numeric, 2)::double precision",
                value_type: "number",
            },
            MeasureDef {
                name: "avg_duration_ms",
                label: "平均耗时(ms)",
                description: "用例平均执行耗时（毫秒）",
                sql_expr: "ROUND(COALESCE(AVG(CASE WHEN tc.started_at IS NOT NULL AND tc.completed_at IS NOT NULL AND tc.completed_at >= tc.started_at THEN EXTRACT(EPOCH FROM (tc.completed_at - tc.started_at)) ELSE tc.execution_time END) * 1000.0, 0)::numeric, 1)::double precision",
                value_type: "number",
            },
        ],
        dimensions: &[
            DimensionDef {
                name: "case_key",
                label: "用例标识",
                description: "用例唯一标识路径",
                sql_expr: "tc.case_key",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "task_id",
                label: "任务 ID",
                description: "所属任务 ID",
                sql_expr: "tc.task_id",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "project_id",
                label: "项目 ID",
                description: "所属项目 ID",
                sql_expr: "t.project_id",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "status",
                label: "用例状态",
                description: "pending / running / passed / failed / error / skipped",
                sql_expr: "tc.status",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "error_type",
                label: "错误类型",
                description: "失败/报错异常类别",
                sql_expr: "COALESCE(tc.error_type, '')",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "machine_code",
                label: "执行机器",
                description: "实际执行该用例的测试机器码",
                sql_expr: "COALESCE(tc.machine_code, '')",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "updated_day",
                label: "日期(天)",
                description: "按天聚合执行日期",
                sql_expr: "TO_CHAR(tc.updated_at AT TIME ZONE 'Asia/Shanghai', 'YYYY-MM-DD')",
                value_type: "string",
                is_time: true,
            },
        ],
    },
    DatasetDef {
        name: "projects",
        label: "测试项目",
        description: "统计项目数量、绑定框架及自动化覆盖率分布",
        from_sql: "projects p",
        project_col: Some("p.id"),
        default_time_col: Some("p.created_at"),
        large: false,
        measures: &[
            MeasureDef {
                name: "count",
                label: "项目数",
                description: "测试项目总数",
                sql_expr: "COUNT(*)::bigint",
                value_type: "integer",
            },
            MeasureDef {
                name: "avg_automation_coverage",
                label: "平均自动化覆盖率(%)",
                description: "项目登记的自动化覆盖率均值",
                sql_expr: "ROUND(COALESCE(AVG(p.automation_coverage), 0)::numeric, 2)::double precision",
                value_type: "number",
            },
        ],
        dimensions: &[
            DimensionDef {
                name: "id",
                label: "项目 ID",
                description: "项目 ID",
                sql_expr: "p.id",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "name",
                label: "项目名称",
                description: "测试项目名称",
                sql_expr: "p.name",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "framework_name",
                label: "绑定框架",
                description: "项目绑定的测试框架",
                sql_expr: "p.framework_name",
                value_type: "string",
                is_time: false,
            },
        ],
    },
    DatasetDef {
        name: "machines",
        label: "测试机器池",
        description: "统计在线率、操作系统分布、空闲/忙碌状态与超融合电源状态",
        from_sql: "machines m",
        project_col: None,
        default_time_col: None,
        large: false,
        measures: &[
            MeasureDef {
                name: "count",
                label: "机器总数",
                description: "已注册测试机总数",
                sql_expr: "COUNT(*)::bigint",
                value_type: "integer",
            },
            MeasureDef {
                name: "online_count",
                label: "在线数",
                description: "agent_status='online' 机器数",
                sql_expr: "COUNT(*) FILTER (WHERE m.agent_status = 'online')::bigint",
                value_type: "integer",
            },
            MeasureDef {
                name: "busy_count",
                label: "忙碌数",
                description: "正在执行任务的机器数",
                sql_expr: "COUNT(*) FILTER (WHERE m.execution_status = 'busy')::bigint",
                value_type: "integer",
            },
            MeasureDef {
                name: "idle_count",
                label: "空闲在线数",
                description: "在线且空闲的机器数",
                sql_expr: "COUNT(*) FILTER (WHERE m.agent_status = 'online' AND m.execution_status = 'idle')::bigint",
                value_type: "integer",
            },
        ],
        dimensions: &[
            DimensionDef {
                name: "machine_code",
                label: "机器码",
                description: "测试机器唯一编码",
                sql_expr: "m.machine_code",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "name",
                label: "机器名称",
                description: "测试机展示名称",
                sql_expr: "COALESCE(NULLIF(m.name, ''), m.hostname, m.machine_code)",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "os_type",
                label: "操作系统",
                description: "Win7 / Win10 / Win11 / Linux / 麒麟 / 统信等",
                sql_expr: "m.os_type",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "agent_status",
                label: "在线状态",
                description: "online / offline",
                sql_expr: "m.agent_status",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "execution_status",
                label: "执行状态",
                description: "idle / busy / maintenance",
                sql_expr: "m.execution_status",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "hci_power_state",
                label: "超融合电源状态",
                description: "running / stopped / unknown",
                sql_expr: "COALESCE(m.hci_power_state, '')",
                value_type: "string",
                is_time: false,
            },
        ],
    },
    DatasetDef {
        name: "failure_analyses",
        label: "失败归因记录",
        description: "统计失败任务的归因状态、根因分类及责任人分布",
        from_sql: "task_failure_analyses fa JOIN tasks t ON t.id = fa.task_id",
        project_col: Some("t.project_id"),
        default_time_col: Some("fa.updated_at"),
        large: false,
        measures: &[
            MeasureDef {
                name: "count",
                label: "归因记录数",
                description: "失败归因记录总数",
                sql_expr: "COUNT(*)::bigint",
                value_type: "integer",
            },
        ],
        dimensions: &[
            DimensionDef {
                name: "status",
                label: "处理状态",
                description: "pending / in_progress / resolved / ignored",
                sql_expr: "fa.status",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "category",
                label: "归因分类",
                description: "product_bug / test_script / environment / flaky / infra / other",
                sql_expr: "fa.category",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "owner",
                label: "责任人",
                description: "归因处理责任人",
                sql_expr: "COALESCE(fa.owner, '')",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "project_id",
                label: "项目 ID",
                description: "所属项目 ID",
                sql_expr: "t.project_id",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "updated_day",
                label: "更新日期(天)",
                description: "按天聚合归因更新时间",
                sql_expr: "TO_CHAR(fa.updated_at AT TIME ZONE 'Asia/Shanghai', 'YYYY-MM-DD')",
                value_type: "string",
                is_time: true,
            },
        ],
    },
    DatasetDef {
        name: "templates",
        label: "任务执行模板",
        description: "统计各项目的定时与手动执行模板配置",
        from_sql: "task_templates tpl",
        project_col: Some("tpl.project_id"),
        default_time_col: Some("tpl.created_at"),
        large: false,
        measures: &[MeasureDef {
            name: "count",
            label: "模板数",
            description: "执行模板总数",
            sql_expr: "COUNT(*)::bigint",
            value_type: "integer",
        }],
        dimensions: &[
            DimensionDef {
                name: "project_id",
                label: "项目 ID",
                description: "所属项目 ID",
                sql_expr: "tpl.project_id",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "schedule_type",
                label: "调度类型",
                description: "none / interval / cron",
                sql_expr: "tpl.schedule_type",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "cron_enabled",
                label: "是否启用定时",
                description: "true / false",
                sql_expr: "CASE WHEN tpl.cron_enabled THEN 'true' ELSE 'false' END",
                value_type: "string",
                is_time: false,
            },
        ],
    },
    DatasetDef {
        name: "alerts",
        label: "系统告警",
        description: "统计平台与超融合告警级别、分类与处理状态",
        from_sql: "system_alerts sa",
        project_col: None,
        default_time_col: Some("sa.created_at"),
        large: true,
        measures: &[MeasureDef {
            name: "count",
            label: "告警数",
            description: "告警记录数",
            sql_expr: "COUNT(*)::bigint",
            value_type: "integer",
        }],
        dimensions: &[
            DimensionDef {
                name: "level",
                label: "告警级别",
                description: "info / warning / error / critical",
                sql_expr: "sa.level",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "source",
                label: "告警来源",
                description: "hci / machine / task / system 等来源",
                sql_expr: "sa.source",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "status",
                label: "处理状态",
                description: "open / resolved",
                sql_expr: "sa.status",
                value_type: "string",
                is_time: false,
            },
            DimensionDef {
                name: "created_day",
                label: "触发日期(天)",
                description: "按天聚合告警触发时间",
                sql_expr: "TO_CHAR(sa.created_at AT TIME ZONE 'Asia/Shanghai', 'YYYY-MM-DD')",
                value_type: "string",
                is_time: true,
            },
        ],
    },
];

pub struct SemanticAnalyticsService {
    repo: Arc<dyn Store>,
}

impl SemanticAnalyticsService {
    pub fn new(repo: Arc<dyn Store>) -> Self {
        Self { repo }
    }

    pub fn meta(&self, dataset_filter: Option<&str>) -> SemanticMetaResponse {
        let filter = dataset_filter.unwrap_or("").trim().to_ascii_lowercase();
        let datasets = DATASETS
            .iter()
            .filter(|d| filter.is_empty() || d.name == filter)
            .map(|d| SemanticDatasetMeta {
                name: d.name.to_string(),
                label: d.label.to_string(),
                description: d.description.to_string(),
                default_time_dimension: d.default_time_col.map(|_| {
                    d.dimensions
                        .iter()
                        .find(|dim| dim.is_time)
                        .map(|dim| dim.name.to_string())
                        .unwrap_or_else(|| "created_day".to_string())
                }),
                large: d.large,
                measures: d
                    .measures
                    .iter()
                    .map(|m| SemanticMemberMeta {
                        name: m.name.to_string(),
                        label: m.label.to_string(),
                        description: m.description.to_string(),
                        value_type: m.value_type.to_string(),
                    })
                    .collect(),
                dimensions: d
                    .dimensions
                    .iter()
                    .map(|dim| SemanticMemberMeta {
                        name: dim.name.to_string(),
                        label: dim.label.to_string(),
                        description: dim.description.to_string(),
                        value_type: dim.value_type.to_string(),
                    })
                    .collect(),
            })
            .collect();
        SemanticMetaResponse { datasets }
    }

    pub async fn query(
        &self,
        mut req: SemanticQueryRequest,
    ) -> ServiceResult<SemanticQueryResponse> {
        let ds_name = req.dataset.trim().to_ascii_lowercase();
        let ds = DATASETS.iter().find(|d| d.name == ds_name).ok_or_else(|| {
            ServiceError::InvalidInput(format!(
                "不支持的数据集 `{}`，可选: {}",
                req.dataset,
                DATASETS
                    .iter()
                    .map(|d| d.name)
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })?;
        req.dataset = ds.name.to_string();

        if req.measures.is_empty() && req.dimensions.is_empty() {
            req.measures.push(ds.measures[0].name.to_string());
        }
        if req.measures.len() > MAX_MEASURES {
            return Err(ServiceError::InvalidInput(format!(
                "单次查询最多指定 {MAX_MEASURES} 个度量"
            )));
        }
        if req.dimensions.len() > MAX_DIMENSIONS {
            return Err(ServiceError::InvalidInput(format!(
                "单次查询最多指定 {MAX_DIMENSIONS} 个维度"
            )));
        }
        if req.filters.len() > MAX_FILTERS {
            return Err(ServiceError::InvalidInput(format!(
                "单次查询最多指定 {MAX_FILTERS} 个过滤条件"
            )));
        }

        let mut selected_dims: Vec<&DimensionDef> = Vec::new();
        for name in &req.dimensions {
            let dim = ds
                .dimensions
                .iter()
                .find(|d| d.name == name.trim())
                .ok_or_else(|| {
                    ServiceError::InvalidInput(format!(
                        "数据集 `{}` 不存在维度 `{}`",
                        ds.name, name
                    ))
                })?;
            if !selected_dims.iter().any(|x| x.name == dim.name) {
                selected_dims.push(dim);
            }
        }

        let mut selected_measures: Vec<&MeasureDef> = Vec::new();
        for name in &req.measures {
            let m = ds
                .measures
                .iter()
                .find(|m| m.name == name.trim())
                .ok_or_else(|| {
                    ServiceError::InvalidInput(format!(
                        "数据集 `{}` 不存在度量 `{}`",
                        ds.name, name
                    ))
                })?;
            if !selected_measures.iter().any(|x| x.name == m.name) {
                selected_measures.push(m);
            }
        }

        let limit = req.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
        req.limit = Some(limit);

        let (time_from, time_to) = resolve_time_bounds(ds, req.time_range.as_ref())?;
        let chart_hint = pick_chart_hint(&selected_dims, &selected_measures);

        let mut columns = Vec::new();
        for d in &selected_dims {
            columns.push(SemanticColumn {
                key: d.name.to_string(),
                label: d.label.to_string(),
                kind: "dimension".to_string(),
                value_type: d.value_type.to_string(),
            });
        }
        for m in &selected_measures {
            columns.push(SemanticColumn {
                key: m.name.to_string(),
                label: m.label.to_string(),
                kind: "measure".to_string(),
                value_type: m.value_type.to_string(),
            });
        }

        let (rows, truncated) = if let Some(pool) = self.repo.pg_pool() {
            self.execute_pg(
                pool,
                ds,
                &selected_dims,
                &selected_measures,
                &req,
                time_from,
                time_to,
                limit,
            )
            .await?
        } else {
            self.execute_memory(
                ds,
                &selected_dims,
                &selected_measures,
                &req,
                time_from,
                time_to,
                limit,
            )
            .await?
        };

        Ok(SemanticQueryResponse {
            dataset: ds.name.to_string(),
            columns,
            rows,
            truncated,
            chart_hint,
            query: req,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_pg(
        &self,
        pool: &sqlx::PgPool,
        ds: &DatasetDef,
        dims: &[&DimensionDef],
        measures: &[&MeasureDef],
        req: &SemanticQueryRequest,
        time_from: Option<DateTime<Utc>>,
        time_to: Option<DateTime<Utc>>,
        limit: usize,
    ) -> ServiceResult<(Vec<Map<String, Value>>, bool)> {
        let mut select_parts: Vec<String> = Vec::new();
        for d in dims {
            select_parts.push(format!("{} AS \"{}\"", d.sql_expr, d.name));
        }
        for m in measures {
            select_parts.push(format!("{} AS \"{}\"", m.sql_expr, m.name));
        }

        let mut where_parts: Vec<String> = Vec::new();
        enum BindVal {
            Text(String),
            TextList(Vec<String>),
            Time(DateTime<Utc>),
        }
        let mut binds: Vec<BindVal> = Vec::new();

        if let (Some(proj_col), Some(allowed)) = (ds.project_col, req.allowed_project_ids.as_ref())
        {
            binds.push(BindVal::TextList(allowed.clone()));
            where_parts.push(format!("{proj_col} = ANY(${})", binds.len()));
        }

        if let Some(time_col) = ds.default_time_col {
            if let Some(from) = time_from {
                binds.push(BindVal::Time(from));
                where_parts.push(format!("{time_col} >= ${}", binds.len()));
            }
            if let Some(to) = time_to {
                binds.push(BindVal::Time(to));
                where_parts.push(format!("{time_col} <= ${}", binds.len()));
            }
        }

        for f in &req.filters {
            let dim = ds
                .dimensions
                .iter()
                .find(|d| d.name == f.member.trim())
                .ok_or_else(|| {
                    ServiceError::InvalidInput(format!(
                        "过滤字段 `{}` 不在数据集 `{}` 合法维度中",
                        f.member, ds.name
                    ))
                })?;
            let op = f.operator.trim().to_ascii_lowercase();
            match op.as_str() {
                "equals" | "eq" => {
                    let v = f.values.first().cloned().unwrap_or_default();
                    binds.push(BindVal::Text(v));
                    where_parts.push(format!("({}) = ${}", dim.sql_expr, binds.len()));
                }
                "not_equals" | "ne" => {
                    let v = f.values.first().cloned().unwrap_or_default();
                    binds.push(BindVal::Text(v));
                    where_parts.push(format!("({}) <> ${}", dim.sql_expr, binds.len()));
                }
                "in" => {
                    binds.push(BindVal::TextList(f.values.clone()));
                    where_parts.push(format!("({}) = ANY(${})", dim.sql_expr, binds.len()));
                }
                "contains" => {
                    let v = format!("%{}%", f.values.first().cloned().unwrap_or_default());
                    binds.push(BindVal::Text(v));
                    where_parts.push(format!("({}) ILIKE ${}", dim.sql_expr, binds.len()));
                }
                "gt" | "gte" | "lt" | "lte" => {
                    let sym = match op.as_str() {
                        "gt" => ">",
                        "gte" => ">=",
                        "lt" => "<",
                        _ => "<=",
                    };
                    let v = f.values.first().cloned().unwrap_or_default();
                    binds.push(BindVal::Text(v));
                    where_parts.push(format!("({}) {} ${}", dim.sql_expr, sym, binds.len()));
                }
                _ => {
                    return Err(ServiceError::InvalidInput(format!(
                        "不支持的过滤操作符 `{}`",
                        f.operator
                    )));
                }
            }
        }

        let mut sql = format!("SELECT {} FROM {}", select_parts.join(", "), ds.from_sql);
        if !where_parts.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&where_parts.join(" AND "));
        }
        if !dims.is_empty() {
            let group_cols: Vec<String> = (1..=dims.len()).map(|i| i.to_string()).collect();
            sql.push_str(" GROUP BY ");
            sql.push_str(&group_cols.join(", "));
        }

        // ORDER BY 严格校验必须在已选字段内
        let mut order_parts: Vec<String> = Vec::new();
        for o in &req.order {
            let member = o.member.trim();
            let valid =
                dims.iter().any(|d| d.name == member) || measures.iter().any(|m| m.name == member);
            if !valid {
                return Err(ServiceError::InvalidInput(format!(
                    "排序字段 `{member}` 必须在本次查询的维度或度量内"
                )));
            }
            let dir = if o.direction.eq_ignore_ascii_case("asc") {
                "ASC"
            } else {
                "DESC"
            };
            order_parts.push(format!("\"{member}\" {dir}"));
        }
        if order_parts.is_empty() {
            if let Some(time_dim) = dims.iter().find(|d| d.is_time) {
                order_parts.push(format!("\"{}\" ASC", time_dim.name));
            } else if let Some(first_m) = measures.first() {
                order_parts.push(format!("\"{}\" DESC", first_m.name));
            }
        }
        if !order_parts.is_empty() {
            sql.push_str(" ORDER BY ");
            sql.push_str(&order_parts.join(", "));
        }
        sql.push_str(&format!(" LIMIT {}", limit + 1));

        let mut tx = pool
            .begin()
            .await
            .map_err(|e| ServiceError::Internal(format!("开启只读语义分析事务失败: {e}")))?;
        sqlx::query("SET TRANSACTION READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(|e| ServiceError::Internal(format!("设置只读事务失败: {e}")))?;
        sqlx::query("SET LOCAL statement_timeout = '15000'")
            .execute(&mut *tx)
            .await
            .map_err(|e| ServiceError::Internal(format!("设置查询超时失败: {e}")))?;

        let mut q = sqlx::query(&sql);
        for b in binds {
            q = match b {
                BindVal::Text(s) => q.bind(s),
                BindVal::TextList(list) => q.bind(list),
                BindVal::Time(ts) => q.bind(ts),
            };
        }

        let pg_rows = q
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| ServiceError::Internal(format!("执行语义分析查询失败: {e}")))?;
        let _ = tx.rollback().await;

        let truncated = pg_rows.len() > limit;
        let mut out_rows = Vec::with_capacity(pg_rows.len().min(limit));
        for row in pg_rows.into_iter().take(limit) {
            let mut obj = Map::new();
            for col in row.columns() {
                let name = col.name();
                let val = if let Ok(v) = row.try_get::<Option<i64>, _>(name) {
                    v.map(Value::from).unwrap_or(Value::Null)
                } else if let Ok(v) = row.try_get::<Option<f64>, _>(name) {
                    v.and_then(|f| serde_json::Number::from_f64(f).map(Value::Number))
                        .unwrap_or(Value::Null)
                } else if let Ok(v) = row.try_get::<Option<String>, _>(name) {
                    v.map(Value::String).unwrap_or(Value::Null)
                } else if let Ok(v) = row.try_get::<Option<bool>, _>(name) {
                    v.map(Value::Bool).unwrap_or(Value::Null)
                } else {
                    Value::Null
                };
                obj.insert(name.to_string(), val);
            }
            out_rows.push(obj);
        }
        Ok((out_rows, truncated))
    }

    /// 内存仓储模式下的语义查询求值器（保证无 PG 本地测试与单测 100% 可用）。
    #[allow(clippy::too_many_arguments)]
    async fn execute_memory(
        &self,
        ds: &DatasetDef,
        dims: &[&DimensionDef],
        measures: &[&MeasureDef],
        req: &SemanticQueryRequest,
        time_from: Option<DateTime<Utc>>,
        time_to: Option<DateTime<Utc>>,
        limit: usize,
    ) -> ServiceResult<(Vec<Map<String, Value>>, bool)> {
        // 统一将记录投影为行 Map（字段值 + 内部度量辅助键）
        let raw_rows: Vec<HashMap<String, Value>> = match ds.name {
            "tasks" => {
                let tasks = self
                    .repo
                    .list_tasks()
                    .await
                    .map_err(|e| ServiceError::Internal(e.to_string()))?;
                tasks
                    .into_iter()
                    .filter(|t| in_time_window(t.created_at, time_from, time_to))
                    .filter(|t| allow_project(&t.project_id, req.allowed_project_ids.as_deref()))
                    .map(|t| {
                        let dur = match (t.started_at, t.completed_at) {
                            (Some(s), Some(e)) => Some((e - s).num_milliseconds() as f64 / 1000.0),
                            _ => None,
                        };
                        let mut m = HashMap::new();
                        m.insert("project_id".into(), json!(t.project_id));
                        m.insert("framework_name".into(), json!(t.framework_name));
                        m.insert("status".into(), json!(t.status));
                        m.insert("result".into(), json!(t.result));
                        m.insert("branch".into(), json!(t.branch));
                        m.insert("git_commit".into(), json!(t.git_commit));
                        m.insert("priority".into(), json!(t.priority));
                        m.insert(
                            "created_day".into(),
                            json!(t.created_at.format("%Y-%m-%d").to_string()),
                        );
                        m.insert(
                            "created_week".into(),
                            json!(t.created_at.format("%G-W%V").to_string()),
                        );
                        m.insert("_total_cases".into(), json!(t.total_cases));
                        m.insert("_passed_cases".into(), json!(t.passed_cases));
                        m.insert("_skipped_cases".into(), json!(t.skipped_cases));
                        m.insert(
                            "_failed_cases".into(),
                            json!(t.failed_cases + t.error_cases),
                        );
                        if let Some(d) = dur {
                            m.insert("_duration_secs".into(), json!(d));
                        }
                        m
                    })
                    .collect()
            }
            "projects" => {
                let projects = self
                    .repo
                    .list_projects()
                    .await
                    .map_err(|e| ServiceError::Internal(e.to_string()))?;
                projects
                    .into_iter()
                    .filter(|p| allow_project(&p.id, req.allowed_project_ids.as_deref()))
                    .map(|p| {
                        let mut m = HashMap::new();
                        m.insert("id".into(), json!(p.id));
                        m.insert("name".into(), json!(p.name));
                        m.insert("framework_name".into(), json!(p.framework_name));
                        m.insert("_automation_coverage".into(), json!(p.automation_coverage));
                        m
                    })
                    .collect()
            }
            "machines" => {
                let machines = self
                    .repo
                    .list_machines()
                    .await
                    .map_err(|e| ServiceError::Internal(e.to_string()))?;
                machines
                    .into_iter()
                    .map(|mc| {
                        let display = if !mc.name.is_empty() {
                            mc.name.clone()
                        } else if !mc.hostname.is_empty() {
                            mc.hostname.clone()
                        } else {
                            mc.machine_code.clone()
                        };
                        let mut m = HashMap::new();
                        m.insert("machine_code".into(), json!(mc.machine_code));
                        m.insert("name".into(), json!(display));
                        m.insert("os_type".into(), json!(mc.os_type));
                        m.insert("agent_status".into(), json!(mc.agent_status));
                        m.insert("execution_status".into(), json!(mc.execution_status));
                        m.insert("hci_power_state".into(), json!(mc.hci_power_state));
                        m
                    })
                    .collect()
            }
            "failure_analyses" => {
                let items = self
                    .repo
                    .list_failure_analyses()
                    .await
                    .map_err(|e| ServiceError::Internal(e.to_string()))?;
                let tasks = self.repo.list_tasks().await.unwrap_or_default();
                let proj_by_task: HashMap<String, String> =
                    tasks.into_iter().map(|t| (t.id, t.project_id)).collect();
                items
                    .into_iter()
                    .filter(|fa| in_time_window(fa.updated_at, time_from, time_to))
                    .map(|fa| {
                        let pid = proj_by_task.get(&fa.task_id).cloned().unwrap_or_default();
                        let mut m = HashMap::new();
                        m.insert("status".into(), json!(fa.status));
                        m.insert("category".into(), json!(fa.category));
                        m.insert("owner".into(), json!(fa.owner));
                        m.insert("project_id".into(), json!(pid));
                        m.insert(
                            "updated_day".into(),
                            json!(fa.updated_at.format("%Y-%m-%d").to_string()),
                        );
                        m
                    })
                    .filter(|m| {
                        allow_project(
                            m.get("project_id").and_then(Value::as_str).unwrap_or(""),
                            req.allowed_project_ids.as_deref(),
                        )
                    })
                    .collect()
            }
            "templates" => {
                let items = self
                    .repo
                    .list_templates()
                    .await
                    .map_err(|e| ServiceError::Internal(e.to_string()))?;
                items
                    .into_iter()
                    .filter(|tpl| {
                        allow_project(&tpl.project_id, req.allowed_project_ids.as_deref())
                    })
                    .map(|tpl| {
                        let mut m = HashMap::new();
                        m.insert("project_id".into(), json!(tpl.project_id));
                        m.insert("schedule_type".into(), json!(tpl.schedule_type));
                        m.insert(
                            "cron_enabled".into(),
                            json!(if tpl.cron_enabled { "true" } else { "false" }),
                        );
                        m
                    })
                    .collect()
            }
            "alerts" => {
                let items = self
                    .repo
                    .list_system_alerts("", "", 500)
                    .await
                    .map_err(|e| ServiceError::Internal(e.to_string()))?;
                items
                    .into_iter()
                    .filter(|a| in_time_window(a.created_at, time_from, time_to))
                    .map(|a| {
                        let mut m = HashMap::new();
                        m.insert("level".into(), json!(a.level));
                        m.insert("source".into(), json!(a.source));
                        m.insert("status".into(), json!(a.status));
                        m.insert(
                            "created_day".into(),
                            json!(a.created_at.format("%Y-%m-%d").to_string()),
                        );
                        m
                    })
                    .collect()
            }
            "task_cases" => {
                let tasks = self
                    .repo
                    .list_tasks()
                    .await
                    .map_err(|e| ServiceError::Internal(e.to_string()))?;
                let mut rows = Vec::new();
                for t in tasks {
                    if !allow_project(&t.project_id, req.allowed_project_ids.as_deref()) {
                        continue;
                    }
                    let cases = self
                        .repo
                        .list_cases_by_task(&t.id)
                        .await
                        .unwrap_or_default();
                    for c in cases {
                        if !in_time_window(c.updated_at, time_from, time_to) {
                            continue;
                        }
                        let mut m = HashMap::new();
                        m.insert("case_key".into(), json!(c.case_key));
                        m.insert("task_id".into(), json!(c.task_id));
                        m.insert("project_id".into(), json!(t.project_id));
                        m.insert("status".into(), json!(c.status));
                        m.insert("error_type".into(), json!(c.error_type));
                        m.insert("machine_code".into(), json!(c.machine_code));
                        m.insert(
                            "updated_day".into(),
                            json!(c.updated_at.format("%Y-%m-%d").to_string()),
                        );
                        m.insert(
                            "_duration_ms".into(),
                            json!(c.effective_execution_time().unwrap_or(0.0) * 1000.0),
                        );
                        rows.push(m);
                    }
                }
                rows
            }
            _ => Vec::new(),
        };

        // 过滤
        let mut filtered: Vec<HashMap<String, Value>> = Vec::new();
        for row in raw_rows {
            let mut ok = true;
            for f in &req.filters {
                if !ds.dimensions.iter().any(|d| d.name == f.member.trim()) {
                    return Err(ServiceError::InvalidInput(format!(
                        "过滤字段 `{}` 不在数据集 `{}` 合法维度中",
                        f.member, ds.name
                    )));
                }
                let actual = row
                    .get(f.member.trim())
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let op = f.operator.trim().to_ascii_lowercase();
                let pass = match op.as_str() {
                    "equals" | "eq" => f.values.first().map(|v| v == actual).unwrap_or(false),
                    "not_equals" | "ne" => f.values.first().map(|v| v != actual).unwrap_or(true),
                    "in" => f.values.iter().any(|v| v == actual),
                    "contains" => f
                        .values
                        .first()
                        .map(|v| {
                            actual
                                .to_ascii_lowercase()
                                .contains(&v.to_ascii_lowercase())
                        })
                        .unwrap_or(false),
                    "gt" => f
                        .values
                        .first()
                        .map(|v| actual > v.as_str())
                        .unwrap_or(false),
                    "gte" => f
                        .values
                        .first()
                        .map(|v| actual >= v.as_str())
                        .unwrap_or(false),
                    "lt" => f
                        .values
                        .first()
                        .map(|v| actual < v.as_str())
                        .unwrap_or(false),
                    "lte" => f
                        .values
                        .first()
                        .map(|v| actual <= v.as_str())
                        .unwrap_or(false),
                    _ => {
                        return Err(ServiceError::InvalidInput(format!(
                            "不支持的过滤操作符 `{}`",
                            f.operator
                        )));
                    }
                };
                if !pass {
                    ok = false;
                    break;
                }
            }
            if ok {
                filtered.push(row);
            }
        }

        // 按维度分组聚合
        let mut groups: BTreeMap<Vec<String>, Vec<&HashMap<String, Value>>> = BTreeMap::new();
        if dims.is_empty() {
            groups.insert(Vec::new(), filtered.iter().collect());
        } else {
            for r in &filtered {
                let key: Vec<String> = dims
                    .iter()
                    .map(|d| {
                        r.get(d.name)
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string()
                    })
                    .collect();
                groups.entry(key).or_default().push(r);
            }
        }

        let mut out_rows: Vec<Map<String, Value>> = Vec::with_capacity(groups.len());
        for (key, bucket) in groups {
            let mut obj = Map::new();
            for (idx, d) in dims.iter().enumerate() {
                obj.insert(d.name.to_string(), json!(key[idx]));
            }
            for m in measures {
                let val = eval_memory_measure(ds.name, m.name, &bucket);
                obj.insert(m.name.to_string(), val);
            }
            out_rows.push(obj);
        }

        // 排序
        let sort_key = req
            .order
            .first()
            .map(|o| {
                (
                    o.member.trim().to_string(),
                    o.direction.eq_ignore_ascii_case("asc"),
                )
            })
            .or_else(|| {
                dims.iter()
                    .find(|d| d.is_time)
                    .map(|d| (d.name.to_string(), true))
            })
            .or_else(|| measures.first().map(|m| (m.name.to_string(), false)));

        if let Some((col, asc)) = sort_key {
            out_rows.sort_by(|a, b| {
                let ord = compare_json_val(a.get(&col), b.get(&col));
                if asc {
                    ord
                } else {
                    ord.reverse()
                }
            });
        }

        let truncated = out_rows.len() > limit;
        out_rows.truncate(limit);
        Ok((out_rows, truncated))
    }
}

fn eval_memory_measure(dataset: &str, measure: &str, rows: &[&HashMap<String, Value>]) -> Value {
    let total = rows.len() as i64;
    match (dataset, measure) {
        (_, "count") => json!(total),
        ("tasks", "passed_tasks") => json!(rows
            .iter()
            .filter(|r| {
                let st = r.get("status").and_then(Value::as_str).unwrap_or("");
                let res = r.get("result").and_then(Value::as_str).unwrap_or("");
                let tc = r.get("_total_cases").and_then(Value::as_i64).unwrap_or(0) as i32;
                st == "completed" && !crate::domain::is_task_execution_failed(st, res, tc)
            })
            .count() as i64),
        ("tasks", "failed_tasks") => json!(rows
            .iter()
            .filter(|r| {
                let st = r.get("status").and_then(Value::as_str).unwrap_or("");
                let res = r.get("result").and_then(Value::as_str).unwrap_or("");
                let tc = r.get("_total_cases").and_then(Value::as_i64).unwrap_or(0) as i32;
                crate::domain::is_task_execution_failed(st, res, tc)
            })
            .count() as i64),
        ("tasks", "pass_rate") => {
            let mut eligible: i64 = 0;
            let mut passed: i64 = 0;
            for r in rows {
                if !matches!(
                    r.get("status").and_then(Value::as_str),
                    Some("completed" | "failed" | "error" | "timeout")
                ) {
                    continue;
                }
                let tc = r.get("_total_cases").and_then(Value::as_i64).unwrap_or(0);
                let sc = r.get("_skipped_cases").and_then(Value::as_i64).unwrap_or(0);
                let pc = r.get("_passed_cases").and_then(Value::as_i64).unwrap_or(0);
                eligible += (tc - sc).max(0);
                passed += pc;
            }
            json!(crate::domain::compute_case_pass_rate(eligible, passed, 0))
        }
        ("tasks", "total_cases_sum") => json!(rows
            .iter()
            .filter_map(|r| r.get("_total_cases").and_then(Value::as_i64))
            .sum::<i64>()),
        ("tasks", "passed_cases_sum") => json!(rows
            .iter()
            .filter_map(|r| r.get("_passed_cases").and_then(Value::as_i64))
            .sum::<i64>()),
        ("tasks", "failed_cases_sum") => json!(rows
            .iter()
            .filter_map(|r| r.get("_failed_cases").and_then(Value::as_i64))
            .sum::<i64>()),
        ("tasks", "skipped_cases_sum") => json!(rows
            .iter()
            .filter_map(|r| r.get("_skipped_cases").and_then(Value::as_i64))
            .sum::<i64>()),
        ("tasks", "avg_duration_secs") => {
            let vals: Vec<f64> = rows
                .iter()
                .filter_map(|r| r.get("_duration_secs").and_then(Value::as_f64))
                .collect();
            let avg = if vals.is_empty() {
                0.0
            } else {
                ((vals.iter().sum::<f64>() / vals.len() as f64) * 10.0).round() / 10.0
            };
            json!(avg)
        }
        ("task_cases", "passed_count") => json!(rows
            .iter()
            .filter(|r| r.get("status").and_then(Value::as_str) == Some("passed"))
            .count() as i64),
        ("task_cases", "failed_count") => json!(rows
            .iter()
            .filter(|r| matches!(
                r.get("status").and_then(Value::as_str),
                Some("failed" | "error")
            ))
            .count() as i64),
        ("task_cases", "fail_rate") => {
            let failed = rows
                .iter()
                .filter(|r| {
                    matches!(
                        r.get("status").and_then(Value::as_str),
                        Some("failed" | "error")
                    )
                })
                .count();
            let pct = if rows.is_empty() {
                0.0
            } else {
                ((failed as f64 * 100.0 / rows.len() as f64) * 100.0).round() / 100.0
            };
            json!(pct)
        }
        ("task_cases", "avg_duration_ms") => {
            let vals: Vec<f64> = rows
                .iter()
                .filter_map(|r| r.get("_duration_ms").and_then(Value::as_f64))
                .collect();
            let avg = if vals.is_empty() {
                0.0
            } else {
                ((vals.iter().sum::<f64>() / vals.len() as f64) * 10.0).round() / 10.0
            };
            json!(avg)
        }
        ("projects", "avg_automation_coverage") => {
            let vals: Vec<f64> = rows
                .iter()
                .filter_map(|r| r.get("_automation_coverage").and_then(Value::as_f64))
                .collect();
            let avg = if vals.is_empty() {
                0.0
            } else {
                ((vals.iter().sum::<f64>() / vals.len() as f64) * 100.0).round() / 100.0
            };
            json!(avg)
        }
        ("machines", "online_count") => json!(rows
            .iter()
            .filter(|r| r.get("agent_status").and_then(Value::as_str) == Some("online"))
            .count() as i64),
        ("machines", "busy_count") => json!(rows
            .iter()
            .filter(|r| r.get("execution_status").and_then(Value::as_str) == Some("busy"))
            .count() as i64),
        ("machines", "idle_count") => json!(rows
            .iter()
            .filter(|r| {
                r.get("agent_status").and_then(Value::as_str) == Some("online")
                    && r.get("execution_status").and_then(Value::as_str) == Some("idle")
            })
            .count() as i64),
        _ => json!(0),
    }
}

fn compare_json_val(a: Option<&Value>, b: Option<&Value>) -> std::cmp::Ordering {
    match (a, b) {
        (Some(Value::Number(x)), Some(Value::Number(y))) => x
            .as_f64()
            .unwrap_or(0.0)
            .partial_cmp(&y.as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal),
        (Some(Value::String(x)), Some(Value::String(y))) => x.cmp(y),
        _ => std::cmp::Ordering::Equal,
    }
}

fn in_time_window(
    ts: DateTime<Utc>,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
) -> bool {
    if let Some(f) = from {
        if ts < f {
            return false;
        }
    }
    if let Some(t) = to {
        if ts > t {
            return false;
        }
    }
    true
}

fn allow_project(pid: &str, allowed: Option<&[String]>) -> bool {
    match allowed {
        None => true,
        Some(list) => list.iter().any(|p| p == pid),
    }
}

type TimeBounds = (Option<DateTime<Utc>>, Option<DateTime<Utc>>);

fn resolve_time_bounds(
    ds: &DatasetDef,
    tr: Option<&SemanticTimeRange>,
) -> ServiceResult<TimeBounds> {
    if ds.default_time_col.is_none() {
        return Ok((None, None));
    }
    let now = Utc::now();
    if let Some(r) = tr {
        if let Some(days) = r.last_days {
            if !(1..=MAX_RANGE_DAYS).contains(&days) {
                return Err(ServiceError::InvalidInput(format!(
                    "last_days 需在 1..={MAX_RANGE_DAYS} 之间"
                )));
            }
            return Ok((Some(now - Duration::days(days)), Some(now)));
        }
        let from = r
            .from
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(parse_date_start)
            .transpose()?;
        let to =
            r.to.as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(parse_date_end)
                .transpose()?;
        if let (Some(f), Some(t)) = (from, to) {
            if f > t {
                return Err(ServiceError::InvalidInput(
                    "时间范围 from 不能晚于 to".into(),
                ));
            }
            if (t - f).num_days() > MAX_RANGE_DAYS {
                return Err(ServiceError::InvalidInput(format!(
                    "单次查询时间跨度不能超过 {MAX_RANGE_DAYS} 天"
                )));
            }
        }
        if from.is_some() || to.is_some() {
            return Ok((from, to));
        }
    }
    if ds.large {
        Ok((Some(now - Duration::days(DEFAULT_LARGE_DAYS)), Some(now)))
    } else {
        Ok((None, None))
    }
}

fn parse_date_start(raw: &str) -> ServiceResult<DateTime<Utc>> {
    let s = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(dt.with_timezone(&Utc));
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let ndt = d.and_hms_opt(0, 0, 0).unwrap();
        return Ok(DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc));
    }
    Err(ServiceError::InvalidInput(format!(
        "无效的时间格式 `{s}`，请使用 YYYY-MM-DD 或 RFC3339"
    )))
}

fn parse_date_end(raw: &str) -> ServiceResult<DateTime<Utc>> {
    let s = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(dt.with_timezone(&Utc));
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let ndt = d.and_hms_opt(23, 59, 59).unwrap();
        return Ok(DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc));
    }
    Err(ServiceError::InvalidInput(format!(
        "无效的时间格式 `{s}`，请使用 YYYY-MM-DD 或 RFC3339"
    )))
}

fn pick_chart_hint(dims: &[&DimensionDef], measures: &[&MeasureDef]) -> String {
    if measures.is_empty() {
        return "table".to_string();
    }
    if dims.len() == 1 && dims[0].is_time {
        return "line".to_string();
    }
    if dims.len() == 1 {
        return "bar".to_string();
    }
    "table".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_eval_memory_tasks_pass_rate_is_case_driven() {
        let mut r1 = HashMap::new();
        r1.insert("status".into(), json!("completed"));
        r1.insert("result".into(), json!("passed"));
        r1.insert("_total_cases".into(), json!(100));
        r1.insert("_passed_cases".into(), json!(100));
        r1.insert("_skipped_cases".into(), json!(0));
        r1.insert("_failed_cases".into(), json!(0));

        let mut r2 = HashMap::new();
        r2.insert("status".into(), json!("completed"));
        r2.insert("result".into(), json!("completed"));
        r2.insert("_total_cases".into(), json!(100));
        r2.insert("_passed_cases".into(), json!(96));
        r2.insert("_skipped_cases".into(), json!(2));
        r2.insert("_failed_cases".into(), json!(2));

        let rows = vec![&r1, &r2];
        // 196 / (200 - 2) = 196 / 198 = 98.9898... -> 99.0%
        assert_eq!(eval_memory_measure("tasks", "pass_rate", &rows), json!(99.0));
        assert_eq!(eval_memory_measure("tasks", "passed_tasks", &rows), json!(2));
        assert_eq!(eval_memory_measure("tasks", "failed_tasks", &rows), json!(0));
        assert_eq!(
            eval_memory_measure("tasks", "passed_cases_sum", &rows),
            json!(196)
        );
        assert_eq!(
            eval_memory_measure("tasks", "skipped_cases_sum", &rows),
            json!(2)
        );
    }
}
