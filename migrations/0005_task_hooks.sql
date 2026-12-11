-- 任务与模板级前置准备（setup_script / setup_env）及后置清理（teardown_script / teardown_env）字段

ALTER TABLE tasks
    ADD COLUMN IF NOT EXISTS setup_script TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS setup_env JSONB NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN IF NOT EXISTS teardown_script TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS teardown_env JSONB NOT NULL DEFAULT '{}'::jsonb;

ALTER TABLE task_templates
    ADD COLUMN IF NOT EXISTS setup_script TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS setup_env JSONB NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN IF NOT EXISTS teardown_script TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS teardown_env JSONB NOT NULL DEFAULT '{}'::jsonb;
