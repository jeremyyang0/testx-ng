use serde_json::Value;
use sqlx::postgres::PgRow;
use sqlx::types::Json;
use sqlx::Row;
use std::collections::{HashMap, HashSet};

use super::{decode_json, map_pg_err, nullable_text, to_json_value, PostgresStore};
use crate::domain;
use crate::store::{Store, StoreError, StoreResult};

const HCI_CLUSTER_SELECT_COLUMNS: &str = r#"
	id, name, provider_type, base_url, auth_type, auth_username,
	auth_secret_ciphertext, auth_secret_nonce, auth_header_name,
	extra_headers_ciphertext, extra_headers_nonce, extra_header_keys,
	provider_options, verify_ssl, timeout_seconds, enabled, auto_schedule_enabled, description,
	max_vcpu_budget, max_memory_mb_budget, max_running_vms,
	min_free_vcpu_reserve, min_free_memory_mb_reserve, max_cpu_usage_percent,
	max_concurrent_booting, idle_shutdown_minutes, min_boot_hold_minutes,
	boot_timeout_seconds, graceful_shutdown_timeout_seconds, warm_standby_count,
	last_capacity_snapshot, last_synced_at, last_error, created_at, updated_at
"#;

const HCI_POWER_OP_SELECT_COLUMNS: &str = r#"
	id, cluster_id, machine_code, vm_id, action, status, trigger_source,
	trigger_task_id, reason, provider_task_id, requested_by_user_id,
	started_at, completed_at, error_message, created_at, updated_at
"#;

const HCI_TEMPLATE_SELECT_COLUMNS: &str = r#"
	id, cluster_id, name, os_type, source_vm_id, source_vm_name,
	source_snapshot_id, source_snapshot_name, target_group_id, clone_type, name_prefix,
	project_ids, default_vcpu, min_vcpu, max_vcpu, default_memory_mb, min_memory_mb, max_memory_mb,
	allow_downgrade_vcpu, max_cloned_vms, max_concurrent_cloning, auto_scale_enabled,
	default_power_policy, reclaim_mode, reclaim_idle_hours, reclaim_force_delete,
	enabled, description, created_at, updated_at
"#;

const HCI_CLONE_OP_SELECT_COLUMNS: &str = r#"
	id, cluster_id, template_id, action, status, trigger_source, trigger_task_id,
	source_vm_id, source_snapshot_id, clone_type, target_vm_name,
	target_vcpu, target_memory_mb, target_project_ids, target_power_policy,
	new_vm_id, new_mac_addresses, claimed_machine_code, provider_task_id,
	requested_by_user_id, reason, error_message, started_at, completed_at,
	auto_destroy_at, idle_ttl_minutes, requested_by_session_id, force_delete, batch_key,
	created_at, updated_at
"#;

fn scan_hci_cluster(row: &PgRow) -> StoreResult<domain::HCICluster> {
    let ct: String = row.try_get("auth_secret_ciphertext").map_err(map_pg_err)?;
    let cap_raw: Option<Json<Value>> = row.try_get("last_capacity_snapshot").map_err(map_pg_err)?;
    let last_capacity_snapshot = cap_raw.and_then(|j| {
        if j.0.is_null() {
            None
        } else {
            serde_json::from_value(j.0).ok()
        }
    });
    Ok(domain::HCICluster {
        id: row.try_get("id").map_err(map_pg_err)?,
        name: row.try_get("name").map_err(map_pg_err)?,
        provider_type: row.try_get("provider_type").map_err(map_pg_err)?,
        base_url: row.try_get("base_url").map_err(map_pg_err)?,
        auth_type: row.try_get("auth_type").map_err(map_pg_err)?,
        auth_username: row.try_get("auth_username").map_err(map_pg_err)?,
        has_auth_secret: !ct.is_empty(),
        auth_secret_ciphertext: ct,
        auth_secret_nonce: row.try_get("auth_secret_nonce").map_err(map_pg_err)?,
        auth_header_name: row.try_get("auth_header_name").map_err(map_pg_err)?,
        extra_headers_ciphertext: row
            .try_get("extra_headers_ciphertext")
            .map_err(map_pg_err)?,
        extra_headers_nonce: row.try_get("extra_headers_nonce").map_err(map_pg_err)?,
        extra_header_keys: decode_json(row.try_get("extra_header_keys").map_err(map_pg_err)?),
        provider_options: decode_json(row.try_get("provider_options").map_err(map_pg_err)?),
        verify_ssl: row.try_get("verify_ssl").map_err(map_pg_err)?,
        timeout_seconds: row.try_get("timeout_seconds").map_err(map_pg_err)?,
        enabled: row.try_get("enabled").map_err(map_pg_err)?,
        auto_schedule_enabled: row.try_get("auto_schedule_enabled").map_err(map_pg_err)?,
        description: row.try_get("description").map_err(map_pg_err)?,
        max_vcpu_budget: row.try_get("max_vcpu_budget").map_err(map_pg_err)?,
        max_memory_mb_budget: row.try_get("max_memory_mb_budget").map_err(map_pg_err)?,
        max_running_vms: row.try_get("max_running_vms").map_err(map_pg_err)?,
        min_free_vcpu_reserve: row.try_get("min_free_vcpu_reserve").map_err(map_pg_err)?,
        min_free_memory_mb_reserve: row
            .try_get("min_free_memory_mb_reserve")
            .map_err(map_pg_err)?,
        max_cpu_usage_percent: row.try_get("max_cpu_usage_percent").map_err(map_pg_err)?,
        max_concurrent_booting: row.try_get("max_concurrent_booting").map_err(map_pg_err)?,
        idle_shutdown_minutes: row.try_get("idle_shutdown_minutes").map_err(map_pg_err)?,
        min_boot_hold_minutes: row.try_get("min_boot_hold_minutes").map_err(map_pg_err)?,
        boot_timeout_seconds: row.try_get("boot_timeout_seconds").map_err(map_pg_err)?,
        graceful_shutdown_timeout_seconds: row
            .try_get("graceful_shutdown_timeout_seconds")
            .map_err(map_pg_err)?,
        warm_standby_count: row.try_get("warm_standby_count").map_err(map_pg_err)?,
        last_capacity_snapshot,
        last_synced_at: row.try_get("last_synced_at").map_err(map_pg_err)?,
        last_error: row.try_get("last_error").map_err(map_pg_err)?,
        managed_summary: None,
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    })
}

