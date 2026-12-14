-- 超融合集群接入、弹性电源操作流水、机器管理增强、个人收藏与站内告警中心（幂等迁移）

CREATE TABLE IF NOT EXISTS hci_clusters (
    id                                VARCHAR(36) PRIMARY KEY,
    name                              VARCHAR(100) NOT NULL UNIQUE,
    provider_type                     VARCHAR(30) NOT NULL DEFAULT 'sangfor_scp',
    base_url                          VARCHAR(500) NOT NULL DEFAULT '',
    auth_type                         VARCHAR(30) NOT NULL DEFAULT 'sangfor_ec2',
    auth_username                     VARCHAR(200) NOT NULL DEFAULT '',
    auth_secret_ciphertext            TEXT NOT NULL DEFAULT '',
    auth_secret_nonce                 VARCHAR(64) NOT NULL DEFAULT '',
    auth_header_name                  VARCHAR(100) NOT NULL DEFAULT 'X-API-Key',
    extra_headers_ciphertext          TEXT NOT NULL DEFAULT '',
    extra_headers_nonce               VARCHAR(64) NOT NULL DEFAULT '',
    extra_header_keys                 JSONB NOT NULL DEFAULT '[]'::jsonb,
    provider_options                  JSONB NOT NULL DEFAULT '{}'::jsonb,
    verify_ssl                        BOOLEAN NOT NULL DEFAULT FALSE,
    timeout_seconds                   INTEGER NOT NULL DEFAULT 30,
    enabled                           BOOLEAN NOT NULL DEFAULT TRUE,
    auto_schedule_enabled             BOOLEAN NOT NULL DEFAULT TRUE,
    description                       TEXT NOT NULL DEFAULT '',
    max_vcpu_budget                   INTEGER,
    max_memory_mb_budget              INTEGER,
    max_running_vms                   INTEGER,
    min_free_vcpu_reserve             INTEGER NOT NULL DEFAULT 4,
    min_free_memory_mb_reserve        INTEGER NOT NULL DEFAULT 4096,
    max_cpu_usage_percent             DOUBLE PRECISION NOT NULL DEFAULT 85.0,
    max_concurrent_booting            INTEGER NOT NULL DEFAULT 3,
    idle_shutdown_minutes             INTEGER NOT NULL DEFAULT 10,
    min_boot_hold_minutes             INTEGER NOT NULL DEFAULT 5,
    boot_timeout_seconds              INTEGER NOT NULL DEFAULT 240,
    graceful_shutdown_timeout_seconds INTEGER NOT NULL DEFAULT 90,
    warm_standby_count                INTEGER NOT NULL DEFAULT 0,
    last_capacity_snapshot            JSONB,
    last_synced_at                    TIMESTAMPTZ,
    last_error                        TEXT NOT NULL DEFAULT '',
    created_at                        TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at                        TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS hci_power_operations (
    id                   VARCHAR(36) PRIMARY KEY,
    cluster_id           VARCHAR(36) NOT NULL REFERENCES hci_clusters(id) ON DELETE CASCADE,
    machine_code         VARCHAR(100) NOT NULL,
    vm_id                VARCHAR(128) NOT NULL,
    action               VARCHAR(30) NOT NULL,
    status               VARCHAR(30) NOT NULL DEFAULT 'pending',
    trigger_source       VARCHAR(30) NOT NULL DEFAULT 'manual',
    trigger_task_id      VARCHAR(36) NOT NULL DEFAULT '',
    reason               TEXT NOT NULL DEFAULT '',
    provider_task_id     VARCHAR(128) NOT NULL DEFAULT '',
    requested_by_user_id VARCHAR(36) NOT NULL DEFAULT '',
    started_at           TIMESTAMPTZ,
    completed_at         TIMESTAMPTZ,
    error_message        TEXT NOT NULL DEFAULT '',
    created_at           TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_hci_power_ops_cluster_created
    ON hci_power_operations (cluster_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_hci_power_ops_machine_status
    ON hci_power_operations (machine_code, status);

CREATE UNIQUE INDEX IF NOT EXISTS uq_hci_power_ops_active_machine
    ON hci_power_operations (machine_code)
    WHERE status IN ('pending', 'dispatched', 'graceful_stopping', 'waiting_ready');

-- 机器表扩展：基础展示/备注、MAC/遥测历史、当前执行上下文、超融合电源状态域及动态克隆预留字段
ALTER TABLE machines ADD COLUMN IF NOT EXISTS name VARCHAR(150) NOT NULL DEFAULT '';
ALTER TABLE machines ADD COLUMN IF NOT EXISTS description TEXT NOT NULL DEFAULT '';
ALTER TABLE machines ADD COLUMN IF NOT EXISTS mac_address VARCHAR(32) NOT NULL DEFAULT '';
ALTER TABLE machines ADD COLUMN IF NOT EXISTS mac_addresses JSONB NOT NULL DEFAULT '[]'::jsonb;
ALTER TABLE machines ADD COLUMN IF NOT EXISTS current_execution_id VARCHAR(64) NOT NULL DEFAULT '';
ALTER TABLE machines ADD COLUMN IF NOT EXISTS current_task_id VARCHAR(64) NOT NULL DEFAULT '';
ALTER TABLE machines ADD COLUMN IF NOT EXISTS resource_history JSONB NOT NULL DEFAULT '[]'::jsonb;

ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_cluster_id VARCHAR(36) REFERENCES hci_clusters(id) ON DELETE SET NULL;
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_vm_id VARCHAR(128) NOT NULL DEFAULT '';
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_vm_name VARCHAR(200) NOT NULL DEFAULT '';
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_power_policy VARCHAR(20) NOT NULL DEFAULT 'unmanaged';
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_power_state VARCHAR(20) NOT NULL DEFAULT 'unknown';
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_vcpu INTEGER NOT NULL DEFAULT 0;
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_memory_mb INTEGER NOT NULL DEFAULT 0;
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_power_updated_at TIMESTAMPTZ;
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_last_boot_at TIMESTAMPTZ;
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_idle_since TIMESTAMPTZ;
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_stopped_since TIMESTAMPTZ;
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_boot_failures INTEGER NOT NULL DEFAULT 0;
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_backoff_until TIMESTAMPTZ;
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_last_error TEXT NOT NULL DEFAULT '';
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_console_active_until TIMESTAMPTZ;
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_template_id VARCHAR(36) NOT NULL DEFAULT '';
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_is_cloned BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE machines ADD COLUMN IF NOT EXISTS hci_name_locked BOOLEAN NOT NULL DEFAULT FALSE;

CREATE INDEX IF NOT EXISTS idx_machines_hci_cluster
    ON machines (hci_cluster_id);

-- 回填存量 projects.machine_codes 到 project_machines 关联表，确保双端读取一致
INSERT INTO project_machines (project_id, machine_code)
SELECT p.id, elem.code
FROM projects p
CROSS JOIN LATERAL jsonb_array_elements_text(COALESCE(p.machine_codes, '[]'::jsonb)) AS elem(code)
JOIN machines m ON m.machine_code = elem.code
ON CONFLICT (project_id, machine_code) DO NOTHING;

-- 用户个人收藏测试机表
CREATE TABLE IF NOT EXISTS user_machine_favorites (
    user_id      VARCHAR(36) NOT NULL,
    machine_code VARCHAR(100) NOT NULL REFERENCES machines(machine_code) ON DELETE CASCADE,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (user_id, machine_code)
);

-- 站内系统告警中心（同指纹未处理前去重合并）
CREATE TABLE IF NOT EXISTS system_alerts (
    id          VARCHAR(36) PRIMARY KEY,
    level       VARCHAR(20) NOT NULL DEFAULT 'warning',
    status      VARCHAR(20) NOT NULL DEFAULT 'open',
    source      VARCHAR(50) NOT NULL DEFAULT 'system',
    fingerprint VARCHAR(200) NOT NULL DEFAULT '',
    title       VARCHAR(200) NOT NULL,
    message     TEXT NOT NULL,
    payload     JSONB NOT NULL DEFAULT '{}'::jsonb,
    resolved_at TIMESTAMPTZ,
    resolved_by VARCHAR(36) NOT NULL DEFAULT '',
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_system_alerts_status_created
    ON system_alerts (status, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_system_alerts_fingerprint_status
    ON system_alerts (fingerprint, status);
