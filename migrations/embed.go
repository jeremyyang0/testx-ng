package migrations

import _ "embed"

// InitCoreSQL 嵌入核心建表迁移脚本，供 PostgreSQL 启动时幂等初始化使用。
//
//go:embed 0001_init_core.sql
var InitCoreSQL string
