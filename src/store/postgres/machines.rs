use chrono::{DateTime, Duration as ChronoDuration, Utc};
use sqlx::types::Json;
use sqlx::Row;

use crate::domain;
use crate::store::postgres::{
    map_pg_err, nullable_text, scan_machine_row, to_json_value, PostgresStore,
    MACHINE_SELECT_COLUMNS,
};
use crate::store::{
    AiLeaseAcquireResult, AiLeaseReleaseResult, MachineAiLeaseAcquire, MachineAiLeaseRelease,
    MachineAiLeaseRollback, MachineExecutionPatch, MachineHciStatePatch, MachineMetadataPatch,
    StoreError, StoreResult,
};

impl PostgresStore {
    pub(crate) async fn pg_upsert_machine_agent_heartbeat(
        &self,
        m: domain::Machine,
        is_register: bool,
    ) -> StoreResult<domain::Machine> {
        let policy = m.effective_hci_power_policy().to_string();
        let power_state = if m.hci_power_state.trim().is_empty() {
            domain::HCI_POWER_UNKNOWN.to_string()
        } else {
            m.hci_power_state.trim().to_string()
        };
        let insert_exec_status = if m.execution_status.trim().is_empty() {
            "idle".to_string()
        } else {
            m.execution_status.trim().to_string()
        };
        let incoming_has_mac = !m.mac_address.trim().is_empty() || !m.mac_addresses.is_empty();
        let sql = format!(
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
                'online',$16,$17,$18,
                $19,$20,$21,$22,$23,
                $24,$25,$26,$27,$28,
                $29,$30,$31,$32,
                $33,$34,$35,$36,
                $37,$38,$39,$40,$41,
                $42,$43,
                $44,$45,$46,$47
            )
            ON CONFLICT (machine_code) DO UPDATE SET
                name = CASE
                    WHEN machines.hci_name_locked OR TRIM(COALESCE(machines.name, '')) <> '' THEN machines.name
                    ELSE EXCLUDED.name
                END,
                hostname = EXCLUDED.hostname,
                os_type = CASE WHEN $48 THEN EXCLUDED.os_type ELSE machines.os_type END,
                os_raw = CASE WHEN $48 THEN EXCLUDED.os_raw ELSE machines.os_raw END,
                arch = CASE WHEN $48 THEN EXCLUDED.arch ELSE machines.arch END,
                advertise_host = EXCLUDED.advertise_host,
                api_port = EXCLUDED.api_port,
                mac_address = CASE WHEN $49 THEN EXCLUDED.mac_address ELSE machines.mac_address END,
                mac_addresses = CASE WHEN $49 THEN EXCLUDED.mac_addresses ELSE machines.mac_addresses END,
                protocol_version = EXCLUDED.protocol_version,
                agent_instance_id = EXCLUDED.agent_instance_id,
                agent_version = CASE WHEN $48 THEN EXCLUDED.agent_version ELSE machines.agent_version END,
                agent_sync_version = GREATEST(machines.agent_sync_version, EXCLUDED.agent_sync_version),
                agent_status = 'online',
                execution_status = CASE
                    WHEN machines.execution_status = 'deleting' THEN 'deleting'
                    WHEN TRIM(COALESCE(machines.ai_diag_session_id, '')) <> '' THEN 'maintenance'
                    WHEN $48
                         AND COALESCE(machines.agent_instance_id, '') <> ''
                         AND machines.agent_instance_id = EXCLUDED.agent_instance_id
                         AND TRIM($50) = '' THEN machines.execution_status
                    WHEN TRIM($50) <> '' THEN TRIM($50)
                    ELSE 'idle'
                END,
                current_execution_id = CASE
                    WHEN machines.execution_status = 'deleting' THEN ''
                    WHEN $48
                         AND COALESCE(machines.agent_instance_id, '') <> ''
                         AND machines.agent_instance_id = EXCLUDED.agent_instance_id
                         AND TRIM($50) = '' THEN machines.current_execution_id
                    ELSE EXCLUDED.current_execution_id
                END,
                current_task_id = CASE
                    WHEN machines.execution_status = 'deleting' THEN ''
                    WHEN $48
                         AND COALESCE(machines.agent_instance_id, '') <> ''
                         AND machines.agent_instance_id = EXCLUDED.agent_instance_id
                         AND TRIM($50) = '' THEN machines.current_task_id
                    ELSE EXCLUDED.current_task_id
                END,
                screen_available = EXCLUDED.screen_available,
                screen_reason = EXCLUDED.screen_reason,
                resources = EXCLUDED.resources,
                resource_history = EXCLUDED.resource_history,
                last_heartbeat_at = GREATEST(machines.last_heartbeat_at, EXCLUDED.last_heartbeat_at),
                hci_power_state = CASE
                    WHEN machines.hci_cluster_id IS NOT NULL AND TRIM(COALESCE(machines.hci_vm_id, '')) <> '' THEN
                        CASE
                            WHEN NOT $48 AND machines.hci_power_state = 'stopping' THEN machines.hci_power_state
                            ELSE 'running'
                        END
                    ELSE machines.hci_power_state
                END,
                hci_power_updated_at = CASE
                    WHEN machines.hci_cluster_id IS NOT NULL AND TRIM(COALESCE(machines.hci_vm_id, '')) <> '' THEN
                        CASE
                            WHEN NOT $48 AND machines.hci_power_state = 'stopping' THEN machines.hci_power_updated_at
                            ELSE EXCLUDED.last_heartbeat_at
                        END
                    ELSE machines.hci_power_updated_at
                END,
                hci_stopped_since = CASE
                    WHEN machines.hci_cluster_id IS NOT NULL AND TRIM(COALESCE(machines.hci_vm_id, '')) <> '' THEN
                        CASE
                            WHEN NOT $48 AND machines.hci_power_state = 'stopping' THEN machines.hci_stopped_since
                            ELSE NULL
                        END
                    ELSE machines.hci_stopped_since
                END,
                hci_boot_failures = CASE
                    WHEN machines.hci_cluster_id IS NOT NULL AND TRIM(COALESCE(machines.hci_vm_id, '')) <> '' THEN 0
                    ELSE machines.hci_boot_failures
                END,
                hci_backoff_until = CASE
                    WHEN machines.hci_cluster_id IS NOT NULL AND TRIM(COALESCE(machines.hci_vm_id, '')) <> '' THEN NULL
                    ELSE machines.hci_backoff_until
                END,
                hci_idle_since = CASE
                    WHEN machines.hci_cluster_id IS NOT NULL AND TRIM(COALESCE(machines.hci_vm_id, '')) <> '' THEN
                        CASE
                            WHEN machines.execution_status = 'deleting' THEN NULL
                            WHEN TRIM(COALESCE(machines.ai_diag_session_id, '')) <> '' THEN NULL
                            WHEN (
                                CASE
                                    WHEN $48
                                         AND COALESCE(machines.agent_instance_id, '') <> ''
                                         AND machines.agent_instance_id = EXCLUDED.agent_instance_id
                                         AND TRIM($50) = '' THEN machines.execution_status
                                    WHEN TRIM($50) <> '' THEN TRIM($50)
                                    ELSE 'idle'
                                END
                            ) = 'idle' THEN COALESCE(machines.hci_idle_since, EXCLUDED.last_heartbeat_at)
                            ELSE NULL
                        END
                    ELSE machines.hci_idle_since
                END,
                updated_at = NOW()
            RETURNING {MACHINE_SELECT_COLUMNS}
            "#
        );

