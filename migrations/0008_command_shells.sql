-- 为任务与执行模板的前置/后置脚本补齐命令行 Shell 模式选择（auto / cmd / powershell / bash / sh）

ALTER TABLE tasks
    ADD COLUMN IF NOT EXISTS setup_shell VARCHAR(32) NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS teardown_shell VARCHAR(32) NOT NULL DEFAULT '';

ALTER TABLE task_templates
    ADD COLUMN IF NOT EXISTS setup_shell VARCHAR(32) NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS teardown_shell VARCHAR(32) NOT NULL DEFAULT '';
