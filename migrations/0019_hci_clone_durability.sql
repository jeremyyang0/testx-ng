-- 持久化 HCI 克隆/删除流水线的强制删除标志与批次分组键，支撑进程重启后断点续传与孤儿虚拟机清理。
ALTER TABLE hci_clone_operations
    ADD COLUMN IF NOT EXISTS force_delete BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS batch_key VARCHAR(128) NOT NULL DEFAULT '';
