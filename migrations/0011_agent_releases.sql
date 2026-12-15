-- PZAgent 发行版本与分平台二进制产物托管表
CREATE TABLE IF NOT EXISTS agent_releases (
    version TEXT PRIMARY KEY,
    notes TEXT NOT NULL DEFAULT '',
    is_active BOOLEAN NOT NULL DEFAULT FALSE,
    published_by TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- 强制全站同一时刻至多只有一个当前推荐版本
CREATE UNIQUE INDEX IF NOT EXISTS idx_agent_releases_single_active
    ON agent_releases (is_active)
    WHERE is_active = TRUE;

CREATE TABLE IF NOT EXISTS agent_release_artifacts (
    id TEXT PRIMARY KEY,
    version TEXT NOT NULL REFERENCES agent_releases(version) ON DELETE CASCADE,
    os TEXT NOT NULL,
    arch TEXT NOT NULL,
    filename TEXT NOT NULL,
    storage_rel_path TEXT NOT NULL,
    size_bytes BIGINT NOT NULL DEFAULT 0,
    sha256 TEXT NOT NULL,
    download_count BIGINT NOT NULL DEFAULT 0,
    uploaded_by TEXT NOT NULL DEFAULT '',
    uploaded_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (version, os, arch)
);

CREATE INDEX IF NOT EXISTS idx_agent_release_artifacts_version
    ON agent_release_artifacts (version);
