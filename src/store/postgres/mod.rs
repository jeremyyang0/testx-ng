mod agent_releases;
mod hci_and_alerts;
mod machines;
mod ops;
mod queries;
mod rbac;

use async_trait::async_trait;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use sqlx::postgres::{PgPoolOptions, PgRow};
use sqlx::types::Json;
use sqlx::{Connection, PgPool, Row};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;
use uuid::Uuid;

use crate::domain;
use crate::store::{
    migration_checksum, AiLeaseAcquireResult, AiLeaseReleaseResult, MachineAiLeaseAcquire,
    MachineAiLeaseRelease, MachineAiLeaseRollback, MachineExecutionPatch, MachineHciStatePatch,
    MachineMetadataPatch, Store, StoreError, StoreResult, MIGRATIONS,
};

const MIGRATION_ADVISORY_LOCK_KEY: i64 = 0x5445_5354_585f_4d49_u64 as i64;

/// 基于 `sqlx 0.8` 的 PostgreSQL 存储实现，支持真实 `FOR UPDATE SKIP LOCKED` 批次认领队列。
#[derive(Clone)]
pub struct PostgresStore {
    pub(crate) pool: PgPool,
    pub(crate) shard_dir: PathBuf,
}

impl PostgresStore {
    pub async fn connect(database_url: &str, shard_dir: &str) -> StoreResult<Self> {
        Self::connect_with_pool_size(database_url, shard_dir, 64).await
    }

    pub async fn connect_with_pool_size(
        database_url: &str,
        shard_dir: &str,
        max_connections: u32,
    ) -> StoreResult<Self> {
        let max_conns = max_connections.clamp(4, 256);
        let min_conns = (max_conns / 8).clamp(2, 16);
        let pool = PgPoolOptions::new()
            .max_connections(max_conns)
            .min_connections(min_conns)
            .idle_timeout(Duration::from_secs(300))
            .acquire_timeout(Duration::from_secs(10))
            .connect(database_url)
            .await
            .map_err(|e| StoreError::Other(format!("连接 PostgreSQL 失败: {e}")))?;

        let shard_path = if shard_dir.trim().is_empty() {
            PathBuf::from(".").join("data").join("shards")
        } else {
            PathBuf::from(shard_dir)
        };

        let store = Self {
            pool,
            shard_dir: shard_path,
        };
        store.migrate().await?;
        Ok(store)
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }

    pub async fn migrate(&self) -> StoreResult<()> {
        let mut conn = self
            .pool
            .acquire()
            .await
            .map_err(|e| StoreError::Other(format!("获取 PostgreSQL 迁移连接失败: {e}")))?;

        sqlx::query("SELECT pg_advisory_lock($1)")
            .bind(MIGRATION_ADVISORY_LOCK_KEY)
            .execute(&mut *conn)
            .await
            .map_err(|e| StoreError::Other(format!("获取 PostgreSQL 迁移锁失败: {e}")))?;

        let result: StoreResult<()> = async {
            sqlx::query(
                r#"
                CREATE TABLE IF NOT EXISTS public.schema_migrations (
                    version VARCHAR(128) PRIMARY KEY,
                    checksum VARCHAR(64) NOT NULL DEFAULT '',
                    applied_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
                )
                "#,
            )
            .execute(&mut *conn)
            .await
            .map_err(|e| StoreError::Other(format!("初始化 schema_migrations 表失败: {e}")))?;

            let rows = sqlx::query("SELECT version, checksum FROM public.schema_migrations")
                .fetch_all(&mut *conn)
                .await
                .map_err(|e| StoreError::Other(format!("读取 schema_migrations 记录失败: {e}")))?;
            let mut applied: HashMap<String, String> = HashMap::with_capacity(rows.len());
            for row in rows {
                let version: String = row.try_get("version").map_err(map_pg_err)?;
                let checksum: String = row.try_get("checksum").map_err(map_pg_err)?;
                applied.insert(version, checksum);
            }

            for (name, sql) in MIGRATIONS {
                let checksum = migration_checksum(sql);
                if let Some(existing_checksum) = applied.get(*name) {
                    if !existing_checksum.is_empty() && existing_checksum != &checksum {
                        tracing::warn!(
                            migration = *name,
                            recorded_checksum = %existing_checksum,
                            current_checksum = %checksum,
                            "PostgreSQL 迁移文件校验和与已应用记录不一致，已跳过重复执行"
                        );
                    }
                    continue;
                }

                let mut tx = conn
                    .begin()
                    .await
                    .map_err(|e| StoreError::Other(format!("开启迁移事务 {name} 失败: {e}")))?;
                sqlx::raw_sql(sql).execute(&mut *tx).await.map_err(|e| {
                    StoreError::Other(format!("执行 PostgreSQL 迁移 {name} 失败: {e}"))
                })?;
                sqlx::query(
                    r#"
                    INSERT INTO public.schema_migrations (version, checksum)
                    VALUES ($1, $2)
                    ON CONFLICT (version) DO NOTHING
                    "#,
                )
                .bind(*name)
                .bind(&checksum)
                .execute(&mut *tx)
                .await
                .map_err(|e| {
                    StoreError::Other(format!("记录 PostgreSQL 迁移 {name} 版本失败: {e}"))
                })?;
                tx.commit()
                    .await
                    .map_err(|e| StoreError::Other(format!("提交迁移事务 {name} 失败: {e}")))?;
                tracing::info!(migration = *name, "已应用 PostgreSQL 迁移");
            }
            Ok(())
        }
        .await;

        let _ = sqlx::query("SELECT pg_advisory_unlock($1)")
            .bind(MIGRATION_ADVISORY_LOCK_KEY)
            .execute(&mut *conn)
            .await;

        result
    }
}

pub(crate) fn map_pg_err(err: sqlx::Error) -> StoreError {
    match err {
        sqlx::Error::RowNotFound => StoreError::NotFound,
        sqlx::Error::Database(db_err) => {
            if db_err.code().as_deref() == Some("23505") {
                StoreError::Conflict
            } else {
                StoreError::Other(db_err.to_string())
            }
        }
        other => StoreError::Other(other.to_string()),
    }
}

pub(crate) fn to_json_value<T: Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

pub(crate) fn decode_json<T: DeserializeOwned + Default>(raw: Option<Json<Value>>) -> T {
    raw.and_then(|j| serde_json::from_value(j.0).ok())
        .unwrap_or_default()
}

