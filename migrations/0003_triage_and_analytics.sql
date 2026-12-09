-- TestX NG 失败分析处理闭环与质量度量统计增量迁移脚本（幂等可执行）

CREATE TABLE IF NOT EXISTS task_failure_analyses (
    task_id VARCHAR(36) PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    status VARCHAR(32) NOT NULL DEFAULT 'pending', -- pending / in_progress / resolved / ignored
    category VARCHAR(48) NOT NULL DEFAULT 'other', -- product_bug / test_script / environment / flaky / infra / other
    owner VARCHAR(120),
    root_cause TEXT,
    resolution TEXT,
    issue_url VARCHAR(1000),
    updated_by VARCHAR(120),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_failure_analyses_status ON task_failure_analyses(status);
CREATE INDEX IF NOT EXISTS idx_task_cases_key_created ON task_cases(case_key, created_at DESC);
