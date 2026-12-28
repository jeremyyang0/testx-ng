use serde_json::Value;
use sqlx::postgres::PgRow;
use sqlx::types::Json;
use sqlx::Row;
use uuid::Uuid;

use super::{decode_json, map_pg_err, to_json_value, PostgresStore};
use crate::domain;
use crate::store::{StoreError, StoreResult};

const TEMPLATE_SELECT_COLUMNS: &str = r#"
	id, name, description, project_id, branch, parallelism, preferred_machine_code,
	target_os_types, require_screen, timeout_seconds,
	params, extra_cli_args, template_pre_clone_script, template_pre_clone_shell,
	setup_script, setup_shell, setup_env, teardown_script, teardown_shell, teardown_env,
	schedule_type, cron_expr, interval_minutes, cron_enabled, last_triggered_at, next_run_at,
	created_at, updated_at
"#;

fn scan_git_cred(row: &PgRow) -> StoreResult<domain::GitCredential> {
    let ct: String = row.try_get("secret_ciphertext").map_err(map_pg_err)?;
    Ok(domain::GitCredential {
        id: row.try_get("id").map_err(map_pg_err)?,
        name: row.try_get("name").map_err(map_pg_err)?,
        host_pattern: row
            .try_get::<Option<String>, _>("host_pattern")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        auth_type: row.try_get("auth_type").map_err(map_pg_err)?,
        username: row
            .try_get::<Option<String>, _>("username")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        has_secret: !ct.is_empty(),
        secret_ciphertext: ct,
        secret_nonce: row.try_get("secret_nonce").map_err(map_pg_err)?,
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    })
}

fn scan_webhook(row: &PgRow) -> StoreResult<domain::NotificationWebhook> {
    Ok(domain::NotificationWebhook {
        id: row.try_get("id").map_err(map_pg_err)?,
        name: row.try_get("name").map_err(map_pg_err)?,
        channel: row.try_get("channel").map_err(map_pg_err)?,
        url: row.try_get("url").map_err(map_pg_err)?,
        secret: row
            .try_get::<Option<String>, _>("secret")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        events: decode_json(row.try_get("events").map_err(map_pg_err)?),
        project_id: row
            .try_get::<Option<String>, _>("project_id")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        is_active: row.try_get("is_active").map_err(map_pg_err)?,
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    })
}

fn scan_template(row: &PgRow) -> StoreResult<domain::TaskTemplate> {
    let mut t = domain::TaskTemplate {
        id: row.try_get("id").map_err(map_pg_err)?,
        name: row.try_get("name").map_err(map_pg_err)?,
        description: row
            .try_get::<Option<String>, _>("description")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        project_id: row.try_get("project_id").map_err(map_pg_err)?,
        branch: row
            .try_get::<Option<String>, _>("branch")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        parallelism: row.try_get("parallelism").map_err(map_pg_err)?,
        preferred_machine_code: row
            .try_get::<Option<String>, _>("preferred_machine_code")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        target_os_types: decode_json(row.try_get("target_os_types").map_err(map_pg_err)?),
        require_screen: row.try_get("require_screen").map_err(map_pg_err)?,
        timeout_seconds: row.try_get("timeout_seconds").map_err(map_pg_err)?,
        params: decode_json(row.try_get("params").map_err(map_pg_err)?),
        extra_cli_args: row
            .try_get::<Option<String>, _>("extra_cli_args")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        template_pre_clone_script: row
            .try_get::<Option<String>, _>("template_pre_clone_script")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        template_pre_clone_shell: row
            .try_get::<Option<String>, _>("template_pre_clone_shell")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        setup_script: row
            .try_get::<Option<String>, _>("setup_script")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        setup_shell: row
            .try_get::<Option<String>, _>("setup_shell")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        setup_env: decode_json(row.try_get("setup_env").map_err(map_pg_err)?),
        teardown_script: row
            .try_get::<Option<String>, _>("teardown_script")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        teardown_shell: row
            .try_get::<Option<String>, _>("teardown_shell")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        teardown_env: decode_json(row.try_get("teardown_env").map_err(map_pg_err)?),
        schedule_type: row
            .try_get::<Option<String>, _>("schedule_type")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        cron_expr: row
            .try_get::<Option<String>, _>("cron_expr")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        interval_minutes: row.try_get("interval_minutes").map_err(map_pg_err)?,
        cron_enabled: row.try_get("cron_enabled").map_err(map_pg_err)?,
        last_triggered_at: row.try_get("last_triggered_at").map_err(map_pg_err)?,
        next_run_at: row.try_get("next_run_at").map_err(map_pg_err)?,
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    };
    if t.schedule_type.is_empty() {
        t.schedule_type = if !t.cron_expr.is_empty() {
            "cron"
        } else {
            "none"
        }
        .to_string();
    }
    Ok(t)
}

