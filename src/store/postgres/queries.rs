use chrono::{DateTime, Datelike, Duration as ChronoDuration, TimeZone, Utc};
use sqlx::postgres::PgRow;
use sqlx::{Postgres, QueryBuilder, Row};
use std::collections::HashMap;

use super::{decode_json, map_pg_err, scan_task_row, PostgresStore, TASK_SELECT_COLUMNS};
use crate::domain;
use crate::store::StoreResult;

const TASK_COMPACT_SELECT_COLUMNS: &str = r#"
    t.id, t.name, t.template_id, t.project_id, t.framework_name, t.framework_snapshot,
    t.status, t.queue_state, t.result, t.progress, t.summary, t.error_message, t.result_url,
    t.framework_finalized, t.execution_mode, t.parallelism, t.preferred_machine_code,
    t.target_os_types, t.branch, t.git_commit, t.timeout_seconds, t.priority,
    t.total_cases, t.passed_cases, t.failed_cases, t.error_cases, t.skipped_cases,
    t.started_at, t.completed_at, t.created_at, t.updated_at
"#;

fn scan_compact_task_row(row: &PgRow) -> StoreResult<domain::Task> {
    Ok(domain::Task {
        id: row.try_get("id").map_err(map_pg_err)?,
        name: row.try_get("name").map_err(map_pg_err)?,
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
        ..Default::default()
    })
}

