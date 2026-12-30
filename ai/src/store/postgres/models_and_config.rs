use chrono::Utc;
use sqlx::types::Json;
use sqlx::Row;
use uuid::Uuid;

use crate::domain::*;
use crate::store::{AiStore, StoreError, StoreResult};

use super::{map_pg_err, scan_model, PostgresAiStore};

impl PostgresAiStore {
    pub(super) async fn pg_list_models(&self) -> StoreResult<Vec<AiModelRecord>> {
        let rows = sqlx::query("SELECT * FROM ai.models ORDER BY is_default DESC, name ASC")
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;
        rows.iter().map(scan_model).collect()
    }

    pub(super) async fn pg_get_model(&self, id: &str) -> StoreResult<AiModelRecord> {
        let row = sqlx::query("SELECT * FROM ai.models WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?;
        scan_model(&row)
    }

    pub(super) async fn pg_get_model_by_name(&self, name: &str) -> StoreResult<AiModelRecord> {
        let row =
            sqlx::query("SELECT * FROM ai.models WHERE id = $1 OR LOWER(name) = LOWER($1) LIMIT 1")
                .bind(name.trim())
                .fetch_one(&self.pool)
                .await
                .map_err(map_pg_err)?;
        scan_model(&row)
    }

    pub(super) async fn pg_upsert_model(
        &self,
        mut model: AiModelRecord,
    ) -> StoreResult<AiModelRecord> {
        if model.id.is_empty() {
            model.id = Uuid::new_v4().to_string();
        }
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        if model.is_default {
            sqlx::query(
                "UPDATE ai.models SET is_default = FALSE WHERE model_type = $1 AND id <> $2",
            )
            .bind(&model.model_type)
            .bind(&model.id)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        }
        let row = sqlx::query(
            r#"
            INSERT INTO ai.models (
                id, name, provider, model_type, model_id, wire_api, base_url,
                api_key_ciphertext, api_key_nonce, endpoints, endpoint_strategy,
                compat, request_overrides, supports_images, supports_reasoning,
                thinking_prefill, thinking_levels, default_thinking_level,
                context_window, max_tokens,
                input_price_per_1m, output_price_per_1m,
                is_default, is_enabled, max_concurrency, updated_at
            ) VALUES (
                $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,$25,NOW()
            )
            ON CONFLICT (id) DO UPDATE SET
                name = EXCLUDED.name,
                provider = EXCLUDED.provider,
                model_type = EXCLUDED.model_type,
                model_id = EXCLUDED.model_id,
                wire_api = EXCLUDED.wire_api,
                base_url = EXCLUDED.base_url,
                api_key_ciphertext = EXCLUDED.api_key_ciphertext,
                api_key_nonce = EXCLUDED.api_key_nonce,
                endpoints = EXCLUDED.endpoints,
                endpoint_strategy = EXCLUDED.endpoint_strategy,
                compat = EXCLUDED.compat,
                request_overrides = EXCLUDED.request_overrides,
                supports_images = EXCLUDED.supports_images,
                supports_reasoning = EXCLUDED.supports_reasoning,
                thinking_prefill = EXCLUDED.thinking_prefill,
                thinking_levels = EXCLUDED.thinking_levels,
                default_thinking_level = EXCLUDED.default_thinking_level,
                context_window = EXCLUDED.context_window,
                max_tokens = EXCLUDED.max_tokens,
                input_price_per_1m = EXCLUDED.input_price_per_1m,
                output_price_per_1m = EXCLUDED.output_price_per_1m,
                is_default = EXCLUDED.is_default,
                is_enabled = EXCLUDED.is_enabled,
                max_concurrency = EXCLUDED.max_concurrency,
                updated_at = NOW()
            RETURNING *
            "#,
        )
        .bind(&model.id)
        .bind(&model.name)
        .bind(&model.provider)
        .bind(&model.model_type)
        .bind(&model.model_id)
        .bind(&model.wire_api)
        .bind(&model.base_url)
        .bind(&model.api_key_ciphertext)
        .bind(&model.api_key_nonce)
        .bind(Json(&model.endpoints))
        .bind(&model.endpoint_strategy)
        .bind(Json(&model.compat))
        .bind(Json(&model.request_overrides))
        .bind(model.supports_images)
        .bind(model.supports_reasoning)
        .bind(model.thinking_prefill)
        .bind(Json(&model.thinking_levels))
        .bind(&model.default_thinking_level)
        .bind(model.context_window)
        .bind(model.max_tokens)
        .bind(model.input_price_per_1m)
        .bind(model.output_price_per_1m)
        .bind(model.is_default)
        .bind(model.is_enabled)
        .bind(model.max_concurrency)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_pg_err)?;
        tx.commit().await.map_err(map_pg_err)?;
        scan_model(&row)
    }

