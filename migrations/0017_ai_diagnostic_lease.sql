-- AI 排障机会话占用租约与“释放占用后再开始销毁倒计时”支持
ALTER TABLE machines
    ADD COLUMN IF NOT EXISTS ai_diag_session_id VARCHAR(128) NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS ai_diag_acquired_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS ai_diag_released_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS ai_diag_idle_ttl_minutes INTEGER NOT NULL DEFAULT 0;

ALTER TABLE hci_clone_operations
    ADD COLUMN IF NOT EXISTS idle_ttl_minutes INTEGER NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS requested_by_session_id VARCHAR(128) NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS idx_machines_ai_diag_session_id
    ON machines (ai_diag_session_id)
    WHERE ai_diag_session_id <> '';
