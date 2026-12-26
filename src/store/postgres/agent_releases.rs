use chrono::Utc;
use sqlx::postgres::PgRow;
use sqlx::Row;
use std::collections::HashMap;

use crate::domain;
use crate::store::postgres::{map_pg_err, PostgresStore};
use crate::store::{StoreError, StoreResult};

fn row_to_release(row: &PgRow) -> domain::AgentRelease {
    domain::AgentRelease {
        version: row.try_get("version").unwrap_or_default(),
        notes: row.try_get("notes").unwrap_or_default(),
        is_active: row.try_get("is_active").unwrap_or(false),
        published_by: row.try_get("published_by").unwrap_or_default(),
        created_at: row.try_get("created_at").unwrap_or_else(|_| Utc::now()),
        updated_at: row.try_get("updated_at").unwrap_or_else(|_| Utc::now()),
        artifacts: Vec::new(),
    }
}

fn row_to_artifact(row: &PgRow) -> domain::AgentReleaseArtifact {
    domain::AgentReleaseArtifact {
        id: row.try_get("id").unwrap_or_default(),
        version: row.try_get("version").unwrap_or_default(),
        os: row.try_get("os").unwrap_or_default(),
        arch: row.try_get("arch").unwrap_or_default(),
        filename: row.try_get("filename").unwrap_or_default(),
        storage_rel_path: row.try_get("storage_rel_path").unwrap_or_default(),
        size_bytes: row.try_get("size_bytes").unwrap_or(0),
        sha256: row.try_get("sha256").unwrap_or_default(),
        download_count: row.try_get("download_count").unwrap_or(0),
        uploaded_by: row.try_get("uploaded_by").unwrap_or_default(),
        uploaded_at: row.try_get("uploaded_at").unwrap_or_else(|_| Utc::now()),
    }
}

impl PostgresStore {
    pub(crate) async fn pg_list_agent_releases(&self) -> StoreResult<Vec<domain::AgentRelease>> {
        let rel_rows = sqlx::query(
            "SELECT version, notes, is_active, published_by, created_at, updated_at
             FROM agent_releases
             ORDER BY created_at DESC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let art_rows = sqlx::query(
            "SELECT id, version, os, arch, filename, storage_rel_path, size_bytes, sha256,
                    download_count, uploaded_by, uploaded_at
             FROM agent_release_artifacts
             ORDER BY os ASC, arch ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let mut by_ver: HashMap<String, Vec<domain::AgentReleaseArtifact>> = HashMap::new();
        for row in art_rows {
            let art = row_to_artifact(&row);
            by_ver.entry(art.version.clone()).or_default().push(art);
        }

        let mut out: Vec<domain::AgentRelease> = rel_rows
            .iter()
            .map(|r| {
                let mut rel = row_to_release(r);
                rel.artifacts = by_ver.remove(&rel.version).unwrap_or_default();
                rel
            })
            .collect();
        out.sort_by(|a, b| domain::compare_semver(&b.version, &a.version));
        Ok(out)
    }

    pub(crate) async fn pg_get_agent_release(
        &self,
        version: &str,
    ) -> StoreResult<domain::AgentRelease> {
        let row = sqlx::query(
            "SELECT version, notes, is_active, published_by, created_at, updated_at
             FROM agent_releases
             WHERE version = $1",
        )
        .bind(version)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let mut rel = row_to_release(&row);
        let art_rows = sqlx::query(
            "SELECT id, version, os, arch, filename, storage_rel_path, size_bytes, sha256,
                    download_count, uploaded_by, uploaded_at
             FROM agent_release_artifacts
             WHERE version = $1
             ORDER BY os ASC, arch ASC",
        )
        .bind(version)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        rel.artifacts = art_rows.iter().map(row_to_artifact).collect();
        Ok(rel)
    }

    pub(crate) async fn pg_get_active_agent_release(
        &self,
    ) -> StoreResult<Option<domain::AgentRelease>> {
        let row_opt = sqlx::query(
            "SELECT version, notes, is_active, published_by, created_at, updated_at
             FROM agent_releases
             WHERE is_active = TRUE
             LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let Some(row) = row_opt else {
            return Ok(None);
        };
        let mut rel = row_to_release(&row);
        let art_rows = sqlx::query(
            "SELECT id, version, os, arch, filename, storage_rel_path, size_bytes, sha256,
                    download_count, uploaded_by, uploaded_at
             FROM agent_release_artifacts
             WHERE version = $1
             ORDER BY os ASC, arch ASC",
        )
        .bind(&rel.version)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        rel.artifacts = art_rows.iter().map(row_to_artifact).collect();
        Ok(Some(rel))
    }

    pub(crate) async fn pg_upsert_agent_release(
        &self,
        release: domain::AgentRelease,
    ) -> StoreResult<domain::AgentRelease> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        if release.is_active {
            sqlx::query("UPDATE agent_releases SET is_active = FALSE WHERE is_active = TRUE AND version <> $1")
                .bind(&release.version)
                .execute(&mut *tx)
                .await
                .map_err(map_pg_err)?;
        }
        let now = Utc::now();
        sqlx::query(
            "INSERT INTO agent_releases (version, notes, is_active, published_by, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $5)
             ON CONFLICT (version) DO UPDATE SET
               notes = EXCLUDED.notes,
               is_active = EXCLUDED.is_active,
               published_by = CASE WHEN EXCLUDED.published_by <> '' THEN EXCLUDED.published_by ELSE agent_releases.published_by END,
               updated_at = EXCLUDED.updated_at",
        )
        .bind(&release.version)
        .bind(&release.notes)
        .bind(release.is_active)
        .bind(&release.published_by)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_pg_err)?;

        tx.commit().await.map_err(map_pg_err)?;
        self.pg_get_agent_release(&release.version).await
    }

    pub(crate) async fn pg_set_active_agent_release(
        &self,
        version: &str,
    ) -> StoreResult<domain::AgentRelease> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let exists: Option<(String,)> =
            sqlx::query_as("SELECT version FROM agent_releases WHERE version = $1")
                .bind(version)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_pg_err)?;
        if exists.is_none() {
            return Err(StoreError::NotFound);
        }

