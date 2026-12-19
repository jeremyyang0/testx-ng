-- 统一命令审批审计表：支持单对象、同构批量与异构多步组合草稿的防重放确认与留痕
CREATE TABLE IF NOT EXISTS command_action_audits (
    id              TEXT PRIMARY KEY,
    user_id         TEXT NOT NULL DEFAULT '',
    username        TEXT NOT NULL DEFAULT '',
    session_id      TEXT NOT NULL DEFAULT '',
    kind            TEXT NOT NULL DEFAULT 'single',
    command_id      TEXT NOT NULL DEFAULT '',
    title           TEXT NOT NULL DEFAULT '',
    danger          BOOLEAN NOT NULL DEFAULT FALSE,
    status          TEXT NOT NULL DEFAULT 'pending',
    request_data    JSONB NOT NULL DEFAULT '{}'::jsonb,
    submitted_data  JSONB,
    result_data     JSONB,
    error_message   TEXT NOT NULL DEFAULT '',
    expires_at      TIMESTAMPTZ NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    confirmed_at    TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_command_action_audits_session
    ON command_action_audits (session_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_command_action_audits_user_status
    ON command_action_audits (user_id, status, created_at DESC);
