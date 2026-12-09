-- TestX NG 核心执行内核初始 PostgreSQL 迁移脚本（对齐 OpenAPI v1.1.0 平台原生 xrun）
-- 设计特性：
-- 1. 框架中心注册（能力清单 + 分 OS 阶段执行配方 collect/run/aggregate + 重跑参数规则 + 参数 Schema）
-- 2. 平台原生 xrun 用例队列（task_cases 租约字段 + FOR UPDATE SKIP LOCKED 索引）
-- 3. 单机租约排他锁（部分唯一索引防并发双分）
-- 4. 单次派发 run_token 仅存 SHA-256 哈希，支持按任务/租约即时吊销
-- 5. 多机分片产物索引（task_shards）与事务 Outbox SKIP LOCKED 表

CREATE TABLE IF NOT EXISTS frameworks (
    id BIGSERIAL PRIMARY KEY,
    name VARCHAR(100) NOT NULL UNIQUE,
    display_name VARCHAR(150) NOT NULL,
    description TEXT,
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    capabilities JSONB NOT NULL DEFAULT '{}'::jsonb,
    execution_spec JSONB NOT NULL DEFAULT '{}'::jsonb,
    retry_config JSONB NOT NULL DEFAULT '{}'::jsonb,
    params JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS projects (
    id VARCHAR(36) PRIMARY KEY,
    name VARCHAR(120) NOT NULL UNIQUE,
    description TEXT,
    repository VARCHAR(500),
    framework_name VARCHAR(100) NOT NULL REFERENCES frameworks(name),
    support_distributed BOOLEAN NOT NULL DEFAULT FALSE,
    execution_spec_override JSONB NOT NULL DEFAULT '{}'::jsonb,
    machine_codes JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS machines (
    id BIGSERIAL PRIMARY KEY,
    machine_code VARCHAR(100) NOT NULL UNIQUE,
    hostname VARCHAR(150) NOT NULL,
    os_type VARCHAR(64) NOT NULL,
    os_raw VARCHAR(200),
    arch VARCHAR(32) NOT NULL,
    advertise_host VARCHAR(128) NOT NULL,
    api_port INTEGER NOT NULL,
    protocol_version INTEGER NOT NULL DEFAULT 3,
    agent_instance_id VARCHAR(64),
    agent_version VARCHAR(50),
    agent_sync_version BIGINT NOT NULL DEFAULT 0,
    agent_status VARCHAR(20) NOT NULL DEFAULT 'offline',
    execution_status VARCHAR(20) NOT NULL DEFAULT 'unknown',
    screen_available BOOLEAN NOT NULL DEFAULT TRUE,
    screen_reason TEXT,
    resources JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_heartbeat_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS project_machines (
    project_id VARCHAR(36) NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    machine_code VARCHAR(100) NOT NULL REFERENCES machines(machine_code) ON DELETE CASCADE,
    PRIMARY KEY (project_id, machine_code)
);

CREATE TABLE IF NOT EXISTS tasks (
    id VARCHAR(36) PRIMARY KEY,
    name VARCHAR(200) NOT NULL,
    project_id VARCHAR(36) NOT NULL REFERENCES projects(id),
    framework_name VARCHAR(100) NOT NULL,
    framework_snapshot JSONB NOT NULL DEFAULT '{}'::jsonb,
    status VARCHAR(32) NOT NULL DEFAULT 'queued',
    queue_state VARCHAR(20) NOT NULL DEFAULT 'none', -- none / collecting / ready / empty
    result VARCHAR(32),
    progress INTEGER NOT NULL DEFAULT 0,
    summary TEXT,
    error_message TEXT,
    result_url VARCHAR(1000),
    framework_finalized BOOLEAN NOT NULL DEFAULT FALSE,
    execution_mode VARCHAR(20) NOT NULL DEFAULT 'standalone', -- standalone / distributed
    parallelism INTEGER NOT NULL DEFAULT 1,
    target_os_types JSONB NOT NULL DEFAULT '[]'::jsonb,
    branch VARCHAR(200),
    params JSONB NOT NULL DEFAULT '{}'::jsonb,
    retry_targets JSONB NOT NULL DEFAULT '[]'::jsonb,
    coordinator_info JSONB NOT NULL DEFAULT '{}'::jsonb,
    timeout_seconds INTEGER NOT NULL DEFAULT 3600,
    total_cases INTEGER NOT NULL DEFAULT 0,
    passed_cases INTEGER NOT NULL DEFAULT 0,
    failed_cases INTEGER NOT NULL DEFAULT 0,
    error_cases INTEGER NOT NULL DEFAULT 0,
    skipped_cases INTEGER NOT NULL DEFAULT 0,
    started_at TIMESTAMPTZ,
    completed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_tasks_project_status ON tasks(project_id, status);
CREATE INDEX IF NOT EXISTS idx_tasks_created_at ON tasks(created_at DESC);

CREATE TABLE IF NOT EXISTS task_cases (
    id BIGSERIAL PRIMARY KEY,
    task_id VARCHAR(36) NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    case_id VARCHAR(100) NOT NULL,
    case_key VARCHAR(500) NOT NULL,
    display_name VARCHAR(200),
    status VARCHAR(32) NOT NULL DEFAULT 'pending',
    -- 平台原生 xrun 批次认领与租约回收字段（租约态 status 仍保持 pending，框架真正进入用例才置 running）
    lease_batch_id VARCHAR(64),
    lease_allocation_id VARCHAR(36),
    lease_claimed_at TIMESTAMPTZ,
    lease_expires_at TIMESTAMPTZ,
    attempt_count INTEGER NOT NULL DEFAULT 0,
    estimated_duration_secs DOUBLE PRECISION,
    execution_time DOUBLE PRECISION,
    error_message TEXT,
    error_type VARCHAR(120),
    stack_trace TEXT,
    output TEXT,
    machine_code VARCHAR(100),
    started_at TIMESTAMPTZ,
    completed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_task_cases_task_case UNIQUE (task_id, case_id)
);

-- 支撑 SELECT ... WHERE task_id = $1 AND status = 'pending' AND lease_batch_id IS NULL ORDER BY id LIMIT $2 FOR UPDATE SKIP LOCKED
CREATE INDEX IF NOT EXISTS idx_task_cases_claim_pending
    ON task_cases(task_id, id)
    WHERE status = 'pending' AND lease_batch_id IS NULL;

-- 支撑租约超时扫描重排
CREATE INDEX IF NOT EXISTS idx_task_cases_lease_expiry
    ON task_cases(task_id, lease_expires_at)
    WHERE lease_batch_id IS NOT NULL AND status IN ('pending', 'running');

CREATE INDEX IF NOT EXISTS idx_task_cases_batch ON task_cases(task_id, lease_batch_id);
CREATE INDEX IF NOT EXISTS idx_task_cases_case_key ON task_cases(case_key);

CREATE TABLE IF NOT EXISTS task_machine_allocations (
    id VARCHAR(36) PRIMARY KEY,
    task_id VARCHAR(36) NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    machine_code VARCHAR(100) NOT NULL,
    role VARCHAR(20) NOT NULL, -- standalone / collector / worker / aggregator / master
    status VARCHAR(20) NOT NULL DEFAULT 'allocated',
    agent_url VARCHAR(255),
    batches_completed INTEGER NOT NULL DEFAULT 0,
    failure_reason TEXT,
    allocated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    joined_at TIMESTAMPTZ,
    released_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- 强一致单机排他租约锁：同一台机器同一时刻仅允许存在一条活跃租约
CREATE UNIQUE INDEX IF NOT EXISTS uq_allocations_active_machine
    ON task_machine_allocations(machine_code)
    WHERE status IN ('allocated', 'preparing', 'running', 'releasing');

CREATE INDEX IF NOT EXISTS idx_allocations_task_role_status
    ON task_machine_allocations(task_id, role, status);

CREATE TABLE IF NOT EXISTS task_run_tokens (
    id VARCHAR(36) PRIMARY KEY,
    token_hash CHAR(64) NOT NULL UNIQUE,
    task_id VARCHAR(36) NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    allocation_id VARCHAR(36) REFERENCES task_machine_allocations(id) ON DELETE CASCADE,
    machine_code VARCHAR(100),
    role VARCHAR(20) NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    revoked_at TIMESTAMPTZ,
    revoke_reason VARCHAR(200),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_run_tokens_task ON task_run_tokens(task_id);
CREATE INDEX IF NOT EXISTS idx_run_tokens_allocation ON task_run_tokens(allocation_id);

-- 多机产物分片元数据表（原始二进制流式落盘或对象存储，不入库）
CREATE TABLE IF NOT EXISTS task_shards (
    shard_id VARCHAR(64) PRIMARY KEY,
    task_id VARCHAR(36) NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    batch_id VARCHAR(64),
    machine_code VARCHAR(100),
    kind VARCHAR(64) NOT NULL,
    shard_name VARCHAR(200) NOT NULL,
    storage_path VARCHAR(1000) NOT NULL,
    size_bytes BIGINT NOT NULL DEFAULT 0,
    sha256 VARCHAR(64),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_task_shards_task_kind ON task_shards(task_id, kind);

-- 基于 PostgreSQL SKIP LOCKED 的事务发件箱（替代 RabbitMQ + Outbox Relay）
CREATE TABLE IF NOT EXISTS execution_outbox (
    id BIGSERIAL PRIMARY KEY,
    command_id VARCHAR(36) NOT NULL UNIQUE,
    command_type VARCHAR(40) NOT NULL,
    task_id VARCHAR(36) NOT NULL,
    allocation_id VARCHAR(36),
    payload JSONB NOT NULL DEFAULT '{}'::jsonb,
    status VARCHAR(20) NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    next_retry_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_error TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_outbox_pending_retry
    ON execution_outbox(status, next_retry_at)
    WHERE status IN ('pending', 'processing');

CREATE TABLE IF NOT EXISTS execution_log_batches (
    id BIGSERIAL PRIMARY KEY,
    task_id VARCHAR(36) NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    execution_id VARCHAR(36) NOT NULL,
    machine_code VARCHAR(100) NOT NULL,
    session_id VARCHAR(64) NOT NULL,
    start_sequence BIGINT NOT NULL,
    end_sequence BIGINT NOT NULL,
    items JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_log_batch_session_range UNIQUE (session_id, start_sequence, end_sequence)
);