    pub(super) async fn pg_delete_model(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM ai.models WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(super) async fn pg_get_agent_config(&self) -> StoreResult<WorkspaceAgentConfig> {
        let row_opt = sqlx::query("SELECT * FROM ai.workspace_agents WHERE key = 'default'")
            .fetch_optional(&self.pool)
            .await
            .map_err(map_pg_err)?;
        let Some(row) = row_opt else {
            return Ok(WorkspaceAgentConfig::default());
        };
        let hosts: Json<Vec<String>> = row.try_get("mcp_allowed_hosts").map_err(map_pg_err)?;
        let raw_pm: String = row
            .try_get("default_permission_mode")
            .unwrap_or_else(|_| default_permission_mode());
        Ok(WorkspaceAgentConfig {
            key: row.try_get("key").map_err(map_pg_err)?,
            name: row.try_get("name").map_err(map_pg_err)?,
            default_model_id: row.try_get("default_model_id").map_err(map_pg_err)?,
            system_prompt: row.try_get("system_prompt").map_err(map_pg_err)?,
            thinking_level: row.try_get("thinking_level").map_err(map_pg_err)?,
            default_permission_mode: normalize_permission_mode(&raw_pm),
            max_tool_turns: row.try_get("max_tool_turns").map_err(map_pg_err)?,
            tool_timeout_secs: row.try_get("tool_timeout_secs").map_err(map_pg_err)?,
            allow_user_mcp: row.try_get("allow_user_mcp").map_err(map_pg_err)?,
            allow_user_skills: row.try_get("allow_user_skills").map_err(map_pg_err)?,
            mcp_allowed_hosts: hosts.0,
            updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
        })
    }

    pub(super) async fn pg_save_agent_config(
        &self,
        cfg: WorkspaceAgentConfig,
    ) -> StoreResult<WorkspaceAgentConfig> {
        let perm_mode = normalize_permission_mode(&cfg.default_permission_mode);
        sqlx::query(
            r#"
            INSERT INTO ai.workspace_agents (
                key, name, default_model_id, system_prompt, thinking_level, default_permission_mode,
                max_tool_turns, tool_timeout_secs, allow_user_mcp, allow_user_skills,
                mcp_allowed_hosts, updated_at
            ) VALUES ('default',$1,$2,$3,$4,$5,$6,$7,$8,$9,$10,NOW())
            ON CONFLICT (key) DO UPDATE SET
                name = EXCLUDED.name,
                default_model_id = EXCLUDED.default_model_id,
                system_prompt = EXCLUDED.system_prompt,
                thinking_level = EXCLUDED.thinking_level,
                default_permission_mode = EXCLUDED.default_permission_mode,
                max_tool_turns = EXCLUDED.max_tool_turns,
                tool_timeout_secs = EXCLUDED.tool_timeout_secs,
                allow_user_mcp = EXCLUDED.allow_user_mcp,
                allow_user_skills = EXCLUDED.allow_user_skills,
                mcp_allowed_hosts = EXCLUDED.mcp_allowed_hosts,
                updated_at = NOW()
            "#,
        )
        .bind(&cfg.name)
        .bind(&cfg.default_model_id)
        .bind(&cfg.system_prompt)
        .bind(&cfg.thinking_level)
        .bind(&perm_mode)
        .bind(cfg.max_tool_turns)
        .bind(cfg.tool_timeout_secs)
        .bind(cfg.allow_user_mcp)
        .bind(cfg.allow_user_skills)
        .bind(Json(&cfg.mcp_allowed_hosts))
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        self.get_agent_config().await
    }

    pub(super) async fn pg_get_user_prefs(&self, user_id: &str) -> StoreResult<UserWorkspacePrefs> {
        let row_opt = sqlx::query("SELECT * FROM ai.user_workspaces WHERE user_id = $1")
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_pg_err)?;
        let Some(r) = row_opt else {
            return Ok(UserWorkspacePrefs {
                user_id: user_id.to_string(),
                updated_at: Utc::now(),
                ..Default::default()
            });
        };
        let ds: Json<Vec<String>> = r.try_get("disabled_skill_ids").map_err(map_pg_err)?;
        let dm: Json<Vec<String>> = r.try_get("disabled_mcp_ids").map_err(map_pg_err)?;
        Ok(UserWorkspacePrefs {
            user_id: r.try_get("user_id").map_err(map_pg_err)?,
            preferred_model_id: r.try_get("preferred_model_id").map_err(map_pg_err)?,
            disabled_skill_ids: ds.0,
            disabled_mcp_ids: dm.0,
            updated_at: r.try_get("updated_at").map_err(map_pg_err)?,
        })
    }