        sqlx::query("UPDATE agent_releases SET is_active = FALSE WHERE is_active = TRUE")
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        sqlx::query(
            "UPDATE agent_releases SET is_active = TRUE, updated_at = $2 WHERE version = $1",
        )
        .bind(version)
        .bind(Utc::now())
        .execute(&mut *tx)
        .await
        .map_err(map_pg_err)?;
        tx.commit().await.map_err(map_pg_err)?;
        self.pg_get_agent_release(version).await
    }

    pub(crate) async fn pg_delete_agent_release(&self, version: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM agent_releases WHERE version = $1")
            .bind(version)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn pg_upsert_agent_release_artifact(
        &self,
        mut artifact: domain::AgentReleaseArtifact,
    ) -> StoreResult<domain::AgentReleaseArtifact> {
        let id = format!("{}:{}:{}", artifact.version, artifact.os, artifact.arch);
        artifact.id = id.clone();
        let now = Utc::now();
        let row = sqlx::query(
            "INSERT INTO agent_release_artifacts (
                id, version, os, arch, filename, storage_rel_path, size_bytes, sha256,
                download_count, uploaded_by, uploaded_at
             ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
             ON CONFLICT (version, os, arch) DO UPDATE SET
               filename = EXCLUDED.filename,
               storage_rel_path = EXCLUDED.storage_rel_path,
               size_bytes = EXCLUDED.size_bytes,
               sha256 = EXCLUDED.sha256,
               uploaded_by = EXCLUDED.uploaded_by,
               uploaded_at = EXCLUDED.uploaded_at
             RETURNING id, version, os, arch, filename, storage_rel_path, size_bytes, sha256,
                       download_count, uploaded_by, uploaded_at",
        )
        .bind(&artifact.id)
        .bind(&artifact.version)
        .bind(&artifact.os)
        .bind(&artifact.arch)
        .bind(&artifact.filename)
        .bind(&artifact.storage_rel_path)
        .bind(artifact.size_bytes)
        .bind(&artifact.sha256)
        .bind(artifact.download_count)
        .bind(&artifact.uploaded_by)
        .bind(now)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        Ok(row_to_artifact(&row))
    }

    pub(crate) async fn pg_get_agent_release_artifact(
        &self,
        version: &str,
        os: &str,
        arch: &str,
    ) -> StoreResult<domain::AgentReleaseArtifact> {
        let row = sqlx::query(
            "SELECT id, version, os, arch, filename, storage_rel_path, size_bytes, sha256,
                    download_count, uploaded_by, uploaded_at
             FROM agent_release_artifacts
             WHERE version = $1 AND os = $2 AND arch = $3",
        )
        .bind(version)
        .bind(os)
        .bind(arch)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        Ok(row_to_artifact(&row))
    }

    pub(crate) async fn pg_delete_agent_release_artifact(
        &self,
        version: &str,
        os: &str,
        arch: &str,
    ) -> StoreResult<()> {
        let res = sqlx::query(
            "DELETE FROM agent_release_artifacts WHERE version = $1 AND os = $2 AND arch = $3",
        )
        .bind(version)
        .bind(os)
        .bind(arch)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn pg_increment_agent_release_download(&self, id: &str) -> StoreResult<()> {
        sqlx::query(
            "UPDATE agent_release_artifacts SET download_count = download_count + 1 WHERE id = $1",
        )
        .bind(id)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        Ok(())
    }
}
