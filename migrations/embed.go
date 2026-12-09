package migrations

import _ "embed"

// InitCoreSQL 嵌入核心建表迁移脚本，供 PostgreSQL 启动时幂等初始化使用。
//
//go:embed 0001_init_core.sql
var InitCoreSQL string

// OpsAndAutomationSQL 嵌入运维与自动化基建（Git 凭据 / Webhook 通知 / 执行模板与定时任务）增量迁移脚本。
//
//go:embed 0002_ops_and_automation.sql
var OpsAndAutomationSQL string

// TriageAndAnalyticsSQL 嵌入失败分析处理闭环与质量统计索引增量迁移脚本。
//
//go:embed 0003_triage_and_analytics.sql
var TriageAndAnalyticsSQL string