    pub(super) async fn pg_save_user_prefs(
        &self,
        prefs: UserWorkspacePrefs,
    ) -> StoreResult<UserWorkspacePrefs> {
        sqlx::query(
            r#"
            INSERT INTO ai.user_workspaces (user_id, preferred_model_id, disabled_skill_ids, disabled_mcp_ids, updated_at)
            VALUES ($1,$2,$3,$4,NOW())
            ON CONFLICT (user_id) DO UPDATE SET
                preferred_model_id = EXCLUDED.preferred_model_id,
                disabled_skill_ids = EXCLUDED.disabled_skill_ids,
                disabled_mcp_ids = EXCLUDED.disabled_mcp_ids,
                updated_at = NOW()
            "#,
        )
        .bind(&prefs.user_id)
        .bind(&prefs.preferred_model_id)
        .bind(Json(&prefs.disabled_skill_ids))
        .bind(Json(&prefs.disabled_mcp_ids))
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        self.get_user_prefs(&prefs.user_id).await
    }

    pub(super) async fn pg_record_usage(&self, entry: UsageLedgerEntry) -> StoreResult<()> {
        sqlx::query(
            r#"
            INSERT INTO ai.usage_ledger (
                user_id, username, session_id, project_id, model_id, model_name,
                provider, endpoint_url, input_tokens, output_tokens, cached_tokens,
                estimated_cost_usd, latency_ms, status, error_message
            ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)
            "#,
        )
        .bind(&entry.user_id)
        .bind(&entry.username)
        .bind(&entry.session_id)
        .bind(&entry.project_id)
        .bind(&entry.model_id)
        .bind(&entry.model_name)
        .bind(&entry.provider)
        .bind(&entry.endpoint_url)
        .bind(entry.input_tokens)
        .bind(entry.output_tokens)
        .bind(entry.cached_tokens)
        .bind(entry.estimated_cost_usd)
        .bind(entry.latency_ms)
        .bind(&entry.status)
        .bind(&entry.error_message)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        Ok(())
    }

