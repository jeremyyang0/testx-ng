use chrono::Utc;
use sqlx::postgres::PgRow;
use sqlx::types::Json;
use sqlx::Row;

use crate::knowledge::domain::*;
use crate::store::{StoreError, StoreResult};

use super::{map_pg, PostgresKbStore};

fn scan_code_repo(row: &PgRow) -> StoreResult<KbCodeRepoRecord> {
    let globs: Json<Vec<String>> = row
        .try_get("exclude_globs")
        .unwrap_or_else(|_| Json(Vec::new()));
    let stats: Json<KbCodeIndexStats> = row
        .try_get("index_stats")
        .unwrap_or_else(|_| Json(KbCodeIndexStats::default()));
    Ok(KbCodeRepoRecord {
        kb_id: row.try_get("kb_id").map_err(map_pg)?,
        repo_url: row.try_get("repo_url").map_err(map_pg)?,
        repo_key: row.try_get("repo_key").map_err(map_pg)?,
        branch: row.try_get("branch").map_err(map_pg)?,
        subpath: row.try_get("subpath").map_err(map_pg)?,
        exclude_globs: globs.0,
        git_credential_id: row.try_get("git_credential_id").map_err(map_pg)?,
        linked_project_id: row.try_get("linked_project_id").map_err(map_pg)?,
        linked_project_name: row.try_get("linked_project_name").map_err(map_pg)?,
        sync_status: row.try_get("sync_status").map_err(map_pg)?,
        sync_stage: row.try_get("sync_stage").map_err(map_pg)?,
        sync_error: row.try_get("sync_error").map_err(map_pg)?,
        current_commit: row.try_get("current_commit").map_err(map_pg)?,
        indexed_commit: row.try_get("indexed_commit").map_err(map_pg)?,
        last_synced_at: row.try_get("last_synced_at").map_err(map_pg)?,
        index_stats: stats.0,
        guide_status: row.try_get("guide_status").map_err(map_pg)?,
        guide_error: row.try_get("guide_error").map_err(map_pg)?,
        guide_commit: row.try_get("guide_commit").map_err(map_pg)?,
        guide_model_id: row.try_get("guide_model_id").map_err(map_pg)?,
        guide_focus: row.try_get("guide_focus").map_err(map_pg)?,
        guide_updated_at: row.try_get("guide_updated_at").map_err(map_pg)?,
        created_at: row.try_get("created_at").map_err(map_pg)?,
        updated_at: row.try_get("updated_at").map_err(map_pg)?,
    })
}

fn scan_code_guide(row: &PgRow) -> StoreResult<KbCodeGuideRecord> {
    Ok(KbCodeGuideRecord {
        id: row.try_get("id").map_err(map_pg)?,
        kb_id: row.try_get("kb_id").map_err(map_pg)?,
        slug: row.try_get("slug").map_err(map_pg)?,
        title: row.try_get("title").map_err(map_pg)?,
        scope_path: row.try_get("scope_path").map_err(map_pg)?,
        content: row.try_get("content").map_err(map_pg)?,
        source: row.try_get("source").map_err(map_pg)?,
        commit_sha: row.try_get("commit_sha").map_err(map_pg)?,
        updated_by: row.try_get("updated_by").map_err(map_pg)?,
        created_at: row.try_get("created_at").map_err(map_pg)?,
        updated_at: row.try_get("updated_at").map_err(map_pg)?,
    })
}

impl PostgresKbStore {
    pub(super) async fn pg_get_code_repo(&self, kb_id: &str) -> StoreResult<KbCodeRepoRecord> {
        let row = sqlx::query("SELECT * FROM ai.kb_code_repos WHERE kb_id = $1")
            .bind(kb_id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg)?;
        scan_code_repo(&row)
    }

