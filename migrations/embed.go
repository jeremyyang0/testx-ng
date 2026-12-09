package migrations

import _ "embed"

// InitCoreSQL 嵌入核心建表迁移脚本，供 PostgreSQL 启动时幂等初始化使用。
//
//go:embed 0001_init_core.sql
var InitCoreSQL string

// M5OpsSQL 嵌入 M5 生产基建（Git 凭据 / Webhook 通知 / 执行模板与定时任务）增量迁移脚本。
//
//go:embed 0002_m5_ops_and_automation.sql
var M5OpsSQL string