pub(crate) fn nullable_text(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(crate) fn merge_snapshot_codes(target: &mut Vec<String>, extra: Vec<String>) {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut clean = Vec::with_capacity(target.len() + extra.len());
    for raw in target.drain(..).chain(extra) {
        let c = raw.trim();
        if !c.is_empty() && seen.insert(c.to_string()) {
            clean.push(c.to_string());
        }
    }
    *target = clean;
}

pub(crate) const MACHINE_SELECT_COLUMNS: &str = r#"
	machine_code, name, description, hostname, os_type, os_raw, arch, advertise_host, api_port,
	mac_address, mac_addresses,
	protocol_version, agent_instance_id, agent_version, agent_sync_version,
	agent_status, execution_status, current_execution_id, current_task_id,
	screen_available, screen_reason, resources, resource_history, last_heartbeat_at, updated_at,
	hci_cluster_id, hci_vm_id, hci_vm_name, hci_power_policy, hci_power_state,
	hci_vcpu, hci_memory_mb, hci_power_updated_at, hci_last_boot_at,
	hci_idle_since, hci_stopped_since, hci_boot_failures, hci_backoff_until,
	hci_last_error, hci_console_active_until, hci_template_id, hci_is_cloned, hci_name_locked,
	hci_clone_purpose, hci_auto_destroy_at,
	ai_diag_session_id, ai_diag_acquired_at, ai_diag_released_at, ai_diag_idle_ttl_minutes
"#;

pub(crate) const TASK_SELECT_COLUMNS: &str = r#"
	id, name, description, template_id, project_id, framework_name, framework_snapshot, status, queue_state,
	result, progress, summary, error_message, result_url, framework_finalized,
	execution_mode, parallelism, preferred_machine_code, target_os_types, branch, git_commit, params, extra_cli_args,
	template_pre_clone_script, template_pre_clone_shell, template_pre_clone_status,
	template_pre_clone_done, template_pre_clone_executed_at, template_pre_clone_output,
	setup_script, setup_shell, setup_env, teardown_script, teardown_shell, teardown_env,
	retry_targets, coordinator_info, timeout_seconds, priority, total_cases, passed_cases, failed_cases, error_cases, skipped_cases,
	started_at, completed_at, created_at, updated_at
"#;

fn scan_framework_row(row: &PgRow) -> StoreResult<domain::Framework> {
    Ok(domain::Framework {
        name: row.try_get("name").map_err(map_pg_err)?,
        display_name: row.try_get("display_name").map_err(map_pg_err)?,
        description: row
            .try_get::<Option<String>, _>("description")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        is_active: row.try_get("is_active").map_err(map_pg_err)?,
        capabilities: decode_json(row.try_get("capabilities").map_err(map_pg_err)?),
        execution_spec: decode_json(row.try_get("execution_spec").map_err(map_pg_err)?),
        retry_config: decode_json(row.try_get("retry_config").map_err(map_pg_err)?),
        params: decode_json(row.try_get("params").map_err(map_pg_err)?),
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    })
}

fn scan_project_row(row: &PgRow) -> StoreResult<domain::Project> {
    Ok(domain::Project {
        id: row.try_get("id").map_err(map_pg_err)?,
        name: row.try_get("name").map_err(map_pg_err)?,
        description: row
            .try_get::<Option<String>, _>("description")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        repository: row
            .try_get::<Option<String>, _>("repository")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        project_types: decode_json(row.try_get("project_types").map_err(map_pg_err)?),
        framework_name: row.try_get("framework_name").map_err(map_pg_err)?,
        support_distributed: row.try_get("support_distributed").map_err(map_pg_err)?,
        require_failure_handling: row
            .try_get("require_failure_handling")
            .map_err(map_pg_err)?,
        automation_coverage: row.try_get("automation_coverage").map_err(map_pg_err)?,
        execution_spec_override: decode_json(
            row.try_get("execution_spec_override").map_err(map_pg_err)?,
        ),
        machine_codes: decode_json(row.try_get("machine_codes").map_err(map_pg_err)?),
        git_credential_id: row
            .try_get::<Option<String>, _>("git_credential_id")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    })
}

pub(crate) fn scan_machine_row(row: &PgRow) -> StoreResult<domain::Machine> {
    let mut m = domain::Machine {
        machine_code: row.try_get("machine_code").map_err(map_pg_err)?,
        name: row
            .try_get::<Option<String>, _>("name")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        description: row
            .try_get::<Option<String>, _>("description")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        hostname: row.try_get("hostname").map_err(map_pg_err)?,
        os_type: row.try_get("os_type").map_err(map_pg_err)?,
        os_raw: row
            .try_get::<Option<String>, _>("os_raw")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        arch: row.try_get("arch").map_err(map_pg_err)?,
        advertise_host: row.try_get("advertise_host").map_err(map_pg_err)?,
        api_port: row.try_get("api_port").map_err(map_pg_err)?,
        mac_address: row
            .try_get::<Option<String>, _>("mac_address")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        mac_addresses: decode_json(row.try_get("mac_addresses").map_err(map_pg_err)?),
        protocol_version: row.try_get("protocol_version").map_err(map_pg_err)?,
        agent_instance_id: row
            .try_get::<Option<String>, _>("agent_instance_id")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        agent_version: row
            .try_get::<Option<String>, _>("agent_version")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        agent_sync_version: row.try_get("agent_sync_version").map_err(map_pg_err)?,
        agent_status: row.try_get("agent_status").map_err(map_pg_err)?,
        execution_status: row.try_get("execution_status").map_err(map_pg_err)?,
        current_execution_id: row
            .try_get::<Option<String>, _>("current_execution_id")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        current_task_id: row
            .try_get::<Option<String>, _>("current_task_id")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        screen_available: row.try_get("screen_available").map_err(map_pg_err)?,
        screen_reason: row
            .try_get::<Option<String>, _>("screen_reason")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        resources: decode_json(row.try_get("resources").map_err(map_pg_err)?),
        resource_history: decode_json(row.try_get("resource_history").map_err(map_pg_err)?),
        last_heartbeat_at: row
            .try_get::<Option<DateTime<Utc>>, _>("last_heartbeat_at")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
        hci_cluster_id: row
            .try_get::<Option<String>, _>("hci_cluster_id")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        hci_vm_id: row
            .try_get::<Option<String>, _>("hci_vm_id")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        hci_vm_name: row
            .try_get::<Option<String>, _>("hci_vm_name")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        hci_power_policy: row
            .try_get::<Option<String>, _>("hci_power_policy")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        hci_power_state: row
            .try_get::<Option<String>, _>("hci_power_state")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        hci_vcpu: row.try_get("hci_vcpu").map_err(map_pg_err)?,
        hci_memory_mb: row.try_get("hci_memory_mb").map_err(map_pg_err)?,
        hci_power_updated_at: row.try_get("hci_power_updated_at").map_err(map_pg_err)?,
        hci_last_boot_at: row.try_get("hci_last_boot_at").map_err(map_pg_err)?,
        hci_idle_since: row.try_get("hci_idle_since").map_err(map_pg_err)?,
        hci_stopped_since: row.try_get("hci_stopped_since").map_err(map_pg_err)?,
        hci_boot_failures: row.try_get("hci_boot_failures").map_err(map_pg_err)?,
        hci_backoff_until: row.try_get("hci_backoff_until").map_err(map_pg_err)?,
        hci_last_error: row
            .try_get::<Option<String>, _>("hci_last_error")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        hci_console_active_until: row
            .try_get("hci_console_active_until")
            .map_err(map_pg_err)?,
        hci_template_id: row
            .try_get::<Option<String>, _>("hci_template_id")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        hci_is_cloned: row.try_get("hci_is_cloned").map_err(map_pg_err)?,
        hci_name_locked: row.try_get("hci_name_locked").map_err(map_pg_err)?,
        hci_clone_purpose: row
            .try_get::<Option<String>, _>("hci_clone_purpose")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        hci_auto_destroy_at: row.try_get("hci_auto_destroy_at").map_err(map_pg_err)?,
        ai_diag_session_id: row
            .try_get::<Option<String>, _>("ai_diag_session_id")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        ai_diag_acquired_at: row.try_get("ai_diag_acquired_at").map_err(map_pg_err)?,
        ai_diag_released_at: row.try_get("ai_diag_released_at").map_err(map_pg_err)?,
        ai_diag_idle_ttl_minutes: row
            .try_get::<Option<i32>, _>("ai_diag_idle_ttl_minutes")
            .map_err(map_pg_err)?
            .unwrap_or(0),
        ..Default::default()
    };
    m.hci_power_policy = m.effective_hci_power_policy().to_string();
    if m.hci_power_state.trim().is_empty() {
        m.hci_power_state = domain::HCI_POWER_UNKNOWN.to_string();
    }
    Ok(m)
}

fn scan_allocation_row(row: &PgRow) -> StoreResult<domain::Allocation> {
    Ok(domain::Allocation {
        id: row.try_get("id").map_err(map_pg_err)?,
        task_id: row.try_get("task_id").map_err(map_pg_err)?,
        machine_code: row.try_get("machine_code").map_err(map_pg_err)?,
        role: row.try_get("role").map_err(map_pg_err)?,
        status: row.try_get("status").map_err(map_pg_err)?,
        agent_url: row
            .try_get::<Option<String>, _>("agent_url")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        batches_completed: row.try_get("batches_completed").map_err(map_pg_err)?,
        failure_reason: row
            .try_get::<Option<String>, _>("failure_reason")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        allocated_at: row.try_get("allocated_at").map_err(map_pg_err)?,
        joined_at: row.try_get("joined_at").map_err(map_pg_err)?,
        released_at: row.try_get("released_at").map_err(map_pg_err)?,
    })
}

pub(crate) fn scan_task_row(row: &PgRow) -> StoreResult<domain::Task> {
    Ok(domain::Task {
        id: row.try_get("id").map_err(map_pg_err)?,
        name: row.try_get("name").map_err(map_pg_err)?,
        description: row
            .try_get::<Option<String>, _>("description")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        template_id: row
            .try_get::<Option<String>, _>("template_id")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        project_id: row.try_get("project_id").map_err(map_pg_err)?,
        framework_name: row.try_get("framework_name").map_err(map_pg_err)?,
        framework_snapshot: decode_json(row.try_get("framework_snapshot").map_err(map_pg_err)?),
        status: row.try_get("status").map_err(map_pg_err)?,
        queue_state: row.try_get("queue_state").map_err(map_pg_err)?,
        result: row
            .try_get::<Option<String>, _>("result")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        progress: row.try_get("progress").map_err(map_pg_err)?,
        summary: row
            .try_get::<Option<String>, _>("summary")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        error_message: row
            .try_get::<Option<String>, _>("error_message")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        result_url: row
            .try_get::<Option<String>, _>("result_url")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        framework_finalized: row.try_get("framework_finalized").map_err(map_pg_err)?,
        execution_mode: row.try_get("execution_mode").map_err(map_pg_err)?,
        parallelism: row.try_get("parallelism").map_err(map_pg_err)?,
        preferred_machine_code: row
            .try_get::<Option<String>, _>("preferred_machine_code")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        target_os_types: decode_json(row.try_get("target_os_types").map_err(map_pg_err)?),
        branch: row
            .try_get::<Option<String>, _>("branch")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        git_commit: row
            .try_get::<Option<String>, _>("git_commit")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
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
        template_pre_clone_status: row
            .try_get::<Option<String>, _>("template_pre_clone_status")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        template_pre_clone_done: row
            .try_get::<Option<bool>, _>("template_pre_clone_done")
            .map_err(map_pg_err)?
            .unwrap_or(false),
        template_pre_clone_executed_at: row
            .try_get("template_pre_clone_executed_at")
            .map_err(map_pg_err)?,
        template_pre_clone_output: row
            .try_get::<Option<String>, _>("template_pre_clone_output")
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
        retry_targets: decode_json(row.try_get("retry_targets").map_err(map_pg_err)?),
        coordinator_info: decode_json(row.try_get("coordinator_info").map_err(map_pg_err)?),
        timeout_seconds: row.try_get("timeout_seconds").map_err(map_pg_err)?,
        priority: row.try_get("priority").map_err(map_pg_err)?,
        total_cases: row.try_get("total_cases").map_err(map_pg_err)?,
        passed_cases: row.try_get("passed_cases").map_err(map_pg_err)?,
        failed_cases: row.try_get("failed_cases").map_err(map_pg_err)?,
        error_cases: row.try_get("error_cases").map_err(map_pg_err)?,
        skipped_cases: row.try_get("skipped_cases").map_err(map_pg_err)?,
        started_at: row.try_get("started_at").map_err(map_pg_err)?,
        completed_at: row.try_get("completed_at").map_err(map_pg_err)?,
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    })
}

#[async_trait]
impl Store for PostgresStore {
    // --- Frameworks ---

    async fn create_framework(&self, mut fw: domain::Framework) -> StoreResult<domain::Framework> {
        fw.name = fw.name.trim().to_ascii_lowercase();
        let row = sqlx::query(
            r#"
            INSERT INTO frameworks (name, display_name, description, is_active, capabilities, execution_spec, retry_config, params)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&fw.name)
        .bind(&fw.display_name)
        .bind(&fw.description)
        .bind(fw.is_active)
        .bind(Json(to_json_value(&fw.capabilities)))
        .bind(Json(to_json_value(&fw.execution_spec)))
        .bind(Json(to_json_value(&fw.retry_config)))
        .bind(Json(to_json_value(&fw.params)))
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        fw.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        fw.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(fw)
    }

    async fn update_framework(&self, mut fw: domain::Framework) -> StoreResult<domain::Framework> {
        fw.name = fw.name.trim().to_ascii_lowercase();
        let row = sqlx::query(
            r#"
            UPDATE frameworks
            SET display_name = $2, description = $3, is_active = $4,
                capabilities = $5, execution_spec = $6, retry_config = $7, params = $8,
                updated_at = NOW()
            WHERE name = $1
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&fw.name)
        .bind(&fw.display_name)
        .bind(&fw.description)
        .bind(fw.is_active)
        .bind(Json(to_json_value(&fw.capabilities)))
        .bind(Json(to_json_value(&fw.execution_spec)))
        .bind(Json(to_json_value(&fw.retry_config)))
        .bind(Json(to_json_value(&fw.params)))
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        fw.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        fw.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(fw)
    }

    async fn get_framework(&self, name: &str) -> StoreResult<domain::Framework> {
        let row = sqlx::query(
            r#"
            SELECT name, display_name, description, is_active, capabilities, execution_spec, retry_config, params, created_at, updated_at
            FROM frameworks WHERE name = $1
            "#,
        )
        .bind(name.trim().to_ascii_lowercase())
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_framework_row(&row)
    }

    async fn list_frameworks(&self) -> StoreResult<Vec<domain::Framework>> {
        let rows = sqlx::query(
            r#"
            SELECT name, display_name, description, is_active, capabilities, execution_spec, retry_config, params, created_at, updated_at
            FROM frameworks ORDER BY name ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        rows.iter().map(scan_framework_row).collect()
    }

    async fn delete_framework(&self, name: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM frameworks WHERE name = $1")
            .bind(name.trim().to_ascii_lowercase())
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    // --- Projects ---

    async fn create_project(&self, mut proj: domain::Project) -> StoreResult<domain::Project> {
        let mut clean_codes = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for raw in &proj.machine_codes {
            let c = raw.trim();
            if !c.is_empty() && seen.insert(c.to_string()) {
                clean_codes.push(c.to_string());
            }
        }
        proj.machine_codes = clean_codes;

        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let row = sqlx::query(
            r#"
            INSERT INTO projects (id, name, description, repository, project_types, framework_name, support_distributed, require_failure_handling, automation_coverage, execution_spec_override, machine_codes, git_credential_id)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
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

    async fn update_project(&self, proj: domain::Project) -> StoreResult<domain::Project> {
        self.pg_update_project_fields(proj, true).await
    }

    async fn update_project_fields(
        &self,
        proj: domain::Project,
        sync_machine_codes: bool,
    ) -> StoreResult<domain::Project> {
        self.pg_update_project_fields(proj, sync_machine_codes)
            .await
    }

    async fn delete_project(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_project(id).await
    }

    async fn get_project(&self, id: &str) -> StoreResult<domain::Project> {
        let row = sqlx::query(
            r#"
            SELECT p.id, p.name, p.description, p.repository, p.project_types, p.framework_name,
                   p.support_distributed, p.require_failure_handling, p.automation_coverage,
                   p.execution_spec_override, p.machine_codes, p.git_credential_id,
                   p.created_at, p.updated_at,
                   COALESCE(pm.codes, ARRAY[]::text[]) AS pm_codes
            FROM projects p
            LEFT JOIN (
                SELECT project_id, ARRAY_AGG(machine_code ORDER BY machine_code) AS codes
                FROM project_machines
                GROUP BY project_id
            ) pm ON pm.project_id = p.id
            WHERE p.id = $1
            "#,
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        let mut proj = scan_project_row(&row)?;
        let pm_codes: Vec<String> = row.try_get("pm_codes").unwrap_or_default();
        merge_snapshot_codes(&mut proj.machine_codes, pm_codes);
        Ok(proj)
    }

    async fn list_projects(&self) -> StoreResult<Vec<domain::Project>> {
        let rows = sqlx::query(
            r#"
            SELECT p.id, p.name, p.description, p.repository, p.project_types, p.framework_name,
                   p.support_distributed, p.require_failure_handling, p.automation_coverage,
                   p.execution_spec_override, p.machine_codes, p.git_credential_id,
                   p.created_at, p.updated_at,
                   COALESCE(pm.codes, ARRAY[]::text[]) AS pm_codes
            FROM projects p
            LEFT JOIN (
                SELECT project_id, ARRAY_AGG(machine_code ORDER BY machine_code) AS codes
                FROM project_machines
                GROUP BY project_id
            ) pm ON pm.project_id = p.id
            ORDER BY p.name ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            let mut proj = scan_project_row(row)?;
            let pm_codes: Vec<String> = row.try_get("pm_codes").unwrap_or_default();
            merge_snapshot_codes(&mut proj.machine_codes, pm_codes);
            out.push(proj);
        }
        Ok(out)
    }

    // --- Machines & Favorites ---

    async fn upsert_machine(&self, mut m: domain::Machine) -> StoreResult<domain::Machine> {
        let policy = m.effective_hci_power_policy().to_string();
        let power_state = if m.hci_power_state.trim().is_empty() {
            domain::HCI_POWER_UNKNOWN.to_string()
        } else {
            m.hci_power_state.trim().to_string()
        };
        let row = sqlx::query(
            r#"
            INSERT INTO machines (
                machine_code, name, description, hostname, os_type, os_raw, arch, advertise_host, api_port,
                mac_address, mac_addresses,
                protocol_version, agent_instance_id, agent_version, agent_sync_version,
                agent_status, execution_status, current_execution_id, current_task_id,
                screen_available, screen_reason, resources, resource_history, last_heartbeat_at,
                hci_cluster_id, hci_vm_id, hci_vm_name, hci_power_policy, hci_power_state,
                hci_vcpu, hci_memory_mb, hci_power_updated_at, hci_last_boot_at,
                hci_idle_since, hci_stopped_since, hci_boot_failures, hci_backoff_until,
                hci_last_error, hci_console_active_until, hci_template_id, hci_is_cloned, hci_name_locked,
                hci_clone_purpose, hci_auto_destroy_at,
                ai_diag_session_id, ai_diag_acquired_at, ai_diag_released_at, ai_diag_idle_ttl_minutes
            ) VALUES (
                $1,$2,$3,$4,$5,$6,$7,$8,$9,
                $10,$11,
                $12,$13,$14,$15,
                $16,$17,$18,$19,
                $20,$21,$22,$23,$24,
                $25,$26,$27,$28,$29,
                $30,$31,$32,$33,
                $34,$35,$36,$37,
                $38,$39,$40,$41,$42,
                $43,$44,
                $45,$46,$47,$48
            )
            ON CONFLICT (machine_code) DO UPDATE SET
                name = EXCLUDED.name,
                description = EXCLUDED.description,
                hostname = EXCLUDED.hostname,
                os_type = EXCLUDED.os_type,
                os_raw = EXCLUDED.os_raw,
                arch = EXCLUDED.arch,
                advertise_host = EXCLUDED.advertise_host,
                api_port = EXCLUDED.api_port,
                mac_address = EXCLUDED.mac_address,
                mac_addresses = EXCLUDED.mac_addresses,
                protocol_version = EXCLUDED.protocol_version,
                agent_instance_id = EXCLUDED.agent_instance_id,
                agent_version = EXCLUDED.agent_version,
                agent_sync_version = GREATEST(machines.agent_sync_version, EXCLUDED.agent_sync_version),
                agent_status = EXCLUDED.agent_status,
                execution_status = EXCLUDED.execution_status,
                current_execution_id = EXCLUDED.current_execution_id,
                current_task_id = EXCLUDED.current_task_id,
                screen_available = EXCLUDED.screen_available,
                screen_reason = EXCLUDED.screen_reason,
                resources = EXCLUDED.resources,
                resource_history = EXCLUDED.resource_history,
                last_heartbeat_at = GREATEST(machines.last_heartbeat_at, EXCLUDED.last_heartbeat_at),
                hci_cluster_id = EXCLUDED.hci_cluster_id,
                hci_vm_id = EXCLUDED.hci_vm_id,
                hci_vm_name = EXCLUDED.hci_vm_name,
                hci_power_policy = EXCLUDED.hci_power_policy,
                hci_power_state = EXCLUDED.hci_power_state,
                hci_vcpu = EXCLUDED.hci_vcpu,
                hci_memory_mb = EXCLUDED.hci_memory_mb,
                hci_power_updated_at = EXCLUDED.hci_power_updated_at,
                hci_last_boot_at = EXCLUDED.hci_last_boot_at,
                hci_idle_since = EXCLUDED.hci_idle_since,
                hci_stopped_since = EXCLUDED.hci_stopped_since,
                hci_boot_failures = EXCLUDED.hci_boot_failures,
                hci_backoff_until = EXCLUDED.hci_backoff_until,
                hci_last_error = EXCLUDED.hci_last_error,
                hci_console_active_until = EXCLUDED.hci_console_active_until,
                hci_template_id = EXCLUDED.hci_template_id,
                hci_is_cloned = EXCLUDED.hci_is_cloned,
                hci_name_locked = EXCLUDED.hci_name_locked,
                hci_clone_purpose = EXCLUDED.hci_clone_purpose,
                hci_auto_destroy_at = EXCLUDED.hci_auto_destroy_at,
                ai_diag_session_id = EXCLUDED.ai_diag_session_id,
                ai_diag_acquired_at = EXCLUDED.ai_diag_acquired_at,
                ai_diag_released_at = EXCLUDED.ai_diag_released_at,
                ai_diag_idle_ttl_minutes = EXCLUDED.ai_diag_idle_ttl_minutes,
                updated_at = NOW()
            RETURNING updated_at
            "#,
        )
        .bind(&m.machine_code)
        .bind(&m.name)
        .bind(&m.description)
        .bind(&m.hostname)
        .bind(&m.os_type)
        .bind(&m.os_raw)
        .bind(&m.arch)
        .bind(&m.advertise_host)
        .bind(m.api_port)
        .bind(&m.mac_address)
        .bind(Json(to_json_value(&m.mac_addresses)))
        .bind(m.protocol_version)
        .bind(&m.agent_instance_id)
        .bind(&m.agent_version)
        .bind(m.agent_sync_version)
        .bind(&m.agent_status)
        .bind(&m.execution_status)
        .bind(&m.current_execution_id)
        .bind(&m.current_task_id)
        .bind(m.screen_available)
        .bind(&m.screen_reason)
        .bind(Json(to_json_value(&m.resources)))
        .bind(Json(to_json_value(&m.resource_history)))
        .bind(m.last_heartbeat_at)
        .bind(nullable_text(&m.hci_cluster_id))
        .bind(&m.hci_vm_id)
        .bind(&m.hci_vm_name)
        .bind(&policy)
        .bind(&power_state)
        .bind(m.hci_vcpu)
        .bind(m.hci_memory_mb)
        .bind(m.hci_power_updated_at)
        .bind(m.hci_last_boot_at)
        .bind(m.hci_idle_since)
        .bind(m.hci_stopped_since)
        .bind(m.hci_boot_failures)
        .bind(m.hci_backoff_until)
        .bind(&m.hci_last_error)
        .bind(m.hci_console_active_until)
        .bind(&m.hci_template_id)
        .bind(m.hci_is_cloned)
        .bind(m.hci_name_locked)
        .bind(&m.hci_clone_purpose)
        .bind(m.hci_auto_destroy_at)
        .bind(&m.ai_diag_session_id)
        .bind(m.ai_diag_acquired_at)
        .bind(m.ai_diag_released_at)
        .bind(m.ai_diag_idle_ttl_minutes)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        m.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        m.hci_power_policy = policy;
        m.hci_power_state = power_state;
        Ok(m)
    }

    async fn upsert_machine_agent_heartbeat(
        &self,
        m: domain::Machine,
        is_register: bool,
    ) -> StoreResult<domain::Machine> {
        self.pg_upsert_machine_agent_heartbeat(m, is_register).await
    }

    async fn update_machine_metadata(
        &self,
        machine_code: &str,
        patch: MachineMetadataPatch,
    ) -> StoreResult<domain::Machine> {
        self.pg_update_machine_metadata(machine_code, patch).await
    }

    async fn update_machine_execution_state(
        &self,
        machine_code: &str,
        patch: MachineExecutionPatch,
    ) -> StoreResult<bool> {
        self.pg_update_machine_execution_state(machine_code, patch)
            .await
    }

    async fn acquire_ai_diagnostic_lease(
        &self,
        machine_code: &str,
        lease: MachineAiLeaseAcquire,
    ) -> StoreResult<AiLeaseAcquireResult> {
        self.pg_acquire_ai_diagnostic_lease(machine_code, lease)
            .await
    }

    async fn rollback_ai_diagnostic_lease(
        &self,
        machine_code: &str,
        rollback: MachineAiLeaseRollback,
    ) -> StoreResult<()> {
        self.pg_rollback_ai_diagnostic_lease(machine_code, rollback)
            .await
    }

    async fn release_ai_diagnostic_lease(
        &self,
        machine_code: &str,
        release: MachineAiLeaseRelease,
    ) -> StoreResult<AiLeaseReleaseResult> {
        self.pg_release_ai_diagnostic_lease(machine_code, release)
            .await
    }

    async fn update_machine_console_activity(
        &self,
        machine_code: &str,
        active_until: Option<DateTime<Utc>>,
    ) -> StoreResult<()> {
        self.pg_update_machine_console_activity(machine_code, active_until)
            .await
    }

    async fn update_machine_hci_state(
        &self,
        machine_code: &str,
        patch: MachineHciStatePatch,
    ) -> StoreResult<domain::Machine> {
        self.pg_update_machine_hci_state(machine_code, patch).await
    }

    async fn get_machine(&self, machine_code: &str) -> StoreResult<domain::Machine> {
        let sql = format!("SELECT {MACHINE_SELECT_COLUMNS} FROM machines WHERE machine_code = $1");
        let row = sqlx::query(&sql)
            .bind(machine_code)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        scan_machine_row(&row)
    }

    async fn list_machines(&self) -> StoreResult<Vec<domain::Machine>> {
        let sql =
            format!("SELECT {MACHINE_SELECT_COLUMNS} FROM machines ORDER BY machine_code ASC");
        let rows = sqlx::query(&sql)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(scan_machine_row).collect()
    }

    async fn delete_machine(&self, machine_code: &str) -> StoreResult<()> {
        self.pg_delete_machine(machine_code).await
    }

    async fn set_machine_projects(
        &self,
        machine_code: &str,
        project_ids: &[String],
    ) -> StoreResult<()> {
        self.pg_set_machine_projects(machine_code, project_ids)
            .await
    }

    async fn add_machine_projects(
        &self,
        machine_code: &str,
        project_ids: &[String],
    ) -> StoreResult<()> {
        self.pg_add_machine_projects(machine_code, project_ids)
            .await
    }

    async fn remove_machine_projects(
        &self,
        machine_code: &str,
        project_ids: &[String],
    ) -> StoreResult<()> {
        self.pg_remove_machine_projects(machine_code, project_ids)
            .await
    }

    async fn list_machine_project_map(&self) -> StoreResult<HashMap<String, Vec<String>>> {
        self.pg_list_machine_project_map().await
    }

    async fn list_tasks_by_machine(
        &self,
        machine_code: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::Task>> {
        self.pg_list_tasks_by_machine(machine_code, limit).await
    }

    async fn list_favorite_machine_codes(&self, user_id: &str) -> StoreResult<Vec<String>> {
        self.pg_list_favorite_machine_codes(user_id).await
    }

    async fn add_favorite_machine(&self, user_id: &str, machine_code: &str) -> StoreResult<()> {
        self.pg_add_favorite_machine(user_id, machine_code).await
    }

    async fn remove_favorite_machine(&self, user_id: &str, machine_code: &str) -> StoreResult<()> {
        self.pg_remove_favorite_machine(user_id, machine_code).await
    }

    // --- HCI Clusters & Power Ops ---

    async fn create_hci_cluster(
        &self,
        cluster: domain::HCICluster,
    ) -> StoreResult<domain::HCICluster> {
        self.pg_create_hci_cluster(cluster).await
    }

    async fn update_hci_cluster(
        &self,
        cluster: domain::HCICluster,
    ) -> StoreResult<domain::HCICluster> {
        self.pg_update_hci_cluster(cluster).await
    }

    async fn update_hci_cluster_sync_state(
        &self,
        id: &str,
        capacity_snapshot: Option<domain::HCICapacitySnapshot>,
        update_capacity: bool,
        last_synced_at: Option<chrono::DateTime<chrono::Utc>>,
        last_error: String,
    ) -> StoreResult<()> {
        self.pg_update_hci_cluster_sync_state(
            id,
            capacity_snapshot,
            update_capacity,
            last_synced_at,
            last_error,
        )
        .await
    }

    async fn get_hci_cluster(&self, id: &str) -> StoreResult<domain::HCICluster> {
        self.pg_get_hci_cluster(id).await
    }

    async fn list_hci_clusters(&self) -> StoreResult<Vec<domain::HCICluster>> {
        self.pg_list_hci_clusters().await
    }

    async fn delete_hci_cluster(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_hci_cluster(id).await
    }

    async fn create_hci_power_operation(
        &self,
        op: domain::HCIPowerOperation,
    ) -> StoreResult<domain::HCIPowerOperation> {
        self.pg_create_hci_power_operation(op).await
    }

    async fn update_hci_power_operation(&self, op: domain::HCIPowerOperation) -> StoreResult<()> {
        self.pg_update_hci_power_operation(op).await
    }

    async fn get_hci_power_operation(&self, id: &str) -> StoreResult<domain::HCIPowerOperation> {
        self.pg_get_hci_power_operation(id).await
    }

    async fn list_hci_power_operations(
        &self,
        cluster_id: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::HCIPowerOperation>> {
        self.pg_list_hci_power_operations(cluster_id, limit).await
    }

    async fn list_active_hci_power_operations(
        &self,
    ) -> StoreResult<Vec<domain::HCIPowerOperation>> {
        self.pg_list_active_hci_power_operations().await
    }

    async fn create_hci_vm_template(
        &self,
        tpl: domain::HCIVmTemplate,
    ) -> StoreResult<domain::HCIVmTemplate> {
        self.pg_create_hci_vm_template(tpl).await
    }

    async fn update_hci_vm_template(
        &self,
        tpl: domain::HCIVmTemplate,
    ) -> StoreResult<domain::HCIVmTemplate> {
        self.pg_update_hci_vm_template(tpl).await
    }

    async fn get_hci_vm_template(&self, id: &str) -> StoreResult<domain::HCIVmTemplate> {
        self.pg_get_hci_vm_template(id).await
    }

    async fn list_hci_vm_templates(
        &self,
        cluster_id: &str,
    ) -> StoreResult<Vec<domain::HCIVmTemplate>> {
        self.pg_list_hci_vm_templates(cluster_id).await
    }

    async fn delete_hci_vm_template(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_hci_vm_template(id).await
    }

    async fn create_hci_clone_operation(
        &self,
        op: domain::HCICloneOperation,
    ) -> StoreResult<domain::HCICloneOperation> {
        self.pg_create_hci_clone_operation(op).await
    }

    async fn update_hci_clone_operation(&self, op: domain::HCICloneOperation) -> StoreResult<()> {
        self.pg_update_hci_clone_operation(op).await
    }

    async fn get_hci_clone_operation(&self, id: &str) -> StoreResult<domain::HCICloneOperation> {
        self.pg_get_hci_clone_operation(id).await
    }

    async fn list_hci_clone_operations(
        &self,
        cluster_id: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::HCICloneOperation>> {
        self.pg_list_hci_clone_operations(cluster_id, limit).await
    }

    async fn list_hci_clone_operations_by_task(
        &self,
        task_id: &str,
    ) -> StoreResult<Vec<domain::HCICloneOperation>> {
        self.pg_list_hci_clone_operations_by_task(task_id).await
    }

    async fn list_active_hci_clone_operations(
        &self,
    ) -> StoreResult<Vec<domain::HCICloneOperation>> {
        self.pg_list_active_hci_clone_operations().await
    }

    // --- System Alerts ---

    async fn upsert_system_alert(
        &self,
        alert: domain::SystemAlert,
    ) -> StoreResult<domain::SystemAlert> {
        self.pg_upsert_system_alert(alert).await
    }

    async fn get_system_alert(&self, id: &str) -> StoreResult<domain::SystemAlert> {
        self.pg_get_system_alert(id).await
    }

    async fn list_system_alerts(
        &self,
        status: &str,
        source: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::SystemAlert>> {
        self.pg_list_system_alerts(status, source, limit).await
    }

    async fn resolve_system_alert(
        &self,
        id: &str,
        resolved_by: &str,
    ) -> StoreResult<domain::SystemAlert> {
        self.pg_resolve_system_alert(id, resolved_by).await
    }

    async fn resolve_system_alerts_batch(
        &self,
        ids: &[String],
        resolved_by: &str,
    ) -> StoreResult<usize> {
        self.pg_resolve_system_alerts_batch(ids, resolved_by).await
    }

    async fn count_open_system_alerts(&self) -> StoreResult<usize> {
        self.pg_count_open_system_alerts().await
    }

    // --- Allocations ---

    async fn create_allocation(
        &self,
        alloc: domain::Allocation,
    ) -> StoreResult<domain::Allocation> {
        let is_active = matches!(
            alloc.status.as_str(),
            "allocated" | "preparing" | "running" | "releasing"
        );
        if is_active {
            let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
            let task_status: String =
                sqlx::query_scalar("SELECT status FROM tasks WHERE id = $1 FOR SHARE")
                    .bind(&alloc.task_id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(map_pg_err)?;
            if domain::is_terminal_task_status(&task_status) {
                return Err(StoreError::Conflict);
            }
            sqlx::query(
                r#"
                INSERT INTO task_machine_allocations (id, task_id, machine_code, role, status, agent_url, batches_completed, failure_reason, allocated_at)
                VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
                "#,
            )
            .bind(&alloc.id)
            .bind(&alloc.task_id)
            .bind(&alloc.machine_code)
            .bind(&alloc.role)
            .bind(&alloc.status)
            .bind(&alloc.agent_url)
            .bind(alloc.batches_completed)
            .bind(&alloc.failure_reason)
            .bind(alloc.allocated_at)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
            tx.commit().await.map_err(map_pg_err)?;
            return Ok(alloc);
        }

        sqlx::query(
            r#"
            INSERT INTO task_machine_allocations (id, task_id, machine_code, role, status, agent_url, batches_completed, failure_reason, allocated_at)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
            "#,
        )
        .bind(&alloc.id)
        .bind(&alloc.task_id)
        .bind(&alloc.machine_code)
        .bind(&alloc.role)
        .bind(&alloc.status)
        .bind(&alloc.agent_url)
        .bind(alloc.batches_completed)
        .bind(&alloc.failure_reason)
        .bind(alloc.allocated_at)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        Ok(alloc)
    }

    async fn get_allocation(&self, id: &str) -> StoreResult<domain::Allocation> {
        let row = sqlx::query(
            r#"
            SELECT id, task_id, machine_code, role, status, agent_url, batches_completed, failure_reason, allocated_at, joined_at, released_at
            FROM task_machine_allocations WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_allocation_row(&row)
    }

    async fn update_allocation(&self, alloc: domain::Allocation) -> StoreResult<()> {
        let res = sqlx::query(
            r#"
            UPDATE task_machine_allocations
            SET status = $2, batches_completed = $3, failure_reason = $4, joined_at = $5, released_at = $6, updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(&alloc.id)
        .bind(&alloc.status)
        .bind(alloc.batches_completed)
        .bind(&alloc.failure_reason)
        .bind(alloc.joined_at)
        .bind(alloc.released_at)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    async fn list_allocations_by_task(
        &self,
        task_id: &str,
    ) -> StoreResult<Vec<domain::Allocation>> {
        let rows = sqlx::query(
            r#"
            SELECT id, task_id, machine_code, role, status, agent_url, batches_completed, failure_reason, allocated_at, joined_at, released_at
            FROM task_machine_allocations WHERE task_id = $1 ORDER BY allocated_at ASC
            "#,
        )
        .bind(task_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        rows.iter().map(scan_allocation_row).collect()
    }

    async fn list_allocations_by_tasks(
        &self,
        task_ids: &[String],
    ) -> StoreResult<Vec<domain::Allocation>> {
        if task_ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows = sqlx::query(
            r#"
            SELECT id, task_id, machine_code, role, status, agent_url, batches_completed, failure_reason, allocated_at, joined_at, released_at
            FROM task_machine_allocations WHERE task_id = ANY($1) ORDER BY allocated_at ASC
            "#,
        )
        .bind(task_ids)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        rows.iter().map(scan_allocation_row).collect()
    }

    async fn list_active_allocations(&self) -> StoreResult<Vec<domain::Allocation>> {
        let rows = sqlx::query(
            r#"
            SELECT id, task_id, machine_code, role, status, agent_url, batches_completed, failure_reason, allocated_at, joined_at, released_at
            FROM task_machine_allocations WHERE status IN ('allocated','preparing','running','releasing') ORDER BY allocated_at ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        rows.iter().map(scan_allocation_row).collect()
    }

    // --- Tasks, Cases & PostgreSQL SKIP LOCKED xrun Queue ---

    async fn create_task(&self, mut task: domain::Task) -> StoreResult<domain::Task> {
        let row = sqlx::query(
            r#"
            INSERT INTO tasks (
                id, name, description, template_id, project_id, framework_name, framework_snapshot, status, queue_state,
                result, progress, summary, error_message, result_url, framework_finalized,
                execution_mode, parallelism, preferred_machine_code, target_os_types, branch, git_commit, params, extra_cli_args,
                template_pre_clone_script, template_pre_clone_shell,
                setup_script, setup_shell, setup_env, teardown_script, teardown_shell, teardown_env,
                retry_targets, coordinator_info, timeout_seconds, priority
            ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,$25,$26,$27,$28,$29,$30,$31,$32,$33,$34,$35)
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&task.id)
        .bind(&task.name)
        .bind(&task.description)
        .bind(&task.template_id)
        .bind(&task.project_id)
        .bind(&task.framework_name)
        .bind(Json(to_json_value(&task.framework_snapshot)))
        .bind(&task.status)
        .bind(&task.queue_state)
        .bind(&task.result)
        .bind(task.progress)
        .bind(&task.summary)
        .bind(&task.error_message)
        .bind(&task.result_url)
        .bind(task.framework_finalized)
        .bind(&task.execution_mode)
        .bind(task.parallelism)
        .bind(&task.preferred_machine_code)
        .bind(Json(to_json_value(&task.target_os_types)))
        .bind(&task.branch)
        .bind(&task.git_commit)
        .bind(Json(to_json_value(&task.params)))
        .bind(&task.extra_cli_args)
        .bind(&task.template_pre_clone_script)
        .bind(&task.template_pre_clone_shell)
        .bind(&task.setup_script)
        .bind(&task.setup_shell)
        .bind(Json(to_json_value(&task.setup_env)))
        .bind(&task.teardown_script)
        .bind(&task.teardown_shell)
        .bind(Json(to_json_value(&task.teardown_env)))
        .bind(Json(to_json_value(&task.retry_targets)))
        .bind(Json(to_json_value(&task.coordinator_info)))
        .bind(task.timeout_seconds)
        .bind(task.priority)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        task.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        task.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(task)
    }

    async fn get_task(&self, id: &str) -> StoreResult<domain::Task> {
        let sql = format!("SELECT {TASK_SELECT_COLUMNS} FROM tasks WHERE id = $1");
        let row = sqlx::query(&sql)
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        scan_task_row(&row)
    }

    async fn update_task(&self, task: domain::Task) -> StoreResult<()> {
        let incoming_rank = domain::task_status_rank(&task.status);
        if incoming_rank < 0 {
            return Err(StoreError::Conflict);
        }
        let res = sqlx::query(
            r#"
            UPDATE tasks
            SET status = $2,
                queue_state = $3,
                result = $4,
                progress = $5,
                summary = $6,
                error_message = $7,
                result_url = CASE WHEN TRIM($8) <> '' THEN $8 ELSE result_url END,
                framework_finalized = (framework_finalized OR $9),
                coordinator_info = $10,
                total_cases = $11,
                passed_cases = $12,
                failed_cases = $13,
                error_cases = $14,
                skipped_cases = $15,
                started_at = COALESCE(started_at, $16),
                completed_at = COALESCE(completed_at, $17),
                updated_at = NOW()
            WHERE id = $1
              AND status NOT IN ('completed', 'failed', 'error', 'cancelled', 'timeout')
              AND $18 >= (
                  CASE LOWER(TRIM(status))
                      WHEN 'queued' THEN 0
                      WHEN 'preparing' THEN 1
                      WHEN 'collecting' THEN 2
                      WHEN 'running' THEN 3
                      WHEN 'aggregating' THEN 4
                      WHEN 'completed' THEN 5
                      WHEN 'failed' THEN 5
                      WHEN 'error' THEN 5
                      WHEN 'cancelled' THEN 5
                      WHEN 'timeout' THEN 5
                      ELSE 0
                  END
              )
            "#,
        )
        .bind(&task.id)
        .bind(&task.status)
        .bind(&task.queue_state)
        .bind(&task.result)
        .bind(task.progress)
        .bind(&task.summary)
        .bind(&task.error_message)
        .bind(&task.result_url)
        .bind(task.framework_finalized)
        .bind(Json(to_json_value(&task.coordinator_info)))
        .bind(task.total_cases)
        .bind(task.passed_cases)
        .bind(task.failed_cases)
        .bind(task.error_cases)
        .bind(task.skipped_cases)
        .bind(task.started_at)
        .bind(task.completed_at)
        .bind(incoming_rank)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            let exists: Option<i32> = sqlx::query_scalar("SELECT 1 FROM tasks WHERE id = $1")
                .bind(&task.id)
                .fetch_optional(&self.pool)
                .await
                .map_err(map_pg_err)?;
            return if exists.is_some() {
                Err(StoreError::Conflict)
            } else {
                Err(StoreError::NotFound)
            };
        }
        Ok(())
    }

    async fn update_task_result_url(&self, task_id: &str, result_url: &str) -> StoreResult<()> {
        let res = sqlx::query("UPDATE tasks SET result_url = $2, updated_at = NOW() WHERE id = $1")
            .bind(task_id)
            .bind(result_url.trim())
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    async fn update_task_case_progress(
        &self,
        task_id: &str,
        summary: &domain::TaskCaseSummary,
        promote_to_running: bool,
    ) -> StoreResult<()> {
        let res = sqlx::query(
            r#"
            UPDATE tasks
            SET total_cases = $2,
                passed_cases = $3,
                failed_cases = $4,
                error_cases = $5,
                skipped_cases = $6,
                progress = $7,
                status = CASE
                    WHEN $8 AND status IN ('queued', 'preparing', 'collecting') THEN 'running'
                    ELSE status
                END,
                started_at = CASE
                    WHEN $8 AND status IN ('queued', 'preparing', 'collecting') THEN COALESCE(started_at, NOW())
                    ELSE started_at
                END,
                updated_at = NOW()
            WHERE id = $1
              AND status NOT IN ('completed', 'failed', 'error', 'cancelled', 'timeout')
            "#,
        )
        .bind(task_id)
        .bind(summary.total)
        .bind(summary.passed)
        .bind(summary.failed)
        .bind(summary.errored)
        .bind(summary.skipped)
        .bind(summary.progress())
        .bind(promote_to_running)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            let exists: Option<i32> = sqlx::query_scalar("SELECT 1 FROM tasks WHERE id = $1")
                .bind(task_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(map_pg_err)?;
            return if exists.is_some() {
                Err(StoreError::Conflict)
            } else {
                Err(StoreError::NotFound)
            };
        }
        Ok(())
    }

    async fn update_task_coordinator_info(
        &self,
        task_id: &str,
        info: &domain::CoordinatorInfo,
    ) -> StoreResult<()> {
        let res = sqlx::query(
            r#"
            UPDATE tasks
            SET coordinator_info = $2, updated_at = NOW()
            WHERE id = $1
              AND status NOT IN ('completed', 'failed', 'error', 'cancelled', 'timeout')
            "#,
        )
        .bind(task_id)
        .bind(Json(to_json_value(info)))
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            let exists: Option<i32> = sqlx::query_scalar("SELECT 1 FROM tasks WHERE id = $1")
                .bind(task_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(map_pg_err)?;
            return if exists.is_some() {
                Err(StoreError::Conflict)
            } else {
                Err(StoreError::NotFound)
            };
        }
        Ok(())
    }

    async fn update_task_template_pre_clone(
        &self,
        task_id: &str,
        status: &str,
        done: bool,
        executed_at: Option<DateTime<Utc>>,
        output: &str,
    ) -> StoreResult<()> {
        let res = sqlx::query(
            r#"
            UPDATE tasks
            SET template_pre_clone_status = $2,
                template_pre_clone_done = (template_pre_clone_done OR $3),
                template_pre_clone_executed_at = COALESCE($4, template_pre_clone_executed_at),
                template_pre_clone_output = $5,
                updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(task_id)
        .bind(status)
        .bind(done)
        .bind(executed_at)
        .bind(output)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    async fn update_task_git_commit(&self, task_id: &str, git_commit: &str) -> StoreResult<bool> {
        let norm = domain::normalize_git_commit(git_commit);
        if norm.is_empty() {
            return Ok(false);
        }
        let res = sqlx::query(
            r#"
            UPDATE tasks
            SET git_commit = $2, updated_at = NOW()
            WHERE id = $1 AND git_commit = ''
            "#,
        )
        .bind(task_id)
        .bind(&norm)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        Ok(res.rows_affected() > 0)
    }

    async fn delete_task(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM tasks WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    async fn list_tasks(&self) -> StoreResult<Vec<domain::Task>> {
        let sql = format!("SELECT {TASK_SELECT_COLUMNS} FROM tasks ORDER BY created_at DESC");
        let rows = sqlx::query(&sql)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(scan_task_row).collect()
    }

    async fn list_active_tasks(&self) -> StoreResult<Vec<domain::Task>> {
        let sql = format!(
            "SELECT {TASK_SELECT_COLUMNS} FROM tasks WHERE status NOT IN ('completed', 'failed', 'error', 'cancelled', 'timeout') ORDER BY created_at DESC"
        );
        let rows = sqlx::query(&sql)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(scan_task_row).collect()
    }

    async fn list_tasks_page(
        &self,
        query: &domain::TaskPageQuery,
    ) -> StoreResult<domain::TaskPageResult> {
        self.pg_list_tasks_page(query).await
    }

    async fn list_tasks_by_template(&self, template_id: &str) -> StoreResult<Vec<domain::Task>> {
        let sql = format!(
            "SELECT {TASK_SELECT_COLUMNS} FROM tasks WHERE template_id = $1 ORDER BY created_at DESC"
        );
        let rows = sqlx::query(&sql)
            .bind(template_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(scan_task_row).collect()
    }

    async fn register_cases(
        &self,
        task_id: &str,
        items: &[domain::CaseResult],
        is_final: bool,
    ) -> StoreResult<(usize, usize, String)> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let task_status: String =
            sqlx::query_scalar("SELECT status FROM tasks WHERE id = $1 FOR UPDATE")
                .bind(task_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_pg_err)?;
        if domain::is_terminal_task_status(&task_status) {
            return Err(StoreError::Conflict);
        }
        let mut registered: usize = 0;
        for chunk in items.chunks(500) {
            let case_ids: Vec<&str> = chunk.iter().map(|i| i.case_id.as_str()).collect();
            let case_keys: Vec<&str> = chunk.iter().map(|i| i.case_key.as_str()).collect();
            let display_names: Vec<&str> = chunk.iter().map(|i| i.display_name.as_str()).collect();
            let est_secs: Vec<Option<f64>> =
                chunk.iter().map(|i| i.estimated_duration_secs).collect();
            let res = sqlx::query(
                r#"
                INSERT INTO task_cases (task_id, case_id, case_key, display_name, status, estimated_duration_secs)
                SELECT $1, u.case_id, u.case_key, u.display_name, 'pending', u.estimated_duration_secs
                FROM UNNEST($2::text[], $3::text[], $4::text[], $5::float8[])
                    AS u(case_id, case_key, display_name, estimated_duration_secs)
                ON CONFLICT (task_id, case_id) DO NOTHING
                "#,
            )
            .bind(task_id)
            .bind(&case_ids)
            .bind(&case_keys)
            .bind(&display_names)
            .bind(&est_secs)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
            registered += res.rows_affected() as usize;
        }

        let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM task_cases WHERE task_id = $1")
            .bind(task_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        let queue_state = if is_final {
            if total == 0 {
                "empty"
            } else {
                "ready"
            }
        } else {
            "collecting"
        };
        sqlx::query(
            "UPDATE tasks SET total_cases = $2, queue_state = $3, updated_at = NOW() WHERE id = $1",
        )
        .bind(task_id)
        .bind(total as i32)
        .bind(queue_state)
        .execute(&mut *tx)
        .await
        .map_err(map_pg_err)?;

        tx.commit().await.map_err(map_pg_err)?;
        Ok((registered, total as usize, queue_state.to_string()))
    }

    async fn claim_batch(
        &self,
        task_id: &str,
        allocation_id: &str,
        machine_code: &str,
        max_batch_size: usize,
        lease_ttl: Duration,
    ) -> StoreResult<domain::BatchClaimResult> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let row = sqlx::query(
            "SELECT status, queue_state, parallelism FROM tasks WHERE id = $1 FOR UPDATE",
        )
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_pg_err)?;
        let status: String = row.try_get("status").map_err(map_pg_err)?;
        let queue_state: String = row.try_get("queue_state").map_err(map_pg_err)?;
        let parallelism: i32 = row.try_get("parallelism").map_err(map_pg_err)?;

        if queue_state == "collecting" {
            return Ok(domain::BatchClaimResult {
                task_id: task_id.to_string(),
                state: "collecting".to_string(),
                retry_after_ms: 1000,
                ..Default::default()
            });
        }
        if queue_state == "empty" || domain::is_terminal_task_status(&status) {
            return Ok(domain::BatchClaimResult {
                task_id: task_id.to_string(),
                state: "exhausted".to_string(),
                ..Default::default()
            });
        }

        // 1. 回收超时租约
        sqlx::query(
            r#"
            UPDATE task_cases
            SET status = 'pending', lease_batch_id = NULL, lease_allocation_id = NULL, lease_claimed_at = NULL, lease_expires_at = NULL, updated_at = NOW()
            WHERE task_id = $1 AND lease_batch_id IS NOT NULL AND status IN ('pending', 'running') AND lease_expires_at IS NOT NULL AND lease_expires_at < NOW()
            "#,
        )
        .bind(task_id)
        .execute(&mut *tx)
        .await
        .map_err(map_pg_err)?;

        let pending_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM task_cases WHERE task_id = $1 AND status = 'pending' AND lease_batch_id IS NULL",
        )
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_pg_err)?;
        if pending_count == 0 {
            return Ok(domain::BatchClaimResult {
                task_id: task_id.to_string(),
                state: "exhausted".to_string(),
                remaining_pending: 0,
                ..Default::default()
            });
        }

        let mut limit = if max_batch_size == 0 {
            10usize
        } else {
            max_batch_size
        };
        let parallel = parallelism.max(1) as usize;
        let pending_usize = pending_count as usize;
        if parallel > 1 && pending_usize < limit * parallel {
            let adaptive = pending_usize.div_ceil(parallel);
            if adaptive < limit {
                limit = adaptive;
            }
        }
        limit = limit.max(1);

        let batch_id = Uuid::new_v4().to_string();
        let expires_at = Utc::now()
            + ChronoDuration::from_std(lease_ttl).unwrap_or(ChronoDuration::seconds(600));

        let rows = sqlx::query(
            r#"
            WITH picked AS (
                SELECT id FROM task_cases
                WHERE task_id = $1 AND status = 'pending' AND lease_batch_id IS NULL
                ORDER BY id ASC
                LIMIT $2
                FOR UPDATE SKIP LOCKED
            )
            UPDATE task_cases c
            SET lease_batch_id = $3,
                lease_allocation_id = $4,
                lease_claimed_at = NOW(),
                lease_expires_at = $5,
                attempt_count = c.attempt_count + 1,
                machine_code = $6,
                updated_at = NOW()
            FROM picked
            WHERE c.id = picked.id
            RETURNING c.case_id, c.case_key, COALESCE(c.display_name, '') AS display_name, c.attempt_count
            "#,
        )
        .bind(task_id)
        .bind(limit as i64)
        .bind(&batch_id)
        .bind(allocation_id)
        .bind(expires_at)
        .bind(machine_code)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_pg_err)?;

        let mut claimed = Vec::with_capacity(rows.len());
        for r in &rows {
            claimed.push(domain::ClaimedCaseItem {
                case_id: r.try_get("case_id").map_err(map_pg_err)?,
                case_key: r.try_get("case_key").map_err(map_pg_err)?,
                display_name: r.try_get("display_name").map_err(map_pg_err)?,
                attempt: r.try_get("attempt_count").map_err(map_pg_err)?,
            });
        }
        if claimed.is_empty() {
            return Ok(domain::BatchClaimResult {
                task_id: task_id.to_string(),
                state: "exhausted".to_string(),
                remaining_pending: 0,
                ..Default::default()
            });
        }

        sqlx::query(
            r#"
            UPDATE tasks
            SET status = CASE WHEN status IN ('queued','preparing','collecting') THEN 'running' ELSE status END,
                started_at = COALESCE(started_at, NOW()),
                updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(task_id)
        .execute(&mut *tx)
        .await
        .map_err(map_pg_err)?;

        tx.commit().await.map_err(map_pg_err)?;

        let rem = (pending_count - claimed.len() as i64).max(0) as i32;
        Ok(domain::BatchClaimResult {
            task_id: task_id.to_string(),
            state: "claimed".to_string(),
            batch_id,
            lease_expires_at: Some(expires_at),
            cases: claimed,
            remaining_pending: rem,
            retry_after_ms: 0,
        })
    }

    async fn heartbeat_batch(
        &self,
        task_id: &str,
        batch_id: &str,
        allocation_id: &str,
        extend_ttl: Duration,
        watchdog: domain::BatchWatchdogLimits,
    ) -> StoreResult<domain::BatchHeartbeatResult> {
        let status: String = sqlx::query_scalar("SELECT status FROM tasks WHERE id = $1")
            .bind(task_id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if domain::is_terminal_task_status(&status) {
            return Ok(domain::BatchHeartbeatResult {
                batch_id: batch_id.to_string(),
                revoked: true,
                revoke_reason: "task_terminal".to_string(),
                ..Default::default()
            });
        }

        let rows = sqlx::query(
            r#"
            SELECT task_id, case_id, case_key, COALESCE(display_name,'') AS display_name, status,
                   COALESCE(lease_batch_id,'') AS lease_batch_id, COALESCE(lease_allocation_id,'') AS lease_allocation_id,
                   lease_claimed_at, lease_expires_at, updated_at
            FROM task_cases
            WHERE task_id = $1 AND lease_batch_id = $2
            ORDER BY id ASC
            "#,
        )
        .bind(task_id)
        .bind(batch_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let mut batch_cases = Vec::with_capacity(rows.len());
        for r in &rows {
            let c = domain::CaseResult {
                task_id: r.try_get("task_id").map_err(map_pg_err)?,
                case_id: r.try_get("case_id").map_err(map_pg_err)?,
                case_key: r.try_get("case_key").map_err(map_pg_err)?,
                display_name: r.try_get("display_name").map_err(map_pg_err)?,
                status: r.try_get("status").map_err(map_pg_err)?,
                lease_batch_id: r.try_get("lease_batch_id").map_err(map_pg_err)?,
                lease_allocation_id: r.try_get("lease_allocation_id").map_err(map_pg_err)?,
                lease_claimed_at: r.try_get("lease_claimed_at").map_err(map_pg_err)?,
                lease_expires_at: r.try_get("lease_expires_at").map_err(map_pg_err)?,
                updated_at: r.try_get("updated_at").map_err(map_pg_err)?,
                ..Default::default()
            };
            if !allocation_id.is_empty() && c.lease_allocation_id != allocation_id {
                return Ok(domain::BatchHeartbeatResult {
                    batch_id: batch_id.to_string(),
                    revoked: true,
                    revoke_reason: "allocation_mismatch".to_string(),
                    ..Default::default()
                });
            }
            batch_cases.push(c);
        }
        if batch_cases.is_empty() {
            return Ok(domain::BatchHeartbeatResult {
                batch_id: batch_id.to_string(),
                revoked: true,
                revoke_reason: "batch_not_found".to_string(),
                ..Default::default()
            });
        }

        let now = Utc::now();
        let (triggered, reason, message) =
            domain::evaluate_batch_watchdog(now, &batch_cases, watchdog);
        if triggered {
            return Ok(domain::BatchHeartbeatResult {
                batch_id: batch_id.to_string(),
                revoked: true,
                revoke_reason: reason,
                revoke_message: message,
                ..Default::default()
            });
        }

        let next_expiry =
            now + ChronoDuration::from_std(extend_ttl).unwrap_or(ChronoDuration::seconds(600));
        sqlx::query(
            r#"
            UPDATE task_cases
            SET lease_expires_at = $3
            WHERE task_id = $1 AND lease_batch_id = $2 AND status IN ('pending', 'running')
            "#,
        )
        .bind(task_id)
        .bind(batch_id)
        .bind(next_expiry)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;

        Ok(domain::BatchHeartbeatResult {
            batch_id: batch_id.to_string(),
            lease_expires_at: Some(next_expiry),
            revoked: false,
            ..Default::default()
        })
    }

    async fn settle_batch(
        &self,
        task_id: &str,
        batch_id: &str,
        input: &domain::BatchSettleInput,
    ) -> StoreResult<(domain::BatchSettleResult, domain::TaskCaseSummary)> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let rows = sqlx::query(
            r#"
            SELECT task_id, case_id, case_key, COALESCE(display_name,'') AS display_name, status,
                   COALESCE(lease_batch_id,'') AS lease_batch_id, COALESCE(lease_allocation_id,'') AS lease_allocation_id,
                   lease_claimed_at, lease_expires_at, updated_at
            FROM task_cases
            WHERE task_id = $1 AND lease_batch_id = $2
            ORDER BY id ASC
            FOR UPDATE
            "#,
        )
        .bind(task_id)
        .bind(batch_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_pg_err)?;

        let mut batch_cases = Vec::with_capacity(rows.len());
        for r in &rows {
            batch_cases.push(domain::CaseResult {
                task_id: r.try_get("task_id").map_err(map_pg_err)?,
                case_id: r.try_get("case_id").map_err(map_pg_err)?,
                case_key: r.try_get("case_key").map_err(map_pg_err)?,
                display_name: r.try_get("display_name").map_err(map_pg_err)?,
                status: r.try_get("status").map_err(map_pg_err)?,
                lease_batch_id: r.try_get("lease_batch_id").map_err(map_pg_err)?,
                lease_allocation_id: r.try_get("lease_allocation_id").map_err(map_pg_err)?,
                lease_claimed_at: r.try_get("lease_claimed_at").map_err(map_pg_err)?,
                lease_expires_at: r.try_get("lease_expires_at").map_err(map_pg_err)?,
                updated_at: r.try_get("updated_at").map_err(map_pg_err)?,
                ..Default::default()
            });
        }

        let (completed, blame_error, requeue_pending) =
            domain::split_batch_for_settle(&batch_cases, &input.error_type);
        let err_type = if input.error_type.trim().is_empty() {
            "worker_process_failed"
        } else {
            input.error_type.trim()
        };
        let err_msg = if input.error_message.trim().is_empty() {
            "批次进程异常退出"
        } else {
            input.error_message.trim()
        };

        for c in &completed {
            sqlx::query(
                r#"
                UPDATE task_cases SET lease_batch_id = NULL, lease_allocation_id = NULL, lease_claimed_at = NULL, lease_expires_at = NULL
                WHERE task_id = $1 AND case_id = $2
                "#,
            )
            .bind(task_id)
            .bind(&c.case_id)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        }
        for c in &blame_error {
            sqlx::query(
                r#"
                UPDATE task_cases
                SET status = 'error',
                    error_type = $3,
                    error_message = $4,
                    started_at = COALESCE(started_at, lease_claimed_at),
                    completed_at = NOW(),
                    execution_time = CASE
                        WHEN COALESCE(started_at, lease_claimed_at) IS NOT NULL
                             AND NOW() >= COALESCE(started_at, lease_claimed_at)
                        THEN ROUND(EXTRACT(EPOCH FROM (NOW() - COALESCE(started_at, lease_claimed_at)))::numeric, 4)::double precision
                        ELSE execution_time
                    END,
                    lease_batch_id = NULL, lease_allocation_id = NULL, lease_claimed_at = NULL, lease_expires_at = NULL, updated_at = NOW()
                WHERE task_id = $1 AND case_id = $2
                "#,
            )
            .bind(task_id)
            .bind(&c.case_id)
            .bind(err_type)
            .bind(err_msg)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        }
        for c in &requeue_pending {
            sqlx::query(
                r#"
                UPDATE task_cases
                SET status = 'pending', started_at = NULL, completed_at = NULL, execution_time = NULL,
                    lease_batch_id = NULL, lease_allocation_id = NULL, lease_claimed_at = NULL, lease_expires_at = NULL, updated_at = NOW()
                WHERE task_id = $1 AND case_id = $2
                "#,
            )
            .bind(task_id)
            .bind(&c.case_id)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        }

        tx.commit().await.map_err(map_pg_err)?;
        let summary = self.summarize_task_cases(task_id).await?;
        Ok((
            domain::BatchSettleResult {
                batch_id: batch_id.to_string(),
                errored_cases: blame_error.len() as i32,
                requeued_cases: requeue_pending.len() as i32,
                completed_cases: completed.len() as i32,
            },
            summary,
        ))
    }

    async fn release_batch(
        &self,
        task_id: &str,
        batch_id: &str,
        only_unfinished: bool,
    ) -> StoreResult<usize> {
        let mut query = String::from(
            r#"
            UPDATE task_cases
            SET status = 'pending', started_at = NULL, completed_at = NULL, execution_time = NULL,
                lease_batch_id = NULL, lease_allocation_id = NULL, lease_expires_at = NULL, updated_at = NOW()
            WHERE task_id = $1 AND lease_batch_id = $2
            "#,
        );
        if only_unfinished {
            query.push_str(" AND status IN ('pending', 'running')");
        }
        let res = sqlx::query(&query)
            .bind(task_id)
            .bind(batch_id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        Ok(res.rows_affected() as usize)
    }

    async fn release_allocation_batches(
        &self,
        task_id: &str,
        allocation_id: &str,
    ) -> StoreResult<usize> {
        let res = sqlx::query(
            r#"
            UPDATE task_cases
            SET status = 'pending', started_at = NULL, completed_at = NULL, execution_time = NULL,
                lease_batch_id = NULL, lease_allocation_id = NULL, lease_expires_at = NULL, updated_at = NOW()
            WHERE task_id = $1 AND lease_allocation_id = $2 AND status IN ('pending', 'running')
            "#,
        )
        .bind(task_id)
        .bind(allocation_id)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        Ok(res.rows_affected() as usize)
    }

    async fn batch_upsert_cases(
        &self,
        task_id: &str,
        items: &[domain::CaseResult],
    ) -> StoreResult<(usize, usize, domain::TaskCaseSummary)> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let mut upserted = 0usize;
        let mut ignored = 0usize;
        for item in items {
            let cur_status: Option<String> = sqlx::query_scalar(
                "SELECT status FROM task_cases WHERE task_id = $1 AND case_id = $2 FOR UPDATE",
            )
            .bind(task_id)
            .bind(&item.case_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_pg_err)?;

            if let Some(cur) = cur_status {
                if !domain::can_transition_case_status(&cur, &item.status) {
                    ignored += 1;
                    continue;
                }
            }

            let clear_lease = domain::case_status_rank(&item.status) >= 2;
            let initial_exec_time = item.effective_execution_time();
            sqlx::query(
                r#"
                INSERT INTO task_cases (
                    task_id, case_id, case_key, display_name, status, lease_batch_id,
                    execution_time, error_message, error_type, stack_trace, output, machine_code, started_at, completed_at
                ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)
                ON CONFLICT (task_id, case_id) DO UPDATE SET
                    case_key = EXCLUDED.case_key,
                    display_name = COALESCE(NULLIF(EXCLUDED.display_name, ''), task_cases.display_name),
                    status = EXCLUDED.status,
                    lease_batch_id = COALESCE(NULLIF(EXCLUDED.lease_batch_id, ''), task_cases.lease_batch_id),
                    lease_expires_at = CASE WHEN $15 THEN NULL ELSE task_cases.lease_expires_at END,
                    execution_time = CASE
                        WHEN COALESCE(task_cases.started_at, EXCLUDED.started_at) IS NOT NULL
                             AND COALESCE(EXCLUDED.completed_at, task_cases.completed_at) IS NOT NULL
                             AND COALESCE(EXCLUDED.completed_at, task_cases.completed_at) >= COALESCE(task_cases.started_at, EXCLUDED.started_at)
                        THEN ROUND(
                            EXTRACT(EPOCH FROM (
                                COALESCE(EXCLUDED.completed_at, task_cases.completed_at)
                                - COALESCE(task_cases.started_at, EXCLUDED.started_at)
                            ))::numeric,
                            4
                        )::double precision
                        ELSE COALESCE(EXCLUDED.execution_time, task_cases.execution_time)
                    END,
                    error_message = COALESCE(NULLIF(EXCLUDED.error_message, ''), task_cases.error_message),
                    error_type = COALESCE(NULLIF(EXCLUDED.error_type, ''), task_cases.error_type),
                    stack_trace = COALESCE(NULLIF(EXCLUDED.stack_trace, ''), task_cases.stack_trace),
                    output = COALESCE(NULLIF(EXCLUDED.output, ''), task_cases.output),
                    machine_code = COALESCE(NULLIF(EXCLUDED.machine_code, ''), task_cases.machine_code),
                    started_at = COALESCE(task_cases.started_at, EXCLUDED.started_at),
                    completed_at = COALESCE(EXCLUDED.completed_at, task_cases.completed_at),
                    updated_at = NOW()
                "#,
            )
            .bind(task_id)
            .bind(&item.case_id)
            .bind(&item.case_key)
            .bind(&item.display_name)
            .bind(&item.status)
            .bind(&item.lease_batch_id)
            .bind(initial_exec_time)
            .bind(&item.error_message)
            .bind(&item.error_type)
            .bind(&item.stack_trace)
            .bind(&item.output)
            .bind(&item.machine_code)
            .bind(item.started_at)
            .bind(item.completed_at)
            .bind(clear_lease)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
            upserted += 1;
        }
        tx.commit().await.map_err(map_pg_err)?;
        let summary = self.summarize_task_cases(task_id).await?;
        Ok((upserted, ignored, summary))
    }

    async fn summarize_task_cases(&self, task_id: &str) -> StoreResult<domain::TaskCaseSummary> {
        let row = sqlx::query(
            r#"
            SELECT
                COUNT(*)::BIGINT AS total,
                COUNT(*) FILTER (WHERE status = 'passed')::BIGINT AS passed,
                COUNT(*) FILTER (WHERE status = 'failed')::BIGINT AS failed,
                COUNT(*) FILTER (WHERE status = 'error')::BIGINT AS errored,
                COUNT(*) FILTER (WHERE status = 'skipped')::BIGINT AS skipped,
                COUNT(*) FILTER (WHERE status IN ('passed', 'failed', 'error', 'skipped', 'cancelled'))::BIGINT AS terminal,
                COUNT(*) FILTER (WHERE status = 'pending' AND COALESCE(lease_batch_id, '') = '')::BIGINT AS unclaimed_pending
            FROM task_cases
            WHERE task_id = $1
            "#,
        )
        .bind(task_id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;

        Ok(domain::TaskCaseSummary {
            total: row.try_get::<i64, _>("total").map_err(map_pg_err)? as i32,
            passed: row.try_get::<i64, _>("passed").map_err(map_pg_err)? as i32,
            failed: row.try_get::<i64, _>("failed").map_err(map_pg_err)? as i32,
            errored: row.try_get::<i64, _>("errored").map_err(map_pg_err)? as i32,
            skipped: row.try_get::<i64, _>("skipped").map_err(map_pg_err)? as i32,
            terminal: row.try_get::<i64, _>("terminal").map_err(map_pg_err)? as i32,
            unclaimed_pending: row
                .try_get::<i64, _>("unclaimed_pending")
                .map_err(map_pg_err)? as i32,
        })
    }

    async fn list_cases_by_task(&self, task_id: &str) -> StoreResult<Vec<domain::CaseResult>> {
        let rows = sqlx::query(
            r#"
            SELECT task_id, case_id, case_key, COALESCE(display_name,'') AS display_name, status,
                   COALESCE(lease_batch_id,'') AS lease_batch_id, COALESCE(lease_allocation_id,'') AS lease_allocation_id,
                   lease_expires_at, attempt_count, execution_time, started_at, completed_at,
                   COALESCE(error_message,'') AS error_message, COALESCE(error_type,'') AS error_type,
                   COALESCE(stack_trace,'') AS stack_trace, COALESCE(output,'') AS output,
                   COALESCE(machine_code,'') AS machine_code, updated_at
            FROM task_cases WHERE task_id = $1 ORDER BY id ASC
            "#,
        )
        .bind(task_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let mut item = domain::CaseResult {
                task_id: r.try_get("task_id").map_err(map_pg_err)?,
                case_id: r.try_get("case_id").map_err(map_pg_err)?,
                case_key: r.try_get("case_key").map_err(map_pg_err)?,
                display_name: r.try_get("display_name").map_err(map_pg_err)?,
                status: r.try_get("status").map_err(map_pg_err)?,
                lease_batch_id: r.try_get("lease_batch_id").map_err(map_pg_err)?,
                lease_allocation_id: r.try_get("lease_allocation_id").map_err(map_pg_err)?,
                lease_expires_at: r.try_get("lease_expires_at").map_err(map_pg_err)?,
                attempt: r.try_get("attempt_count").map_err(map_pg_err)?,
                execution_time: r.try_get("execution_time").map_err(map_pg_err)?,
                started_at: r.try_get("started_at").map_err(map_pg_err)?,
                completed_at: r.try_get("completed_at").map_err(map_pg_err)?,
                error_message: r.try_get("error_message").map_err(map_pg_err)?,
                error_type: r.try_get("error_type").map_err(map_pg_err)?,
                stack_trace: r.try_get("stack_trace").map_err(map_pg_err)?,
                output: r.try_get("output").map_err(map_pg_err)?,
                machine_code: r.try_get("machine_code").map_err(map_pg_err)?,
                updated_at: r.try_get("updated_at").map_err(map_pg_err)?,
                ..Default::default()
            };
            item.normalize_execution_time();
            out.push(item);
        }
        Ok(out)
    }

    async fn list_cases_by_task_page(
        &self,
        task_id: &str,
        query: &domain::CasePageQuery,
    ) -> StoreResult<domain::CasePageResult> {
        self.pg_list_cases_by_task_page(task_id, query).await
    }

    // --- Shards ---

    async fn save_shard(
        &self,
        mut meta: domain::ShardMeta,
        payload: &[u8],
    ) -> StoreResult<domain::ShardMeta> {
        let task_dir = self.shard_dir.join(&meta.task_id);
        tokio::fs::create_dir_all(&task_dir).await?;
        let full_path = task_dir.join(format!("{}.bin", meta.shard_id));
        tokio::fs::write(&full_path, payload).await?;
        let full_path_str = full_path.to_string_lossy().into_owned();
        meta.size_bytes = payload.len() as i64;
        let res = sqlx::query(
            r#"
            INSERT INTO task_shards (shard_id, task_id, batch_id, machine_code, kind, shard_name, storage_path, size_bytes, sha256)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
            RETURNING created_at
            "#,
        )
        .bind(&meta.shard_id)
        .bind(&meta.task_id)
        .bind(&meta.batch_id)
        .bind(&meta.machine_code)
        .bind(&meta.kind)
        .bind(&meta.shard_name)
        .bind(&full_path_str)
        .bind(meta.size_bytes)
        .bind(&meta.sha256)
        .fetch_one(&self.pool)
        .await;

        match res {
            Ok(row) => {
                meta.created_at = row.try_get("created_at").map_err(map_pg_err)?;
                Ok(meta)
            }
            Err(err) => {
                let _ = tokio::fs::remove_file(&full_path).await;
                Err(map_pg_err(err))
            }
        }
    }

    async fn list_shards(&self, task_id: &str, kind: &str) -> StoreResult<Vec<domain::ShardMeta>> {
        let rows = sqlx::query(
            r#"
            SELECT shard_id, task_id, COALESCE(batch_id,'') AS batch_id, COALESCE(machine_code,'') AS machine_code,
                   kind, shard_name, size_bytes, COALESCE(sha256,'') AS sha256, created_at
            FROM task_shards
            WHERE task_id = $1 AND ($2 = '' OR LOWER(kind) = LOWER($2))
            ORDER BY created_at ASC
            "#,
        )
        .bind(task_id)
        .bind(kind)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let sid: String = r.try_get("shard_id").map_err(map_pg_err)?;
            let tid: String = r.try_get("task_id").map_err(map_pg_err)?;
            out.push(domain::ShardMeta {
                download_path: format!("/api/v1/open/runs/{tid}/shards/{sid}/download"),
                shard_id: sid,
                task_id: tid,
                batch_id: r.try_get("batch_id").map_err(map_pg_err)?,
                machine_code: r.try_get("machine_code").map_err(map_pg_err)?,
                kind: r.try_get("kind").map_err(map_pg_err)?,
                shard_name: r.try_get("shard_name").map_err(map_pg_err)?,
                size_bytes: r.try_get("size_bytes").map_err(map_pg_err)?,
                sha256: r.try_get("sha256").map_err(map_pg_err)?,
                created_at: r.try_get("created_at").map_err(map_pg_err)?,
            });
        }
        Ok(out)
    }

    async fn get_shard(
        &self,
        task_id: &str,
        shard_id: &str,
    ) -> StoreResult<(domain::ShardMeta, Vec<u8>)> {
        let row = sqlx::query(
            r#"
            SELECT shard_id, task_id, COALESCE(batch_id,'') AS batch_id, COALESCE(machine_code,'') AS machine_code,
                   kind, shard_name, storage_path, size_bytes, COALESCE(sha256,'') AS sha256, created_at
            FROM task_shards WHERE task_id = $1 AND shard_id = $2
            "#,
        )
        .bind(task_id)
        .bind(shard_id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let storage_path: String = row.try_get("storage_path").map_err(map_pg_err)?;
        let data = tokio::fs::read(&storage_path).await?;
        let sid: String = row.try_get("shard_id").map_err(map_pg_err)?;
        let tid: String = row.try_get("task_id").map_err(map_pg_err)?;
        let meta = domain::ShardMeta {
            download_path: format!("/api/v1/open/runs/{tid}/shards/{sid}/download"),
            shard_id: sid,
            task_id: tid,
            batch_id: row.try_get("batch_id").map_err(map_pg_err)?,
            machine_code: row.try_get("machine_code").map_err(map_pg_err)?,
            kind: row.try_get("kind").map_err(map_pg_err)?,
            shard_name: row.try_get("shard_name").map_err(map_pg_err)?,
            size_bytes: row.try_get("size_bytes").map_err(map_pg_err)?,
            sha256: row.try_get("sha256").map_err(map_pg_err)?,
            created_at: row.try_get("created_at").map_err(map_pg_err)?,
        };
        Ok((meta, data))
    }

    // --- Run Tokens ---

    async fn create_run_token(&self, tok: domain::RunToken) -> StoreResult<()> {
        sqlx::query(
            r#"
            INSERT INTO task_run_tokens (id, token_hash, task_id, allocation_id, machine_code, role, expires_at)
            VALUES ($1,$2,$3,$4,$5,$6,$7)
            "#,
        )
        .bind(&tok.id)
        .bind(&tok.token_hash)
        .bind(&tok.task_id)
        .bind(nullable_text(&tok.allocation_id))
        .bind(&tok.machine_code)
        .bind(&tok.role)
        .bind(tok.expires_at)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        Ok(())
    }

    async fn get_run_token_by_hash(&self, token_hash: &str) -> StoreResult<domain::RunToken> {
        let row = sqlx::query(
            r#"
            SELECT id, token_hash, task_id, allocation_id, machine_code, role, expires_at, revoked_at, revoke_reason, created_at
            FROM task_run_tokens WHERE token_hash = $1
            "#,
        )
        .bind(token_hash)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        Ok(domain::RunToken {
            id: row.try_get("id").map_err(map_pg_err)?,
            token_hash: row.try_get("token_hash").map_err(map_pg_err)?,
            task_id: row.try_get("task_id").map_err(map_pg_err)?,
            allocation_id: row
                .try_get::<Option<String>, _>("allocation_id")
                .map_err(map_pg_err)?
                .unwrap_or_default(),
            machine_code: row
                .try_get::<Option<String>, _>("machine_code")
                .map_err(map_pg_err)?
                .unwrap_or_default(),
            role: row.try_get("role").map_err(map_pg_err)?,
            expires_at: row.try_get("expires_at").map_err(map_pg_err)?,
            revoked_at: row.try_get("revoked_at").map_err(map_pg_err)?,
            revoke_reason: row
                .try_get::<Option<String>, _>("revoke_reason")
                .map_err(map_pg_err)?
                .unwrap_or_default(),
            created_at: row.try_get("created_at").map_err(map_pg_err)?,
        })
    }

    async fn revoke_run_tokens_by_task(&self, task_id: &str, reason: &str) -> StoreResult<()> {
        sqlx::query(
            r#"
            UPDATE task_run_tokens SET revoked_at = NOW(), revoke_reason = $2
            WHERE task_id = $1 AND revoked_at IS NULL
            "#,
        )
        .bind(task_id)
        .bind(reason)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        Ok(())
    }

    async fn revoke_run_tokens_by_allocation(
        &self,
        allocation_id: &str,
        reason: &str,
    ) -> StoreResult<()> {
        sqlx::query(
            r#"
            UPDATE task_run_tokens SET revoked_at = NOW(), revoke_reason = $2
            WHERE allocation_id = $1 AND revoked_at IS NULL
            "#,
        )
        .bind(allocation_id)
        .bind(reason)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        Ok(())
    }

    // --- Logs ---

    async fn append_log_batch(&self, batch: domain::LogBatch) -> StoreResult<i64> {
        let (ack, _) = self.append_log_batch_returning(batch).await?;
        Ok(ack)
    }

    async fn append_log_batch_returning(
        &self,
        mut batch: domain::LogBatch,
    ) -> StoreResult<(i64, Option<domain::LogBatch>)> {
        if batch.items.is_empty() {
            return Ok((0, None));
        }
        let start_seq = batch.items.first().map(|i| i.sequence).unwrap_or(0);
        let end_seq = batch.items.last().map(|i| i.sequence).unwrap_or(0);
        let inserted_id: Option<i64> = sqlx::query_scalar(
            r#"
            INSERT INTO execution_log_batches (task_id, execution_id, machine_code, session_id, start_sequence, end_sequence, items)
            VALUES ($1,$2,$3,$4,$5,$6,$7)
            ON CONFLICT (session_id, start_sequence, end_sequence) DO NOTHING
            RETURNING id
            "#,
        )
        .bind(&batch.task_id)
        .bind(&batch.execution_id)
        .bind(&batch.machine_code)
        .bind(&batch.session_id)
        .bind(start_seq)
        .bind(end_seq)
        .bind(Json(to_json_value(&batch.items)))
        .fetch_optional(&self.pool)
        .await
        .map_err(map_pg_err)?;

        if let Some(id) = inserted_id {
            batch.id = id;
            Ok((end_seq, Some(batch)))
        } else {
            Ok((end_seq, None))
        }
    }

    async fn list_logs_by_task(&self, task_id: &str) -> StoreResult<Vec<domain::LogBatch>> {
        let rows = sqlx::query(
            r#"
            SELECT id, task_id, execution_id, machine_code, session_id, items
            FROM execution_log_batches WHERE task_id = $1 ORDER BY id ASC
            "#,
        )
        .bind(task_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            out.push(domain::LogBatch {
                id: r.try_get("id").map_err(map_pg_err)?,
                task_id: r.try_get("task_id").map_err(map_pg_err)?,
                execution_id: r.try_get("execution_id").map_err(map_pg_err)?,
                machine_code: r.try_get("machine_code").map_err(map_pg_err)?,
                session_id: r.try_get("session_id").map_err(map_pg_err)?,
                items: decode_json(r.try_get("items").map_err(map_pg_err)?),
            });
        }
        Ok(out)
    }

    async fn query_logs_by_task(
        &self,
        task_id: &str,
        query: &domain::LogQuery,
    ) -> StoreResult<domain::LogPageResult> {
        self.pg_query_logs_by_task(task_id, query).await
    }

    async fn prune_expired_log_batches(
        &self,
        before: chrono::DateTime<chrono::Utc>,
    ) -> StoreResult<u64> {
        const CHUNK_SIZE: i64 = 10_000;
        const MAX_CHUNKS_PER_RUN: usize = 50;
        let mut total_deleted = 0u64;
        for _ in 0..MAX_CHUNKS_PER_RUN {
            let res = sqlx::query(
                r#"
                DELETE FROM execution_log_batches
                WHERE id IN (
                    SELECT id FROM execution_log_batches
                    WHERE created_at < $1
                    ORDER BY created_at ASC
                    LIMIT $2
                )
                "#,
            )
            .bind(before)
            .bind(CHUNK_SIZE)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
            let deleted = res.rows_affected();
            total_deleted += deleted;
            if deleted < CHUNK_SIZE as u64 {
                break;
            }
            tokio::task::yield_now().await;
        }
        Ok(total_deleted)
    }

    // --- Git Credentials ---

    async fn create_git_credential(
        &self,
        cred: domain::GitCredential,
    ) -> StoreResult<domain::GitCredential> {
        self.pg_create_git_credential(cred).await
    }

    async fn get_git_credential(&self, id: &str) -> StoreResult<domain::GitCredential> {
        self.pg_get_git_credential(id).await
    }

    async fn list_git_credentials(&self) -> StoreResult<Vec<domain::GitCredential>> {
        self.pg_list_git_credentials().await
    }

    async fn delete_git_credential(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_git_credential(id).await
    }

    // --- Webhooks ---

    async fn create_webhook(
        &self,
        hook: domain::NotificationWebhook,
    ) -> StoreResult<domain::NotificationWebhook> {
        self.pg_create_webhook(hook).await
    }

    async fn update_webhook(
        &self,
        hook: domain::NotificationWebhook,
    ) -> StoreResult<domain::NotificationWebhook> {
        self.pg_update_webhook(hook).await
    }

    async fn get_webhook(&self, id: &str) -> StoreResult<domain::NotificationWebhook> {
        self.pg_get_webhook(id).await
    }

    async fn list_webhooks(&self) -> StoreResult<Vec<domain::NotificationWebhook>> {
        self.pg_list_webhooks().await
    }

    async fn delete_webhook(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_webhook(id).await
    }

    // --- Templates ---

    async fn create_template(
        &self,
        tpl: domain::TaskTemplate,
    ) -> StoreResult<domain::TaskTemplate> {
        self.pg_create_template(tpl).await
    }

    async fn update_template(
        &self,
        tpl: domain::TaskTemplate,
    ) -> StoreResult<domain::TaskTemplate> {
        self.pg_update_template(tpl).await
    }

    async fn get_template(&self, id: &str) -> StoreResult<domain::TaskTemplate> {
        self.pg_get_template(id).await
    }

    async fn list_templates(&self) -> StoreResult<Vec<domain::TaskTemplate>> {
        self.pg_list_templates().await
    }

    async fn delete_template(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_template(id).await
    }

    // --- Failure Analysis ---

    async fn upsert_failure_analysis(
        &self,
        fa: domain::FailureAnalysis,
    ) -> StoreResult<domain::FailureAnalysis> {
        self.pg_upsert_failure_analysis(fa).await
    }

    async fn get_failure_analysis(&self, task_id: &str) -> StoreResult<domain::FailureAnalysis> {
        self.pg_get_failure_analysis(task_id).await
    }

    async fn list_failure_analyses(&self) -> StoreResult<Vec<domain::FailureAnalysis>> {
        self.pg_list_failure_analyses().await
    }

    async fn compute_analytics_overview(
        &self,
        days: i32,
        project_id: &str,
    ) -> StoreResult<domain::AnalyticsOverview> {
        self.pg_compute_analytics_overview(days, project_id).await
    }

    // --- RBAC ---

    async fn create_user(&self, user: domain::User) -> StoreResult<domain::User> {
        self.pg_create_user(user).await
    }

    async fn update_user(&self, user: domain::User) -> StoreResult<domain::User> {
        self.pg_update_user(user).await
    }

    async fn get_user(&self, id: &str) -> StoreResult<domain::User> {
        self.pg_get_user(id).await
    }

    async fn get_user_by_username(&self, username: &str) -> StoreResult<domain::User> {
        self.pg_get_user_by_username(username).await
    }

    async fn list_users(&self) -> StoreResult<Vec<domain::User>> {
        self.pg_list_users().await
    }

    async fn delete_user(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_user(id).await
    }

    async fn create_role(&self, role: domain::Role) -> StoreResult<domain::Role> {
        self.pg_create_role(role).await
    }

    async fn update_role(&self, role: domain::Role) -> StoreResult<domain::Role> {
        self.pg_update_role(role).await
    }

    async fn get_role(&self, id: &str) -> StoreResult<domain::Role> {
        self.pg_get_role(id).await
    }

    async fn get_role_by_code(&self, code: &str) -> StoreResult<domain::Role> {
        self.pg_get_role_by_code(code).await
    }

    async fn list_roles(&self) -> StoreResult<Vec<domain::Role>> {
        self.pg_list_roles().await
    }

    async fn delete_role(&self, id: &str) -> StoreResult<()> {
        self.pg_delete_role(id).await
    }

    async fn sync_api_routes(&self, routes: &[domain::APIRoute]) -> StoreResult<usize> {
        self.pg_sync_api_routes(routes).await
    }

    async fn list_api_routes(&self) -> StoreResult<Vec<domain::APIRoute>> {
        self.pg_list_api_routes().await
    }

    async fn load_casbin_rules(&self) -> StoreResult<Vec<domain::CasbinRule>> {
        self.pg_load_casbin_rules().await
    }

    async fn save_casbin_rules(&self, rules: &[domain::CasbinRule]) -> StoreResult<()> {
        self.pg_save_casbin_rules(rules).await
    }

    async fn add_casbin_rule(&self, rule: domain::CasbinRule) -> StoreResult<()> {
        self.pg_add_casbin_rule(rule).await
    }

    async fn remove_casbin_rule(&self, rule: domain::CasbinRule) -> StoreResult<()> {
        self.pg_remove_casbin_rule(rule).await
    }

    async fn remove_filtered_casbin_rules(
        &self,
        ptype: &str,
        field_index: usize,
        field_values: &[String],
    ) -> StoreResult<()> {
        self.pg_remove_filtered_casbin_rules(ptype, field_index, field_values)
            .await
    }

    async fn list_agent_releases(&self) -> StoreResult<Vec<domain::AgentRelease>> {
        self.pg_list_agent_releases().await
    }

    async fn get_agent_release(&self, version: &str) -> StoreResult<domain::AgentRelease> {
        self.pg_get_agent_release(version).await
    }

    async fn get_active_agent_release(&self) -> StoreResult<Option<domain::AgentRelease>> {
        self.pg_get_active_agent_release().await
    }

    async fn upsert_agent_release(
        &self,
        release: domain::AgentRelease,
    ) -> StoreResult<domain::AgentRelease> {
        self.pg_upsert_agent_release(release).await
    }

    async fn set_active_agent_release(&self, version: &str) -> StoreResult<domain::AgentRelease> {
        self.pg_set_active_agent_release(version).await
    }

    async fn delete_agent_release(&self, version: &str) -> StoreResult<()> {
        self.pg_delete_agent_release(version).await
    }

    async fn upsert_agent_release_artifact(
        &self,
        artifact: domain::AgentReleaseArtifact,
    ) -> StoreResult<domain::AgentReleaseArtifact> {
        self.pg_upsert_agent_release_artifact(artifact).await
    }

    async fn get_agent_release_artifact(
        &self,
        version: &str,
        os: &str,
        arch: &str,
    ) -> StoreResult<domain::AgentReleaseArtifact> {
        self.pg_get_agent_release_artifact(version, os, arch).await
    }

    async fn delete_agent_release_artifact(
        &self,
        version: &str,
        os: &str,
        arch: &str,
    ) -> StoreResult<()> {
        self.pg_delete_agent_release_artifact(version, os, arch)
            .await
    }

    async fn increment_agent_release_download(&self, id: &str) -> StoreResult<()> {
        self.pg_increment_agent_release_download(id).await
    }

    async fn create_command_action_audit(
        &self,
        audit: domain::CommandActionAudit,
    ) -> StoreResult<domain::CommandActionAudit> {
        self.pg_create_command_action_audit(audit).await
    }

    async fn get_command_action_audit(&self, id: &str) -> StoreResult<domain::CommandActionAudit> {
        self.pg_get_command_action_audit(id).await
    }

    async fn claim_command_action_audit(
        &self,
        id: &str,
        allowed_statuses: &[&str],
    ) -> StoreResult<domain::CommandActionAudit> {
        self.pg_claim_command_action_audit(id, allowed_statuses)
            .await
    }

    async fn update_command_action_audit(
        &self,
        audit: domain::CommandActionAudit,
    ) -> StoreResult<domain::CommandActionAudit> {
        self.pg_update_command_action_audit(audit).await
    }

    async fn list_command_action_audits(
        &self,
        session_id: &str,
        user_id: &str,
        limit: i64,
        approval_only: bool,
    ) -> StoreResult<Vec<domain::CommandActionAudit>> {
        self.pg_list_command_action_audits(session_id, user_id, limit, approval_only)
            .await
    }

    fn pg_pool(&self) -> Option<&sqlx::PgPool> {
        Some(&self.pool)
    }
}
