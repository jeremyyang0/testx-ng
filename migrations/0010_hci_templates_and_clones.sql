-- 超融合动态克隆模板与克隆/改配/回收异步操作流水表（幂等迁移）

CREATE TABLE IF NOT EXISTS hci_vm_templates (
    id                      VARCHAR(36) PRIMARY KEY,
    cluster_id              VARCHAR(36) NOT NULL REFERENCES hci_clusters(id) ON DELETE CASCADE,
    name                    VARCHAR(120) NOT NULL,
    os_type                 VARCHAR(50) NOT NULL,
    source_vm_id            VARCHAR(128) NOT NULL,
    source_vm_name          VARCHAR(200) NOT NULL DEFAULT '',
    source_snapshot_id      VARCHAR(128) NOT NULL DEFAULT '',
    source_snapshot_name    VARCHAR(200) NOT NULL DEFAULT '',
    target_group_id         VARCHAR(128) NOT NULL DEFAULT '',
    clone_type              VARCHAR(20) NOT NULL DEFAULT 'link',
    name_prefix             VARCHAR(50) NOT NULL DEFAULT 'auto-vm',
    project_ids             JSONB NOT NULL DEFAULT '[]'::jsonb,
    default_vcpu            INTEGER NOT NULL DEFAULT 4,
    min_vcpu                INTEGER NOT NULL DEFAULT 2,
    max_vcpu                INTEGER NOT NULL DEFAULT 16,
    default_memory_mb       INTEGER NOT NULL DEFAULT 8192,
    min_memory_mb           INTEGER NOT NULL DEFAULT 4096,
    max_memory_mb           INTEGER NOT NULL DEFAULT 32768,
    allow_downgrade_vcpu    BOOLEAN NOT NULL DEFAULT FALSE,
    max_cloned_vms          INTEGER NOT NULL DEFAULT 10,
    max_concurrent_cloning  INTEGER NOT NULL DEFAULT 2,
    auto_scale_enabled      BOOLEAN NOT NULL DEFAULT FALSE,
    default_power_policy    VARCHAR(20) NOT NULL DEFAULT 'elastic',
    reclaim_mode            VARCHAR(30) NOT NULL DEFAULT 'keep_stopped',
    reclaim_idle_hours      INTEGER NOT NULL DEFAULT 24,
    reclaim_force_delete    BOOLEAN NOT NULL DEFAULT FALSE,
    enabled                 BOOLEAN NOT NULL DEFAULT TRUE,
    description             TEXT NOT NULL DEFAULT '',
    created_at              TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at              TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (cluster_id, name)
);

CREATE INDEX IF NOT EXISTS idx_hci_vm_templates_cluster_enabled
    ON hci_vm_templates (cluster_id, enabled);

CREATE INDEX IF NOT EXISTS idx_hci_vm_templates_os_type
    ON hci_vm_templates (os_type);

CREATE TABLE IF NOT EXISTS hci_clone_operations (
    id                      VARCHAR(36) PRIMARY KEY,
    cluster_id              VARCHAR(36) NOT NULL REFERENCES hci_clusters(id) ON DELETE CASCADE,
    template_id             VARCHAR(36) REFERENCES hci_vm_templates(id) ON DELETE SET NULL,
    action                  VARCHAR(30) NOT NULL DEFAULT 'clone',
    status                  VARCHAR(30) NOT NULL DEFAULT 'pending',
    trigger_source          VARCHAR(30) NOT NULL DEFAULT 'manual',
    trigger_task_id         VARCHAR(36) NOT NULL DEFAULT '',
    source_vm_id            VARCHAR(128) NOT NULL DEFAULT '',
    source_snapshot_id      VARCHAR(128) NOT NULL DEFAULT '',
    clone_type              VARCHAR(20) NOT NULL DEFAULT 'link',
    target_vm_name          VARCHAR(200) NOT NULL DEFAULT '',
    target_vcpu             INTEGER NOT NULL DEFAULT 4,
    target_memory_mb        INTEGER NOT NULL DEFAULT 8192,
    target_project_ids      JSONB NOT NULL DEFAULT '[]'::jsonb,
    target_power_policy     VARCHAR(20) NOT NULL DEFAULT 'elastic',
    new_vm_id               VARCHAR(128) NOT NULL DEFAULT '',
    new_mac_addresses       JSONB NOT NULL DEFAULT '[]'::jsonb,
    claimed_machine_code    VARCHAR(100) NOT NULL DEFAULT '',
    provider_task_id        VARCHAR(128) NOT NULL DEFAULT '',
    requested_by_user_id    VARCHAR(36) NOT NULL DEFAULT '',
    reason                  TEXT NOT NULL DEFAULT '',
    error_message           TEXT NOT NULL DEFAULT '',
    started_at              TIMESTAMPTZ,
    completed_at            TIMESTAMPTZ,
    created_at              TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at              TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_hci_clone_ops_cluster_created
    ON hci_clone_operations (cluster_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_hci_clone_ops_template_status
    ON hci_clone_operations (template_id, status);

CREATE INDEX IF NOT EXISTS idx_hci_clone_ops_new_vm_id
    ON hci_clone_operations (new_vm_id);

CREATE INDEX IF NOT EXISTS idx_hci_clone_ops_claimed_machine
    ON hci_clone_operations (claimed_machine_code);
