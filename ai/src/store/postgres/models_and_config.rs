use chrono::{Duration, Utc};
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
        let cutoff = Utc::now() - Duration::days(days.clamp(1, 365));
        let agg = if let Some(uid) = user_id {
            sqlx::query(
                r#"
                SELECT
                    COUNT(*)::bigint AS total_requests,
                    COUNT(*) FILTER (WHERE status <> 'ok')::bigint AS error_requests,
                    COALESCE(SUM(input_tokens), 0)::bigint AS total_input_tokens,
                    COALESCE(SUM(output_tokens), 0)::bigint AS total_output_tokens,
                    COALESCE(SUM(cached_tokens), 0)::bigint AS total_cached_tokens,
                    COALESCE(SUM(estimated_cost_usd), 0)::double precision AS total_cost_usd
                FROM ai.usage_ledger
                WHERE created_at >= $1 AND user_id = $2
                "#,
            )
            .bind(cutoff)
            .bind(uid)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?
        } else {
            sqlx::query(
                r#"
                SELECT
                    COUNT(*)::bigint AS total_requests,
                    COUNT(*) FILTER (WHERE status <> 'ok')::bigint AS error_requests,
                    COALESCE(SUM(input_tokens), 0)::bigint AS total_input_tokens,
                    COALESCE(SUM(output_tokens), 0)::bigint AS total_output_tokens,
                    COALESCE(SUM(cached_tokens), 0)::bigint AS total_cached_tokens,
                    COALESCE(SUM(estimated_cost_usd), 0)::double precision AS total_cost_usd
                FROM ai.usage_ledger
                WHERE created_at >= $1
                "#,
            )
            .bind(cutoff)
            .fetch_one(&self.pool)
            .await
            .map_err(map_pg_err)?
        };

        let effective_limit = limit.clamp(1, 100);
        let recent_rows = if let Some(uid) = user_id {
            sqlx::query(
                "SELECT * FROM ai.usage_ledger WHERE created_at >= $1 AND user_id = $2 ORDER BY created_at DESC LIMIT $3",
            )
            .bind(cutoff)
            .bind(uid)
            .bind(effective_limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?
        } else {
            sqlx::query(
                "SELECT * FROM ai.usage_ledger WHERE created_at >= $1 ORDER BY created_at DESC LIMIT $2",
            )
            .bind(cutoff)
            .bind(effective_limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(map_pg_err)?
        };

        let recent = recent_rows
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
            .collect::<StoreResult<Vec<_>>>()?;

        Ok(UsageSummaryResponse {
            total_requests: agg.try_get("total_requests").map_err(map_pg_err)?,
            error_requests: agg.try_get("error_requests").map_err(map_pg_err)?,
            total_input_tokens: agg.try_get("total_input_tokens").map_err(map_pg_err)?,
            total_output_tokens: agg.try_get("total_output_tokens").map_err(map_pg_err)?,
            total_cached_tokens: agg.try_get("total_cached_tokens").map_err(map_pg_err)?,
            total_cost_usd: agg.try_get("total_cost_usd").map_err(map_pg_err)?,
            recent_limit: effective_limit,
            recent,
        })
    }
}
