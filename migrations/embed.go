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

// RBACSQL 嵌入 RBAC 用户/角色/API 目录与 Casbin 策略表增量迁移脚本。
//
//go:embed 0004_rbac.sql
var RBACSQL string

// TaskHooksSQL 嵌入任务与执行模板级前置/后置脚本及阶段环境变量增量迁移脚本。
//
//go:embed 0005_task_hooks.sql
var TaskHooksSQL string

// RunnerTemplatesSQL 嵌入任务描述/模板历史关联/指定机器亲和/附加命令行参数及间隔定时增量迁移脚本。
//
//go:embed 0006_runner_templates_and_cli_args.sql
var RunnerTemplatesSQL string

// LegacyUIParitySQL 嵌入项目类型、自动化覆盖率、失败处理必填开关与任务优先级增量迁移脚本。
//
//go:embed 0007_legacy_ui_parity.sql
var LegacyUIParitySQL string

// CommandShellsSQL 嵌入任务与模板级 setup/teardown 命令行模式（cmd/powershell/bash/sh）增量迁移脚本。
//
//go:embed 0008_command_shells.sql
var CommandShellsSQL string

// MachinesHCIAndAlertsSQL 嵌入超融合集群、弹性电源操作、机器管理增强、个人收藏与站内告警中心增量迁移脚本。
//
//go:embed 0009_machines_hci_and_alerts.sql
var MachinesHCIAndAlertsSQL string