fn scan_hci_power_op(row: &PgRow) -> StoreResult<domain::HCIPowerOperation> {
    Ok(domain::HCIPowerOperation {
        id: row.try_get("id").map_err(map_pg_err)?,
        cluster_id: row.try_get("cluster_id").map_err(map_pg_err)?,
        machine_code: row.try_get("machine_code").map_err(map_pg_err)?,
        vm_id: row.try_get("vm_id").map_err(map_pg_err)?,
        action: row.try_get("action").map_err(map_pg_err)?,
        status: row.try_get("status").map_err(map_pg_err)?,
        trigger_source: row.try_get("trigger_source").map_err(map_pg_err)?,
        trigger_task_id: row.try_get("trigger_task_id").map_err(map_pg_err)?,
        reason: row.try_get("reason").map_err(map_pg_err)?,
        provider_task_id: row.try_get("provider_task_id").map_err(map_pg_err)?,
        requested_by_user_id: row.try_get("requested_by_user_id").map_err(map_pg_err)?,
        started_at: row.try_get("started_at").map_err(map_pg_err)?,
        completed_at: row.try_get("completed_at").map_err(map_pg_err)?,
        error_message: row.try_get("error_message").map_err(map_pg_err)?,
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    })
}

fn scan_hci_vm_template(row: &PgRow) -> StoreResult<domain::HCIVmTemplate> {
    Ok(domain::HCIVmTemplate {
        id: row.try_get("id").map_err(map_pg_err)?,
        cluster_id: row.try_get("cluster_id").map_err(map_pg_err)?,
        name: row.try_get("name").map_err(map_pg_err)?,
        os_type: row.try_get("os_type").map_err(map_pg_err)?,
        source_vm_id: row.try_get("source_vm_id").map_err(map_pg_err)?,
        source_vm_name: row.try_get("source_vm_name").map_err(map_pg_err)?,
        source_snapshot_id: row.try_get("source_snapshot_id").map_err(map_pg_err)?,
        source_snapshot_name: row.try_get("source_snapshot_name").map_err(map_pg_err)?,
        target_group_id: row.try_get("target_group_id").map_err(map_pg_err)?,
        clone_type: row.try_get("clone_type").map_err(map_pg_err)?,
        name_prefix: row.try_get("name_prefix").map_err(map_pg_err)?,
        project_ids: decode_json(row.try_get("project_ids").map_err(map_pg_err)?),
        default_vcpu: row.try_get("default_vcpu").map_err(map_pg_err)?,
        min_vcpu: row.try_get("min_vcpu").map_err(map_pg_err)?,
        max_vcpu: row.try_get("max_vcpu").map_err(map_pg_err)?,
        default_memory_mb: row.try_get("default_memory_mb").map_err(map_pg_err)?,
        min_memory_mb: row.try_get("min_memory_mb").map_err(map_pg_err)?,
        max_memory_mb: row.try_get("max_memory_mb").map_err(map_pg_err)?,
        allow_downgrade_vcpu: row.try_get("allow_downgrade_vcpu").map_err(map_pg_err)?,
        max_cloned_vms: row.try_get("max_cloned_vms").map_err(map_pg_err)?,
        max_concurrent_cloning: row.try_get("max_concurrent_cloning").map_err(map_pg_err)?,
        auto_scale_enabled: row.try_get("auto_scale_enabled").map_err(map_pg_err)?,
        default_power_policy: row.try_get("default_power_policy").map_err(map_pg_err)?,
        reclaim_mode: row.try_get("reclaim_mode").map_err(map_pg_err)?,
        reclaim_idle_hours: row.try_get("reclaim_idle_hours").map_err(map_pg_err)?,
        reclaim_force_delete: row.try_get("reclaim_force_delete").map_err(map_pg_err)?,
        enabled: row.try_get("enabled").map_err(map_pg_err)?,
        description: row.try_get("description").map_err(map_pg_err)?,
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
        ..Default::default()
    })
}

fn scan_hci_clone_op(row: &PgRow) -> StoreResult<domain::HCICloneOperation> {
    Ok(domain::HCICloneOperation {
        id: row.try_get("id").map_err(map_pg_err)?,
        cluster_id: row.try_get("cluster_id").map_err(map_pg_err)?,
        template_id: row
            .try_get::<Option<String>, _>("template_id")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        action: row.try_get("action").map_err(map_pg_err)?,
        status: row.try_get("status").map_err(map_pg_err)?,
        trigger_source: row.try_get("trigger_source").map_err(map_pg_err)?,
        trigger_task_id: row.try_get("trigger_task_id").map_err(map_pg_err)?,
        source_vm_id: row.try_get("source_vm_id").map_err(map_pg_err)?,
        source_snapshot_id: row.try_get("source_snapshot_id").map_err(map_pg_err)?,
        clone_type: row.try_get("clone_type").map_err(map_pg_err)?,
        target_vm_name: row.try_get("target_vm_name").map_err(map_pg_err)?,
        target_vcpu: row.try_get("target_vcpu").map_err(map_pg_err)?,
        target_memory_mb: row.try_get("target_memory_mb").map_err(map_pg_err)?,
        target_project_ids: decode_json(row.try_get("target_project_ids").map_err(map_pg_err)?),
        target_power_policy: row.try_get("target_power_policy").map_err(map_pg_err)?,
        new_vm_id: row.try_get("new_vm_id").map_err(map_pg_err)?,
        new_mac_addresses: decode_json(row.try_get("new_mac_addresses").map_err(map_pg_err)?),
        claimed_machine_code: row.try_get("claimed_machine_code").map_err(map_pg_err)?,
        provider_task_id: row.try_get("provider_task_id").map_err(map_pg_err)?,
        requested_by_user_id: row.try_get("requested_by_user_id").map_err(map_pg_err)?,
        reason: row.try_get("reason").map_err(map_pg_err)?,
        error_message: row.try_get("error_message").map_err(map_pg_err)?,
        started_at: row.try_get("started_at").map_err(map_pg_err)?,
        completed_at: row.try_get("completed_at").map_err(map_pg_err)?,
        auto_destroy_at: row.try_get("auto_destroy_at").map_err(map_pg_err)?,
        idle_ttl_minutes: row
            .try_get::<Option<i32>, _>("idle_ttl_minutes")
            .map_err(map_pg_err)?
            .unwrap_or(0),
        requested_by_session_id: row
            .try_get::<Option<String>, _>("requested_by_session_id")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        force_delete: row
            .try_get::<Option<bool>, _>("force_delete")
            .map_err(map_pg_err)?
            .unwrap_or(false),
        batch_key: row
            .try_get::<Option<String>, _>("batch_key")
            .map_err(map_pg_err)?
            .unwrap_or_default(),
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
        ..Default::default()
    })
}

