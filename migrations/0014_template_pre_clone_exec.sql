ALTER TABLE tasks
    ADD COLUMN IF NOT EXISTS template_pre_clone_script TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS template_pre_clone_shell VARCHAR(32) NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS template_pre_clone_status VARCHAR(32) NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS template_pre_clone_done BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS template_pre_clone_executed_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS template_pre_clone_output TEXT NOT NULL DEFAULT '';

ALTER TABLE task_templates
    ADD COLUMN IF NOT EXISTS template_pre_clone_script TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS template_pre_clone_shell VARCHAR(32) NOT NULL DEFAULT '';
