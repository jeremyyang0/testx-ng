-- TestX NG 生产运维与自动化基建增量迁移脚本（幂等可执行）
-- 包含：加密 Git 凭据、项目凭据绑定、终态通知 Webhook、可复用执行模板与定时任务。

CREATE TABLE IF NOT EXISTS git_credentials (
    id VARCHAR(36) PRIMARY KEY,
    name VARCHAR(120) NOT NULL UNIQUE,
    host_pattern VARCHAR(200),
    auth_type VARCHAR(32) NOT NULL DEFAULT 'token',
    username VARCHAR(150),
    secret_ciphertext TEXT NOT NULL,
    secret_nonce VARCHAR(64) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

ALTER TABLE projects ADD COLUMN IF NOT EXISTS git_credential_id VARCHAR(36);

CREATE TABLE IF NOT EXISTS notification_webhooks (
    id VARCHAR(36) PRIMARY KEY,
    name VARCHAR(120) NOT NULL,
    channel VARCHAR(32) NOT NULL DEFAULT 'webhook',
    url VARCHAR(1000) NOT NULL,
    secret VARCHAR(255),
    events JSONB NOT NULL DEFAULT '["failed","error"]'::jsonb,
    project_id VARCHAR(36),
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS task_templates (
    id VARCHAR(36) PRIMARY KEY,
    name VARCHAR(150) NOT NULL UNIQUE,
    description TEXT,
    project_id VARCHAR(36) NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    branch VARCHAR(200),
    parallelism INTEGER NOT NULL DEFAULT 1,
    target_os_types JSONB NOT NULL DEFAULT '[]'::jsonb,
    timeout_seconds INTEGER NOT NULL DEFAULT 3600,
    params JSONB NOT NULL DEFAULT '{}'::jsonb,
    cron_expr VARCHAR(100),
    cron_enabled BOOLEAN NOT NULL DEFAULT FALSE,
    last_triggered_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_task_templates_cron ON task_templates(cron_enabled) WHERE cron_enabled = TRUE;