fn push_task_filters<'a>(qb: &mut QueryBuilder<'a, Postgres>, query: &'a domain::TaskPageQuery) {
    let pid = query.project_id.trim();
    if !pid.is_empty() && pid != "__all__" {
        qb.push(" AND t.project_id = ");
        qb.push_bind(pid);
    }
    let tid = query.template_id.trim();
    if !tid.is_empty() && tid != "__all__" {
        qb.push(" AND t.template_id = ");
        qb.push_bind(tid);
    }
    let st = query.status.trim();
    if !st.is_empty() && st != "__all__" {
        qb.push(" AND t.status = ");
        qb.push_bind(st);
    }
    let kw = query.keyword.trim();
    if !kw.is_empty() {
        let pattern = format!("%{}%", escape_like(kw));
        qb.push(" AND (t.name ILIKE ");
        qb.push_bind(pattern.clone());
        qb.push(" ESCAPE '\\' OR t.framework_name ILIKE ");
        qb.push_bind(pattern);
        qb.push(" ESCAPE '\\')");
    }
    let fs = query.failure_status.trim();
    let has_failure_sql = concat!(
        "(t.status IN ('completed','failed','error','timeout')",
        " AND (t.status IN ('failed','error','timeout')",
        " OR COALESCE(t.result,'') IN ('failed','error')",
        " OR t.failed_cases > 0 OR t.error_cases > 0))"
    );
    if fs == "pending_handle" {
        qb.push(" AND COALESCE(p.require_failure_handling, TRUE) = TRUE AND ");
        qb.push(has_failure_sql);
        qb.push(" AND (fa.status IS NULL OR fa.status NOT IN ('resolved','ignored'))");
    } else if fs == "handled" {
        qb.push(" AND ");
        qb.push(has_failure_sql);
        qb.push(" AND fa.status IN ('resolved','ignored')");
    }
}

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn prefix_task_columns_with_t() -> String {
    TASK_SELECT_COLUMNS
        .split(',')
        .map(|col| format!("t.{}", col.trim()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

impl PostgresStore {
    pub(crate) async fn pg_list_tasks_page(
        &self,
        query: &domain::TaskPageQuery,
    ) -> StoreResult<domain::TaskPageResult> {
        let page = query.page.max(1);
        let page_size = query.page_size.clamp(1, 200);
        let offset = ((page - 1) * page_size) as i64;

        let mut count_qb = QueryBuilder::<Postgres>::new(
            r#"
            SELECT COUNT(*)::bigint
            FROM tasks t
            LEFT JOIN projects p ON p.id = t.project_id
            LEFT JOIN task_failure_analyses fa ON fa.task_id = t.id
            WHERE 1=1
            "#,
        );
        push_task_filters(&mut count_qb, query);
        let total: i64 = count_qb
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;

        let active_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM tasks WHERE status NOT IN ('completed','failed','error','cancelled','timeout')",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let select_cols = if query.compact {
            TASK_COMPACT_SELECT_COLUMNS.to_string()
        } else {
            prefix_task_columns_with_t()
        };

        let mut list_qb = QueryBuilder::<Postgres>::new(format!(
            r#"
            SELECT {select_cols}
            FROM tasks t
            LEFT JOIN projects p ON p.id = t.project_id
            LEFT JOIN task_failure_analyses fa ON fa.task_id = t.id
            WHERE 1=1
            "#
        ));
        push_task_filters(&mut list_qb, query);
        list_qb.push(" ORDER BY t.created_at DESC LIMIT ");
        list_qb.push_bind(page_size as i64);
        list_qb.push(" OFFSET ");
        list_qb.push_bind(offset);

        let rows = list_qb
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;

        let items: Vec<domain::Task> = if query.compact {
            rows.iter()
                .map(scan_compact_task_row)
                .collect::<StoreResult<Vec<_>>>()?
        } else {
            rows.iter()
                .map(scan_task_row)
                .collect::<StoreResult<Vec<_>>>()?
        };

        let mut failure_analyses = HashMap::new();
        if !items.is_empty() {
            let task_ids: Vec<String> = items.iter().map(|t| t.id.clone()).collect();
            let fa_rows = sqlx::query(
                r#"
                SELECT task_id, status, category, owner, root_cause, resolution, issue_url, updated_by, created_at, updated_at
                FROM task_failure_analyses
                WHERE task_id = ANY($1)
                "#,
            )
            .bind(&task_ids)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
            for r in &fa_rows {
                let fa = domain::FailureAnalysis {
                    task_id: r.try_get("task_id").map_err(map_pg_err)?,
                    status: r.try_get("status").map_err(map_pg_err)?,
                    category: r.try_get("category").map_err(map_pg_err)?,
                    owner: r
                        .try_get::<Option<String>, _>("owner")
                        .map_err(map_pg_err)?
                        .unwrap_or_default(),
                    root_cause: r
                        .try_get::<Option<String>, _>("root_cause")
                        .map_err(map_pg_err)?
                        .unwrap_or_default(),
                    resolution: r
                        .try_get::<Option<String>, _>("resolution")
                        .map_err(map_pg_err)?
                        .unwrap_or_default(),
                    issue_url: r
                        .try_get::<Option<String>, _>("issue_url")
                        .map_err(map_pg_err)?
                        .unwrap_or_default(),
                    updated_by: r
                        .try_get::<Option<String>, _>("updated_by")
                        .map_err(map_pg_err)?
                        .unwrap_or_default(),
                    created_at: r.try_get("created_at").map_err(map_pg_err)?,
                    updated_at: r.try_get("updated_at").map_err(map_pg_err)?,
                };
                failure_analyses.insert(fa.task_id.clone(), fa);
            }
        }

        Ok(domain::TaskPageResult {
            items,
            total: total.max(0) as usize,
            page,
            page_size,
            active_count: active_count.max(0) as usize,
            failure_analyses,
        })
    }

    pub(crate) async fn pg_list_cases_by_task_page(
        &self,
        task_id: &str,
        query: &domain::CasePageQuery,
    ) -> StoreResult<domain::CasePageResult> {
        let page = query.page.max(1);
        let page_size = query.page_size.clamp(1, 200);
        let offset = ((page - 1) * page_size) as i64;

        let machine_codes: Vec<String> = sqlx::query_scalar(
            r#"
            SELECT DISTINCT machine_code
            FROM task_cases
            WHERE task_id = $1 AND COALESCE(machine_code, '') <> ''
            ORDER BY machine_code ASC
            "#,
        )
        .bind(task_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let mc = query.machine_code.trim();
        let st = query.status.trim();
        let kw = query.keyword.trim();

        let mut count_qb = QueryBuilder::<Postgres>::new(
            "SELECT COUNT(*)::bigint FROM task_cases WHERE task_id = ",
        );
        count_qb.push_bind(task_id);
        if !mc.is_empty() && mc != "__all__" {
            count_qb.push(" AND COALESCE(machine_code, '') = ");
            count_qb.push_bind(mc);
        }
        if !st.is_empty() && st != "__all__" {
            count_qb.push(" AND status = ");
            count_qb.push_bind(st);
        }
        if !kw.is_empty() {
            let pattern = format!("%{}%", escape_like(kw));
            count_qb.push(" AND (case_key ILIKE ");
            count_qb.push_bind(pattern.clone());
            count_qb.push(" ESCAPE '\\' OR COALESCE(display_name, '') ILIKE ");
            count_qb.push_bind(pattern.clone());
            count_qb.push(" ESCAPE '\\' OR case_id ILIKE ");
            count_qb.push_bind(pattern);
            count_qb.push(" ESCAPE '\\')");
        }
        let total: i64 = count_qb
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;

        let mut list_qb = QueryBuilder::<Postgres>::new(
            r#"
            SELECT task_id, case_id, case_key, COALESCE(display_name,'') AS display_name, status,
                   COALESCE(lease_batch_id,'') AS lease_batch_id, COALESCE(lease_allocation_id,'') AS lease_allocation_id,
                   lease_expires_at, attempt_count, execution_time, started_at, completed_at,
                   COALESCE(error_message,'') AS error_message, COALESCE(error_type,'') AS error_type,
                   COALESCE(stack_trace,'') AS stack_trace, COALESCE(output,'') AS output,
                   COALESCE(machine_code,'') AS machine_code, updated_at
            FROM task_cases
            WHERE task_id = 
            "#,
        );
        list_qb.push_bind(task_id);
        if !mc.is_empty() && mc != "__all__" {
            list_qb.push(" AND COALESCE(machine_code, '') = ");
            list_qb.push_bind(mc);
        }
        if !st.is_empty() && st != "__all__" {
            list_qb.push(" AND status = ");
            list_qb.push_bind(st);
        }
        if !kw.is_empty() {
            let pattern = format!("%{}%", escape_like(kw));
            list_qb.push(" AND (case_key ILIKE ");
            list_qb.push_bind(pattern.clone());
            list_qb.push(" ESCAPE '\\' OR COALESCE(display_name, '') ILIKE ");
            list_qb.push_bind(pattern.clone());
            list_qb.push(" ESCAPE '\\' OR case_id ILIKE ");
            list_qb.push_bind(pattern);
            list_qb.push(" ESCAPE '\\')");
        }
        list_qb.push(" ORDER BY id ASC LIMIT ");
        list_qb.push_bind(page_size as i64);
        list_qb.push(" OFFSET ");
        list_qb.push_bind(offset);

        let rows = list_qb
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        let mut items = Vec::with_capacity(rows.len());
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
            items.push(item);
        }

        Ok(domain::CasePageResult {
            items,
            total: total.max(0) as usize,
            page,
            page_size,
            machine_codes,
        })
    }

    pub(crate) async fn pg_query_logs_by_task(
        &self,
        task_id: &str,
        query: &domain::LogQuery,
    ) -> StoreResult<domain::LogPageResult> {
        let mc = query.machine_code.trim();
        let has_mc = !mc.is_empty() && mc != "__all__";

        let machine_codes: Vec<String> = sqlx::query_scalar(
            r#"
            SELECT DISTINCT machine_code
            FROM execution_log_batches
            WHERE task_id = $1 AND COALESCE(machine_code, '') <> ''
            ORDER BY machine_code ASC
            "#,
        )
        .bind(task_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let total_batches: i64 = if has_mc {
            sqlx::query_scalar(
                "SELECT COUNT(*)::bigint FROM execution_log_batches WHERE task_id = $1 AND machine_code = $2",
            )
            .bind(task_id)
            .bind(mc)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?
        } else {
            sqlx::query_scalar(
                "SELECT COUNT(*)::bigint FROM execution_log_batches WHERE task_id = $1",
            )
            .bind(task_id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?
        };

        let mut rows: Vec<PgRow>;
        let mut has_more_before = false;

        if let Some(after_id) = query.after_id {
            let lim = query.limit.unwrap_or(500).clamp(1, 2000) as i64;
            let mut qb = QueryBuilder::<Postgres>::new(
                "SELECT id, task_id, execution_id, machine_code, session_id, items FROM execution_log_batches WHERE task_id = ",
            );
            qb.push_bind(task_id);
            if has_mc {
                qb.push(" AND machine_code = ");
                qb.push_bind(mc);
            }
            qb.push(" AND id > ");
            qb.push_bind(after_id);
            qb.push(" ORDER BY id ASC LIMIT ");
            qb.push_bind(lim);
            rows = qb.build().fetch_all(&self.pool).await.map_err(map_pg_err)?;
        } else if let Some(before_id) = query.before_id {
            let lim = query.limit.unwrap_or(200).clamp(1, 2000) as i64;
            let mut qb = QueryBuilder::<Postgres>::new(
                "SELECT id, task_id, execution_id, machine_code, session_id, items FROM execution_log_batches WHERE task_id = ",
            );
            qb.push_bind(task_id);
            if has_mc {
                qb.push(" AND machine_code = ");
                qb.push_bind(mc);
            }
            qb.push(" AND id < ");
            qb.push_bind(before_id);
            qb.push(" ORDER BY id DESC LIMIT ");
            qb.push_bind(lim + 1);
            rows = qb.build().fetch_all(&self.pool).await.map_err(map_pg_err)?;
            if rows.len() as i64 > lim {
                has_more_before = true;
                rows.truncate(lim as usize);
            }
            rows.reverse();
        } else if let Some(tail) = query.tail {
            let lim = tail.clamp(1, 2000) as i64;
            let mut qb = QueryBuilder::<Postgres>::new(
                "SELECT id, task_id, execution_id, machine_code, session_id, items FROM execution_log_batches WHERE task_id = ",
            );
            qb.push_bind(task_id);
            if has_mc {
                qb.push(" AND machine_code = ");
                qb.push_bind(mc);
            }
            qb.push(" ORDER BY id DESC LIMIT ");
            qb.push_bind(lim + 1);
            rows = qb.build().fetch_all(&self.pool).await.map_err(map_pg_err)?;
            if rows.len() as i64 > lim {
                has_more_before = true;
                rows.truncate(lim as usize);
            }
            rows.reverse();
        } else {
            let mut qb = QueryBuilder::<Postgres>::new(
                "SELECT id, task_id, execution_id, machine_code, session_id, items FROM execution_log_batches WHERE task_id = ",
            );
            qb.push_bind(task_id);
            if has_mc {
                qb.push(" AND machine_code = ");
                qb.push_bind(mc);
            }
            qb.push(" ORDER BY id ASC");
            if let Some(lim) = query.limit {
                qb.push(" LIMIT ");
                qb.push_bind(lim.clamp(1, 5000) as i64);
            }
            rows = qb.build().fetch_all(&self.pool).await.map_err(map_pg_err)?;
        }

        let mut items = Vec::with_capacity(rows.len());
        for r in &rows {
            items.push(domain::LogBatch {
                id: r.try_get("id").map_err(map_pg_err)?,
                task_id: r.try_get("task_id").map_err(map_pg_err)?,
                execution_id: r.try_get("execution_id").map_err(map_pg_err)?,
                machine_code: r.try_get("machine_code").map_err(map_pg_err)?,
                session_id: r.try_get("session_id").map_err(map_pg_err)?,
                items: decode_json(r.try_get("items").map_err(map_pg_err)?),
            });
        }
        let first_id = items.first().map(|b| b.id);
        let last_id = items.last().map(|b| b.id);

        Ok(domain::LogPageResult {
            items,
            total_batches: total_batches.max(0) as usize,
            first_id,
            last_id,
            has_more_before,
            machine_codes,
        })
    }

    pub(crate) async fn pg_compute_analytics_overview(
        &self,
        days: i32,
        project_id: &str,
    ) -> StoreResult<domain::AnalyticsOverview> {
        let days = if days <= 0 {
            14
        } else if days > 90 {
            90
        } else {
            days
        };
        let now = Utc::now();
        let today_start = Utc
            .with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
            .single()
            .unwrap_or(now);
        let start_day = today_start - ChronoDuration::days((days - 1) as i64);
        let project_id = project_id.trim();

        let rows = sqlx::query(
            r#"
            SELECT t.id, t.framework_name, t.status, COALESCE(t.result, '') AS result,
                   t.total_cases, t.passed_cases, t.failed_cases, t.error_cases, t.skipped_cases,
                   t.created_at,
                   COALESCE((t.framework_snapshot->'capabilities'->>'case_results')::boolean, false) AS has_case_results,
                   fa.status AS fa_status
            FROM tasks t
            LEFT JOIN task_failure_analyses fa ON fa.task_id = t.id
            WHERE t.created_at >= $1 AND ($2 = '' OR t.project_id = $2)
            ORDER BY t.created_at DESC
            "#,
        )
        .bind(start_day)
        .bind(project_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let mut trend_map: HashMap<String, domain::DailyTrendPoint> = HashMap::new();
        let mut ordered_dates = Vec::with_capacity(days as usize);
        for i in 0..days {
            let d = (start_day + ChronoDuration::days(i as i64))
                .format("%Y-%m-%d")
                .to_string();
            trend_map.insert(
                d.clone(),
                domain::DailyTrendPoint {
                    date: d.clone(),
                    ..Default::default()
                },
            );
            ordered_dates.push(d);
        }

        let mut fw_map: HashMap<String, domain::FrameworkUsageStat> = HashMap::new();
        let mut overview = domain::AnalyticsOverview {
            window_days: days,
            ..Default::default()
        };
        let mut recent_case_task_ids: Vec<String> = Vec::new();

        for (idx, r) in rows.iter().enumerate() {
            let tid: String = r.try_get("id").map_err(map_pg_err)?;
            let fw_name: String = r.try_get("framework_name").map_err(map_pg_err)?;
            let status: String = r.try_get("status").map_err(map_pg_err)?;
            let result: String = r.try_get("result").map_err(map_pg_err)?;
            let total_cases: i32 = r.try_get("total_cases").map_err(map_pg_err)?;
            let passed_cases: i32 = r.try_get("passed_cases").map_err(map_pg_err)?;
            let failed_cases: i32 = r.try_get("failed_cases").map_err(map_pg_err)?;
            let error_cases: i32 = r.try_get("error_cases").map_err(map_pg_err)?;
            let skipped_cases: i32 = r.try_get("skipped_cases").map_err(map_pg_err)?;
            let created_at: DateTime<Utc> = r.try_get("created_at").map_err(map_pg_err)?;
            let has_case_results: bool = r.try_get("has_case_results").map_err(map_pg_err)?;
            let fa_status: Option<String> = r.try_get("fa_status").map_err(map_pg_err)?;

            overview.total_tasks += 1;
            let date_key = created_at.format("%Y-%m-%d").to_string();
            let fw = fw_map
                .entry(fw_name.clone())
                .or_insert_with(|| domain::FrameworkUsageStat {
                    framework_name: fw_name,
                    ..Default::default()
                });
            fw.total_tasks += 1;

            if domain::is_terminal_task_status(&status) && status != "cancelled" {
                overview.completed_tasks += 1;
                overview.total_cases += total_cases as i64;
                overview.passed_cases += passed_cases as i64;
                overview.failed_cases += (failed_cases + error_cases) as i64;
                overview.skipped_cases += skipped_cases as i64;

                fw.total_cases += total_cases as i64;
                fw.passed_cases += passed_cases as i64;
                fw.failed_cases += (failed_cases + error_cases) as i64;
                fw.skipped_cases += skipped_cases as i64;

                if let Some(day_pt) = trend_map.get_mut(&date_key) {
                    day_pt.total += 1;
                    day_pt.case_total += total_cases;
                    day_pt.case_passed += passed_cases;
                    day_pt.case_failed += failed_cases + error_cases;
                    day_pt.case_skipped += skipped_cases;
                }
                let exec_failed =
                    domain::is_task_execution_failed(&status, &result, total_cases);
                if !exec_failed && status == "completed" {
                    overview.passed_tasks += 1;
                    fw.passed_tasks += 1;
                    if let Some(day_pt) = trend_map.get_mut(&date_key) {
                        day_pt.passed += 1;
                    }
                } else if status == "error"
                    || status == "timeout"
                    || (total_cases <= 0 && result == "error")
                {
                    overview.failed_tasks += 1;
                    if let Some(day_pt) = trend_map.get_mut(&date_key) {
                        day_pt.errored += 1;
                    }
                } else {
                    overview.failed_tasks += 1;
                    if let Some(day_pt) = trend_map.get_mut(&date_key) {
                        day_pt.failed += 1;
                    }
                }

                let needs_triage = matches!(status.as_str(), "failed" | "error" | "timeout")
                    || matches!(result.as_str(), "failed" | "error")
                    || failed_cases > 0
                    || error_cases > 0;
                if needs_triage {
                    match fa_status.as_deref() {
                        None | Some("pending") | Some("in_progress") => {
                            overview.pending_failures += 1;
                        }
                        _ => {}
                    }
                }
            }

            if idx < 120 && has_case_results {
                recent_case_task_ids.push(tid);
            }
        }

        let eligible_cases = (overview.total_cases - overview.skipped_cases).max(0);
        overview.case_pass_rate = domain::compute_case_pass_rate(
            overview.total_cases,
            overview.passed_cases,
            overview.skipped_cases,
        );
        if eligible_cases > 0 {
            overview.task_pass_rate = overview.case_pass_rate;
        } else if overview.completed_tasks > 0 {
            overview.task_pass_rate =
                round1(overview.passed_tasks as f64 * 100.0 / overview.completed_tasks as f64);
        }

        if !recent_case_task_ids.is_empty() {
            let flaky_rows = sqlx::query(
                r#"
                WITH target_tasks AS (
                    SELECT id, created_at FROM tasks WHERE id = ANY($1)
                )
                SELECT c.case_key,
                       COALESCE(MAX(NULLIF(c.display_name, '')), '') AS display_name,
                       COUNT(*)::int AS total_runs,
                       COUNT(*) FILTER (WHERE c.status = 'passed')::int AS passed_runs,
                       COUNT(*) FILTER (WHERE c.status IN ('failed', 'error'))::int AS failed_runs,
                       MAX(COALESCE(c.completed_at, tt.created_at)) FILTER (WHERE c.status IN ('failed', 'error')) AS last_failed_at,
                       (ARRAY_AGG(c.task_id ORDER BY COALESCE(c.completed_at, tt.created_at) DESC) FILTER (WHERE c.status IN ('failed', 'error')))[1] AS last_task_id
                FROM task_cases c
                JOIN target_tasks tt ON tt.id = c.task_id
                WHERE c.status IN ('passed', 'failed', 'error')
                GROUP BY c.case_key
                HAVING COUNT(*) FILTER (WHERE c.status = 'passed') > 0
                   AND COUNT(*) FILTER (WHERE c.status IN ('failed', 'error')) > 0
                ORDER BY failed_runs DESC,
                         (COUNT(*) FILTER (WHERE c.status IN ('failed', 'error'))::float8 / COUNT(*)::float8) DESC
                LIMIT 20
                "#,
            )
            .bind(&recent_case_task_ids)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;

            let mut flaky = Vec::with_capacity(flaky_rows.len());
            for r in &flaky_rows {
                let total_runs: i32 = r.try_get("total_runs").map_err(map_pg_err)?;
                let passed_runs: i32 = r.try_get("passed_runs").map_err(map_pg_err)?;
                let failed_runs: i32 = r.try_get("failed_runs").map_err(map_pg_err)?;
                let failure_rate = if total_runs > 0 {
                    round1(failed_runs as f64 * 100.0 / total_runs as f64)
                } else {
                    0.0
                };
                flaky.push(domain::FlakyCaseStat {
                    case_key: r.try_get("case_key").map_err(map_pg_err)?,
                    display_name: r.try_get("display_name").map_err(map_pg_err)?,
                    total_runs,
                    passed_runs,
                    failed_runs,
                    failure_rate,
                    last_failed_at: r.try_get("last_failed_at").map_err(map_pg_err)?,
                    last_task_id: r
                        .try_get::<Option<String>, _>("last_task_id")
                        .map_err(map_pg_err)?
                        .unwrap_or_default(),
                });
            }
            overview.flaky_cases = flaky;
        }

        overview.daily_trends = ordered_dates
            .into_iter()
            .filter_map(|d| trend_map.remove(&d))
            .map(|mut pt| {
                let day_eligible = (pt.case_total as i64 - pt.case_skipped as i64).max(0);
                pt.case_pass_rate = domain::compute_case_pass_rate(
                    pt.case_total as i64,
                    pt.case_passed as i64,
                    pt.case_skipped as i64,
                );
                if day_eligible > 0 {
                    pt.pass_rate = pt.case_pass_rate;
                } else if pt.total > 0 {
                    pt.pass_rate = round1(pt.passed as f64 * 100.0 / pt.total as f64);
                }
                pt
            })
            .collect();

        let mut fw_list: Vec<domain::FrameworkUsageStat> = fw_map
            .into_values()
            .map(|mut item| {
                let fw_eligible = (item.total_cases - item.skipped_cases).max(0);
                item.case_pass_rate = domain::compute_case_pass_rate(
                    item.total_cases,
                    item.passed_cases,
                    item.skipped_cases,
                );
                if fw_eligible > 0 {
                    item.pass_rate = item.case_pass_rate;
                } else if item.total_tasks > 0 {
                    item.pass_rate =
                        round1(item.passed_tasks as f64 * 100.0 / item.total_tasks as f64);
                }
                item
            })
            .collect();
        fw_list.sort_by_key(|a| std::cmp::Reverse(a.total_tasks));
        overview.framework_breakdown = fw_list;

        Ok(overview)
    }
}
