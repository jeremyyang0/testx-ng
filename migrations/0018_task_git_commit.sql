-- 任务记录执行时的 Git Commit 号，确保分布式节点与 AI 排障复现代码版本一致
ALTER TABLE tasks
    ADD COLUMN IF NOT EXISTS git_commit VARCHAR(64) NOT NULL DEFAULT '';
