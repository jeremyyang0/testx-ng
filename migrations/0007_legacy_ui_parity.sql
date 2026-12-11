-- 补齐与老版 TestX 对齐的项目属性（项目类型、是否要求失败处理、自动化覆盖率）与任务优先级

ALTER TABLE projects
    ADD COLUMN IF NOT EXISTS project_types JSONB NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN IF NOT EXISTS require_failure_handling BOOLEAN NOT NULL DEFAULT TRUE,
    ADD COLUMN IF NOT EXISTS automation_coverage DOUBLE PRECISION NOT NULL DEFAULT 0;

ALTER TABLE tasks
    ADD COLUMN IF NOT EXISTS priority INTEGER NOT NULL DEFAULT 1;
