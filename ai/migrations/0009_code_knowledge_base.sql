-- TestX NG 代码知识库扩展（复用 ai.kb_spaces / ai.kb_bases 权限与目录体系）

ALTER TABLE ai.kb_bases
    ADD COLUMN IF NOT EXISTS kb_kind VARCHAR(24) NOT NULL DEFAULT 'document';

CREATE INDEX IF NOT EXISTS idx_ai_kb_bases_kind ON ai.kb_bases (kb_kind);

-- 1. 代码知识库仓库与同步/引导元数据（与 kb_kind='code_repo' 的 ai.kb_bases 1:1 关联）
CREATE TABLE IF NOT EXISTS ai.kb_code_repos (
    kb_id               VARCHAR(36) PRIMARY KEY REFERENCES ai.kb_bases(id) ON DELETE CASCADE,
    repo_url            TEXT NOT NULL DEFAULT '',
    repo_key            VARCHAR(32) NOT NULL DEFAULT '',
    branch              VARCHAR(200) NOT NULL DEFAULT '',
    subpath             TEXT NOT NULL DEFAULT '',
    exclude_globs       JSONB NOT NULL DEFAULT '[]'::jsonb,
    git_credential_id   VARCHAR(64) NOT NULL DEFAULT '',
    linked_project_id   VARCHAR(64) NOT NULL DEFAULT '',
    linked_project_name VARCHAR(200) NOT NULL DEFAULT '',
    sync_status         VARCHAR(24) NOT NULL DEFAULT 'idle',
    sync_stage          VARCHAR(120) NOT NULL DEFAULT '',
    sync_error          TEXT NOT NULL DEFAULT '',
    current_commit      VARCHAR(64) NOT NULL DEFAULT '',
    indexed_commit      VARCHAR(64) NOT NULL DEFAULT '',
    last_synced_at      TIMESTAMPTZ,
    index_stats         JSONB NOT NULL DEFAULT '{}'::jsonb,
    guide_status        VARCHAR(24) NOT NULL DEFAULT 'idle',
    guide_error         TEXT NOT NULL DEFAULT '',
    guide_commit        VARCHAR(64) NOT NULL DEFAULT '',
    guide_model_id      VARCHAR(64) NOT NULL DEFAULT '',
    guide_focus         TEXT NOT NULL DEFAULT '',
    guide_updated_at    TIMESTAMPTZ,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_ai_kb_code_repos_key ON ai.kb_code_repos (repo_key);
CREATE INDEX IF NOT EXISTS idx_ai_kb_code_repos_project ON ai.kb_code_repos (linked_project_id);

-- 2. 代码知识库渐进式 AI 引导文档（slug='overview' 为精简总导览，其余为大仓按模块拆分的子导览）
CREATE TABLE IF NOT EXISTS ai.kb_code_guides (
    id                  VARCHAR(36) PRIMARY KEY,
    kb_id               VARCHAR(36) NOT NULL REFERENCES ai.kb_bases(id) ON DELETE CASCADE,
    slug                VARCHAR(120) NOT NULL,
    title               VARCHAR(200) NOT NULL DEFAULT '',
    scope_path          TEXT NOT NULL DEFAULT '',
    content             TEXT NOT NULL DEFAULT '',
    source              VARCHAR(24) NOT NULL DEFAULT 'auto',
    commit_sha          VARCHAR(64) NOT NULL DEFAULT '',
    updated_by          VARCHAR(120) NOT NULL DEFAULT '',
    created_at          TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_ai_kb_code_guides_kb_slug UNIQUE (kb_id, slug)
);

CREATE INDEX IF NOT EXISTS idx_ai_kb_code_guides_kb ON ai.kb_code_guides (kb_id, slug ASC);