        let row = sqlx::query(&sql)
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
            .bind(&insert_exec_status)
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
            .bind(is_register)
            .bind(incoming_has_mac)
            .bind(m.execution_status.trim())
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;

        scan_machine_row(&row)
    }

    pub(crate) async fn pg_update_machine_metadata(
        &self,
        machine_code: &str,
        patch: MachineMetadataPatch,
    ) -> StoreResult<domain::Machine> {
        let sql = format!(
            r#"
            UPDATE machines
            SET name = COALESCE($2, name),
                description = COALESCE($3, description),
                hci_name_locked = COALESCE($4, hci_name_locked),
                hci_power_policy = COALESCE($5, hci_power_policy),
                updated_at = NOW()
            WHERE machine_code = $1
            RETURNING {MACHINE_SELECT_COLUMNS}
            "#
        );
        let row = sqlx::query(&sql)
            .bind(machine_code)
            .bind(patch.name)
            .bind(patch.description)
            .bind(patch.hci_name_locked)
            .bind(patch.hci_power_policy)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        scan_machine_row(&row)
    }

    pub(crate) async fn pg_update_machine_execution_state(
        &self,
        machine_code: &str,
        patch: MachineExecutionPatch,
    ) -> StoreResult<bool> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let row = sqlx::query(
            r#"
            SELECT agent_status, execution_status, current_execution_id, current_task_id,
                   hci_idle_since, last_heartbeat_at, ai_diag_session_id
            FROM machines
            WHERE machine_code = $1
            FOR UPDATE
            "#,
        )
        .bind(machine_code)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_pg_err)?;

        let mut agent_status: String = row.try_get("agent_status").map_err(map_pg_err)?;
        let mut execution_status: String = row.try_get("execution_status").map_err(map_pg_err)?;
        let mut current_execution_id: String = row
            .try_get::<Option<String>, _>("current_execution_id")
            .map_err(map_pg_err)?
            .unwrap_or_default();
        let mut current_task_id: String = row
            .try_get::<Option<String>, _>("current_task_id")
            .map_err(map_pg_err)?
            .unwrap_or_default();
        let mut hci_idle_since: Option<DateTime<Utc>> =
            row.try_get("hci_idle_since").map_err(map_pg_err)?;
        let last_heartbeat_at: Option<DateTime<Utc>> =
            row.try_get("last_heartbeat_at").map_err(map_pg_err)?;
        let ai_diag_session_id: String = row
            .try_get::<Option<String>, _>("ai_diag_session_id")
            .map_err(map_pg_err)?
            .unwrap_or_default();

        if let Some(cutoff) = patch.require_heartbeat_before {
            if last_heartbeat_at.is_some_and(|ts| ts > cutoff) {
                tx.commit().await.map_err(map_pg_err)?;
                return Ok(false);
            }
        }
        if patch.reject_if_ai_leased && !ai_diag_session_id.trim().is_empty() {
            tx.commit().await.map_err(map_pg_err)?;
            return Ok(false);
        }

        let is_deleting = execution_status == "deleting";
        let has_ai_diag = !ai_diag_session_id.trim().is_empty();
        let is_maintenance = execution_status == "maintenance";

        if let Some(a) = patch.agent_status {
            agent_status = a;
        }
        if let Some(next_exec) = patch.execution_status {
            let blocked_by_deleting =
                patch.preserve_deleting && is_deleting && next_exec != "deleting";
            let blocked_by_maint =
                patch.preserve_maintenance && is_maintenance && next_exec != "deleting";
            let blocked_by_ai = patch.preserve_ai_diag && has_ai_diag && next_exec != "deleting";
            if !blocked_by_deleting && !blocked_by_maint && !blocked_by_ai {
                execution_status = next_exec;
            }
        }
        if let Some(cid) = patch.current_execution_id {
            current_execution_id = cid;
        }
        if let Some(tid) = patch.current_task_id {
            current_task_id = tid;
        }
        if let Some(next_idle) = patch.hci_idle_since {
            if execution_status == "deleting" || execution_status == "maintenance" {
                hci_idle_since = None;
            } else if patch.only_if_idle_since_empty {
                if hci_idle_since.is_none() {
                    hci_idle_since = next_idle;
                }
            } else {
                hci_idle_since = next_idle;
            }
        }

        sqlx::query(
            r#"
            UPDATE machines
            SET agent_status = $2,
                execution_status = $3,
                current_execution_id = $4,
                current_task_id = $5,
                hci_idle_since = $6,
                updated_at = NOW()
            WHERE machine_code = $1
            "#,
        )
        .bind(machine_code)
        .bind(&agent_status)
        .bind(&execution_status)
        .bind(&current_execution_id)
        .bind(&current_task_id)
        .bind(hci_idle_since)
        .execute(&mut *tx)
        .await
        .map_err(map_pg_err)?;

        tx.commit().await.map_err(map_pg_err)?;
        Ok(true)
    }

    pub(crate) async fn pg_acquire_ai_diagnostic_lease(
        &self,
        machine_code: &str,
        lease: MachineAiLeaseAcquire,
    ) -> StoreResult<AiLeaseAcquireResult> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let row = sqlx::query(
            "SELECT execution_status, ai_diag_session_id FROM machines WHERE machine_code = $1 FOR UPDATE",
        )
        .bind(machine_code)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_pg_err)?;

        let exec_status: String = row.try_get("execution_status").map_err(map_pg_err)?;
        let cur_session: String = row
            .try_get::<Option<String>, _>("ai_diag_session_id")
            .map_err(map_pg_err)?
            .unwrap_or_default();

        if exec_status == "deleting" {
            tx.commit().await.map_err(map_pg_err)?;
            return Ok(AiLeaseAcquireResult::Deleting);
        }
        if !cur_session.trim().is_empty() && cur_session != lease.session_id {
            tx.commit().await.map_err(map_pg_err)?;
            return Ok(AiLeaseAcquireResult::OccupiedBy(cur_session));
        }

        let sql = format!(
            r#"
            UPDATE machines
            SET execution_status = 'maintenance',
                hci_idle_since = NULL,
                ai_diag_session_id = $2,
                ai_diag_acquired_at = $3,
                ai_diag_released_at = NULL,
                ai_diag_idle_ttl_minutes = $4,
                hci_auto_destroy_at = NULL,
                updated_at = NOW()
            WHERE machine_code = $1
            RETURNING {MACHINE_SELECT_COLUMNS}
            "#
        );
        let updated_row = sqlx::query(&sql)
            .bind(machine_code)
            .bind(&lease.session_id)
            .bind(lease.acquired_at)
            .bind(lease.idle_ttl_minutes)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        tx.commit().await.map_err(map_pg_err)?;
        Ok(AiLeaseAcquireResult::Acquired(Box::new(scan_machine_row(
            &updated_row,
        )?)))
    }

    pub(crate) async fn pg_rollback_ai_diagnostic_lease(
        &self,
        machine_code: &str,
        rb: MachineAiLeaseRollback,
    ) -> StoreResult<()> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let row = sqlx::query(
            "SELECT agent_status, ai_diag_session_id FROM machines WHERE machine_code = $1 FOR UPDATE",
        )
        .bind(machine_code)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_pg_err)?;
        let agent_status: String = row.try_get("agent_status").map_err(map_pg_err)?;
        let cur_session: String = row
            .try_get::<Option<String>, _>("ai_diag_session_id")
            .map_err(map_pg_err)?
            .unwrap_or_default();

        if !rb.expected_session_id.trim().is_empty()
            && !cur_session.trim().is_empty()
            && cur_session != rb.expected_session_id.trim()
        {
            tx.commit().await.map_err(map_pg_err)?;
            return Ok(());
        }

        let next_exec = if !rb.prev_execution_status.trim().is_empty() {
            rb.prev_execution_status.clone()
        } else if agent_status == "online" {
            "idle".to_string()
        } else {
            "unknown".to_string()
        };

        sqlx::query(
            r#"
            UPDATE machines
            SET execution_status = $2,
                ai_diag_session_id = $3,
                ai_diag_acquired_at = $4,
                ai_diag_released_at = $5,
                hci_auto_destroy_at = $6,
                updated_at = NOW()
            WHERE machine_code = $1
            "#,
        )
        .bind(machine_code)
        .bind(&next_exec)
        .bind(&rb.prev_session_id)
        .bind(rb.prev_acquired_at)
        .bind(rb.prev_released_at)
        .bind(rb.prev_auto_destroy_at)
        .execute(&mut *tx)
        .await
        .map_err(map_pg_err)?;

        tx.commit().await.map_err(map_pg_err)?;
        Ok(())
    }

    pub(crate) async fn pg_release_ai_diagnostic_lease(
        &self,
        machine_code: &str,
        rel: MachineAiLeaseRelease,
    ) -> StoreResult<AiLeaseReleaseResult> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let row = sqlx::query(
            r#"
            SELECT agent_status, execution_status, hci_is_cloned, hci_idle_since,
                   ai_diag_session_id, ai_diag_idle_ttl_minutes
            FROM machines
            WHERE machine_code = $1
            FOR UPDATE
            "#,
        )
        .bind(machine_code)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_pg_err)?;

        let agent_status: String = row.try_get("agent_status").map_err(map_pg_err)?;
        let exec_status: String = row.try_get("execution_status").map_err(map_pg_err)?;
        let hci_is_cloned: bool = row.try_get("hci_is_cloned").map_err(map_pg_err)?;
        let cur_idle_since: Option<DateTime<Utc>> =
            row.try_get("hci_idle_since").map_err(map_pg_err)?;
        let cur_session: String = row
            .try_get::<Option<String>, _>("ai_diag_session_id")
            .map_err(map_pg_err)?
            .unwrap_or_default();
        let cur_ttl: i32 = row
            .try_get("ai_diag_idle_ttl_minutes")
            .map_err(map_pg_err)?;

        if exec_status == "deleting" {
            tx.commit().await.map_err(map_pg_err)?;
            return Ok(AiLeaseReleaseResult::Deleting);
        }
        let sid = rel.session_id.trim();
        if !sid.is_empty() && !cur_session.trim().is_empty() && cur_session != sid {
            tx.commit().await.map_err(map_pg_err)?;
            return Ok(AiLeaseReleaseResult::OccupiedBy(cur_session));
        }

        let (next_exec, next_idle_since, next_auto_destroy, next_ttl, notify_pool) =
            if hci_is_cloned {
                let base_ttl = rel
                    .idle_ttl_override
                    .filter(|&v| v > 0)
                    .or_else(|| (cur_ttl > 0).then_some(cur_ttl))
                    .unwrap_or(rel.default_ttl)
                    .clamp(rel.min_ttl, rel.max_ttl);
                (
                    "maintenance".to_string(),
                    None,
                    Some(rel.released_at + ChronoDuration::minutes(base_ttl as i64)),
                    base_ttl,
                    false,
                )
            } else if agent_status == "online" {
                (
                    "idle".to_string(),
                    cur_idle_since.or(Some(rel.released_at)),
                    None,
                    cur_ttl,
                    true,
                )
            } else {
                ("unknown".to_string(), cur_idle_since, None, cur_ttl, false)
            };

        let sql = format!(
            r#"
            UPDATE machines
            SET ai_diag_session_id = '',
                ai_diag_acquired_at = NULL,
                ai_diag_released_at = $2,
                ai_diag_idle_ttl_minutes = $3,
                execution_status = $4,
                hci_idle_since = $5,
                hci_auto_destroy_at = $6,
                updated_at = NOW()
            WHERE machine_code = $1
            RETURNING {MACHINE_SELECT_COLUMNS}
            "#
        );
        let updated_row = sqlx::query(&sql)
            .bind(machine_code)
            .bind(rel.released_at)
            .bind(next_ttl)
            .bind(&next_exec)
            .bind(next_idle_since)
            .bind(next_auto_destroy)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_pg_err)?;

        tx.commit().await.map_err(map_pg_err)?;
        Ok(AiLeaseReleaseResult::Released {
            machine: Box::new(scan_machine_row(&updated_row)?),
            notify_pool,
        })
    }

    pub(crate) async fn pg_update_machine_console_activity(
        &self,
        machine_code: &str,
        active_until: Option<DateTime<Utc>>,
    ) -> StoreResult<()> {
        let res = sqlx::query(
            "UPDATE machines SET hci_console_active_until = $2, updated_at = NOW() WHERE machine_code = $1",
        )
        .bind(machine_code)
        .bind(active_until)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn pg_update_machine_hci_state(
        &self,
        machine_code: &str,
        patch: MachineHciStatePatch,
    ) -> StoreResult<domain::Machine> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let select_sql = format!(
            "SELECT {MACHINE_SELECT_COLUMNS} FROM machines WHERE machine_code = $1 FOR UPDATE"
        );
        let row = sqlx::query(&select_sql)
            .bind(machine_code)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        let mut m = scan_machine_row(&row)?;

        if let Some(v) = patch.hci_cluster_id {
            m.hci_cluster_id = v;
        }
        if let Some(v) = patch.hci_vm_id {
            m.hci_vm_id = v;
        }
        if let Some(v) = patch.hci_vm_name {
            m.hci_vm_name = v;
        }
        if let Some(v) = patch.hci_power_policy {
            m.hci_power_policy = v;
        }
        if let Some(v) = patch.hci_power_state {
            m.hci_power_state = v;
        }
        if let Some(v) = patch.hci_vcpu {
            m.hci_vcpu = v;
        }
        if let Some(v) = patch.hci_memory_mb {
            m.hci_memory_mb = v;
        }
        if let Some(v) = patch.hci_power_updated_at {
            m.hci_power_updated_at = v;
        }
        if let Some(v) = patch.hci_last_boot_at {
            m.hci_last_boot_at = v;
        }
        if let Some(v) = patch.hci_idle_since {
            m.hci_idle_since = v;
        }
        if let Some(v) = patch.hci_stopped_since {
            m.hci_stopped_since = v;
        }
        if let Some(v) = patch.hci_boot_failures {
            m.hci_boot_failures = v;
        }
        if let Some(v) = patch.hci_backoff_until {
            m.hci_backoff_until = v;
        }
        if let Some(v) = patch.hci_last_error {
            m.hci_last_error = v;
        }
        if let Some(v) = patch.hci_template_id {
            m.hci_template_id = v;
        }
        if let Some(v) = patch.hci_is_cloned {
            m.hci_is_cloned = v;
        }
        if let Some(v) = patch.name {
            m.name = v;
        }
        if let Some(v) = patch.os_type {
            m.os_type = v;
        }
        if let Some(v) = patch.hci_name_locked {
            m.hci_name_locked = v;
        }
        if let Some(v) = patch.hci_clone_purpose {
            m.hci_clone_purpose = v;
        }
        if let Some(v) = patch.hci_auto_destroy_at {
            m.hci_auto_destroy_at = v;
        }
        if let Some(v) = patch.ai_diag_session_id {
            m.ai_diag_session_id = v;
        }
        if let Some(v) = patch.ai_diag_acquired_at {
            m.ai_diag_acquired_at = v;
        }
        if let Some(v) = patch.ai_diag_released_at {
            m.ai_diag_released_at = v;
        }
        if let Some(v) = patch.ai_diag_idle_ttl_minutes {
            m.ai_diag_idle_ttl_minutes = v;
        }
        if let Some(v) = patch.execution_status {
            if m.execution_status != "deleting" || v == "deleting" {
                m.execution_status = v;
            }
        }
        if patch.force_offline {
            m.agent_status = "offline".to_string();
            if m.execution_status != "deleting" && m.execution_status != "maintenance" {
                m.execution_status = "unknown".to_string();
            }
            m.current_execution_id.clear();
            m.current_task_id.clear();
        }

        let policy = m.effective_hci_power_policy().to_string();
        let power_state = if m.hci_power_state.trim().is_empty() {
            domain::HCI_POWER_UNKNOWN.to_string()
        } else {
            m.hci_power_state.trim().to_string()
        };

        let update_sql = format!(
            r#"
            UPDATE machines
            SET name = $2,
                os_type = $3,
                hci_name_locked = $4,
                agent_status = $5,
                execution_status = $6,
                current_execution_id = $7,
                current_task_id = $8,
                hci_cluster_id = $9,
                hci_vm_id = $10,
                hci_vm_name = $11,
                hci_power_policy = $12,
                hci_power_state = $13,
                hci_vcpu = $14,
                hci_memory_mb = $15,
                hci_power_updated_at = $16,
                hci_last_boot_at = $17,
                hci_idle_since = $18,
                hci_stopped_since = $19,
                hci_boot_failures = $20,
                hci_backoff_until = $21,
                hci_last_error = $22,
                hci_template_id = $23,
                hci_is_cloned = $24,
                hci_clone_purpose = $25,
                hci_auto_destroy_at = $26,
                ai_diag_session_id = $27,
                ai_diag_acquired_at = $28,
                ai_diag_released_at = $29,
                ai_diag_idle_ttl_minutes = $30,
                updated_at = NOW()
            WHERE machine_code = $1
            RETURNING {MACHINE_SELECT_COLUMNS}
            "#
        );

        let updated_row = sqlx::query(&update_sql)
            .bind(machine_code)
            .bind(&m.name)
            .bind(&m.os_type)
            .bind(m.hci_name_locked)
            .bind(&m.agent_status)
            .bind(&m.execution_status)
            .bind(&m.current_execution_id)
            .bind(&m.current_task_id)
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
            .bind(&m.hci_template_id)
            .bind(m.hci_is_cloned)
            .bind(&m.hci_clone_purpose)
            .bind(m.hci_auto_destroy_at)
            .bind(&m.ai_diag_session_id)
            .bind(m.ai_diag_acquired_at)
            .bind(m.ai_diag_released_at)
            .bind(m.ai_diag_idle_ttl_minutes)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_pg_err)?;

        tx.commit().await.map_err(map_pg_err)?;
        scan_machine_row(&updated_row)
    }
}
