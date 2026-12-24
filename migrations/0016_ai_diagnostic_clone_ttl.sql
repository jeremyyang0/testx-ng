-- AI 排障专用克隆机用途标记与强制自动销毁截止时间（防止 AI 忘记释放造成超融合资源泄漏）
ALTER TABLE machines
    ADD COLUMN IF NOT EXISTS hci_clone_purpose VARCHAR(32) NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS hci_auto_destroy_at TIMESTAMPTZ;

ALTER TABLE hci_clone_operations
    ADD COLUMN IF NOT EXISTS auto_destroy_at TIMESTAMPTZ;

CREATE INDEX IF NOT EXISTS idx_machines_hci_auto_destroy_at
    ON machines (hci_auto_destroy_at)
    WHERE hci_auto_destroy_at IS NOT NULL;