    pub(super) async fn pg_list_code_repos(&self) -> StoreResult<Vec<KbCodeRepoRecord>> {
        let rows = sqlx::query("SELECT * FROM ai.kb_code_repos ORDER BY created_at ASC")
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg)?;
        rows.iter().map(scan_code_repo).collect()
    }

    pub(super) async fn pg_upsert_code_repo(
        &self,
        mut rec: KbCodeRepoRecord,
    ) -> StoreResult<KbCodeRepoRecord> {
        rec.updated_at = Utc::now();
        sqlx::query(
            r#"
            INSERT INTO ai.kb_code_repos (
                kb_id, repo_url, repo_key, branch, subpath, exclude_globs,
                git_credential_id, linked_project_id, linked_project_name,
                sync_status, sync_stage, sync_error, current_commit, indexed_commit,
                last_synced_at, index_stats,
                guide_status, guide_error, guide_commit, guide_model_id, guide_focus,
                guide_updated_at, created_at, updated_at
            ) VALUES (
                $1, $2, $3, $4, $5, $6,
                $7, $8, $9,
                $10, $11, $12, $13, $14,
                $15, $16,
                $17, $18, $19, $20, $21,
                $22, $23, $24
            )
            ON CONFLICT (kb_id) DO UPDATE SET
                repo_url = EXCLUDED.repo_url,
                repo_key = EXCLUDED.repo_key,
                branch = EXCLUDED.branch,
                subpath = EXCLUDED.subpath,
                exclude_globs = EXCLUDED.exclude_globs,
                git_credential_id = EXCLUDED.git_credential_id,
                linked_project_id = EXCLUDED.linked_project_id,
                linked_project_name = EXCLUDED.linked_project_name,
                sync_status = EXCLUDED.sync_status,
                sync_stage = EXCLUDED.sync_stage,
                sync_error = EXCLUDED.sync_error,
                current_commit = EXCLUDED.current_commit,
                indexed_commit = EXCLUDED.indexed_commit,
                last_synced_at = EXCLUDED.last_synced_at,
                index_stats = EXCLUDED.index_stats,
                guide_status = EXCLUDED.guide_status,
                guide_error = EXCLUDED.guide_error,
                guide_commit = EXCLUDED.guide_commit,
                guide_model_id = EXCLUDED.guide_model_id,
                guide_focus = EXCLUDED.guide_focus,
                guide_updated_at = EXCLUDED.guide_updated_at,
                updated_at = EXCLUDED.updated_at
            "#,
        )
        .bind(&rec.kb_id)
        .bind(&rec.repo_url)
        .bind(&rec.repo_key)
        .bind(&rec.branch)
        .bind(&rec.subpath)
        .bind(Json(&rec.exclude_globs))
        .bind(&rec.git_credential_id)
        .bind(&rec.linked_project_id)
        .bind(&rec.linked_project_name)
        .bind(&rec.sync_status)
        .bind(&rec.sync_stage)
        .bind(&rec.sync_error)
        .bind(&rec.current_commit)
        .bind(&rec.indexed_commit)
        .bind(rec.last_synced_at)
        .bind(Json(&rec.index_stats))
        .bind(&rec.guide_status)
        .bind(&rec.guide_error)
        .bind(&rec.guide_commit)
        .bind(&rec.guide_model_id)
        .bind(&rec.guide_focus)
        .bind(rec.guide_updated_at)
        .bind(rec.created_at)
        .bind(rec.updated_at)
        .execute(&self.pool)
        .await
        .map_err(map_pg)?;
        Ok(rec)
    }

    pub(super) async fn pg_delete_code_repo(&self, kb_id: &str) -> StoreResult<()> {
        sqlx::query("DELETE FROM ai.kb_code_repos WHERE kb_id = $1")
            .bind(kb_id)
            .execute(&self.pool)
            .await
            .map_err(map_pg)?;
        Ok(())
    }

    pub(super) async fn pg_list_code_guides(
        &self,
        kb_id: &str,
    ) -> StoreResult<Vec<KbCodeGuideRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT * FROM ai.kb_code_guides
            WHERE kb_id = $1
            ORDER BY CASE WHEN slug = 'overview' THEN 0 ELSE 1 END, slug ASC
            "#,
        )
        .bind(kb_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg)?;
        rows.iter().map(scan_code_guide).collect()
    }

    pub(super) async fn pg_get_code_guide(
        &self,
        kb_id: &str,
        slug: &str,
    ) -> StoreResult<KbCodeGuideRecord> {
        let row =
            sqlx::query("SELECT * FROM ai.kb_code_guides WHERE kb_id = $1 AND slug = $2")
                .bind(kb_id)
                .bind(slug)
                .fetch_one(&self.pool)
                .await
                .map_err(map_pg)?;
        scan_code_guide(&row)
    }

    pub(super) async fn pg_upsert_code_guide(
        &self,
        mut guide: KbCodeGuideRecord,
    ) -> StoreResult<KbCodeGuideRecord> {
        guide.updated_at = Utc::now();
        sqlx::query(
            r#"
            INSERT INTO ai.kb_code_guides (
                id, kb_id, slug, title, scope_path, content, source, commit_sha,
                updated_by, created_at, updated_at
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
            ON CONFLICT (kb_id, slug) DO UPDATE SET
                title = EXCLUDED.title,
                scope_path = EXCLUDED.scope_path,
                content = EXCLUDED.content,
                source = EXCLUDED.source,
                commit_sha = EXCLUDED.commit_sha,
                updated_by = EXCLUDED.updated_by,
                updated_at = EXCLUDED.updated_at
            "#,
        )
        .bind(&guide.id)
        .bind(&guide.kb_id)
        .bind(&guide.slug)
        .bind(&guide.title)
        .bind(&guide.scope_path)
        .bind(&guide.content)
        .bind(&guide.source)
        .bind(&guide.commit_sha)
        .bind(&guide.updated_by)
        .bind(guide.created_at)
        .bind(guide.updated_at)
        .execute(&self.pool)
        .await
        .map_err(map_pg)?;
        self.pg_get_code_guide(&guide.kb_id, &guide.slug).await
    }

    pub(super) async fn pg_delete_code_guide(&self, kb_id: &str, slug: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM ai.kb_code_guides WHERE kb_id = $1 AND slug = $2")
            .bind(kb_id)
            .bind(slug)
            .execute(&self.pool)
            .await
            .map_err(map_pg)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(super) async fn pg_delete_auto_code_guides(&self, kb_id: &str) -> StoreResult<()> {
        sqlx::query("DELETE FROM ai.kb_code_guides WHERE kb_id = $1 AND source = 'auto'")
            .bind(kb_id)
            .execute(&self.pool)
            .await
            .map_err(map_pg)?;
        Ok(())
    }
}
