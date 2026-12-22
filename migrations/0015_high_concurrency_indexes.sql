-- 高并发（300~500 台执行机）热路径索引与日志清理索引（幂等迁移）

-- 1. 仅索引活跃（非终态）任务：调度器与 HCI 编排器轮询活跃任务时避免随历史任务增长全表扫描
CREATE INDEX IF NOT EXISTS idx_tasks_active_created_at
    ON tasks (created_at DESC)
    WHERE status NOT IN ('completed', 'failed', 'error', 'cancelled', 'timeout');

-- 2. 用例状态汇总覆盖索引：支撑 summarize_task_cases 走 Index-Only Scan，不回表读取大 TEXT 字段
CREATE INDEX IF NOT EXISTS idx_task_cases_task_status_lease
    ON task_cases (task_id, status) INCLUDE (lease_batch_id);

-- 3. 超融合克隆记录按触发任务查询索引（支撑任务停止/取消时精准中止与清理克隆机）
CREATE INDEX IF NOT EXISTS idx_hci_clone_ops_trigger_task
    ON hci_clone_operations (trigger_task_id, created_at DESC)
    WHERE trigger_task_id <> '';

-- 4. 超融合活跃克隆操作部分索引（补齐 preparing_template 状态覆盖）
CREATE INDEX IF NOT EXISTS idx_hci_clone_ops_active_v2
    ON hci_clone_operations (cluster_id, template_id, created_at DESC)
    WHERE status IN ('pending', 'preparing_template', 'cloning', 'configuring', 'booting', 'waiting_claim', 'resizing', 'deleting');

-- 5. 执行日志批次按创建时间索引（支撑分批 TTL 清理不锁表、不扫全表）
CREATE INDEX IF NOT EXISTS idx_execution_log_batches_created_at
    ON execution_log_batches (created_at);