fn scan_failure_analysis(row: &PgRow) -> StoreResult<domain::FailureAnalysis> {
    Ok(domain::FailureAnalysis {
        task_id: row.try_get("task_id").map_err(map_pg_err)?,
        status: row.try_get("status").map_err(map_pg_err)?,
        category: row.try_get("category").map_err(map_pg_err)?,
        owner: row
            .try_get::<Option<String>, _>("owner")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        root_cause: row
            .try_get::<Option<String>, _>("root_cause")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        resolution: row
            .try_get::<Option<String>, _>("resolution")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        issue_url: row
            .try_get::<Option<String>, _>("issue_url")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        updated_by: row
            .try_get::<Option<String>, _>("updated_by")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    })
}

impl PostgresStore {
    pub(crate) async fn pg_update_project_fields(
        &self,
        mut proj: domain::Project,
        sync_machine_codes: bool,
    ) -> StoreResult<domain::Project> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        if !sync_machine_codes {
            let row = sqlx::query(
                r#"
                UPDATE projects
                SET name = $2, description = $3, repository = $4, project_types = $5, framework_name = $6,
                    support_distributed = $7, require_failure_handling = $8, automation_coverage = $9,
                    execution_spec_override = $10, git_credential_id = $11, updated_at = NOW()
                WHERE id = $1
                RETURNING machine_codes, created_at, updated_at
                "#,
            )
            .bind(&proj.id)
            .bind(&proj.name)
            .bind(&proj.description)
            .bind(&proj.repository)
            .bind(Json(to_json_value(&proj.project_types)))
            .bind(&proj.framework_name)
            .bind(proj.support_distributed)
            .bind(proj.require_failure_handling)
            .bind(proj.automation_coverage)
            .bind(Json(to_json_value(&proj.execution_spec_override)))
            .bind(&proj.git_credential_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_pg_err)?;
            proj.machine_codes = decode_json(row.try_get("machine_codes").map_err(map_pg_err)?);
            proj.created_at = row.try_get("created_at").map_err(map_pg_err)?;
            proj.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;

            let pm_codes: Vec<String> = sqlx::query_scalar(
                "SELECT machine_code FROM project_machines WHERE project_id = $1 ORDER BY machine_code ASC",
            )
            .bind(&proj.id)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_pg_err)?;
            crate::store::postgres::merge_snapshot_codes(&mut proj.machine_codes, pm_codes);
            tx.commit().await.map_err(map_pg_err)?;
            return Ok(proj);
        }

        let mut clean_codes = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for raw in &proj.machine_codes {
            let c = raw.trim();
            if !c.is_empty() && seen.insert(c.to_string()) {
                clean_codes.push(c.to_string());
            }
        }
        proj.machine_codes = clean_codes;

        let row = sqlx::query(
            r#"
            UPDATE projects
            SET name = $2, description = $3, repository = $4, project_types = $5, framework_name = $6,
                support_distributed = $7, require_failure_handling = $8, automation_coverage = $9,
                execution_spec_override = $10, machine_codes = $11,
                git_credential_id = $12, updated_at = NOW()
            WHERE id = $1
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&proj.id)
        .bind(&proj.name)
        .bind(&proj.description)
        .bind(&proj.repository)
        .bind(Json(to_json_value(&proj.project_types)))
        .bind(&proj.framework_name)
        .bind(proj.support_distributed)
        .bind(proj.require_failure_handling)
        .bind(proj.automation_coverage)
        .bind(Json(to_json_value(&proj.execution_spec_override)))
        .bind(Json(to_json_value(&proj.machine_codes)))
        .bind(&proj.git_credential_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_pg_err)?;
        proj.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        proj.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;

        sqlx::query("DELETE FROM project_machines WHERE project_id = $1")
            .bind(&proj.id)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        for code in &proj.machine_codes {
            sqlx::query(
                r#"
                INSERT INTO project_machines (project_id, machine_code)
                SELECT $1, m.machine_code FROM machines m WHERE m.machine_code = $2
                ON CONFLICT (project_id, machine_code) DO NOTHING
                "#,
            )
            .bind(&proj.id)
            .bind(code)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        }
        tx.commit().await.map_err(map_pg_err)?;
        Ok(proj)
    }

    pub(crate) async fn pg_delete_project(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM projects WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn pg_create_git_credential(
        &self,
        mut cred: domain::GitCredential,
    ) -> StoreResult<domain::GitCredential> {
        let row = sqlx::query(
            r#"
            INSERT INTO git_credentials (id, name, host_pattern, auth_type, username, secret_ciphertext, secret_nonce)
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&cred.id)
        .bind(&cred.name)
        .bind(&cred.host_pattern)
        .bind(&cred.auth_type)
        .bind(&cred.username)
        .bind(&cred.secret_ciphertext)
        .bind(&cred.secret_nonce)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        cred.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        cred.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        cred.has_secret = !cred.secret_ciphertext.is_empty();
        Ok(cred)
    }

    pub(crate) async fn pg_get_git_credential(
        &self,
        id: &str,
    ) -> StoreResult<domain::GitCredential> {
        let row = sqlx::query(
            r#"
            SELECT id, name, host_pattern, auth_type, username, secret_ciphertext, secret_nonce, created_at, updated_at
            FROM git_credentials WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_git_cred(&row)
    }

    pub(crate) async fn pg_list_git_credentials(&self) -> StoreResult<Vec<domain::GitCredential>> {
        let rows = sqlx::query(
            r#"
            SELECT id, name, host_pattern, auth_type, username, secret_ciphertext, secret_nonce, created_at, updated_at
            FROM git_credentials ORDER BY name ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        rows.iter().map(scan_git_cred).collect()
    }

    pub(crate) async fn pg_delete_git_credential(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM git_credentials WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn pg_create_webhook(
        &self,
        mut hook: domain::NotificationWebhook,
    ) -> StoreResult<domain::NotificationWebhook> {
        let row = sqlx::query(
            r#"
            INSERT INTO notification_webhooks (id, name, channel, url, secret, events, project_id, is_active)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&hook.id)
        .bind(&hook.name)
        .bind(&hook.channel)
        .bind(&hook.url)
        .bind(&hook.secret)
        .bind(Json(to_json_value(&hook.events)))
        .bind(&hook.project_id)
        .bind(hook.is_active)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        hook.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        hook.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(hook)
    }

    pub(crate) async fn pg_update_webhook(
        &self,
        mut hook: domain::NotificationWebhook,
    ) -> StoreResult<domain::NotificationWebhook> {
        let row = sqlx::query(
            r#"
            UPDATE notification_webhooks
            SET name = $2, channel = $3, url = $4, secret = $5, events = $6, project_id = $7, is_active = $8, updated_at = NOW()
            WHERE id = $1
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&hook.id)
        .bind(&hook.name)
        .bind(&hook.channel)
        .bind(&hook.url)
        .bind(&hook.secret)
        .bind(Json(to_json_value(&hook.events)))
        .bind(&hook.project_id)
        .bind(hook.is_active)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        hook.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        hook.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(hook)
    }

    pub(crate) async fn pg_get_webhook(
        &self,
        id: &str,
    ) -> StoreResult<domain::NotificationWebhook> {
        let row = sqlx::query(
            r#"
            SELECT id, name, channel, url, secret, events, project_id, is_active, created_at, updated_at
            FROM notification_webhooks WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_webhook(&row)
    }

    pub(crate) async fn pg_list_webhooks(&self) -> StoreResult<Vec<domain::NotificationWebhook>> {
        let rows = sqlx::query(
            r#"
            SELECT id, name, channel, url, secret, events, project_id, is_active, created_at, updated_at
            FROM notification_webhooks ORDER BY created_at DESC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        rows.iter().map(scan_webhook).collect()
    }

    pub(crate) async fn pg_delete_webhook(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM notification_webhooks WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn pg_create_template(
        &self,
        mut tpl: domain::TaskTemplate,
    ) -> StoreResult<domain::TaskTemplate> {
        let row = sqlx::query(
            r#"
            INSERT INTO task_templates (
                id, name, description, project_id, branch, parallelism, preferred_machine_code,
                target_os_types, require_screen, timeout_seconds,
                params, extra_cli_args, template_pre_clone_script, template_pre_clone_shell,
                setup_script, setup_shell, setup_env, teardown_script, teardown_shell, teardown_env,
                schedule_type, cron_expr, interval_minutes, cron_enabled, last_triggered_at, next_run_at
            )
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,$25,$26)
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&tpl.id)
        .bind(&tpl.name)
        .bind(&tpl.description)
        .bind(&tpl.project_id)
        .bind(&tpl.branch)
        .bind(tpl.parallelism)
        .bind(&tpl.preferred_machine_code)
        .bind(Json(to_json_value(&tpl.target_os_types)))
        .bind(tpl.require_screen)
        .bind(tpl.timeout_seconds)
        .bind(Json(to_json_value(&tpl.params)))
        .bind(&tpl.extra_cli_args)
        .bind(&tpl.template_pre_clone_script)
        .bind(&tpl.template_pre_clone_shell)
        .bind(&tpl.setup_script)
        .bind(&tpl.setup_shell)
        .bind(Json(to_json_value(&tpl.setup_env)))
        .bind(&tpl.teardown_script)
        .bind(&tpl.teardown_shell)
        .bind(Json(to_json_value(&tpl.teardown_env)))
        .bind(&tpl.schedule_type)
        .bind(&tpl.cron_expr)
        .bind(tpl.interval_minutes)
        .bind(tpl.cron_enabled)
        .bind(tpl.last_triggered_at)
        .bind(tpl.next_run_at)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        tpl.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        tpl.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(tpl)
    }

    pub(crate) async fn pg_update_template(
        &self,
        mut tpl: domain::TaskTemplate,
    ) -> StoreResult<domain::TaskTemplate> {
        let row = sqlx::query(
            r#"
            UPDATE task_templates
            SET name = $2, description = $3, project_id = $4, branch = $5, parallelism = $6,
                preferred_machine_code = $7, target_os_types = $8, require_screen = $9, timeout_seconds = $10,
                params = $11, extra_cli_args = $12, template_pre_clone_script = $13, template_pre_clone_shell = $14,
                setup_script = $15, setup_shell = $16, setup_env = $17,
                teardown_script = $18, teardown_shell = $19, teardown_env = $20,
                schedule_type = $21, cron_expr = $22, interval_minutes = $23, cron_enabled = $24,
                last_triggered_at = $25, next_run_at = $26, updated_at = NOW()
            WHERE id = $1
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&tpl.id)
        .bind(&tpl.name)
        .bind(&tpl.description)
        .bind(&tpl.project_id)
        .bind(&tpl.branch)
        .bind(tpl.parallelism)
        .bind(&tpl.preferred_machine_code)
        .bind(Json(to_json_value(&tpl.target_os_types)))
        .bind(tpl.require_screen)
        .bind(tpl.timeout_seconds)
        .bind(Json(to_json_value(&tpl.params)))
        .bind(&tpl.extra_cli_args)
        .bind(&tpl.template_pre_clone_script)
        .bind(&tpl.template_pre_clone_shell)
        .bind(&tpl.setup_script)
        .bind(&tpl.setup_shell)
        .bind(Json(to_json_value(&tpl.setup_env)))
        .bind(&tpl.teardown_script)
        .bind(&tpl.teardown_shell)
        .bind(Json(to_json_value(&tpl.teardown_env)))
        .bind(&tpl.schedule_type)
        .bind(&tpl.cron_expr)
        .bind(tpl.interval_minutes)
        .bind(tpl.cron_enabled)
        .bind(tpl.last_triggered_at)
        .bind(tpl.next_run_at)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        tpl.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        tpl.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(tpl)
    }

    pub(crate) async fn pg_get_template(&self, id: &str) -> StoreResult<domain::TaskTemplate> {
        let sql = format!("SELECT {TEMPLATE_SELECT_COLUMNS} FROM task_templates WHERE id = $1");
        let row = sqlx::query(&sql)
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        scan_template(&row)
    }

    pub(crate) async fn pg_list_templates(&self) -> StoreResult<Vec<domain::TaskTemplate>> {
        let sql = format!(
            "SELECT {TEMPLATE_SELECT_COLUMNS} FROM task_templates ORDER BY updated_at DESC, name ASC"
        );
        let rows = sqlx::query(&sql)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(scan_template).collect()
    }

    pub(crate) async fn pg_delete_template(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM task_templates WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn pg_upsert_failure_analysis(
        &self,
        mut fa: domain::FailureAnalysis,
    ) -> StoreResult<domain::FailureAnalysis> {
        let row = sqlx::query(
            r#"
            INSERT INTO task_failure_analyses (task_id, status, category, owner, root_cause, resolution, issue_url, updated_by)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            ON CONFLICT (task_id) DO UPDATE SET
                status = EXCLUDED.status,
                category = EXCLUDED.category,
                owner = EXCLUDED.owner,
                root_cause = EXCLUDED.root_cause,
                resolution = EXCLUDED.resolution,
                issue_url = EXCLUDED.issue_url,
                updated_by = EXCLUDED.updated_by,
                updated_at = NOW()
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&fa.task_id)
        .bind(&fa.status)
        .bind(&fa.category)
        .bind(&fa.owner)
        .bind(&fa.root_cause)
        .bind(&fa.resolution)
        .bind(&fa.issue_url)
        .bind(&fa.updated_by)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        fa.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        fa.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(fa)
    }

    pub(crate) async fn pg_get_failure_analysis(
        &self,
        task_id: &str,
    ) -> StoreResult<domain::FailureAnalysis> {
        let row = sqlx::query(
            r#"
            SELECT task_id, status, category, owner, root_cause, resolution, issue_url, updated_by, created_at, updated_at
            FROM task_failure_analyses WHERE task_id = $1
            "#,
        )
        .bind(task_id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_failure_analysis(&row)
    }

    pub(crate) async fn pg_list_failure_analyses(
        &self,
    ) -> StoreResult<Vec<domain::FailureAnalysis>> {
        let rows = sqlx::query(
            r#"
            SELECT task_id, status, category, owner, root_cause, resolution, issue_url, updated_by, created_at, updated_at
            FROM task_failure_analyses ORDER BY updated_at DESC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        rows.iter().map(scan_failure_analysis).collect()
    }

    pub(crate) async fn pg_create_command_action_audit(
        &self,
        mut audit: domain::CommandActionAudit,
    ) -> StoreResult<domain::CommandActionAudit> {
        if audit.id.trim().is_empty() {
            audit.id = Uuid::new_v4().to_string();
        }
        let row = sqlx::query(
            r#"
            INSERT INTO command_action_audits (
                id, user_id, username, session_id, kind, command_id, title, danger,
                status, request_data, submitted_data, result_data, error_message,
                expires_at, created_at, updated_at, confirmed_at
            )
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,NOW(),NOW(),$15)
            RETURNING id, user_id, username, session_id, kind, command_id, title, danger,
                      status, request_data, submitted_data, result_data, error_message,
                      expires_at, created_at, updated_at, confirmed_at
            "#,
        )
        .bind(&audit.id)
        .bind(&audit.user_id)
        .bind(&audit.username)
        .bind(&audit.session_id)
        .bind(&audit.kind)
        .bind(&audit.command_id)
        .bind(&audit.title)
        .bind(audit.danger)
        .bind(&audit.status)
        .bind(Json(&audit.request_data))
        .bind(audit.submitted_data.as_ref().map(Json))
        .bind(audit.result_data.as_ref().map(Json))
        .bind(&audit.error_message)
        .bind(audit.expires_at)
        .bind(audit.confirmed_at)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_command_action_audit(&row)
    }

    pub(crate) async fn pg_get_command_action_audit(
        &self,
        id: &str,
    ) -> StoreResult<domain::CommandActionAudit> {
        let row = sqlx::query(
            r#"
            SELECT id, user_id, username, session_id, kind, command_id, title, danger,
                   status, request_data, submitted_data, result_data, error_message,
                   expires_at, created_at, updated_at, confirmed_at
            FROM command_action_audits WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_command_action_audit(&row)
    }

    pub(crate) async fn pg_claim_command_action_audit(
        &self,
        id: &str,
        allowed_statuses: &[&str],
    ) -> StoreResult<domain::CommandActionAudit> {
        let allowed: Vec<String> = allowed_statuses.iter().map(|s| (*s).to_string()).collect();
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let row = sqlx::query(
            r#"
            SELECT status FROM command_action_audits WHERE id = $1 FOR UPDATE
            "#,
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_pg_err)?;
        let Some(r) = row else {
            return Err(StoreError::NotFound);
        };
        let status: String = r.try_get("status").map_err(map_pg_err)?;
        if !allowed.iter().any(|s| s == &status) {
            return Err(StoreError::Conflict);
        }
        let updated = sqlx::query(
            r#"
            UPDATE command_action_audits
            SET status = 'executing', updated_at = NOW()
            WHERE id = $1
            RETURNING id, user_id, username, session_id, kind, command_id, title, danger,
                      status, request_data, submitted_data, result_data, error_message,
                      expires_at, created_at, updated_at, confirmed_at
            "#,
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_pg_err)?;
        tx.commit().await.map_err(map_pg_err)?;
        scan_command_action_audit(&updated)
    }

    pub(crate) async fn pg_update_command_action_audit(
        &self,
        audit: domain::CommandActionAudit,
    ) -> StoreResult<domain::CommandActionAudit> {
        let row = sqlx::query(
            r#"
            UPDATE command_action_audits
            SET status = $2, submitted_data = $3, result_data = $4,
                error_message = $5, confirmed_at = $6, updated_at = NOW()
            WHERE id = $1
            RETURNING id, user_id, username, session_id, kind, command_id, title, danger,
                      status, request_data, submitted_data, result_data, error_message,
                      expires_at, created_at, updated_at, confirmed_at
            "#,
        )
        .bind(&audit.id)
        .bind(&audit.status)
        .bind(audit.submitted_data.as_ref().map(Json))
        .bind(audit.result_data.as_ref().map(Json))
        .bind(&audit.error_message)
        .bind(audit.confirmed_at)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_command_action_audit(&row)
    }

    pub(crate) async fn pg_list_command_action_audits(
        &self,
        session_id: &str,
        user_id: &str,
        limit: i64,
        approval_only: bool,
    ) -> StoreResult<Vec<domain::CommandActionAudit>> {
        let lim = limit.clamp(1, 200);
        let rows = sqlx::query(
            r#"
            SELECT id, user_id, username, session_id, kind, command_id, title, danger,
                   status, request_data, submitted_data, result_data, error_message,
                   expires_at, created_at, updated_at, confirmed_at
            FROM command_action_audits
            WHERE ($1 = '' OR session_id = $1)
              AND ($2 = '' OR user_id = $2)
              AND (
                  NOT $4
                  OR (
                      COALESCE(request_data->>'entry_point', '') NOT IN ('submit', 'execute')
                      AND COALESCE(request_data->>'direct', 'false') <> 'true'
                  )
              )
            ORDER BY created_at DESC
            LIMIT $3
            "#,
        )
        .bind(session_id)
        .bind(user_id)
        .bind(lim)
        .bind(approval_only)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        rows.iter().map(scan_command_action_audit).collect()
    }
}

fn scan_command_action_audit(row: &PgRow) -> StoreResult<domain::CommandActionAudit> {
    let req_json: Json<Value> = row.try_get("request_data").map_err(map_pg_err)?;
    let sub_json: Option<Json<Value>> = row.try_get("submitted_data").map_err(map_pg_err)?;
    let res_json: Option<Json<Value>> = row.try_get("result_data").map_err(map_pg_err)?;
    Ok(domain::CommandActionAudit {
        id: row.try_get("id").map_err(map_pg_err)?,
        user_id: row.try_get("user_id").map_err(map_pg_err)?,
        username: row.try_get("username").map_err(map_pg_err)?,
        session_id: row.try_get("session_id").map_err(map_pg_err)?,
        kind: row.try_get("kind").map_err(map_pg_err)?,
        command_id: row.try_get("command_id").map_err(map_pg_err)?,
        title: row.try_get("title").map_err(map_pg_err)?,
        danger: row.try_get("danger").map_err(map_pg_err)?,
        status: row.try_get("status").map_err(map_pg_err)?,
        request_data: req_json.0,
        submitted_data: sub_json.map(|j| j.0),
        result_data: res_json.map(|j| j.0),
        error_message: row.try_get("error_message").map_err(map_pg_err)?,
        expires_at: row.try_get("expires_at").map_err(map_pg_err)?,
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
        confirmed_at: row.try_get("confirmed_at").map_err(map_pg_err)?,
    })
}
