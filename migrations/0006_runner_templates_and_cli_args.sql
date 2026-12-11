-- 补齐任务与模板级执行配置（描述、模板来源追踪、指定机器亲和、附加 CLI 参数、间隔/Cron 定时与下次触发时间）

ALTER TABLE tasks
    ADD COLUMN IF NOT EXISTS description TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS template_id TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS preferred_machine_code TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS extra_cli_args TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS idx_tasks_template_id ON tasks (template_id, created_at DESC);

ALTER TABLE task_templates
    ADD COLUMN IF NOT EXISTS schedule_type TEXT NOT NULL DEFAULT 'none',
    ADD COLUMN IF NOT EXISTS interval_minutes INTEGER NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS next_run_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS preferred_machine_code TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS extra_cli_args TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS require_screen BOOLEAN NOT NULL DEFAULT FALSE;

UPDATE task_templates
SET schedule_type = 'cron'
WHERE schedule_type = 'none' AND TRIM(COALESCE(cron_expr, '')) <> '';