    pub(super) async fn pg_query_usage_summary(
        &self,
        days: i64,
        user_id: Option<&str>,
        limit: usize,
    ) -> StoreResult<UsageSummaryResponse> {
        use std::collections::HashMap;

        let now = Utc::now();
        let (window_days, cutoff, ordered_dates) = usage_window_bounds(now, days);
        let (_, mini_cutoff, mini_dates) = usage_window_bounds(now, 14);
        let filter_uid = user_id.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("");

        // 1. 总体汇总
        let agg = sqlx::query(
            r#"
            WITH scoped AS (
                SELECT
                    COALESCE(NULLIF(TRIM(user_id), ''), NULLIF(TRIM(username), ''), 'system') AS ukey,
                    status, input_tokens, output_tokens, cached_tokens, estimated_cost_usd
                FROM ai.usage_ledger
                WHERE created_at >= $1
                  AND ($2 = '' OR COALESCE(NULLIF(TRIM(user_id), ''), NULLIF(TRIM(username), ''), 'system') = $2)
            )
            SELECT
                COUNT(*)::bigint AS total_requests,
                COUNT(*) FILTER (WHERE status <> 'ok')::bigint AS error_requests,
                COALESCE(SUM(input_tokens), 0)::bigint AS total_input_tokens,
                COALESCE(SUM(output_tokens), 0)::bigint AS total_output_tokens,
                COALESCE(SUM(cached_tokens), 0)::bigint AS total_cached_tokens,
                COALESCE(SUM(estimated_cost_usd), 0)::double precision AS total_cost_usd,
                COUNT(DISTINCT ukey)::bigint AS active_users
            FROM scoped
            "#,
        )
        .bind(cutoff)
        .bind(filter_uid)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;

        // 2. 每日热力图（含当日主力模型）
        let daily_rows = sqlx::query(
            r#"
            WITH scoped AS (
                SELECT
                    TO_CHAR(created_at AT TIME ZONE 'Asia/Shanghai', 'YYYY-MM-DD') AS day_key,
                    COALESCE(NULLIF(TRIM(user_id), ''), NULLIF(TRIM(username), ''), 'system') AS ukey,
                    model_name, status, input_tokens, output_tokens, cached_tokens, estimated_cost_usd
                FROM ai.usage_ledger
                WHERE created_at >= $1
                  AND ($2 = '' OR COALESCE(NULLIF(TRIM(user_id), ''), NULLIF(TRIM(username), ''), 'system') = $2)
            ),
            daily_agg AS (
                SELECT
                    day_key,
                    COUNT(*)::bigint AS requests,
                    COUNT(*) FILTER (WHERE status <> 'ok')::bigint AS error_requests,
                    COALESCE(SUM(input_tokens), 0)::bigint AS input_tokens,
                    COALESCE(SUM(output_tokens), 0)::bigint AS output_tokens,
                    COALESCE(SUM(cached_tokens), 0)::bigint AS cached_tokens,
                    COALESCE(SUM(input_tokens + output_tokens), 0)::bigint AS total_tokens,
                    COALESCE(SUM(estimated_cost_usd), 0)::double precision AS cost_usd,
                    COUNT(DISTINCT ukey)::bigint AS active_users
                FROM scoped
                GROUP BY day_key
            ),
            daily_top AS (
                SELECT day_key, model_name,
                       ROW_NUMBER() OVER (
                           PARTITION BY day_key
                           ORDER BY SUM(GREATEST(input_tokens + output_tokens, 1)) DESC, COUNT(*) DESC
                       ) AS rn
                FROM scoped
                WHERE TRIM(model_name) <> ''
                GROUP BY day_key, model_name
            )
            SELECT d.day_key, d.requests, d.error_requests, d.input_tokens, d.output_tokens,
                   d.cached_tokens, d.total_tokens, d.cost_usd, d.active_users,
                   COALESCE(t.model_name, '') AS top_model
            FROM daily_agg d
            LEFT JOIN daily_top t ON t.day_key = d.day_key AND t.rn = 1
            "#,
        )
        .bind(cutoff)
        .bind(filter_uid)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let mut daily_by_key: HashMap<String, UsageDailyPoint> = HashMap::with_capacity(daily_rows.len());
        for r in &daily_rows {
            let date: String = r.try_get("day_key").map_err(map_pg_err)?;
            daily_by_key.insert(
                date.clone(),
                UsageDailyPoint {
                    date,
                    requests: r.try_get("requests").map_err(map_pg_err)?,
                    error_requests: r.try_get("error_requests").map_err(map_pg_err)?,
                    input_tokens: r.try_get("input_tokens").map_err(map_pg_err)?,
                    output_tokens: r.try_get("output_tokens").map_err(map_pg_err)?,
                    cached_tokens: r.try_get("cached_tokens").map_err(map_pg_err)?,
                    total_tokens: r.try_get("total_tokens").map_err(map_pg_err)?,
                    cost_usd: r.try_get("cost_usd").map_err(map_pg_err)?,
                    active_users: r.try_get("active_users").map_err(map_pg_err)?,
                    top_model: r.try_get("top_model").map_err(map_pg_err)?,
                },
            );
        }
        let mut active_days = 0i64;
        let mut daily_heatmap = Vec::with_capacity(ordered_dates.len());
        for d in ordered_dates {
            let pt = daily_by_key.remove(&d).unwrap_or(UsageDailyPoint {
                date: d,
                ..Default::default()
            });
            if pt.requests > 0 {
                active_days += 1;
            }
            daily_heatmap.push(pt);
        }
        let current_streak_days = compute_usage_streak(&daily_heatmap);

        // 3. 模型分布
        let model_rows = sqlx::query(
            r#"
            SELECT
                model_name,
                provider,
                COUNT(*)::bigint AS requests,
                COALESCE(SUM(input_tokens), 0)::bigint AS input_tokens,
                COALESCE(SUM(output_tokens), 0)::bigint AS output_tokens,
                COALESCE(SUM(cached_tokens), 0)::bigint AS cached_tokens,
                COALESCE(SUM(input_tokens + output_tokens), 0)::bigint AS total_tokens,
                COALESCE(SUM(estimated_cost_usd), 0)::double precision AS cost_usd
            FROM ai.usage_ledger
            WHERE created_at >= $1
              AND ($2 = '' OR COALESCE(NULLIF(TRIM(user_id), ''), NULLIF(TRIM(username), ''), 'system') = $2)
            GROUP BY model_name, provider
            ORDER BY total_tokens DESC, requests DESC
            "#,
        )
        .bind(cutoff)
        .bind(filter_uid)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let by_model = model_rows
            .iter()
            .map(|r| {
                Ok(UsageModelStat {
                    model_name: r.try_get("model_name").map_err(map_pg_err)?,
                    provider: r.try_get("provider").map_err(map_pg_err)?,
                    requests: r.try_get("requests").map_err(map_pg_err)?,
                    input_tokens: r.try_get("input_tokens").map_err(map_pg_err)?,
                    output_tokens: r.try_get("output_tokens").map_err(map_pg_err)?,
                    cached_tokens: r.try_get("cached_tokens").map_err(map_pg_err)?,
                    total_tokens: r.try_get("total_tokens").map_err(map_pg_err)?,
                    cost_usd: r.try_get("cost_usd").map_err(map_pg_err)?,
                })
            })
            .collect::<StoreResult<Vec<_>>>()?;

        // 4. 成员统计（含主力模型与近 14 天微热力条）
        let user_rows = sqlx::query(
            r#"
            WITH scoped AS (
                SELECT
                    COALESCE(NULLIF(TRIM(user_id), ''), NULLIF(TRIM(username), ''), 'system') AS ukey,
                    NULLIF(TRIM(username), '') AS uname,
                    NULLIF(TRIM(session_id), '') AS sid,
                    TO_CHAR(created_at AT TIME ZONE 'Asia/Shanghai', 'YYYY-MM-DD') AS day_key,
                    model_name, status, input_tokens, output_tokens, cached_tokens, estimated_cost_usd, created_at
                FROM ai.usage_ledger
                WHERE created_at >= $1
                  AND ($2 = '' OR COALESCE(NULLIF(TRIM(user_id), ''), NULLIF(TRIM(username), ''), 'system') = $2)
            ),
            uagg AS (
                SELECT
                    ukey,
                    COALESCE(
                        (ARRAY_AGG(uname ORDER BY created_at DESC) FILTER (WHERE uname IS NOT NULL))[1],
                        CASE WHEN ukey = 'system' THEN '系统任务' ELSE ukey END
                    ) AS display_name,
                    COUNT(*)::bigint AS requests,
                    COUNT(*) FILTER (WHERE status <> 'ok')::bigint AS error_requests,
                    COUNT(DISTINCT sid)::bigint AS sessions,
                    COALESCE(SUM(input_tokens), 0)::bigint AS input_tokens,
                    COALESCE(SUM(output_tokens), 0)::bigint AS output_tokens,
                    COALESCE(SUM(cached_tokens), 0)::bigint AS cached_tokens,
                    COALESCE(SUM(input_tokens + output_tokens), 0)::bigint AS total_tokens,
                    COALESCE(SUM(estimated_cost_usd), 0)::double precision AS cost_usd,
                    COUNT(DISTINCT day_key)::bigint AS active_days,
                    MAX(created_at) AS last_active_at
                FROM scoped
                GROUP BY ukey
            ),
            utop AS (
                SELECT ukey, model_name,
                       ROW_NUMBER() OVER (
                           PARTITION BY ukey
                           ORDER BY SUM(GREATEST(input_tokens + output_tokens, 1)) DESC, COUNT(*) DESC
                       ) AS rn
                FROM scoped
                WHERE TRIM(model_name) <> ''
                GROUP BY ukey, model_name
            )
            SELECT u.ukey, u.display_name, u.requests, u.error_requests, u.sessions,
                   u.input_tokens, u.output_tokens, u.cached_tokens, u.total_tokens,
                   u.cost_usd, u.active_days, u.last_active_at,
                   COALESCE(t.model_name, '') AS top_model
            FROM uagg u
            LEFT JOIN utop t ON t.ukey = u.ukey AND t.rn = 1
            ORDER BY u.total_tokens DESC, u.requests DESC, u.display_name ASC
            "#,
        )
        .bind(cutoff)
        .bind(filter_uid)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let mini_rows = sqlx::query(
            r#"
            SELECT
                COALESCE(NULLIF(TRIM(user_id), ''), NULLIF(TRIM(username), ''), 'system') AS ukey,
                TO_CHAR(created_at AT TIME ZONE 'Asia/Shanghai', 'YYYY-MM-DD') AS day_key,
                COALESCE(SUM(input_tokens + output_tokens), 0)::bigint AS total_tokens,
                COUNT(*)::bigint AS requests,
                COALESCE(SUM(estimated_cost_usd), 0)::double precision AS cost_usd
            FROM ai.usage_ledger
            WHERE created_at >= $1
              AND ($2 = '' OR COALESCE(NULLIF(TRIM(user_id), ''), NULLIF(TRIM(username), ''), 'system') = $2)
            GROUP BY ukey, day_key
            "#,
        )
        .bind(mini_cutoff)
        .bind(filter_uid)
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;

        let mut mini_map: HashMap<(String, String), (i64, i64, f64)> =
            HashMap::with_capacity(mini_rows.len());
        for r in &mini_rows {
            let ukey: String = r.try_get("ukey").map_err(map_pg_err)?;
            let day_key: String = r.try_get("day_key").map_err(map_pg_err)?;
            let tok: i64 = r.try_get("total_tokens").map_err(map_pg_err)?;
            let req: i64 = r.try_get("requests").map_err(map_pg_err)?;
            let cost: f64 = r.try_get("cost_usd").map_err(map_pg_err)?;
            mini_map.insert((ukey, day_key), (tok, req, cost));
        }

        let by_user = user_rows
            .iter()
            .map(|r| {
                let ukey: String = r.try_get("ukey").map_err(map_pg_err)?;
                let recent_14d = mini_dates
                    .iter()
                    .map(|d| {
                        let (tok, req, cost) = mini_map
                            .get(&(ukey.clone(), d.clone()))
                            .copied()
                            .unwrap_or((0, 0, 0.0));
                        UsageMiniDay {
                            date: d.clone(),
                            total_tokens: tok,
                            requests: req,
                            cost_usd: cost,
                        }
                    })
                    .collect();
                Ok(UsageUserStat {
                    user_id: ukey,
                    username: r.try_get("display_name").map_err(map_pg_err)?,
                    requests: r.try_get("requests").map_err(map_pg_err)?,
                    error_requests: r.try_get("error_requests").map_err(map_pg_err)?,
                    sessions: r.try_get("sessions").map_err(map_pg_err)?,
                    input_tokens: r.try_get("input_tokens").map_err(map_pg_err)?,
                    output_tokens: r.try_get("output_tokens").map_err(map_pg_err)?,
                    cached_tokens: r.try_get("cached_tokens").map_err(map_pg_err)?,
                    total_tokens: r.try_get("total_tokens").map_err(map_pg_err)?,
                    cost_usd: r.try_get("cost_usd").map_err(map_pg_err)?,
                    active_days: r.try_get("active_days").map_err(map_pg_err)?,
                    last_active_at: r.try_get("last_active_at").map_err(map_pg_err)?,
                    top_model: r.try_get("top_model").map_err(map_pg_err)?,
                    recent_14d,
                })
            })
            .collect::<StoreResult<Vec<_>>>()?;

        // 5. 兼容历史调用方的最近流水（前端传 limit=0 时跳过查询）
        let effective_limit = limit.min(100);
        let recent = if effective_limit > 0 {
            let recent_rows = sqlx::query(
                r#"
                SELECT * FROM ai.usage_ledger
                WHERE created_at >= $1
                  AND ($2 = '' OR COALESCE(NULLIF(TRIM(user_id), ''), NULLIF(TRIM(username), ''), 'system') = $2)
                ORDER BY created_at DESC
                LIMIT $3
                "#,
            )
            .bind(cutoff)
            .bind(filter_uid)
            .bind(effective_limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?;

            recent_rows
                .iter()
                .map(|r| {
                    Ok(UsageLedgerEntry {
                        id: r.try_get("id").map_err(map_pg_err)?,
                        user_id: r.try_get("user_id").map_err(map_pg_err)?,
                        username: r.try_get("username").map_err(map_pg_err)?,
                        session_id: r.try_get("session_id").map_err(map_pg_err)?,
                        project_id: r.try_get("project_id").map_err(map_pg_err)?,
                        model_id: r.try_get("model_id").map_err(map_pg_err)?,
                        model_name: r.try_get("model_name").map_err(map_pg_err)?,
                        provider: r.try_get("provider").map_err(map_pg_err)?,
                        endpoint_url: r.try_get("endpoint_url").map_err(map_pg_err)?,
                        input_tokens: r.try_get("input_tokens").map_err(map_pg_err)?,
                        output_tokens: r.try_get("output_tokens").map_err(map_pg_err)?,
                        cached_tokens: r.try_get("cached_tokens").map_err(map_pg_err)?,
                        estimated_cost_usd: r.try_get("estimated_cost_usd").map_err(map_pg_err)?,
                        latency_ms: r.try_get("latency_ms").map_err(map_pg_err)?,
                        status: r.try_get("status").map_err(map_pg_err)?,
                        error_message: r.try_get("error_message").map_err(map_pg_err)?,
                        created_at: r.try_get("created_at").map_err(map_pg_err)?,
                    })
                })
                .collect::<StoreResult<Vec<_>>>()?
        } else {
            Vec::new()
        };

        Ok(UsageSummaryResponse {
            window_days,
            total_requests: agg.try_get("total_requests").map_err(map_pg_err)?,
            error_requests: agg.try_get("error_requests").map_err(map_pg_err)?,
            total_input_tokens: agg.try_get("total_input_tokens").map_err(map_pg_err)?,
            total_output_tokens: agg.try_get("total_output_tokens").map_err(map_pg_err)?,
            total_cached_tokens: agg.try_get("total_cached_tokens").map_err(map_pg_err)?,
            total_cost_usd: agg.try_get("total_cost_usd").map_err(map_pg_err)?,
            active_users: agg.try_get("active_users").map_err(map_pg_err)?,
            active_days,
            current_streak_days,
            daily_heatmap,
            by_user,
            by_model,
            recent_limit: effective_limit,
            recent,
        })
    }
}