fn scan_system_alert(row: &PgRow) -> StoreResult<domain::SystemAlert> {
    Ok(domain::SystemAlert {
        id: row.try_get("id").map_err(map_pg_err)?,
        level: row.try_get("level").map_err(map_pg_err)?,
        status: row.try_get("status").map_err(map_pg_err)?,
        source: row.try_get("source").map_err(map_pg_err)?,
        fingerprint: row.try_get("fingerprint").map_err(map_pg_err)?,
        title: row.try_get("title").map_err(map_pg_err)?,
        message: row.try_get("message").map_err(map_pg_err)?,
        payload: decode_json(row.try_get("payload").map_err(map_pg_err)?),
        resolved_at: row.try_get("resolved_at").map_err(map_pg_err)?,
        resolved_by: row.try_get("resolved_by").map_err(map_pg_err)?,
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    })
}

impl PostgresStore {
    pub(crate) async fn pg_delete_machine(&self, machine_code: &str) -> StoreResult<()> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        // 与 pg_update_project_fields 保持完全一致的锁序：先按 id 升序锁受影响 projects，再删 machines（级联删 project_machines）
        let mut affected_pids: Vec<String> = sqlx::query_scalar(
            r#"
            SELECT id FROM projects
            WHERE machine_codes @> to_jsonb(ARRAY[$1]::text[])
               OR id IN (SELECT project_id FROM project_machines WHERE machine_code = $1)
            ORDER BY id ASC
            "#,
        )
        .bind(machine_code)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_pg_err)?;
        affected_pids.sort();
        affected_pids.dedup();

        if !affected_pids.is_empty() {
            let rows = sqlx::query(
                "SELECT id, machine_codes FROM projects WHERE id = ANY($1) ORDER BY id ASC FOR UPDATE",
            )
            .bind(&affected_pids)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_pg_err)?;
            for r in &rows {
                let pid: String = r.try_get("id").map_err(map_pg_err)?;
                let codes: Vec<String> =
                    decode_json(r.try_get("machine_codes").map_err(map_pg_err)?);
                if codes.iter().any(|c| c == machine_code) {
                    let filtered: Vec<String> =
                        codes.into_iter().filter(|c| c != machine_code).collect();
                    sqlx::query(
                        "UPDATE projects SET machine_codes = $2, updated_at = NOW() WHERE id = $1",
                    )
                    .bind(&pid)
                    .bind(Json(to_json_value(&filtered)))
                    .execute(&mut *tx)
                    .await
                    .map_err(map_pg_err)?;
                }
            }
        }

        let res = sqlx::query("DELETE FROM machines WHERE machine_code = $1")
            .bind(machine_code)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        tx.commit().await.map_err(map_pg_err)?;
        Ok(())
    }

    pub(crate) async fn pg_set_machine_projects(
        &self,
        machine_code: &str,
        project_ids: &[String],
    ) -> StoreResult<()> {
        let want: HashSet<String> = project_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let exists: Option<i32> =
            sqlx::query_scalar("SELECT 1 FROM machines WHERE machine_code = $1 FOR KEY SHARE")
                .bind(machine_code)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_pg_err)?;
        if exists.is_none() {
            return Err(StoreError::NotFound);
        }

        // 先收集当前已关联项目 + 目标项目，按 id 升序锁 projects 行（与 pg_update_project_fields 同锁序，零死锁、零锁全表）
        let mut affected: Vec<String> = sqlx::query_scalar(
            r#"
            SELECT id FROM projects
            WHERE machine_codes @> to_jsonb(ARRAY[$1]::text[])
               OR id IN (SELECT project_id FROM project_machines WHERE machine_code = $1)
            "#,
        )
        .bind(machine_code)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_pg_err)?;
        affected.extend(want.iter().cloned());
        affected.sort();
        affected.dedup();

        let mut valid_want: Vec<String> = Vec::new();
        if !affected.is_empty() {
            let rows = sqlx::query(
                "SELECT id, machine_codes FROM projects WHERE id = ANY($1) ORDER BY id ASC FOR UPDATE",
            )
            .bind(&affected)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_pg_err)?;
            for r in &rows {
                let pid: String = r.try_get("id").map_err(map_pg_err)?;
                let codes: Vec<String> =
                    decode_json(r.try_get("machine_codes").map_err(map_pg_err)?);
                let has = codes.iter().any(|c| c == machine_code);
                let want_this = want.contains(&pid);
                if want_this {
                    valid_want.push(pid.clone());
                }
                if want_this && !has {
                    let mut next = codes;
                    next.push(machine_code.to_string());
                    sqlx::query(
                        "UPDATE projects SET machine_codes = $2, updated_at = NOW() WHERE id = $1",
                    )
                    .bind(&pid)
                    .bind(Json(to_json_value(&next)))
                    .execute(&mut *tx)
                    .await
                    .map_err(map_pg_err)?;
                } else if !want_this && has {
                    let next: Vec<String> =
                        codes.into_iter().filter(|c| c != machine_code).collect();
                    sqlx::query(
                        "UPDATE projects SET machine_codes = $2, updated_at = NOW() WHERE id = $1",
                    )
                    .bind(&pid)
                    .bind(Json(to_json_value(&next)))
                    .execute(&mut *tx)
                    .await
                    .map_err(map_pg_err)?;
                }
            }
        }

        sqlx::query("DELETE FROM project_machines WHERE machine_code = $1")
            .bind(machine_code)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        for pid in &valid_want {
            sqlx::query(
                r#"
                INSERT INTO project_machines (project_id, machine_code)
                VALUES ($1, $2)
                ON CONFLICT (project_id, machine_code) DO NOTHING
                "#,
            )
            .bind(pid)
            .bind(machine_code)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        }
        tx.commit().await.map_err(map_pg_err)?;
        Ok(())
    }

    pub(crate) async fn pg_add_machine_projects(
        &self,
        machine_code: &str,
        project_ids: &[String],
    ) -> StoreResult<()> {
        let mut target_pids: Vec<String> = project_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        target_pids.sort();
        target_pids.dedup();
        if target_pids.is_empty() {
            return Ok(());
        }

        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let exists: Option<i32> =
            sqlx::query_scalar("SELECT 1 FROM machines WHERE machine_code = $1 FOR KEY SHARE")
                .bind(machine_code)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_pg_err)?;
        if exists.is_none() {
            return Err(StoreError::NotFound);
        }

        let rows = sqlx::query(
            "SELECT id, machine_codes FROM projects WHERE id = ANY($1) ORDER BY id ASC FOR UPDATE",
        )
        .bind(&target_pids)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_pg_err)?;
        for r in &rows {
            let pid: String = r.try_get("id").map_err(map_pg_err)?;
            let mut codes: Vec<String> =
                decode_json(r.try_get("machine_codes").map_err(map_pg_err)?);
            if !codes.iter().any(|c| c == machine_code) {
                codes.push(machine_code.to_string());
                sqlx::query(
                    "UPDATE projects SET machine_codes = $2, updated_at = NOW() WHERE id = $1",
                )
                .bind(&pid)
                .bind(Json(to_json_value(&codes)))
                .execute(&mut *tx)
                .await
                .map_err(map_pg_err)?;
            }
            sqlx::query(
                r#"
                INSERT INTO project_machines (project_id, machine_code)
                VALUES ($1, $2)
                ON CONFLICT (project_id, machine_code) DO NOTHING
                "#,
            )
            .bind(&pid)
            .bind(machine_code)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        }
        tx.commit().await.map_err(map_pg_err)?;
        Ok(())
    }

    pub(crate) async fn pg_remove_machine_projects(
        &self,
        machine_code: &str,
        project_ids: &[String],
    ) -> StoreResult<()> {
        let mut target_pids: Vec<String> = project_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        target_pids.sort();
        target_pids.dedup();
        if target_pids.is_empty() {
            return Ok(());
        }

        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let exists: Option<i32> =
            sqlx::query_scalar("SELECT 1 FROM machines WHERE machine_code = $1 FOR KEY SHARE")
                .bind(machine_code)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_pg_err)?;
        if exists.is_none() {
            return Err(StoreError::NotFound);
        }

        let rows = sqlx::query(
            "SELECT id, machine_codes FROM projects WHERE id = ANY($1) ORDER BY id ASC FOR UPDATE",
        )
        .bind(&target_pids)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_pg_err)?;
        for r in &rows {
            let pid: String = r.try_get("id").map_err(map_pg_err)?;
            let codes: Vec<String> = decode_json(r.try_get("machine_codes").map_err(map_pg_err)?);
            if codes.iter().any(|c| c == machine_code) {
                let next: Vec<String> = codes.into_iter().filter(|c| c != machine_code).collect();
                sqlx::query(
                    "UPDATE projects SET machine_codes = $2, updated_at = NOW() WHERE id = $1",
                )
                .bind(&pid)
                .bind(Json(to_json_value(&next)))
                .execute(&mut *tx)
                .await
                .map_err(map_pg_err)?;
            }
        }
        sqlx::query(
            "DELETE FROM project_machines WHERE machine_code = $1 AND project_id = ANY($2)",
        )
        .bind(machine_code)
        .bind(&target_pids)
        .execute(&mut *tx)
        .await
        .map_err(map_pg_err)?;
        tx.commit().await.map_err(map_pg_err)?;
        Ok(())
    }

    pub(crate) async fn pg_list_machine_project_map(
        &self,
    ) -> StoreResult<HashMap<String, Vec<String>>> {
        let rows = sqlx::query(
            r#"
            SELECT p.id, p.machine_codes, COALESCE(pm.codes, ARRAY[]::text[]) AS pm_codes
            FROM projects p
            LEFT JOIN (
                SELECT project_id, ARRAY_AGG(machine_code ORDER BY machine_code) AS codes
                FROM project_machines
                GROUP BY project_id
            ) pm ON pm.project_id = p.id
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let mut sets: HashMap<String, HashSet<String>> = HashMap::new();
        for r in &rows {
            let pid: String = r.try_get("id").map_err(map_pg_err)?;
            let mut codes: Vec<String> =
                decode_json(r.try_get("machine_codes").map_err(map_pg_err)?);
            let pm_codes: Vec<String> = r.try_get("pm_codes").unwrap_or_default();
            crate::store::postgres::merge_snapshot_codes(&mut codes, pm_codes);
            for raw in codes {
                let c = raw.trim();
                if !c.is_empty() && !pid.trim().is_empty() {
                    sets.entry(c.to_string()).or_default().insert(pid.clone());
                }
            }
        }

        let mut out = HashMap::with_capacity(sets.len());
        for (code, set) in sets {
            let mut ids: Vec<String> = set.into_iter().collect();
            ids.sort();
            out.insert(code, ids);
        }
        Ok(out)
    }

    pub(crate) async fn pg_list_tasks_by_machine(
        &self,
        machine_code: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::Task>> {
        let limit = if limit == 0 || limit > 200 { 30 } else { limit };
        let rows = sqlx::query(
            r#"
            SELECT DISTINCT t.id, t.created_at
            FROM tasks t
            JOIN task_machine_allocations a ON a.task_id = t.id
            WHERE a.machine_code = $1
            ORDER BY t.created_at DESC
            LIMIT $2
            "#,
        )
        .bind(machine_code)
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            if let Ok(id) = r.try_get::<String, _>("id") {
                if let Ok(task) = self.get_task(&id).await {
                    out.push(task);
                }
            }
        }
        Ok(out)
    }

    pub(crate) async fn pg_list_favorite_machine_codes(
        &self,
        user_id: &str,
    ) -> StoreResult<Vec<String>> {
        let rows = sqlx::query(
            "SELECT machine_code FROM user_machine_favorites WHERE user_id = $1 ORDER BY created_at DESC",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        rows.iter()
            .map(|r| r.try_get("machine_code").map_err(map_pg_err))
            .collect()
    }

    pub(crate) async fn pg_add_favorite_machine(
        &self,
        user_id: &str,
        machine_code: &str,
    ) -> StoreResult<()> {
        self.get_machine(machine_code).await?;
        sqlx::query(
            r#"
            INSERT INTO user_machine_favorites (user_id, machine_code)
            VALUES ($1, $2)
            ON CONFLICT (user_id, machine_code) DO NOTHING
            "#,
        )
        .bind(user_id)
        .bind(machine_code)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        Ok(())
    }

    pub(crate) async fn pg_remove_favorite_machine(
        &self,
        user_id: &str,
        machine_code: &str,
    ) -> StoreResult<()> {
        sqlx::query("DELETE FROM user_machine_favorites WHERE user_id = $1 AND machine_code = $2")
            .bind(user_id)
            .bind(machine_code)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        Ok(())
    }

    pub(crate) async fn pg_create_hci_cluster(
        &self,
        mut c: domain::HCICluster,
    ) -> StoreResult<domain::HCICluster> {
        let cap = c
            .last_capacity_snapshot
            .as_ref()
            .map(|s| Json(to_json_value(s)));
        let row = sqlx::query(
            r#"
            INSERT INTO hci_clusters (
                id, name, provider_type, base_url, auth_type, auth_username,
                auth_secret_ciphertext, auth_secret_nonce, auth_header_name,
                extra_headers_ciphertext, extra_headers_nonce, extra_header_keys,
                provider_options, verify_ssl, timeout_seconds, enabled, auto_schedule_enabled, description,
                max_vcpu_budget, max_memory_mb_budget, max_running_vms,
                min_free_vcpu_reserve, min_free_memory_mb_reserve, max_cpu_usage_percent,
                max_concurrent_booting, idle_shutdown_minutes, min_boot_hold_minutes,
                boot_timeout_seconds, graceful_shutdown_timeout_seconds, warm_standby_count,
                last_capacity_snapshot, last_synced_at, last_error
            ) VALUES (
                $1,$2,$3,$4,$5,$6,
                $7,$8,$9,
                $10,$11,$12,
                $13,$14,$15,$16,$17,$18,
                $19,$20,$21,
                $22,$23,$24,
                $25,$26,$27,
                $28,$29,$30,
                $31,$32,$33
            )
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&c.id)
        .bind(&c.name)
        .bind(&c.provider_type)
        .bind(&c.base_url)
        .bind(&c.auth_type)
        .bind(&c.auth_username)
        .bind(&c.auth_secret_ciphertext)
        .bind(&c.auth_secret_nonce)
        .bind(&c.auth_header_name)
        .bind(&c.extra_headers_ciphertext)
        .bind(&c.extra_headers_nonce)
        .bind(Json(to_json_value(&c.extra_header_keys)))
        .bind(Json(to_json_value(&c.provider_options)))
        .bind(c.verify_ssl)
        .bind(c.timeout_seconds)
        .bind(c.enabled)
        .bind(c.auto_schedule_enabled)
        .bind(&c.description)
        .bind(c.max_vcpu_budget)
        .bind(c.max_memory_mb_budget)
        .bind(c.max_running_vms)
        .bind(c.min_free_vcpu_reserve)
        .bind(c.min_free_memory_mb_reserve)
        .bind(c.max_cpu_usage_percent)
        .bind(c.max_concurrent_booting)
        .bind(c.idle_shutdown_minutes)
        .bind(c.min_boot_hold_minutes)
        .bind(c.boot_timeout_seconds)
        .bind(c.graceful_shutdown_timeout_seconds)
        .bind(c.warm_standby_count)
        .bind(cap)
        .bind(c.last_synced_at)
        .bind(&c.last_error)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        c.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        c.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        c.has_auth_secret = !c.auth_secret_ciphertext.is_empty();
        Ok(c)
    }

    pub(crate) async fn pg_update_hci_cluster(
        &self,
        mut c: domain::HCICluster,
    ) -> StoreResult<domain::HCICluster> {
        let cap = c
            .last_capacity_snapshot
            .as_ref()
            .map(|s| Json(to_json_value(s)));
        let row = sqlx::query(
            r#"
            UPDATE hci_clusters SET
                name = $2, provider_type = $3, base_url = $4, auth_type = $5, auth_username = $6,
                auth_secret_ciphertext = $7, auth_secret_nonce = $8, auth_header_name = $9,
                extra_headers_ciphertext = $10, extra_headers_nonce = $11, extra_header_keys = $12,
                provider_options = $13, verify_ssl = $14, timeout_seconds = $15, enabled = $16,
                auto_schedule_enabled = $17, description = $18,
                max_vcpu_budget = $19, max_memory_mb_budget = $20, max_running_vms = $21,
                min_free_vcpu_reserve = $22, min_free_memory_mb_reserve = $23, max_cpu_usage_percent = $24,
                max_concurrent_booting = $25, idle_shutdown_minutes = $26, min_boot_hold_minutes = $27,
                boot_timeout_seconds = $28, graceful_shutdown_timeout_seconds = $29, warm_standby_count = $30,
                last_capacity_snapshot = $31, last_synced_at = $32, last_error = $33, updated_at = NOW()
            WHERE id = $1
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&c.id)
        .bind(&c.name)
        .bind(&c.provider_type)
        .bind(&c.base_url)
        .bind(&c.auth_type)
        .bind(&c.auth_username)
        .bind(&c.auth_secret_ciphertext)
        .bind(&c.auth_secret_nonce)
        .bind(&c.auth_header_name)
        .bind(&c.extra_headers_ciphertext)
        .bind(&c.extra_headers_nonce)
        .bind(Json(to_json_value(&c.extra_header_keys)))
        .bind(Json(to_json_value(&c.provider_options)))
        .bind(c.verify_ssl)
        .bind(c.timeout_seconds)
        .bind(c.enabled)
        .bind(c.auto_schedule_enabled)
        .bind(&c.description)
        .bind(c.max_vcpu_budget)
        .bind(c.max_memory_mb_budget)
        .bind(c.max_running_vms)
        .bind(c.min_free_vcpu_reserve)
        .bind(c.min_free_memory_mb_reserve)
        .bind(c.max_cpu_usage_percent)
        .bind(c.max_concurrent_booting)
        .bind(c.idle_shutdown_minutes)
        .bind(c.min_boot_hold_minutes)
        .bind(c.boot_timeout_seconds)
        .bind(c.graceful_shutdown_timeout_seconds)
        .bind(c.warm_standby_count)
        .bind(cap)
        .bind(c.last_synced_at)
        .bind(&c.last_error)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        c.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        c.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        c.has_auth_secret = !c.auth_secret_ciphertext.is_empty();
        Ok(c)
    }

    pub(crate) async fn pg_update_hci_cluster_sync_state(
        &self,
        id: &str,
        capacity_snapshot: Option<domain::HCICapacitySnapshot>,
        update_capacity: bool,
        last_synced_at: Option<chrono::DateTime<chrono::Utc>>,
        last_error: String,
    ) -> StoreResult<()> {
        let cap = capacity_snapshot.as_ref().map(|s| Json(to_json_value(s)));
        let res = sqlx::query(
            r#"
            UPDATE hci_clusters SET
                last_capacity_snapshot = CASE WHEN $2 THEN $3 ELSE last_capacity_snapshot END,
                last_synced_at = COALESCE($4, last_synced_at),
                last_error = $5,
                updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(id)
        .bind(update_capacity)
        .bind(cap)
        .bind(last_synced_at)
        .bind(&last_error)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn pg_get_hci_cluster(&self, id: &str) -> StoreResult<domain::HCICluster> {
        let sql = format!("SELECT {HCI_CLUSTER_SELECT_COLUMNS} FROM hci_clusters WHERE id = $1");
        let row = sqlx::query(&sql)
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        scan_hci_cluster(&row)
    }

    pub(crate) async fn pg_list_hci_clusters(&self) -> StoreResult<Vec<domain::HCICluster>> {
        let sql = format!(
            "SELECT {HCI_CLUSTER_SELECT_COLUMNS} FROM hci_clusters ORDER BY created_at DESC, name ASC"
        );
        let rows = sqlx::query(&sql)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(scan_hci_cluster).collect()
    }

    pub(crate) async fn pg_delete_hci_cluster(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM hci_clusters WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn pg_create_hci_power_operation(
        &self,
        mut op: domain::HCIPowerOperation,
    ) -> StoreResult<domain::HCIPowerOperation> {
        let row = sqlx::query(
            r#"
            INSERT INTO hci_power_operations (
                id, cluster_id, machine_code, vm_id, action, status, trigger_source,
                trigger_task_id, reason, provider_task_id, requested_by_user_id,
                started_at, completed_at, error_message
            ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&op.id)
        .bind(&op.cluster_id)
        .bind(&op.machine_code)
        .bind(&op.vm_id)
        .bind(&op.action)
        .bind(&op.status)
        .bind(&op.trigger_source)
        .bind(&op.trigger_task_id)
        .bind(&op.reason)
        .bind(&op.provider_task_id)
        .bind(&op.requested_by_user_id)
        .bind(op.started_at)
        .bind(op.completed_at)
        .bind(&op.error_message)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        op.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        op.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(op)
    }

    pub(crate) async fn pg_update_hci_power_operation(
        &self,
        op: domain::HCIPowerOperation,
    ) -> StoreResult<()> {
        let res = sqlx::query(
            r#"
            UPDATE hci_power_operations SET
                status = $2, provider_task_id = $3, reason = $4,
                started_at = $5, completed_at = $6, error_message = $7, updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(&op.id)
        .bind(&op.status)
        .bind(&op.provider_task_id)
        .bind(&op.reason)
        .bind(op.started_at)
        .bind(op.completed_at)
        .bind(&op.error_message)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn pg_get_hci_power_operation(
        &self,
        id: &str,
    ) -> StoreResult<domain::HCIPowerOperation> {
        let sql =
            format!("SELECT {HCI_POWER_OP_SELECT_COLUMNS} FROM hci_power_operations WHERE id = $1");
        let row = sqlx::query(&sql)
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        scan_hci_power_op(&row)
    }

    pub(crate) async fn pg_list_hci_power_operations(
        &self,
        cluster_id: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::HCIPowerOperation>> {
        let limit = if limit == 0 || limit > 200 { 50 } else { limit };
        let rows = if !cluster_id.trim().is_empty() {
            let sql = format!(
                "SELECT {HCI_POWER_OP_SELECT_COLUMNS} FROM hci_power_operations WHERE cluster_id = $1 ORDER BY created_at DESC LIMIT $2"
            );
            sqlx::query(&sql)
                .bind(cluster_id)
                .bind(limit as i64)
                .fetch_all(&self.pool)
                .await
                .map_err(map_pg_err)?
        } else {
            let sql = format!(
                "SELECT {HCI_POWER_OP_SELECT_COLUMNS} FROM hci_power_operations ORDER BY created_at DESC LIMIT $1"
            );
            sqlx::query(&sql)
                .bind(limit as i64)
                .fetch_all(&self.pool)
                .await
                .map_err(map_pg_err)?
        };
        rows.iter().map(scan_hci_power_op).collect()
    }

    pub(crate) async fn pg_list_active_hci_power_operations(
        &self,
    ) -> StoreResult<Vec<domain::HCIPowerOperation>> {
        let sql = format!(
            "SELECT {HCI_POWER_OP_SELECT_COLUMNS} FROM hci_power_operations WHERE status IN ('pending', 'dispatched', 'graceful_stopping', 'waiting_ready') ORDER BY created_at ASC"
        );
        let rows = sqlx::query(&sql)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(scan_hci_power_op).collect()
    }

    pub(crate) async fn pg_create_hci_vm_template(
        &self,
        mut t: domain::HCIVmTemplate,
    ) -> StoreResult<domain::HCIVmTemplate> {
        let row = sqlx::query(
            r#"
            INSERT INTO hci_vm_templates (
                id, cluster_id, name, os_type, source_vm_id, source_vm_name,
                source_snapshot_id, source_snapshot_name, target_group_id, clone_type, name_prefix,
                project_ids, default_vcpu, min_vcpu, max_vcpu, default_memory_mb, min_memory_mb, max_memory_mb,
                allow_downgrade_vcpu, max_cloned_vms, max_concurrent_cloning, auto_scale_enabled,
                default_power_policy, reclaim_mode, reclaim_idle_hours, reclaim_force_delete,
                enabled, description
            ) VALUES (
                $1,$2,$3,$4,$5,$6,
                $7,$8,$9,$10,$11,
                $12,$13,$14,$15,$16,$17,$18,
                $19,$20,$21,$22,
                $23,$24,$25,$26,
                $27,$28
            )
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&t.id)
        .bind(&t.cluster_id)
        .bind(&t.name)
        .bind(&t.os_type)
        .bind(&t.source_vm_id)
        .bind(&t.source_vm_name)
        .bind(&t.source_snapshot_id)
        .bind(&t.source_snapshot_name)
        .bind(&t.target_group_id)
        .bind(&t.clone_type)
        .bind(&t.name_prefix)
        .bind(Json(to_json_value(&t.project_ids)))
        .bind(t.default_vcpu)
        .bind(t.min_vcpu)
        .bind(t.max_vcpu)
        .bind(t.default_memory_mb)
        .bind(t.min_memory_mb)
        .bind(t.max_memory_mb)
        .bind(t.allow_downgrade_vcpu)
        .bind(t.max_cloned_vms)
        .bind(t.max_concurrent_cloning)
        .bind(t.auto_scale_enabled)
        .bind(&t.default_power_policy)
        .bind(&t.reclaim_mode)
        .bind(t.reclaim_idle_hours)
        .bind(t.reclaim_force_delete)
        .bind(t.enabled)
        .bind(&t.description)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        t.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        t.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(t)
    }

    pub(crate) async fn pg_update_hci_vm_template(
        &self,
        mut t: domain::HCIVmTemplate,
    ) -> StoreResult<domain::HCIVmTemplate> {
        let row = sqlx::query(
            r#"
            UPDATE hci_vm_templates SET
                name = $2, os_type = $3, source_vm_id = $4, source_vm_name = $5,
                source_snapshot_id = $6, source_snapshot_name = $7, target_group_id = $8,
                clone_type = $9, name_prefix = $10, project_ids = $11,
                default_vcpu = $12, min_vcpu = $13, max_vcpu = $14,
                default_memory_mb = $15, min_memory_mb = $16, max_memory_mb = $17,
                allow_downgrade_vcpu = $18, max_cloned_vms = $19, max_concurrent_cloning = $20,
                auto_scale_enabled = $21, default_power_policy = $22, reclaim_mode = $23,
                reclaim_idle_hours = $24, reclaim_force_delete = $25, enabled = $26,
                description = $27, updated_at = NOW()
            WHERE id = $1
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&t.id)
        .bind(&t.name)
        .bind(&t.os_type)
        .bind(&t.source_vm_id)
        .bind(&t.source_vm_name)
        .bind(&t.source_snapshot_id)
        .bind(&t.source_snapshot_name)
        .bind(&t.target_group_id)
        .bind(&t.clone_type)
        .bind(&t.name_prefix)
        .bind(Json(to_json_value(&t.project_ids)))
        .bind(t.default_vcpu)
        .bind(t.min_vcpu)
        .bind(t.max_vcpu)
        .bind(t.default_memory_mb)
        .bind(t.min_memory_mb)
        .bind(t.max_memory_mb)
        .bind(t.allow_downgrade_vcpu)
        .bind(t.max_cloned_vms)
        .bind(t.max_concurrent_cloning)
        .bind(t.auto_scale_enabled)
        .bind(&t.default_power_policy)
        .bind(&t.reclaim_mode)
        .bind(t.reclaim_idle_hours)
        .bind(t.reclaim_force_delete)
        .bind(t.enabled)
        .bind(&t.description)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        t.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        t.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(t)
    }

    pub(crate) async fn pg_get_hci_vm_template(
        &self,
        id: &str,
    ) -> StoreResult<domain::HCIVmTemplate> {
        let sql =
            format!("SELECT {HCI_TEMPLATE_SELECT_COLUMNS} FROM hci_vm_templates WHERE id = $1");
        let row = sqlx::query(&sql)
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        scan_hci_vm_template(&row)
    }

    pub(crate) async fn pg_list_hci_vm_templates(
        &self,
        cluster_id: &str,
    ) -> StoreResult<Vec<domain::HCIVmTemplate>> {
        let rows = if !cluster_id.trim().is_empty() {
            let sql = format!(
                "SELECT {HCI_TEMPLATE_SELECT_COLUMNS} FROM hci_vm_templates WHERE cluster_id = $1 ORDER BY created_at ASC, name ASC"
            );
            sqlx::query(&sql)
                .bind(cluster_id)
                .fetch_all(&self.pool)
                .await
                .map_err(map_pg_err)?
        } else {
            let sql = format!(
                "SELECT {HCI_TEMPLATE_SELECT_COLUMNS} FROM hci_vm_templates ORDER BY created_at ASC, name ASC"
            );
            sqlx::query(&sql)
                .fetch_all(&self.pool)
                .await
                .map_err(map_pg_err)?
        };
        rows.iter().map(scan_hci_vm_template).collect()
    }

    pub(crate) async fn pg_delete_hci_vm_template(&self, id: &str) -> StoreResult<()> {
        let _ = sqlx::query("UPDATE machines SET hci_template_id = '' WHERE hci_template_id = $1")
            .bind(id)
            .execute(&self.pool)
            .await;
        let res = sqlx::query("DELETE FROM hci_vm_templates WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn pg_create_hci_clone_operation(
        &self,
        mut op: domain::HCICloneOperation,
    ) -> StoreResult<domain::HCICloneOperation> {
        let row = sqlx::query(
            r#"
            INSERT INTO hci_clone_operations (
                id, cluster_id, template_id, action, status, trigger_source, trigger_task_id,
                source_vm_id, source_snapshot_id, clone_type, target_vm_name,
                target_vcpu, target_memory_mb, target_project_ids, target_power_policy,
                new_vm_id, new_mac_addresses, claimed_machine_code, provider_task_id,
                requested_by_user_id, reason, error_message, started_at, completed_at,
                auto_destroy_at, idle_ttl_minutes, requested_by_session_id, force_delete, batch_key
            ) VALUES (
                $1,$2,$3,$4,$5,$6,$7,
                $8,$9,$10,$11,
                $12,$13,$14,$15,
                $16,$17,$18,$19,
                $20,$21,$22,$23,$24,
                $25,$26,$27,$28,$29
            )
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&op.id)
        .bind(&op.cluster_id)
        .bind(nullable_text(&op.template_id))
        .bind(&op.action)
        .bind(&op.status)
        .bind(&op.trigger_source)
        .bind(&op.trigger_task_id)
        .bind(&op.source_vm_id)
        .bind(&op.source_snapshot_id)
        .bind(&op.clone_type)
        .bind(&op.target_vm_name)
        .bind(op.target_vcpu)
        .bind(op.target_memory_mb)
        .bind(Json(to_json_value(&op.target_project_ids)))
        .bind(&op.target_power_policy)
        .bind(&op.new_vm_id)
        .bind(Json(to_json_value(&op.new_mac_addresses)))
        .bind(&op.claimed_machine_code)
        .bind(&op.provider_task_id)
        .bind(&op.requested_by_user_id)
        .bind(&op.reason)
        .bind(&op.error_message)
        .bind(op.started_at)
        .bind(op.completed_at)
        .bind(op.auto_destroy_at)
        .bind(op.idle_ttl_minutes)
        .bind(&op.requested_by_session_id)
        .bind(op.force_delete)
        .bind(&op.batch_key)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        op.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        op.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(op)
    }

    pub(crate) async fn pg_update_hci_clone_operation(
        &self,
        op: domain::HCICloneOperation,
    ) -> StoreResult<()> {
        let res = sqlx::query(
            r#"
            UPDATE hci_clone_operations SET
                status = $2, target_vm_name = $3, target_vcpu = $4, target_memory_mb = $5,
                new_vm_id = $6, new_mac_addresses = $7, claimed_machine_code = $8,
                provider_task_id = $9, reason = $10, error_message = $11,
                started_at = $12, completed_at = $13, auto_destroy_at = $14,
                force_delete = $15, batch_key = $16, updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(&op.id)
        .bind(&op.status)
        .bind(&op.target_vm_name)
        .bind(op.target_vcpu)
        .bind(op.target_memory_mb)
        .bind(&op.new_vm_id)
        .bind(Json(to_json_value(&op.new_mac_addresses)))
        .bind(&op.claimed_machine_code)
        .bind(&op.provider_task_id)
        .bind(&op.reason)
        .bind(&op.error_message)
        .bind(op.started_at)
        .bind(op.completed_at)
        .bind(op.auto_destroy_at)
        .bind(op.force_delete)
        .bind(&op.batch_key)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn pg_get_hci_clone_operation(
        &self,
        id: &str,
    ) -> StoreResult<domain::HCICloneOperation> {
        let sql =
            format!("SELECT {HCI_CLONE_OP_SELECT_COLUMNS} FROM hci_clone_operations WHERE id = $1");
        let row = sqlx::query(&sql)
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        scan_hci_clone_op(&row)
    }

    pub(crate) async fn pg_list_hci_clone_operations(
        &self,
        cluster_id: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::HCICloneOperation>> {
        let limit = if limit == 0 || limit > 500 {
            100
        } else {
            limit
        };
        let rows = if !cluster_id.trim().is_empty() {
            let sql = format!(
                "SELECT {HCI_CLONE_OP_SELECT_COLUMNS} FROM hci_clone_operations WHERE cluster_id = $1 ORDER BY created_at DESC LIMIT $2"
            );
            sqlx::query(&sql)
                .bind(cluster_id)
                .bind(limit as i64)
                .fetch_all(&self.pool)
                .await
                .map_err(map_pg_err)?
        } else {
            let sql = format!(
                "SELECT {HCI_CLONE_OP_SELECT_COLUMNS} FROM hci_clone_operations ORDER BY created_at DESC LIMIT $1"
            );
            sqlx::query(&sql)
                .bind(limit as i64)
                .fetch_all(&self.pool)
                .await
                .map_err(map_pg_err)?
        };
        rows.iter().map(scan_hci_clone_op).collect()
    }

    pub(crate) async fn pg_list_active_hci_clone_operations(
        &self,
    ) -> StoreResult<Vec<domain::HCICloneOperation>> {
        let sql = format!(
            "SELECT {HCI_CLONE_OP_SELECT_COLUMNS} FROM hci_clone_operations WHERE status IN ('pending', 'preparing_template', 'cloning', 'configuring', 'booting', 'waiting_claim') ORDER BY created_at ASC"
        );
        let rows = sqlx::query(&sql)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(scan_hci_clone_op).collect()
    }

    pub(crate) async fn pg_list_hci_clone_operations_by_task(
        &self,
        task_id: &str,
    ) -> StoreResult<Vec<domain::HCICloneOperation>> {
        let tid = task_id.trim();
        if tid.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT {HCI_CLONE_OP_SELECT_COLUMNS} FROM hci_clone_operations WHERE trigger_task_id = $1 ORDER BY created_at ASC"
        );
        let rows = sqlx::query(&sql)
            .bind(tid)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(scan_hci_clone_op).collect()
    }

    pub(crate) async fn pg_upsert_system_alert(
        &self,
        alert: domain::SystemAlert,
    ) -> StoreResult<domain::SystemAlert> {
        let payload_json = Json(to_json_value(&alert.payload));
        if !alert.fingerprint.is_empty() && alert.status == domain::ALERT_STATUS_OPEN {
            let existing: Option<String> = sqlx::query_scalar(
                "SELECT id FROM system_alerts WHERE fingerprint = $1 AND status = 'open' ORDER BY created_at DESC LIMIT 1",
            )
            .bind(&alert.fingerprint)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_pg_err)?;
            if let Some(existing_id) = existing {
                if let Ok(row) = sqlx::query(
                    r#"
                    UPDATE system_alerts SET
                        level = $2, source = $3, title = $4, message = $5, payload = $6, updated_at = NOW()
                    WHERE id = $1
                    RETURNING id, level, status, source, fingerprint, title, message, payload, resolved_at, resolved_by, created_at, updated_at
                    "#,
                )
                .bind(&existing_id)
                .bind(&alert.level)
                .bind(&alert.source)
                .bind(&alert.title)
                .bind(&alert.message)
                .bind(&payload_json)
                .fetch_one(&self.pool)
                .await
                {
                    return scan_system_alert(&row);
                }
            }
        }

        let row = sqlx::query(
            r#"
            INSERT INTO system_alerts (id, level, status, source, fingerprint, title, message, payload)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
            RETURNING id, level, status, source, fingerprint, title, message, payload, resolved_at, resolved_by, created_at, updated_at
            "#,
        )
        .bind(&alert.id)
        .bind(&alert.level)
        .bind(&alert.status)
        .bind(&alert.source)
        .bind(&alert.fingerprint)
        .bind(&alert.title)
        .bind(&alert.message)
        .bind(&payload_json)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_system_alert(&row)
    }

    pub(crate) async fn pg_get_system_alert(&self, id: &str) -> StoreResult<domain::SystemAlert> {
        let row = sqlx::query(
            "SELECT id, level, status, source, fingerprint, title, message, payload, resolved_at, resolved_by, created_at, updated_at FROM system_alerts WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_system_alert(&row)
    }

    pub(crate) async fn pg_list_system_alerts(
        &self,
        status: &str,
        source: &str,
        limit: usize,
    ) -> StoreResult<Vec<domain::SystemAlert>> {
        let limit = if limit == 0 || limit > 200 { 50 } else { limit };
        let mut query = String::from(
            "SELECT id, level, status, source, fingerprint, title, message, payload, resolved_at, resolved_by, created_at, updated_at FROM system_alerts WHERE 1=1",
        );
        let mut idx = 1usize;
        if !status.is_empty() {
            query.push_str(&format!(" AND status = ${idx}"));
            idx += 1;
        }
        if !source.is_empty() {
            query.push_str(&format!(" AND source = ${idx}"));
            idx += 1;
        }
        query.push_str(&format!(" ORDER BY updated_at DESC LIMIT ${idx}"));

        let mut q = sqlx::query(&query);
        if !status.is_empty() {
            q = q.bind(status);
        }
        if !source.is_empty() {
            q = q.bind(source);
        }
        q = q.bind(limit as i64);

        let rows = q.fetch_all(&self.pool).await.map_err(map_pg_err)?;
        rows.iter().map(scan_system_alert).collect()
    }

    pub(crate) async fn pg_resolve_system_alert(
        &self,
        id: &str,
        resolved_by: &str,
    ) -> StoreResult<domain::SystemAlert> {
        let row = sqlx::query(
            r#"
            UPDATE system_alerts
            SET status = 'resolved', resolved_at = NOW(), resolved_by = $2, updated_at = NOW()
            WHERE id = $1
            RETURNING id, level, status, source, fingerprint, title, message, payload, resolved_at, resolved_by, created_at, updated_at
            "#,
        )
        .bind(id)
        .bind(resolved_by)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_system_alert(&row)
    }

    pub(crate) async fn pg_resolve_system_alerts_batch(
        &self,
        ids: &[String],
        resolved_by: &str,
    ) -> StoreResult<usize> {
        let res = if ids.is_empty() {
            sqlx::query(
                r#"
                UPDATE system_alerts
                SET status = 'resolved', resolved_at = NOW(), resolved_by = $1, updated_at = NOW()
                WHERE status = 'open'
                "#,
            )
            .bind(resolved_by)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?
        } else {
            sqlx::query(
                r#"
                UPDATE system_alerts
                SET status = 'resolved', resolved_at = NOW(), resolved_by = $2, updated_at = NOW()
                WHERE id = ANY($1) AND status = 'open'
                "#,
            )
            .bind(ids)
            .bind(resolved_by)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?
        };
        Ok(res.rows_affected() as usize)
    }

    pub(crate) async fn pg_count_open_system_alerts(&self) -> StoreResult<usize> {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM system_alerts WHERE status = 'open'")
                .fetch_one(&self.pool)
                .await
                .map_err(map_pg_err)?;
        Ok(count.max(0) as usize)
    }
}
