-- 会话目标执行环境绑定（空表示默认 TestX 平台上下文；绑定在线测试机后可进一步指定工作目录）
ALTER TABLE ai.sessions
    ADD COLUMN IF NOT EXISTS target_machine_code VARCHAR(128),
    ADD COLUMN IF NOT EXISTS target_work_dir TEXT;
