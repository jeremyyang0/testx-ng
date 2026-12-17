-- 实时日志按任务顺序、增量游标与尾读查询复合索引（消除 execution_log_batches 全表扫描）
CREATE INDEX IF NOT EXISTS idx_execution_log_batches_task_id_id
    ON execution_log_batches (task_id, id);

CREATE INDEX IF NOT EXISTS idx_execution_log_batches_task_machine_id
    ON execution_log_batches (task_id, machine_code, id);

-- 用例结果列表真分页与按状态/机器筛选索引
CREATE INDEX IF NOT EXISTS idx_task_cases_task_id_id
    ON task_cases (task_id, id);

CREATE INDEX IF NOT EXISTS idx_task_cases_task_status_id
    ON task_cases (task_id, status, id);

CREATE INDEX IF NOT EXISTS idx_task_cases_task_machine_id
    ON task_cases (task_id, machine_code, id);

-- 任务租约按任务分配时间排序与按机器查询历史任务索引
CREATE INDEX IF NOT EXISTS idx_allocations_task_allocated_at
    ON task_machine_allocations (task_id, allocated_at ASC);

CREATE INDEX IF NOT EXISTS idx_allocations_machine_task
    ON task_machine_allocations (machine_code, task_id);

-- 任务列表按状态与创建时间倒序复合索引
CREATE INDEX IF NOT EXISTS idx_tasks_status_created_at
    ON tasks (status, created_at DESC);

-- 超融合活跃克隆与电源操作部分索引（加速在途操作热路径）
CREATE INDEX IF NOT EXISTS idx_hci_clone_ops_active
    ON hci_clone_operations (cluster_id, template_id, created_at DESC)
    WHERE status IN ('pending', 'cloning', 'configuring', 'booting', 'waiting_claim', 'resizing', 'deleting');

CREATE INDEX IF NOT EXISTS idx_hci_power_ops_active
    ON hci_power_operations (cluster_id, created_at DESC)
    WHERE status IN ('pending', 'running');
