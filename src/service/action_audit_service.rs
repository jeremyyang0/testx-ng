//! 统一写操作草稿与服务端审批审计服务。
//!
//! 完整复刻并增强单对象、同构批量（最多 50 项：`uniform` 统一修改 + 单行微调 / `per_item` 逐行独立编辑）
//! 与异构多步组合（最多 20 步：`plan` 跨命令按序执行）审批流：
//! - 严格校验每项/每步命令存在性、`batchable` 标记与最新 Casbin RBAC 权限；
//! - 编辑类命令按每个目标对象单独 merge（未改字段通过 `fill_defaults` 自动保留各自原值），绝不互相覆盖；
//! - 单项预检失败隔离标红并默认取消勾选，不阻塞整批其余有效对象；
//! - 确认执行通过 `claim_command_action_audit`（PostgreSQL `FOR UPDATE` 行锁）防重放，逐项独立执行并汇总明细；
//! - 含失败项时支持调用 `retry_failed` 仅针对失败项重新生成待审批草稿卡片。

use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::command::{
    clean_values, coerce_choice, expand_paths, fill_defaults, format_field_value, get_path,
    get_path_raw, has_path, or_str, parse_bool_string, set_path, unknown_keys, validate_form,
    value_to_string, BatchDiff, BatchFormSpec, BatchItemSpec, Bus, Command, CommandContext,
    CommandError, CommandResult, FormField, FormSpec, JsonMap, Meta, PlanFormSpec, PlanStepSpec,
    SummaryItem, TargetInfo, MODE_WRITE, WIDGET_SWITCH,
};
use crate::domain;
use crate::store::{Store, StoreError};

pub const MAX_BATCH_ITEMS: usize = 50;
pub const MAX_COMPOSITE_STEPS: usize = 20;
const AUDIT_TTL_HOURS: i64 = 24;
const HREF_KEYS: &[&str] = &[
    "task_path",
    "machine_path",
    "project_path",
    "template_path",
    "path",
];

#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
pub struct CompositeStepDraft {
    pub command_id: String,
    #[serde(default)]
    #[schema(value_type = Object)]
    pub values: JsonMap,
}

#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
pub struct CreateActionDraftRequest {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub command_id: Option<String>,
    #[serde(default)]
    #[schema(value_type = Object)]
    pub values: JsonMap,
    #[serde(default)]
    #[schema(value_type = Option<Vec<Object>>)]
    pub items: Option<Vec<JsonMap>>,
    #[serde(default)]
    pub steps: Option<Vec<CompositeStepDraft>>,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ActionItemPreview {
    pub index: usize,
    pub command_id: String,
    pub label: String,
    pub danger: bool,
    pub valid: bool,
    #[schema(value_type = Object)]
    pub values: JsonMap,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub errors: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ActionAuditView {
    pub audit: domain::CommandActionAudit,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<FormSpec>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub errors: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previews: Vec<ActionItemPreview>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, ToSchema)]
pub struct ConfirmActionRequest {
    /// 单对象审批时为用户编辑后的表单值；批量/组合审批时可传结构化提交态
    /// (`{ kind: "batch", common_values, active_patch_keys, items }` 或 `{ kind: "plan", steps }`)
    #[serde(default)]
    #[schema(value_type = Option<Object>)]
    pub values: Option<JsonMap>,
    /// 批量/组合审批时兼容模式：勾选执行的索引列表（空表示全部有效项）
    #[serde(default)]
    pub selected_indices: Option<Vec<usize>>,
    /// 批量/组合审批时兼容模式：用户修改后的逐项参数覆写（index -> values）
    #[serde(default)]
    #[schema(value_type = Option<Object>)]
    pub item_overrides: Option<BTreeMap<String, JsonMap>>,
    /// 仅重试上次失败的项（status == "partial" | "failed" 时生效）
    #[serde(default)]
    pub retry_failed_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ActionItemOutcome {
    pub index: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key_label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    pub command_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command_label: String,
    pub ok: bool,
    /// "success" | "failed" | "skipped"
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub field_errors: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ConfirmActionResponse {
    pub audit: domain::CommandActionAudit,
    pub ok: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outcomes: Vec<ActionItemOutcome>,
}

struct PlannedExecEntry {
    id: String,
    index: usize,
    key_label: String,
    title: String,
    command_id: String,
    command_label: String,
    selected: bool,
    skip_reason: Option<String>,
    submit_values: JsonMap,
    retry_raw: JsonMap,
    href: Option<String>,
}

/// 判断审计记录是否来自 `/commands/{id}/submit` 或 `/commands/{id}/execute` 的免审批直执行路径（如 Bypass 模式）。
/// 该类记录用于后端审计追溯，不应作为对话中的待审批/已审批卡片渲染。
pub fn is_direct_execution_audit(audit: &domain::CommandActionAudit) -> bool {
    let Some(obj) = audit.request_data.as_object() else {
        return false;
    };
    if obj.get("direct").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    matches!(
        obj.get("entry_point").and_then(Value::as_str),
        Some("submit" | "execute")
    )
}

pub struct ActionAuditService {
    repo: Arc<dyn Store>,
    bus: Arc<Bus>,
}

impl ActionAuditService {
    pub fn new(repo: Arc<dyn Store>, bus: Arc<Bus>) -> Self {
        Self { repo, bus }
    }

    pub async fn create_draft(
        &self,
        req: &CreateActionDraftRequest,
        cctx: &CommandContext,
    ) -> Result<ActionAuditView, CommandError> {
        if req.items.is_some() && req.steps.is_some() {
            return Err(CommandError::new(400, "items 与 steps 不能同时传入"));
        }

        let user_id = cctx.user.as_ref().map(|u| u.id.clone()).unwrap_or_default();
        let username = cctx.operator_name();
        let now = Utc::now();
        let expires_at = now + ChronoDuration::hours(AUDIT_TTL_HOURS);

        // 1. 异构多步组合计划（plan）
        if let Some(steps) = req.steps.as_ref() {
            if req
                .command_id
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            {
                return Err(CommandError::new(
                    400,
                    "传入 steps 组合多个能力时不需要传 command_id",
                ));
            }
            if !req.values.is_empty() {
                return Err(CommandError::new(
                    400,
                    "传入 steps 时请把参数写在每个 step 的 values 中",
                ));
            }
            if steps.is_empty() || steps.len() > MAX_COMPOSITE_STEPS {
                return Err(CommandError::new(
                    400,
                    format!("steps 数量需在 1..={MAX_COMPOSITE_STEPS} 之间"),
                ));
            }

            let draft_state = json!({
                "kind": "plan",
                "title": req.title.as_deref().unwrap_or("").trim(),
                "steps": steps
                    .iter()
                    .enumerate()
                    .map(|(idx, s)| json!({
                        "step_id": format!("step-{}", idx + 1),
                        "command_id": s.command_id.trim(),
                        "values": s.values,
                        "selected": true,
                    }))
                    .collect::<Vec<_>>(),
            });
            let (spec, errors, normalized) =
                self.build_plan_spec(&draft_state, cctx, true, None).await?;
            let previews = previews_from_spec(&spec);

            let audit = self
                .repo
                .create_command_action_audit(domain::CommandActionAudit {
                    id: Uuid::new_v4().to_string(),
                    user_id,
                    username,
                    session_id: req.session_id.trim().to_string(),
                    kind: "composite".to_string(),
                    command_id: "plan:composite".to_string(),
                    title: spec.title.clone(),
                    danger: spec.danger,
                    status: "pending".to_string(),
                    request_data: normalized,
                    submitted_data: None,
                    result_data: None,
                    error_message: String::new(),
                    expires_at,
                    created_at: now,
                    updated_at: now,
                    confirmed_at: None,
                })
                .await
                .map_err(|e| CommandError::new(500, format!("保存组合审批草稿失败: {e}")))?;

            return Ok(ActionAuditView {
                audit,
                spec: Some(spec),
                errors,
                previews,
            });
        }

        let cmd_id = req
            .command_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| CommandError::new(400, "未传入 steps 时必须提供 command_id"))?;
        let cmd = self.bus.require(cmd_id, cctx).await?;
        let meta = cmd.meta();
        if meta.mode != MODE_WRITE {
            return Err(CommandError::new(
                400,
                format!("命令 `{}` 为只读命令，无需创建审批草稿", meta.id),
            ));
        }

        // 2. 同构批量草稿（batch）
        if let Some(items) = req.items.as_ref() {
            require_batchable(&meta)?;
            if items.is_empty() || items.len() > MAX_BATCH_ITEMS {
                return Err(CommandError::new(
                    400,
                    format!("items 数量需在 1..={MAX_BATCH_ITEMS} 之间"),
                ));
            }
            let draft_state = json!({
                "kind": "batch",
                "command_id": meta.id,
                "title": req.title.as_deref().unwrap_or("").trim(),
                "common_values": req.values,
                "items": items
                    .iter()
                    .enumerate()
                    .map(|(idx, item)| json!({
                        "item_id": format!("item-{}", idx + 1),
                        "raw": item,
                        "selected": true,
                    }))
                    .collect::<Vec<_>>(),
            });
            let (spec, errors, normalized) = self
                .build_batch_spec(cmd.as_ref(), &draft_state, cctx, true, None)
                .await?;
            let previews = previews_from_spec(&spec);

            let audit = self
                .repo
                .create_command_action_audit(domain::CommandActionAudit {
                    id: Uuid::new_v4().to_string(),
                    user_id,
                    username,
                    session_id: req.session_id.trim().to_string(),
                    kind: "batch".to_string(),
                    command_id: meta.id.clone(),
                    title: spec.title.clone(),
                    danger: spec.danger,
                    status: "pending".to_string(),
                    request_data: normalized,
                    submitted_data: None,
                    result_data: None,
                    error_message: String::new(),
                    expires_at,
                    created_at: now,
                    updated_at: now,
                    confirmed_at: None,
                })
                .await
                .map_err(|e| CommandError::new(500, format!("保存批量审批草稿失败: {e}")))?;

            return Ok(ActionAuditView {
                audit,
                spec: Some(spec),
                errors,
                previews,
            });
        }

        // 3. 单对象写操作草稿
        let (spec, errs) = self.bus.draft(&meta.id, &req.values, cctx, true).await?;
        let title = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if !meta.form_title.is_empty() {
                    meta.form_title.clone()
                } else {
                    meta.label.clone()
                }
            });

        let audit = self
            .repo
            .create_command_action_audit(domain::CommandActionAudit {
                id: Uuid::new_v4().to_string(),
                user_id,
                username,
                session_id: req.session_id.trim().to_string(),
                kind: "single".to_string(),
                command_id: meta.id.clone(),
                title,
                danger: meta.danger,
                status: "pending".to_string(),
                request_data: json!({
                    "command_id": meta.id,
                    "values": req.values,
                }),
                submitted_data: None,
                result_data: None,
                error_message: String::new(),
                expires_at,
                created_at: now,
                updated_at: now,
                confirmed_at: None,
            })
            .await
            .map_err(|e| CommandError::new(500, format!("保存审批草稿失败: {e}")))?;

        Ok(ActionAuditView {
            audit,
            spec: Some(spec),
            errors: errs,
            previews: Vec::new(),
        })
    }

    pub async fn list_audits(
        &self,
        session_id: Option<&str>,
        status: Option<&str>,
        limit: usize,
        approval_only: bool,
        cctx: &CommandContext,
    ) -> Result<Vec<domain::CommandActionAudit>, CommandError> {
        let user_filter = cctx
            .user
            .as_ref()
            .and_then(|u| {
                if u.is_superuser {
                    None
                } else {
                    Some(u.id.as_str())
                }
            })
            .unwrap_or("");
        let sess = session_id.map(str::trim).unwrap_or("");
        let st = status.map(str::trim).filter(|s| !s.is_empty());
        let mut items = self
            .repo
            .list_command_action_audits(
                sess,
                user_filter,
                limit.clamp(1, 200) as i64,
                approval_only,
            )
            .await
            .map_err(|e| CommandError::new(500, format!("查询审批记录失败: {e}")))?;
        if approval_only {
            items.retain(|a| !is_direct_execution_audit(a));
        }
        if let Some(status_filter) = st {
            items.retain(|a| a.status.eq_ignore_ascii_case(status_filter));
        }
        Ok(items)
    }

    pub async fn get_audit_view(
        &self,
        audit_id: &str,
        cctx: &CommandContext,
    ) -> Result<ActionAuditView, CommandError> {
        let mut audit = self.load_owned_audit(audit_id, cctx).await?;
        if audit.status == "pending" && audit.expires_at < Utc::now() {
            audit.status = "expired".to_string();
            let _ = self.repo.update_command_action_audit(audit.clone()).await;
        }
        self.hydrate_view(audit, None, cctx).await
    }

    pub async fn resolve_form(
        &self,
        audit_id: &str,
        values: &JsonMap,
        cctx: &CommandContext,
    ) -> Result<ActionAuditView, CommandError> {
        let audit = self.load_owned_audit(audit_id, cctx).await?;
        if audit.status != "pending" {
            return Err(CommandError::new(409, "该操作已结束，不能再编辑"));
        }
        self.hydrate_view(audit, Some(values), cctx).await
    }

    pub async fn cancel(
        &self,
        audit_id: &str,
        cctx: &CommandContext,
    ) -> Result<domain::CommandActionAudit, CommandError> {
        let _ = self.load_owned_audit(audit_id, cctx).await?;
        let mut claimed = self
            .repo
            .claim_command_action_audit(audit_id, &["pending"])
            .await
            .map_err(|e| match e {
                StoreError::NotFound => CommandError::new(404, "审批记录不存在"),
                StoreError::Conflict => CommandError::new(409, "该审批记录已处理或不可取消"),
                other => CommandError::new(500, other.to_string()),
            })?;
        claimed.status = "cancelled".to_string();
        self.repo
            .update_command_action_audit(claimed)
            .await
            .map_err(|e| CommandError::new(500, format!("取消审批记录失败: {e}")))
    }

    /// 针对已结束且含失败项的批量/组合审计，仅提取失败项生成新的待审批草稿卡片。
    pub async fn retry_failed(
        &self,
        audit_id: &str,
        cctx: &CommandContext,
    ) -> Result<ActionAuditView, CommandError> {
        let audit = self.load_owned_audit(audit_id, cctx).await?;
        if audit.kind != "batch" && audit.kind != "composite" {
            return Err(CommandError::new(400, "仅批量或组合操作支持失败项重试"));
        }
        if audit.status != "partial" && audit.status != "failed" {
            return Err(CommandError::new(
                409,
                "仅存在失败项的已完成操作可重新生成失败项草稿",
            ));
        }

        let failed_items: Vec<Value> = audit
            .result_data
            .as_ref()
            .and_then(|v| v.get("items"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter(|e| e.get("status").and_then(Value::as_str) == Some("failed"))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        if failed_items.is_empty() {
            return Err(CommandError::new(400, "该操作没有失败项需要重试"));
        }

        let base_title = audit.title.trim();
        let retry_title = if base_title.is_empty() {
            None
        } else if base_title.ends_with("（重试失败项）") {
            Some(base_title.to_string())
        } else {
            Some(format!("{base_title}（重试失败项）"))
        };

        if audit.kind == "batch" {
            let cmd_id = audit
                .request_data
                .get("command_id")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&audit.command_id)
                .to_string();
            let common_values = audit
                .submitted_data
                .as_ref()
                .and_then(|v| v.get("common_values"))
                .and_then(Value::as_object)
                .or_else(|| {
                    audit
                        .request_data
                        .get("common_values")
                        .and_then(Value::as_object)
                })
                .cloned()
                .unwrap_or_default();
            let items: Vec<JsonMap> = failed_items
                .iter()
                .map(|entry| {
                    entry
                        .get("retry_raw")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default()
                })
                .collect();
            return self
                .create_draft(
                    &CreateActionDraftRequest {
                        session_id: audit.session_id.clone(),
                        command_id: Some(cmd_id),
                        values: common_values,
                        items: Some(items),
                        steps: None,
                        title: retry_title,
                    },
                    cctx,
                )
                .await;
        }

        let steps: Vec<CompositeStepDraft> = failed_items
            .iter()
            .filter_map(|entry| {
                let cid = entry.get("command_id").and_then(Value::as_str)?.trim();
                if cid.is_empty() {
                    return None;
                }
                let vals = entry
                    .get("retry_raw")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                Some(CompositeStepDraft {
                    command_id: cid.to_string(),
                    values: vals,
                })
            })
            .collect();
        if steps.is_empty() {
            return Err(CommandError::new(400, "无法从失败记录恢复重试步骤"));
        }

        self.create_draft(
            &CreateActionDraftRequest {
                session_id: audit.session_id.clone(),
                command_id: None,
                values: JsonMap::new(),
                items: None,
                steps: Some(steps),
                title: retry_title,
            },
            cctx,
        )
        .await
    }

    /// 面向 `/commands/{id}/execute` 与 `/commands/{id}/submit` 的受审计直执行写路径：
    /// 始终走完整 `submit_form`（RBAC、未知字段拦截、precheck、默认值补全、表单校验、`check`、`from_form`、`validate`），
    /// 并落库一条 `command_action_audits` 审计记录，杜绝任何跳过校验或审计的写操作。
    pub async fn execute_audited_direct(
        &self,
        command_id: &str,
        values: &JsonMap,
        cctx: &CommandContext,
        entry_point: &str,
    ) -> Result<(CommandResult, JsonMap), CommandError> {
        let cmd = self.bus.require(command_id, cctx).await?;
        let meta = cmd.meta();
        let user_id = cctx.user.as_ref().map(|u| u.id.clone()).unwrap_or_default();
        let username = cctx.operator_name();
        let title = if !meta.form_title.is_empty() {
            meta.form_title.clone()
        } else {
            meta.label.clone()
        };
        let now = Utc::now();
        let req_data = json!({
            "command_id": meta.id,
            "values": values,
            "source": cctx.source,
            "entry_point": entry_point,
            "direct": true,
        });

        match self.bus.submit_form(&meta.id, values, cctx).await {
            Ok((res, cleaned)) => {
                let href = first_href(&res.summary);
                let outcome = ActionItemOutcome {
                    index: 0,
                    id: "item-1".to_string(),
                    key_label: String::new(),
                    title: title.clone(),
                    command_id: meta.id.clone(),
                    command_label: meta.label.clone(),
                    ok: true,
                    status: "success".to_string(),
                    message: res.message.clone(),
                    data: res.data.clone(),
                    field_errors: BTreeMap::new(),
                    href,
                };
                let audit = domain::CommandActionAudit {
                    id: Uuid::new_v4().to_string(),
                    user_id,
                    username,
                    session_id: cctx.session_id.trim().to_string(),
                    kind: "single".to_string(),
                    command_id: meta.id.clone(),
                    title,
                    danger: meta.danger,
                    status: "confirmed".to_string(),
                    request_data: req_data,
                    submitted_data: Some(Value::Object(cleaned.clone())),
                    result_data: Some(json!({
                        "message": res.message,
                        "data": res.data,
                        "summary": res.summary,
                        "outcomes": [&outcome],
                    })),
                    error_message: String::new(),
                    expires_at: now + ChronoDuration::hours(AUDIT_TTL_HOURS),
                    created_at: now,
                    updated_at: now,
                    confirmed_at: Some(now),
                };
                if let Err(err) = self.repo.create_command_action_audit(audit).await {
                    tracing::error!(
                        command_id = %meta.id,
                        entry_point,
                        error = %err,
                        "写命令执行后落库审计记录失败"
                    );
                }
                Ok((res, cleaned))
            }
            Err(err) => {
                let audit = domain::CommandActionAudit {
                    id: Uuid::new_v4().to_string(),
                    user_id,
                    username,
                    session_id: cctx.session_id.trim().to_string(),
                    kind: "single".to_string(),
                    command_id: meta.id.clone(),
                    title,
                    danger: meta.danger,
                    status: "failed".to_string(),
                    request_data: req_data,
                    submitted_data: Some(Value::Object(values.clone())),
                    result_data: None,
                    error_message: err.message.clone(),
                    expires_at: now + ChronoDuration::hours(AUDIT_TTL_HOURS),
                    created_at: now,
                    updated_at: now,
                    confirmed_at: None,
                };
                if let Err(audit_err) = self.repo.create_command_action_audit(audit).await {
                    tracing::warn!(
                        command_id = %meta.id,
                        entry_point,
                        error = %audit_err,
                        "写命令失败后落库审计记录失败"
                    );
                }
                Err(err)
            }
        }
    }

    pub async fn confirm(
        &self,
        audit_id: &str,
        req: &ConfirmActionRequest,
        cctx: &CommandContext,
    ) -> Result<ConfirmActionResponse, CommandError> {
        let current = self.load_owned_audit(audit_id, cctx).await?;
        if current.status == "confirmed" {
            let outcomes = extract_outcomes(&current.result_data);
            return Ok(ConfirmActionResponse {
                audit: current,
                ok: true,
                message: "该操作已确认完成（幂等返回原结果）".to_string(),
                outcomes,
            });
        }
        if current.status == "cancelled" || current.status == "expired" {
            return Err(CommandError::new(
                409,
                format!("审批草稿已处于 {} 状态，不可再次提交", current.status),
            ));
        }
        if current.expires_at < Utc::now() {
            let mut expired = current;
            expired.status = "expired".to_string();
            let _ = self.repo.update_command_action_audit(expired).await;
            return Err(CommandError::new(409, "审批草稿已过期，请重新生成"));
        }

        let prev_status = current.status.clone();
        let allowed: &[&str] = if req.retry_failed_only {
            &["partial", "failed"]
        } else {
            &["pending"]
        };

        let mut audit = self
            .repo
            .claim_command_action_audit(audit_id, allowed)
            .await
            .map_err(|e| match e {
                StoreError::NotFound => CommandError::new(404, "审批记录不存在"),
                StoreError::Conflict => CommandError::new(409, "审批记录正在执行或状态不允许提交"),
                other => CommandError::new(500, other.to_string()),
            })?;

        let exec_cctx = if cctx.session_id.trim().is_empty() && !audit.session_id.trim().is_empty()
        {
            let mut copy = cctx.clone();
            copy.session_id = audit.session_id.trim().to_string();
            copy
        } else {
            cctx.clone()
        };

        match audit.kind.as_str() {
            "single" => {
                let submit_vals = req.values.clone().unwrap_or_else(|| {
                    audit
                        .request_data
                        .get("values")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default()
                });
                match self
                    .bus
                    .submit_form(&audit.command_id, &submit_vals, &exec_cctx)
                    .await
                {
                    Ok((res, cleaned)) => {
                        let href = first_href(&res.summary);
                        let outcome = ActionItemOutcome {
                            index: 0,
                            id: "item-1".to_string(),
                            key_label: String::new(),
                            title: audit.title.clone(),
                            command_id: audit.command_id.clone(),
                            command_label: audit.title.clone(),
                            ok: true,
                            status: "success".to_string(),
                            message: res.message.clone(),
                            data: res.data.clone(),
                            field_errors: BTreeMap::new(),
                            href,
                        };
                        audit.status = "confirmed".to_string();
                        audit.submitted_data = Some(Value::Object(cleaned));
                        audit.result_data = Some(json!({
                            "message": res.message,
                            "data": res.data,
                            "summary": res.summary,
                            "outcomes": [&outcome],
                        }));
                        audit.error_message.clear();
                        audit.confirmed_at = Some(Utc::now());
                        let saved = self
                            .repo
                            .update_command_action_audit(audit)
                            .await
                            .map_err(|e| CommandError::new(500, e.to_string()))?;
                        Ok(ConfirmActionResponse {
                            audit: saved,
                            ok: true,
                            message: outcome.message.clone(),
                            outcomes: vec![outcome],
                        })
                    }
                    Err(err) => {
                        if err.status_code == 422 || err.status_code == 400 {
                            audit.status = prev_status;
                            audit.error_message = err.message.clone();
                            let _ = self.repo.update_command_action_audit(audit).await;
                            return Err(err);
                        }
                        let outcome = ActionItemOutcome {
                            index: 0,
                            id: "item-1".to_string(),
                            key_label: String::new(),
                            title: audit.title.clone(),
                            command_id: audit.command_id.clone(),
                            command_label: audit.title.clone(),
                            ok: false,
                            status: "failed".to_string(),
                            message: err.message.clone(),
                            data: None,
                            field_errors: err.field_errors.clone(),
                            href: None,
                        };
                        audit.status = "failed".to_string();
                        audit.submitted_data = Some(Value::Object(submit_vals));
                        audit.result_data = Some(json!({ "outcomes": [&outcome] }));
                        audit.error_message = err.message.clone();
                        audit.confirmed_at = Some(Utc::now());
                        let saved = self
                            .repo
                            .update_command_action_audit(audit)
                            .await
                            .map_err(|e| CommandError::new(500, e.to_string()))?;
                        Ok(ConfirmActionResponse {
                            audit: saved,
                            ok: false,
                            message: err.message,
                            outcomes: vec![outcome],
                        })
                    }
                }
            }
            "batch" | "composite" => {
                let prepared = self.prepare_composite_execution(&audit, req, cctx).await;
                let (kind_label, title, entries, submitted_record) = match prepared {
                    Ok(p) => p,
                    Err(err) => {
                        // 权限或表单校验未通过时回退到原状态，允许用户修正表单后重新提交
                        audit.status = prev_status;
                        audit.error_message = err.message.clone();
                        let _ = self.repo.update_command_action_audit(audit).await;
                        return Err(err);
                    }
                };

                let prev_outcomes = extract_outcomes(&audit.result_data);
                let prev_ok: HashSet<usize> = prev_outcomes
                    .iter()
                    .filter(|o| o.ok && o.status != "skipped")
                    .map(|o| o.index)
                    .collect();

                let mut result_items: Vec<Value> = Vec::with_capacity(entries.len());
                let mut outcomes: Vec<ActionItemOutcome> = Vec::with_capacity(entries.len());
                let mut succeeded_count = 0usize;
                let mut failed_count = 0usize;
                let mut skipped_count = 0usize;

                for entry in entries {
                    if req.retry_failed_only && prev_ok.contains(&entry.index) {
                        if let Some(existing) =
                            prev_outcomes.iter().find(|o| o.index == entry.index)
                        {
                            succeeded_count += 1;
                            result_items.push(json!({
                                "id": entry.id,
                                "index": entry.index,
                                "key_label": entry.key_label,
                                "title": entry.title,
                                "command_id": entry.command_id,
                                "command_label": entry.command_label,
                                "status": "success",
                                "message": existing.message,
                                "href": existing.href.clone().or(entry.href.clone()),
                            }));
                            outcomes.push(existing.clone());
                            continue;
                        }
                    }

                    if !entry.selected {
                        skipped_count += 1;
                        let reason = entry
                            .skip_reason
                            .unwrap_or_else(|| "用户取消勾选，已跳过".to_string());
                        result_items.push(json!({
                            "id": entry.id,
                            "index": entry.index,
                            "key_label": entry.key_label,
                            "title": entry.title,
                            "command_id": entry.command_id,
                            "command_label": entry.command_label,
                            "status": "skipped",
                            "message": reason,
                            "href": entry.href,
                        }));
                        outcomes.push(ActionItemOutcome {
                            index: entry.index,
                            id: entry.id,
                            key_label: entry.key_label,
                            title: entry.title,
                            command_id: entry.command_id,
                            command_label: entry.command_label,
                            ok: true,
                            status: "skipped".to_string(),
                            message: reason,
                            data: Some(json!({ "skipped": true })),
                            field_errors: BTreeMap::new(),
                            href: entry.href,
                        });
                        continue;
                    }

                    match self
                        .bus
                        .submit_form(&entry.command_id, &entry.submit_values, &exec_cctx)
                        .await
                    {
                        Ok((res, _)) => {
                            succeeded_count += 1;
                            let href = first_href(&res.summary).or(entry.href.clone());
                            let msg = if res.message.trim().is_empty() {
                                "执行成功".to_string()
                            } else {
                                res.message.clone()
                            };
                            result_items.push(json!({
                                "id": entry.id,
                                "index": entry.index,
                                "key_label": entry.key_label,
                                "title": entry.title,
                                "command_id": entry.command_id,
                                "command_label": entry.command_label,
                                "status": "success",
                                "message": msg,
                                "summary": res.summary,
                                "href": href,
                            }));
                            outcomes.push(ActionItemOutcome {
                                index: entry.index,
                                id: entry.id,
                                key_label: entry.key_label,
                                title: entry.title,
                                command_id: entry.command_id,
                                command_label: entry.command_label,
                                ok: true,
                                status: "success".to_string(),
                                message: msg,
                                data: res.data,
                                field_errors: BTreeMap::new(),
                                href,
                            });
                        }
                        Err(err) => {
                            failed_count += 1;
                            result_items.push(json!({
                                "id": entry.id,
                                "index": entry.index,
                                "key_label": entry.key_label,
                                "title": entry.title,
                                "command_id": entry.command_id,
                                "command_label": entry.command_label,
                                "status": "failed",
                                "message": err.message,
                                "field_errors": err.field_errors,
                                "retry_raw": entry.retry_raw,
                                "href": entry.href,
                            }));
                            outcomes.push(ActionItemOutcome {
                                index: entry.index,
                                id: entry.id,
                                key_label: entry.key_label,
                                title: entry.title,
                                command_id: entry.command_id,
                                command_label: entry.command_label,
                                ok: false,
                                status: "failed".to_string(),
                                message: err.message,
                                data: None,
                                field_errors: err.field_errors,
                                href: entry.href,
                            });
                        }
                    }
                }

                let total_executed = succeeded_count + failed_count;
                let all_ok = failed_count == 0;
                let partial = succeeded_count > 0 && failed_count > 0;
                let mut summary_msg = if failed_count == 0 {
                    format!("{title}完成：全部 {succeeded_count} 项已生效")
                } else if succeeded_count == 0 {
                    format!("{title}失败：{failed_count} 项均未成功")
                } else {
                    format!("{title}部分完成：成功 {succeeded_count} 项，失败 {failed_count} 项")
                };
                if skipped_count > 0 {
                    summary_msg.push_str(&format!("（跳过 {skipped_count} 项）"));
                }

                audit.status = if all_ok {
                    "confirmed".to_string()
                } else if partial {
                    "partial".to_string()
                } else {
                    "failed".to_string()
                };
                audit.submitted_data = Some(submitted_record);
                audit.result_data = Some(json!({
                    "kind": kind_label,
                    "message": summary_msg,
                    "total": total_executed,
                    "ok_count": succeeded_count,
                    "succeeded_count": succeeded_count,
                    "failed_count": failed_count,
                    "skipped_count": skipped_count,
                    "succeeded": all_ok,
                    "partial": partial,
                    "can_retry_failed": failed_count > 0,
                    "items": result_items,
                    "outcomes": &outcomes,
                }));
                audit.error_message = if all_ok {
                    String::new()
                } else {
                    summary_msg.clone()
                };
                audit.confirmed_at = Some(Utc::now());

                let saved = self
                    .repo
                    .update_command_action_audit(audit)
                    .await
                    .map_err(|e| CommandError::new(500, e.to_string()))?;

                Ok(ConfirmActionResponse {
                    audit: saved,
                    ok: all_ok,
                    message: summary_msg,
                    outcomes,
                })
            }
            other => Err(CommandError::new(400, format!("未知审批类型: {other}"))),
        }
    }

    async fn load_owned_audit(
        &self,
        audit_id: &str,
        cctx: &CommandContext,
    ) -> Result<domain::CommandActionAudit, CommandError> {
        let audit = self
            .repo
            .get_command_action_audit(audit_id)
            .await
            .map_err(|e| match e {
                StoreError::NotFound => CommandError::new(404, "审批记录不存在"),
                other => CommandError::new(500, other.to_string()),
            })?;
        if let Some(ref user) = cctx.user {
            if !audit.user_id.is_empty() && !user.is_superuser && audit.user_id != user.id {
                return Err(CommandError::new(403, "无权访问他人的审批草稿"));
            }
        }
        Ok(audit)
    }

    async fn hydrate_view(
        &self,
        audit: domain::CommandActionAudit,
        override_vals: Option<&JsonMap>,
        cctx: &CommandContext,
    ) -> Result<ActionAuditView, CommandError> {
        match audit.kind.as_str() {
            "single" if !audit.command_id.is_empty() => {
                let vals = override_vals.cloned().unwrap_or_else(|| {
                    audit
                        .submitted_data
                        .as_ref()
                        .and_then(Value::as_object)
                        .or_else(|| audit.request_data.get("values").and_then(Value::as_object))
                        .cloned()
                        .unwrap_or_default()
                });
                match self.bus.draft(&audit.command_id, &vals, cctx, false).await {
                    Ok((spec, errs)) => Ok(ActionAuditView {
                        audit,
                        spec: Some(spec),
                        errors: errs,
                        previews: Vec::new(),
                    }),
                    Err(err) if audit.status == "pending" && override_vals.is_some() => Err(err),
                    Err(_) => Ok(ActionAuditView {
                        audit,
                        spec: None,
                        errors: BTreeMap::new(),
                        previews: Vec::new(),
                    }),
                }
            }
            "batch" => {
                let submitted_override = if audit.status != "pending" {
                    audit.submitted_data.as_ref().and_then(Value::as_object)
                } else {
                    None
                };
                let effective_override = override_vals.or(submitted_override);
                let cmd_id = audit
                    .request_data
                    .get("command_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&audit.command_id)
                    .to_string();
                let res = async {
                    let cmd = self.bus.require(&cmd_id, cctx).await?;
                    self.build_batch_spec(
                        cmd.as_ref(),
                        &audit.request_data,
                        cctx,
                        false,
                        effective_override,
                    )
                    .await
                }
                .await;
                match res {
                    Ok((spec, errs, _)) => {
                        let previews = previews_from_spec(&spec);
                        let errors = if audit.status == "pending" {
                            errs
                        } else {
                            BTreeMap::new()
                        };
                        Ok(ActionAuditView {
                            audit,
                            spec: Some(spec),
                            errors,
                            previews,
                        })
                    }
                    Err(err) if audit.status == "pending" => Err(err),
                    Err(_) => Ok(ActionAuditView {
                        spec: Some(fallback_composite_spec(&audit)),
                        audit,
                        errors: BTreeMap::new(),
                        previews: Vec::new(),
                    }),
                }
            }
            "composite" => {
                let submitted_override = if audit.status != "pending" {
                    audit.submitted_data.as_ref().and_then(Value::as_object)
                } else {
                    None
                };
                let effective_override = override_vals.or(submitted_override);
                match self
                    .build_plan_spec(&audit.request_data, cctx, false, effective_override)
                    .await
                {
                    Ok((spec, errs, _)) => {
                        let previews = previews_from_spec(&spec);
                        let errors = if audit.status == "pending" {
                            errs
                        } else {
                            BTreeMap::new()
                        };
                        Ok(ActionAuditView {
                            audit,
                            spec: Some(spec),
                            errors,
                            previews,
                        })
                    }
                    Err(err) if audit.status == "pending" => Err(err),
                    Err(_) => Ok(ActionAuditView {
                        spec: Some(fallback_composite_spec(&audit)),
                        audit,
                        errors: BTreeMap::new(),
                        previews: Vec::new(),
                    }),
                }
            }
            _ => Ok(ActionAuditView {
                audit,
                spec: None,
                errors: BTreeMap::new(),
                previews: Vec::new(),
            }),
        }
    }

    async fn build_batch_spec(
        &self,
        command: &dyn Command,
        draft_state: &Value,
        cctx: &CommandContext,
        strict_unknown: bool,
        override_submission: Option<&JsonMap>,
    ) -> Result<(FormSpec, BTreeMap<String, String>, Value), CommandError> {
        let meta = command.meta();
        let raw_items = draft_state
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if raw_items.is_empty() {
            return Err(CommandError::new(422, "批量操作至少需要 1 个目标对象"));
        }
        if raw_items.len() > MAX_BATCH_ITEMS {
            return Err(CommandError::new(
                422,
                format!("单张批量卡片最多支持 {MAX_BATCH_ITEMS} 个对象"),
            ));
        }

        // 兼容新格式 (`{ item_id, raw, selected }`) 与旧版扁平格式 (`{ ...fields }`)
        let draft_items: Vec<(String, JsonMap, bool)> = raw_items
            .iter()
            .enumerate()
            .map(|(idx, entry)| {
                let obj = entry.as_object();
                if let Some(raw_obj) = obj.and_then(|o| o.get("raw")).and_then(Value::as_object) {
                    let item_id = obj
                        .and_then(|o| o.get("item_id"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("item-{}", idx + 1));
                    let selected = obj
                        .and_then(|o| o.get("selected"))
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    (item_id, raw_obj.clone(), selected)
                } else {
                    (
                        format!("item-{}", idx + 1),
                        obj.cloned().unwrap_or_default(),
                        true,
                    )
                }
            })
            .collect();

        let mut sub_map: HashMap<String, JsonMap> = HashMap::new();
        let (common_raw, active_patch_keys_in): (JsonMap, Option<Vec<String>>) =
            if let Some(sub) = override_submission {
                if let Some(arr) = sub.get("items").and_then(Value::as_array) {
                    for entry in arr {
                        if let Some(o) = entry.as_object() {
                            if let Some(iid) = o.get("item_id").and_then(Value::as_str) {
                                sub_map.insert(iid.to_string(), o.clone());
                            }
                        }
                    }
                }
                let cm = sub
                    .get("common_values")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                let apk = sub
                    .get("active_patch_keys")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    });
                (expand_paths(&cm), apk)
            } else {
                let cm = draft_state
                    .get("common_values")
                    .and_then(Value::as_object)
                    .or_else(|| draft_state.get("values").and_then(Value::as_object))
                    .cloned()
                    .unwrap_or_default();
                let apk = draft_state
                    .get("active_patch_keys")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    });
                (expand_paths(&cm), apk)
            };

        let mut sample_fields: Option<Vec<FormField>> = None;
        let mut built_items: Vec<BatchItemSpec> = Vec::with_capacity(draft_items.len());
        let mut aggregated_errors: BTreeMap<String, String> = BTreeMap::new();
        let mut all_notices: Vec<String> = Vec::new();
        let mut valid_count = 0usize;
        let mut per_item_non_readonly_keys: Vec<String> = Vec::new();
        let mut any_item_has_own_editable = false;

        for (idx, (item_id, raw_item_map, default_selected)) in draft_items.iter().enumerate() {
            let draft_raw = expand_paths(raw_item_map);
            let sub_entry = sub_map.get(item_id);

            let probe_fields = match command.fields(cctx, &draft_raw).await {
                Ok(f) => f,
                Err(exc) => {
                    let fallback_key = fallback_key_label(idx, &draft_raw);
                    let fallback_title = draft_raw
                        .get("title")
                        .or_else(|| draft_raw.get("name"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| fallback_key.clone());
                    built_items.push(BatchItemSpec {
                        item_id: item_id.clone(),
                        index: idx,
                        key_label: fallback_key,
                        title: fallback_title,
                        subtitle: String::new(),
                        selected: false,
                        target_values: draft_raw,
                        original_values: JsonMap::new(),
                        original_display: BTreeMap::new(),
                        values: JsonMap::new(),
                        overrides: JsonMap::new(),
                        diffs: Vec::new(),
                        precheck_error: Some(exc.message),
                        field_errors: BTreeMap::new(),
                        href: None,
                    });
                    continue;
                }
            };

            if sample_fields.is_none() {
                sample_fields = Some(probe_fields.clone());
            }

            let probe_by_key: HashMap<&str, &FormField> =
                probe_fields.iter().map(|f| (f.key.as_str(), f)).collect();
            let readonly_keys: HashSet<&str> = probe_fields
                .iter()
                .filter(|f| f.readonly)
                .map(|f| f.key.as_str())
                .collect();
            let editable_fields: Vec<FormField> = probe_fields
                .iter()
                .filter(|f| !f.readonly)
                .cloned()
                .collect();

            if strict_unknown {
                let mut combined_probe = common_raw.clone();
                for (k, v) in &draft_raw {
                    combined_probe.insert(k.clone(), v.clone());
                }
                let combined_probe = expand_paths(&combined_probe);
                let unknown = unknown_keys(&probe_fields, &combined_probe);
                if !unknown.is_empty() {
                    let fe: BTreeMap<String, String> = unknown
                        .iter()
                        .map(|k| (k.clone(), "不支持的字段".to_string()))
                        .collect();
                    return Err(CommandError::field_error(
                        422,
                        format!("草稿包含不支持的字段：{}", unknown.join("、")),
                        fe,
                    ));
                }
            }

            // 只读主键永远锁定在草稿上
            let mut target_values = JsonMap::new();
            for f in &probe_fields {
                if f.readonly && has_path(&draft_raw, &f.key) {
                    if let Some(v) = get_path_raw(&draft_raw, &f.key) {
                        target_values.insert(f.key.clone(), v.clone());
                    }
                }
            }

            // 该对象当前数据库原值（来自 fields() 返回的 default）
            let mut original_values = JsonMap::new();
            let mut original_display = BTreeMap::new();
            for f in &editable_fields {
                let def_val = f.default.clone().unwrap_or(Value::Null);
                original_display.insert(f.key.clone(), format_field_value(f, f.default.as_ref()));
                original_values.insert(f.key.clone(), def_val);
            }

            // 公共 Patch 与单项覆写
            let mut common_flat = extract_present_flat(&common_raw, &editable_fields);
            if let Some(ref apk) = active_patch_keys_in {
                let active_set: HashSet<&str> = apk
                    .iter()
                    .map(String::as_str)
                    .filter(|k| probe_by_key.get(*k).is_some_and(|f| !f.readonly))
                    .collect();
                common_flat.retain(|k, _| active_set.contains(k.as_str()));
            }

            let (item_editable, mut selected) = if let Some(sub) = sub_entry {
                let raw_ov = sub
                    .get("overrides")
                    .or_else(|| sub.get("values"))
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                let exp_ov = expand_paths(&raw_ov);
                let mut ed = extract_present_flat(&exp_ov, &editable_fields);
                ed.retain(|k, _| !readonly_keys.contains(k.as_str()));
                let sel = sub.get("selected").and_then(Value::as_bool).unwrap_or(true);
                (ed, sel)
            } else {
                let mut ed = extract_present_flat(&draft_raw, &editable_fields);
                ed.retain(|k, _| !readonly_keys.contains(k.as_str()));
                (ed, *default_selected)
            };

            if !item_editable.is_empty() {
                any_item_has_own_editable = true;
                for k in item_editable.keys() {
                    if !per_item_non_readonly_keys.contains(k) {
                        per_item_non_readonly_keys.push(k.clone());
                    }
                }
            }

            // 合并：只读主键 + 公共 Patch + 单项覆写（未改字段留空交给 fill_defaults 补该对象原值）
            let mut merged_flat_input = target_values.clone();
            for (k, v) in &common_flat {
                merged_flat_input.insert(k.clone(), v.clone());
            }
            for (k, v) in &item_editable {
                merged_flat_input.insert(k.clone(), v.clone());
            }
            let merged_nested_input = merge_nested_from_flat(&merged_flat_input);

            let mut precheck_error: Option<String> = None;
            let (fields, target) = match command.fields(cctx, &merged_nested_input).await {
                Ok(f) => match command.precheck(cctx, &merged_nested_input).await {
                    Ok(()) => match command.target_info(cctx, &merged_nested_input).await {
                        Ok(ti) => (f, ti),
                        Err(exc) => {
                            precheck_error = Some(exc.message);
                            let fallback_ti = command
                                .target_info(cctx, &draft_raw)
                                .await
                                .unwrap_or_default();
                            (f, fallback_ti)
                        }
                    },
                    Err(exc) => {
                        precheck_error = Some(exc.message);
                        let fallback_ti = command
                            .target_info(cctx, &draft_raw)
                            .await
                            .unwrap_or_default();
                        (f, fallback_ti)
                    }
                },
                Err(exc) => {
                    precheck_error = Some(exc.message);
                    let fallback_ti = command
                        .target_info(cctx, &draft_raw)
                        .await
                        .unwrap_or_default();
                    (probe_fields.clone(), fallback_ti)
                }
            };

            if precheck_error.is_some() {
                selected = false;
            } else {
                valid_count += 1;
            }

            let fields_by_key: HashMap<&str, &FormField> =
                fields.iter().map(|f| (f.key.as_str(), f)).collect();
            let mut coerced_overrides = JsonMap::new();
            for (k, v) in &item_editable {
                if let Some(f) = fields_by_key.get(k.as_str()) {
                    coerced_overrides.insert(k.clone(), coerce_value(f, v.clone()));
                }
            }
            let mut coerced_common_keys: Vec<String> = Vec::new();
            for k in common_flat.keys() {
                if fields_by_key.contains_key(k.as_str()) {
                    coerced_common_keys.push(k.clone());
                }
            }

            let full_merged = fill_defaults(&fields, &merged_nested_input);

            let mut item_field_errors = BTreeMap::new();
            if precheck_error.is_none() {
                item_field_errors = validate_form(&fields, &full_merged);
                if item_field_errors.is_empty() {
                    let cleaned = clean_values(&fields, &full_merged);
                    item_field_errors = command.check(cctx, &cleaned).await.unwrap_or_default();
                }
                if selected {
                    for (fkey, ferr) in &item_field_errors {
                        aggregated_errors.insert(format!("{item_id}.{fkey}"), ferr.clone());
                    }
                }
            }

            let mut effective_editable = JsonMap::new();
            for f in &fields {
                if !f.readonly {
                    let v = get_path(&full_merged, &f.key)
                        .cloned()
                        .unwrap_or(Value::Null);
                    effective_editable.insert(f.key.clone(), v);
                }
            }

            let mut diff_keys: Vec<String> = Vec::new();
            for k in coerced_common_keys.iter().chain(coerced_overrides.keys()) {
                if !diff_keys.contains(k) {
                    diff_keys.push(k.clone());
                }
            }
            let diffs = build_diffs(
                &fields_by_key,
                &diff_keys,
                &original_values,
                &effective_editable,
            );

            let (key_label, title, subtitle) =
                target_summary(idx, &target, &target_values, &draft_raw);
            for notice in &target.notices {
                if !all_notices.contains(notice) {
                    all_notices.push(notice.clone());
                }
            }

            built_items.push(BatchItemSpec {
                item_id: item_id.clone(),
                index: idx,
                key_label,
                title,
                subtitle,
                selected,
                target_values,
                original_values,
                original_display,
                values: effective_editable,
                overrides: coerced_overrides,
                diffs,
                precheck_error,
                field_errors: item_field_errors,
                href: first_href(&target.refs),
            });
        }

        if valid_count == 0 && strict_unknown {
            let reasons: Vec<String> = built_items
                .iter()
                .filter_map(|it| {
                    it.precheck_error
                        .as_ref()
                        .map(|e| format!("{}: {e}", it.key_label))
                })
                .take(5)
                .collect();
            return Err(CommandError::new(
                400,
                format!(
                    "批量预检全部未通过，无法生成操作卡片：{}",
                    reasons.join("；")
                ),
            ));
        }

        let editable_sample: Vec<FormField> = sample_fields
            .unwrap_or_default()
            .into_iter()
            .filter(|f| !f.readonly)
            .collect();
        let editable_by_key: HashMap<&str, &FormField> = editable_sample
            .iter()
            .map(|f| (f.key.as_str(), f))
            .collect();

        let mut common_flat_norm = JsonMap::new();
        for (k, v) in extract_present_flat(&common_raw, &editable_sample) {
            if let Some(f) = editable_by_key.get(k.as_str()) {
                common_flat_norm.insert(k, coerce_value(f, v));
            }
        }

        let mut active_patch_keys: Vec<String> = if let Some(ref apk) = active_patch_keys_in {
            apk.iter()
                .filter(|k| editable_by_key.contains_key(k.as_str()))
                .cloned()
                .collect()
        } else {
            editable_sample
                .iter()
                .filter(|f| common_flat_norm.contains_key(&f.key))
                .map(|f| f.key.clone())
                .collect()
        };

        let batch_mode = if !common_flat_norm.is_empty()
            || !active_patch_keys.is_empty()
            || !any_item_has_own_editable
        {
            if active_patch_keys.is_empty() && !any_item_has_own_editable {
                let req_keys: Vec<String> = editable_sample
                    .iter()
                    .filter(|f| f.required)
                    .map(|f| f.key.clone())
                    .collect();
                if !req_keys.is_empty() {
                    active_patch_keys = req_keys;
                }
            }
            "uniform".to_string()
        } else {
            "per_item".to_string()
        };

        let mut editable_keys: Vec<String> = editable_sample
            .iter()
            .filter(|f| per_item_non_readonly_keys.contains(&f.key) || f.required)
            .map(|f| f.key.clone())
            .collect();
        if editable_keys.is_empty() {
            editable_keys = editable_sample
                .iter()
                .take(4)
                .map(|f| f.key.clone())
                .collect();
        }

        // 补充“未改字段自动保留原值”提示（当存在未修改的可编辑字段且是针对既有对象时）
        let has_readonly_pk = built_items.iter().any(|it| !it.target_values.is_empty());
        if batch_mode == "uniform"
            && has_readonly_pk
            && !editable_sample.is_empty()
            && active_patch_keys.len() < editable_sample.len()
        {
            let preserved: Vec<&str> = editable_sample
                .iter()
                .filter(|f| !active_patch_keys.contains(&f.key))
                .map(|f| f.label.as_str())
                .collect();
            if !preserved.is_empty() {
                let mut preview_names = preserved
                    .iter()
                    .take(5)
                    .copied()
                    .collect::<Vec<_>>()
                    .join("、");
                if preserved.len() > 5 {
                    preview_names.push_str(" 等");
                }
                let preserve_notice = format!(
                    "未修改的字段（{preview_names}）将自动保留每个对象各自的原值，不会相互覆盖。"
                );
                if !all_notices.contains(&preserve_notice) {
                    all_notices.insert(0, preserve_notice);
                }
            }
        }

        let title = draft_state
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| default_batch_title(&meta));
        let submit_label = or_str(&meta.submit_label, "确认批量提交").to_string();
        let selected_count = built_items
            .iter()
            .filter(|it| it.selected && it.precheck_error.is_none())
            .count();

        let mut summary_rows = vec![
            SummaryItem {
                label: "批量能力".to_string(),
                value: json!(meta.label),
            },
            SummaryItem {
                label: "目标数量".to_string(),
                value: json!(format!("{selected_count} / {} 项", built_items.len())),
            },
        ];
        if !active_patch_keys.is_empty() {
            let patch_summary: Vec<String> = active_patch_keys
                .iter()
                .take(4)
                .filter_map(|k| {
                    let f = editable_by_key.get(k.as_str())?;
                    Some(format!(
                        "{}={}",
                        f.label,
                        format_field_value(f, common_flat_norm.get(k))
                    ))
                })
                .collect();
            if !patch_summary.is_empty() {
                summary_rows.push(SummaryItem {
                    label: "统一修改".to_string(),
                    value: json!(patch_summary.join("，")),
                });
            }
        }

        let patch_fields: Vec<FormField> = editable_sample
            .into_iter()
            .map(|mut f| {
                f.default = None;
                f
            })
            .collect();

        let normalized_items: Vec<Value> = built_items
            .iter()
            .map(|item| {
                let mut raw = item.target_values.clone();
                if batch_mode == "per_item" {
                    for k in &editable_keys {
                        if let Some(v) = item.values.get(k) {
                            raw.insert(k.clone(), v.clone());
                        }
                    }
                } else {
                    for (k, v) in &item.overrides {
                        raw.insert(k.clone(), v.clone());
                    }
                }
                json!({
                    "item_id": item.item_id,
                    "raw": raw,
                    "selected": item.selected,
                })
            })
            .collect();

        let normalized_draft = json!({
            "kind": "batch",
            "command_id": meta.id,
            "title": title,
            "common_values": common_flat_norm,
            "active_patch_keys": active_patch_keys,
            "items": normalized_items,
        });

        let spec = FormSpec {
            mode: Some("batch".to_string()),
            title,
            submit_label,
            danger: meta.danger,
            fields: Vec::new(),
            values: JsonMap::new(),
            cleared: Vec::new(),
            unknown: Vec::new(),
            items: summary_rows.clone(),
            refs: JsonMap::new(),
            notices: all_notices,
            summary_items: summary_rows,
            batch: Some(BatchFormSpec {
                command_id: meta.id,
                command_label: meta.label,
                batch_mode,
                common_values: common_flat_norm,
                active_patch_keys,
                editable_keys,
                patch_fields,
                items: built_items,
            }),
            plan: None,
        };

        Ok((spec, aggregated_errors, normalized_draft))
    }

    async fn build_plan_spec(
        &self,
        draft_state: &Value,
        cctx: &CommandContext,
        strict_unknown: bool,
        override_submission: Option<&JsonMap>,
    ) -> Result<(FormSpec, BTreeMap<String, String>, Value), CommandError> {
        let draft_steps = draft_state
            .get("steps")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if draft_steps.is_empty() {
            return Err(CommandError::new(422, "组合操作计划至少需要 1 个步骤"));
        }
        if draft_steps.len() > MAX_COMPOSITE_STEPS {
            return Err(CommandError::new(
                422,
                format!("单张组合卡片最多支持 {MAX_COMPOSITE_STEPS} 个步骤"),
            ));
        }

        // 先统一校验所有步骤涉及命令的存在性、batchable 与当前用户最新 Casbin RBAC 权限
        let mut commands: Vec<Arc<dyn Command>> = Vec::with_capacity(draft_steps.len());
        for step in &draft_steps {
            let cid = step
                .get("command_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let cmd = self.bus.require(cid, cctx).await?;
            require_batchable(&cmd.meta())?;
            commands.push(cmd);
        }

        let mut sub_map: HashMap<String, JsonMap> = HashMap::new();
        if let Some(sub) = override_submission {
            if let Some(arr) = sub.get("steps").and_then(Value::as_array) {
                for entry in arr {
                    if let Some(o) = entry.as_object() {
                        if let Some(sid) = o.get("step_id").and_then(Value::as_str) {
                            sub_map.insert(sid.to_string(), o.clone());
                        }
                    }
                }
            }
        }

        let mut built_steps: Vec<PlanStepSpec> = Vec::with_capacity(draft_steps.len());
        let mut aggregated_errors: BTreeMap<String, String> = BTreeMap::new();
        let mut all_notices: Vec<String> = Vec::new();
        let mut any_danger = false;
        let mut valid_count = 0usize;

        for (idx, (step_entry, command)) in draft_steps.iter().zip(commands.iter()).enumerate() {
            let meta = command.meta();
            if meta.danger {
                any_danger = true;
            }
            let step_id = step_entry
                .get("step_id")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("step-{}", idx + 1));
            let raw_step_vals = step_entry
                .get("values")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let draft_raw = expand_paths(&raw_step_vals);
            let sub_entry = sub_map.get(&step_id);

            let probe_fields = match command.fields(cctx, &draft_raw).await {
                Ok(f) => f,
                Err(exc) => {
                    built_steps.push(PlanStepSpec {
                        step_id,
                        order: idx + 1,
                        command_id: meta.id,
                        command_label: meta.label.clone(),
                        danger: meta.danger,
                        selected: false,
                        key_label: format!("步骤 {}", idx + 1),
                        target_label: meta.label,
                        target_subtitle: String::new(),
                        target_values: draft_raw,
                        fields: Vec::new(),
                        touched_keys: Vec::new(),
                        original_values: JsonMap::new(),
                        original_display: BTreeMap::new(),
                        values: JsonMap::new(),
                        diffs: Vec::new(),
                        precheck_error: Some(exc.message),
                        field_errors: BTreeMap::new(),
                        href: None,
                    });
                    continue;
                }
            };

            if strict_unknown {
                let unknown = unknown_keys(&probe_fields, &draft_raw);
                if !unknown.is_empty() {
                    let fe: BTreeMap<String, String> = unknown
                        .iter()
                        .map(|k| (format!("{step_id}.{k}"), "不支持的字段".to_string()))
                        .collect();
                    return Err(CommandError::field_error(
                        422,
                        format!(
                            "步骤 {}（{}）包含不支持的字段：{}",
                            idx + 1,
                            meta.id,
                            unknown.join("、")
                        ),
                        fe,
                    ));
                }
            }

            let readonly_keys: HashSet<&str> = probe_fields
                .iter()
                .filter(|f| f.readonly)
                .map(|f| f.key.as_str())
                .collect();
            let editable_fields: Vec<FormField> = probe_fields
                .iter()
                .filter(|f| !f.readonly)
                .cloned()
                .collect();

            let mut target_values = JsonMap::new();
            for f in &probe_fields {
                if f.readonly && has_path(&draft_raw, &f.key) {
                    if let Some(v) = get_path_raw(&draft_raw, &f.key) {
                        target_values.insert(f.key.clone(), v.clone());
                    }
                }
            }

            let mut original_values = JsonMap::new();
            let mut original_display = BTreeMap::new();
            let mut editable_by_key: HashMap<&str, &FormField> = HashMap::new();
            for f in &editable_fields {
                editable_by_key.insert(f.key.as_str(), f);
                original_display.insert(f.key.clone(), format_field_value(f, f.default.as_ref()));
                original_values.insert(f.key.clone(), f.default.clone().unwrap_or(Value::Null));
            }

            let mut draft_editable = extract_present_flat(&draft_raw, &editable_fields);
            draft_editable.retain(|k, _| !readonly_keys.contains(k.as_str()));

            let (step_editable, mut selected) = if let Some(sub) = sub_entry {
                let raw_sub = sub
                    .get("values")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                let exp_sub = expand_paths(&raw_sub);
                let extracted = extract_present_flat(&exp_sub, &editable_fields);
                // 仅提取草稿原改字段、相对原值有实质变化的字段（避免展开全部字段时误覆盖未改字段）
                let mut filtered = JsonMap::new();
                for (k, v) in extracted {
                    if readonly_keys.contains(k.as_str()) {
                        continue;
                    }
                    let in_draft = draft_editable.contains_key(&k);
                    let changed_from_orig = editable_by_key
                        .get(k.as_str())
                        .map(|f| {
                            let coerced = coerce_value(f, v.clone());
                            format_field_value(f, Some(&coerced))
                                != original_display
                                    .get(&k)
                                    .cloned()
                                    .unwrap_or_else(|| "（空）".to_string())
                        })
                        .unwrap_or(true);
                    if in_draft || changed_from_orig {
                        filtered.insert(k, v);
                    }
                }
                let sel = sub.get("selected").and_then(Value::as_bool).unwrap_or(true);
                (filtered, sel)
            } else {
                let sel = step_entry
                    .get("selected")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                (draft_editable.clone(), sel)
            };

            let mut merged_flat = target_values.clone();
            for (k, v) in &step_editable {
                merged_flat.insert(k.clone(), v.clone());
            }
            let merged_nested = merge_nested_from_flat(&merged_flat);

            let mut precheck_error: Option<String> = None;
            let (fields, target) = match command.fields(cctx, &merged_nested).await {
                Ok(f) => match command.precheck(cctx, &merged_nested).await {
                    Ok(()) => match command.target_info(cctx, &merged_nested).await {
                        Ok(ti) => (f, ti),
                        Err(exc) => {
                            precheck_error = Some(exc.message);
                            let fallback_ti = command
                                .target_info(cctx, &draft_raw)
                                .await
                                .unwrap_or_default();
                            (f, fallback_ti)
                        }
                    },
                    Err(exc) => {
                        precheck_error = Some(exc.message);
                        let fallback_ti = command
                            .target_info(cctx, &draft_raw)
                            .await
                            .unwrap_or_default();
                        (f, fallback_ti)
                    }
                },
                Err(exc) => {
                    precheck_error = Some(exc.message);
                    let fallback_ti = command
                        .target_info(cctx, &draft_raw)
                        .await
                        .unwrap_or_default();
                    (probe_fields.clone(), fallback_ti)
                }
            };

            if precheck_error.is_some() {
                selected = false;
            } else {
                valid_count += 1;
            }

            let fields_by_key: HashMap<&str, &FormField> =
                fields.iter().map(|f| (f.key.as_str(), f)).collect();
            let full_merged = fill_defaults(&fields, &merged_nested);

            let mut step_field_errors = BTreeMap::new();
            if precheck_error.is_none() {
                step_field_errors = validate_form(&fields, &full_merged);
                if step_field_errors.is_empty() {
                    let cleaned = clean_values(&fields, &full_merged);
                    step_field_errors = command.check(cctx, &cleaned).await.unwrap_or_default();
                }
                if selected {
                    for (fkey, ferr) in &step_field_errors {
                        aggregated_errors.insert(format!("{step_id}.{fkey}"), ferr.clone());
                    }
                }
            }

            let mut effective_editable = JsonMap::new();
            let mut non_readonly_fields: Vec<FormField> = Vec::new();
            for f in &fields {
                if !f.readonly {
                    let v = get_path(&full_merged, &f.key)
                        .cloned()
                        .unwrap_or(Value::Null);
                    effective_editable.insert(f.key.clone(), v);
                    non_readonly_fields.push(f.clone());
                }
            }

            let mut touched_keys: Vec<String> = Vec::new();
            for k in draft_editable.keys().chain(step_editable.keys()) {
                if !touched_keys.contains(k) {
                    touched_keys.push(k.clone());
                }
            }
            for f in &non_readonly_fields {
                if f.required
                    && step_field_errors.contains_key(&f.key)
                    && !touched_keys.contains(&f.key)
                {
                    touched_keys.push(f.key.clone());
                }
            }
            if touched_keys.is_empty() {
                touched_keys = non_readonly_fields
                    .iter()
                    .take(3)
                    .map(|f| f.key.clone())
                    .collect();
            }

            let diffs = build_diffs(
                &fields_by_key,
                &touched_keys,
                &original_values,
                &effective_editable,
            );
            let (key_label, target_label, target_subtitle) =
                target_summary(idx, &target, &target_values, &draft_raw);

            built_steps.push(PlanStepSpec {
                step_id,
                order: idx + 1,
                command_id: meta.id,
                command_label: meta.label,
                danger: meta.danger,
                selected,
                key_label,
                target_label,
                target_subtitle,
                target_values,
                fields: non_readonly_fields,
                touched_keys,
                original_values,
                original_display,
                values: effective_editable,
                diffs,
                precheck_error,
                field_errors: step_field_errors,
                href: first_href(&target.refs),
            });
        }

        if valid_count == 0 && strict_unknown {
            let reasons: Vec<String> = built_steps
                .iter()
                .filter_map(|s| {
                    s.precheck_error
                        .as_ref()
                        .map(|e| format!("步骤{}({}): {e}", s.order, s.command_id))
                })
                .take(5)
                .collect();
            return Err(CommandError::new(
                400,
                format!(
                    "组合计划预检全部未通过，无法生成操作卡片：{}",
                    reasons.join("；")
                ),
            ));
        }

        if any_danger {
            let mut danger_cmds: Vec<String> = Vec::new();
            for s in &built_steps {
                if s.danger && !danger_cmds.contains(&s.command_id) {
                    danger_cmds.push(s.command_id.clone());
                }
            }
            all_notices.push(format!(
                "本组合计划包含高风险步骤（{}），确认后将按顺序逐项独立执行并汇总明细。",
                danger_cmds.join("、")
            ));
        } else {
            all_notices.push(
                "提交后将按顺序逐项校验并执行已勾选步骤；单步失败不会静默丢弃其他步骤结果。"
                    .to_string(),
            );
        }

        let title = draft_state
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("组合执行计划（{} 个操作）", built_steps.len()));

        let selected_count = built_steps
            .iter()
            .filter(|s| s.selected && s.precheck_error.is_none())
            .count();

        let mut unique_labels: Vec<String> = Vec::new();
        for s in &built_steps {
            if !unique_labels.contains(&s.command_label) {
                unique_labels.push(s.command_label.clone());
                if unique_labels.len() >= 4 {
                    break;
                }
            }
        }
        let summary_rows = vec![
            SummaryItem {
                label: "操作步骤".to_string(),
                value: json!(format!("{selected_count} / {} 步", built_steps.len())),
            },
            SummaryItem {
                label: "涉及能力".to_string(),
                value: json!(unique_labels.join("、")),
            },
        ];

        let normalized_steps: Vec<Value> = built_steps
            .iter()
            .map(|step| {
                let mut vals = step.target_values.clone();
                for k in &step.touched_keys {
                    if let Some(v) = step.values.get(k) {
                        vals.insert(k.clone(), v.clone());
                    }
                }
                json!({
                    "step_id": step.step_id,
                    "command_id": step.command_id,
                    "values": vals,
                    "selected": step.selected,
                })
            })
            .collect();

        let normalized_draft = json!({
            "kind": "plan",
            "title": title,
            "steps": normalized_steps,
        });

        let spec = FormSpec {
            mode: Some("plan".to_string()),
            title,
            submit_label: "执行已选步骤".to_string(),
            danger: any_danger,
            fields: Vec::new(),
            values: JsonMap::new(),
            cleared: Vec::new(),
            unknown: Vec::new(),
            items: summary_rows.clone(),
            refs: JsonMap::new(),
            notices: all_notices,
            summary_items: summary_rows,
            batch: None,
            plan: Some(PlanFormSpec { steps: built_steps }),
        };

        Ok((spec, aggregated_errors, normalized_draft))
    }

    async fn prepare_composite_execution(
        &self,
        audit: &domain::CommandActionAudit,
        req: &ConfirmActionRequest,
        cctx: &CommandContext,
    ) -> Result<(String, String, Vec<PlannedExecEntry>, Value), CommandError> {
        let synthesized_override = synthesize_override_from_confirm_req(audit, req);
        let override_ref = synthesized_override.as_ref();

        if audit.kind == "batch" {
            let cmd_id = audit
                .request_data
                .get("command_id")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&audit.command_id)
                .to_string();
            let command = self.bus.require(&cmd_id, cctx).await?;
            let meta = command.meta();
            require_batchable(&meta)?;

            let (spec, errors, _) = self
                .build_batch_spec(
                    command.as_ref(),
                    &audit.request_data,
                    cctx,
                    false,
                    override_ref,
                )
                .await?;
            let batch_spec = spec
                .batch
                .as_ref()
                .ok_or_else(|| CommandError::new(500, "构建批量执行规格失败"))?;

            let valid_selected = batch_spec
                .items
                .iter()
                .filter(|it| it.selected && it.precheck_error.is_none())
                .count();
            if valid_selected == 0 {
                return Err(CommandError::new(422, "请至少勾选 1 个可执行的目标对象"));
            }
            if !errors.is_empty() {
                return Err(CommandError::field_error(
                    422,
                    "部分选中项校验未通过，请修正标红字段后重试",
                    errors,
                ));
            }

            let mut entries = Vec::with_capacity(batch_spec.items.len());
            for item in &batch_spec.items {
                if !item.selected || item.precheck_error.is_some() {
                    entries.push(PlannedExecEntry {
                        id: item.item_id.clone(),
                        index: item.index,
                        key_label: item.key_label.clone(),
                        title: item.title.clone(),
                        command_id: meta.id.clone(),
                        command_label: meta.label.clone(),
                        selected: false,
                        skip_reason: item
                            .precheck_error
                            .clone()
                            .or_else(|| Some("用户取消勾选，已跳过".to_string())),
                        submit_values: JsonMap::new(),
                        retry_raw: JsonMap::new(),
                        href: item.href.clone(),
                    });
                    continue;
                }

                let mut editable_patch = JsonMap::new();
                let mut retry_raw = item.target_values.clone();
                if batch_spec.batch_mode == "per_item" {
                    for k in &batch_spec.editable_keys {
                        if let Some(v) = item.values.get(k) {
                            editable_patch.insert(k.clone(), v.clone());
                            retry_raw.insert(k.clone(), v.clone());
                        }
                    }
                } else {
                    for k in &batch_spec.active_patch_keys {
                        if let Some(v) = batch_spec.common_values.get(k) {
                            editable_patch.insert(k.clone(), v.clone());
                        }
                    }
                    for (k, v) in &item.overrides {
                        editable_patch.insert(k.clone(), v.clone());
                        retry_raw.insert(k.clone(), v.clone());
                    }
                }

                let mut submit_flat = item.target_values.clone();
                for (k, v) in &editable_patch {
                    submit_flat.insert(k.clone(), v.clone());
                }
                entries.push(PlannedExecEntry {
                    id: item.item_id.clone(),
                    index: item.index,
                    key_label: item.key_label.clone(),
                    title: item.title.clone(),
                    command_id: meta.id.clone(),
                    command_label: meta.label.clone(),
                    selected: true,
                    skip_reason: None,
                    submit_values: merge_nested_from_flat(&submit_flat),
                    retry_raw,
                    href: item.href.clone(),
                });
            }

            let submitted_record = json!({
                "kind": "batch",
                "command_id": meta.id,
                "common_values": batch_spec.common_values,
                "active_patch_keys": batch_spec.active_patch_keys,
                "items": batch_spec
                    .items
                    .iter()
                    .map(|item| {
                        let ov: JsonMap = if batch_spec.batch_mode == "per_item" {
                            batch_spec
                                .editable_keys
                                .iter()
                                .filter_map(|k| item.values.get(k).map(|v| (k.clone(), v.clone())))
                                .collect()
                        } else {
                            item.overrides.clone()
                        };
                        json!({
                            "item_id": item.item_id,
                            "selected": item.selected,
                            "overrides": ov,
                        })
                    })
                    .collect::<Vec<_>>(),
            });

            return Ok(("batch".to_string(), spec.title, entries, submitted_record));
        }

        // 异构组合计划（plan）
        let (spec, errors, _) = self
            .build_plan_spec(&audit.request_data, cctx, false, override_ref)
            .await?;
        let plan_spec = spec
            .plan
            .as_ref()
            .ok_or_else(|| CommandError::new(500, "构建组合执行规格失败"))?;

        let valid_selected = plan_spec
            .steps
            .iter()
            .filter(|s| s.selected && s.precheck_error.is_none())
            .count();
        if valid_selected == 0 {
            return Err(CommandError::new(422, "请至少勾选 1 个可执行的步骤"));
        }
        if !errors.is_empty() {
            return Err(CommandError::field_error(
                422,
                "部分选中步骤校验未通过，请修正标红字段后重试",
                errors,
            ));
        }

        let mut entries = Vec::with_capacity(plan_spec.steps.len());
        for step in &plan_spec.steps {
            let step_title = format!("{} · {}", step.command_label, step.target_label);
            if !step.selected || step.precheck_error.is_some() {
                entries.push(PlannedExecEntry {
                    id: step.step_id.clone(),
                    index: step.order.saturating_sub(1),
                    key_label: format!("步骤 {}", step.order),
                    title: step_title,
                    command_id: step.command_id.clone(),
                    command_label: step.command_label.clone(),
                    selected: false,
                    skip_reason: step
                        .precheck_error
                        .clone()
                        .or_else(|| Some("用户取消勾选，已跳过".to_string())),
                    submit_values: JsonMap::new(),
                    retry_raw: JsonMap::new(),
                    href: step.href.clone(),
                });
                continue;
            }

            let mut submit_flat = step.target_values.clone();
            for k in &step.touched_keys {
                if let Some(v) = step.values.get(k) {
                    submit_flat.insert(k.clone(), v.clone());
                }
            }
            entries.push(PlannedExecEntry {
                id: step.step_id.clone(),
                index: step.order.saturating_sub(1),
                key_label: format!("步骤 {}", step.order),
                title: step_title,
                command_id: step.command_id.clone(),
                command_label: step.command_label.clone(),
                selected: true,
                skip_reason: None,
                submit_values: merge_nested_from_flat(&submit_flat),
                retry_raw: submit_flat,
                href: step.href.clone(),
            });
        }

        let submitted_record = json!({
            "kind": "plan",
            "steps": plan_spec
                .steps
                .iter()
                .map(|step| {
                    let vals: JsonMap = step
                        .touched_keys
                        .iter()
                        .filter_map(|k| step.values.get(k).map(|v| (k.clone(), v.clone())))
                        .collect();
                    json!({
                        "step_id": step.step_id,
                        "selected": step.selected,
                        "values": vals,
                    })
                })
                .collect::<Vec<_>>(),
        });

        Ok(("plan".to_string(), spec.title, entries, submitted_record))
    }
}

/// 将 `ConfirmActionRequest` 统一转为 `override_submission`：
/// - 优先直接使用前端 `BatchActionView` 传来的结构化 `req.values`；
/// - 兼容旧版只传 `selected_indices` / `item_overrides` 的客户端调用。
fn synthesize_override_from_confirm_req(
    audit: &domain::CommandActionAudit,
    req: &ConfirmActionRequest,
) -> Option<JsonMap> {
    if let Some(ref vals) = req.values {
        if !vals.is_empty() {
            return Some(vals.clone());
        }
    }
    let has_sel = req.selected_indices.as_ref().is_some_and(|v| !v.is_empty());
    let has_ov = req.item_overrides.as_ref().is_some_and(|m| !m.is_empty());
    if !has_sel && !has_ov {
        return None;
    }

    let selected_set: Option<HashSet<usize>> = req
        .selected_indices
        .as_ref()
        .filter(|v| !v.is_empty())
        .map(|v| v.iter().copied().collect());

    if audit.kind == "batch" {
        let raw_items = audit
            .request_data
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let common_values = audit
            .request_data
            .get("common_values")
            .or_else(|| audit.request_data.get("values"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        let active_patch_keys = audit.request_data.get("active_patch_keys").cloned();

        let items: Vec<Value> = raw_items
            .iter()
            .enumerate()
            .map(|(idx, entry)| {
                let item_id = entry
                    .get("item_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("item-{}", idx + 1));
                let mut overrides = entry
                    .get("raw")
                    .and_then(Value::as_object)
                    .cloned()
                    .or_else(|| entry.as_object().cloned())
                    .unwrap_or_default();
                if let Some(ov) = req
                    .item_overrides
                    .as_ref()
                    .and_then(|m| m.get(&idx.to_string()))
                {
                    for (k, v) in ov {
                        overrides.insert(k.clone(), v.clone());
                    }
                }
                let selected = selected_set
                    .as_ref()
                    .map(|set| set.contains(&idx))
                    .unwrap_or(true);
                json!({
                    "item_id": item_id,
                    "selected": selected,
                    "overrides": overrides,
                })
            })
            .collect();

        let mut map = JsonMap::new();
        map.insert("kind".to_string(), json!("batch"));
        map.insert("common_values".to_string(), common_values);
        if let Some(apk) = active_patch_keys {
            map.insert("active_patch_keys".to_string(), apk);
        }
        map.insert("items".to_string(), Value::Array(items));
        return Some(map);
    }

    let raw_steps = audit
        .request_data
        .get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let steps: Vec<Value> = raw_steps
        .iter()
        .enumerate()
        .map(|(idx, entry)| {
            let step_id = entry
                .get("step_id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("step-{}", idx + 1));
            let mut vals = entry
                .get("values")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if let Some(ov) = req
                .item_overrides
                .as_ref()
                .and_then(|m| m.get(&idx.to_string()))
            {
                for (k, v) in ov {
                    vals.insert(k.clone(), v.clone());
                }
            }
            let selected = selected_set
                .as_ref()
                .map(|set| set.contains(&idx))
                .unwrap_or(true);
            json!({
                "step_id": step_id,
                "selected": selected,
                "values": vals,
            })
        })
        .collect();
    let mut map = JsonMap::new();
    map.insert("kind".to_string(), json!("plan"));
    map.insert("steps".to_string(), Value::Array(steps));
    Some(map)
}

fn require_batchable(meta: &Meta) -> Result<(), CommandError> {
    if meta.mode != MODE_WRITE {
        return Err(CommandError::new(
            400,
            format!("能力「{}」不是写操作，不需要批量确认卡片", meta.label),
        ));
    }
    if !meta.batchable {
        return Err(CommandError::new(
            400,
            format!(
                "能力「{}」（{}）不支持通用批量/组合调用，请直接单独调用或使用平台原生批量命令",
                meta.label, meta.id
            ),
        ));
    }
    Ok(())
}

fn default_batch_title(meta: &Meta) -> String {
    let base = or_str(&meta.form_title, &meta.label);
    if base.starts_with("批量") {
        base.to_string()
    } else {
        format!("批量{base}")
    }
}

fn extract_present_flat(expanded: &JsonMap, fields: &[FormField]) -> JsonMap {
    let mut out = JsonMap::new();
    for f in fields {
        if has_path(expanded, &f.key) {
            if let Some(v) = get_path_raw(expanded, &f.key) {
                out.insert(f.key.clone(), v.clone());
            }
        }
    }
    out
}

fn merge_nested_from_flat(flat: &JsonMap) -> JsonMap {
    let mut nested = JsonMap::new();
    for (k, v) in flat {
        set_path(&mut nested, k, v.clone());
    }
    nested
}

fn coerce_value(field: &FormField, value: Value) -> Value {
    if value.is_null() {
        return Value::Null;
    }
    if field.widget == WIDGET_SWITCH {
        if let Some(b) = parse_bool_string(&value) {
            return Value::Bool(b);
        }
    }
    coerce_choice(field, value)
}

fn first_href(refs: &JsonMap) -> Option<String> {
    for key in HREF_KEYS {
        if let Some(s) = refs.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn format_key_badge(key: &str, val: &Value) -> String {
    let s = value_to_string(val).trim().to_string();
    if s.is_empty() {
        return String::new();
    }
    if key.ends_with("_id") && s.chars().all(|c| c.is_ascii_digit()) {
        return format!("#{s}");
    }
    // UUID 展示前 8 位，避免撑宽标签
    if s.len() == 36 && s.chars().filter(|&c| c == '-').count() == 4 {
        return s[..8].to_string();
    }
    s
}

fn fallback_key_label(index: usize, raw: &JsonMap) -> String {
    for (k, v) in raw {
        if !v.is_null() {
            let badge = format_key_badge(k, v);
            if !badge.is_empty() {
                return badge;
            }
        }
    }
    format!("#{}", index + 1)
}

fn target_summary(
    index: usize,
    target: &TargetInfo,
    readonly_values: &JsonMap,
    raw_values: &JsonMap,
) -> (String, String, String) {
    let mut key_label = String::new();
    for (k, v) in readonly_values {
        if !v.is_null() {
            let badge = format_key_badge(k, v);
            if !badge.is_empty() {
                key_label = badge;
                break;
            }
        }
    }
    if key_label.is_empty() {
        key_label = format!("#{}", index + 1);
    }

    let mut title = String::new();
    let mut subtitle_parts: Vec<String> = Vec::new();
    if !target.items.is_empty() {
        title = value_to_string(&target.items[0].value).trim().to_string();
        for entry in &target.items[1..] {
            let val = value_to_string(&entry.value).trim().to_string();
            if !val.is_empty() {
                subtitle_parts.push(format!("{}：{val}", entry.label));
            }
        }
    }
    if title.is_empty() {
        for fallback_key in ["title", "name", "machine_code", "task_id"] {
            if let Some(v) = raw_values.get(fallback_key) {
                let s = value_to_string(v).trim().to_string();
                if !s.is_empty() {
                    title = s;
                    break;
                }
            }
        }
    }
    if title.is_empty() {
        title = format!("第 {} 项", index + 1);
    }

    (key_label, title, subtitle_parts.join(" · "))
}

fn build_diffs(
    fields_by_key: &HashMap<&str, &FormField>,
    keys: &[String],
    original_values: &JsonMap,
    effective_values: &JsonMap,
) -> Vec<BatchDiff> {
    let mut diffs = Vec::new();
    let mut seen = HashSet::new();
    for key in keys {
        if !seen.insert(key.as_str()) {
            continue;
        }
        let Some(field) = fields_by_key.get(key.as_str()) else {
            continue;
        };
        if field.readonly {
            continue;
        }
        let before_text = format_field_value(field, original_values.get(key));
        let after_text = format_field_value(field, effective_values.get(key));
        diffs.push(BatchDiff {
            key: key.clone(),
            label: field.label.clone(),
            changed: before_text != after_text,
            before: before_text,
            after: after_text,
        });
    }
    diffs
}

fn previews_from_spec(spec: &FormSpec) -> Vec<ActionItemPreview> {
    if let Some(ref b) = spec.batch {
        return b
            .items
            .iter()
            .map(|it| {
                let mut errors = it.field_errors.clone();
                if let Some(ref pe) = it.precheck_error {
                    errors.insert("_precheck".to_string(), pe.clone());
                }
                let mut vals = it.target_values.clone();
                for (k, v) in &it.values {
                    vals.insert(k.clone(), v.clone());
                }
                ActionItemPreview {
                    index: it.index,
                    command_id: b.command_id.clone(),
                    label: it.title.clone(),
                    danger: spec.danger,
                    valid: it.precheck_error.is_none() && it.field_errors.is_empty(),
                    values: vals,
                    errors,
                    target: None,
                }
            })
            .collect();
    }
    if let Some(ref p) = spec.plan {
        return p
            .steps
            .iter()
            .map(|st| {
                let mut errors = st.field_errors.clone();
                if let Some(ref pe) = st.precheck_error {
                    errors.insert("_precheck".to_string(), pe.clone());
                }
                let mut vals = st.target_values.clone();
                for (k, v) in &st.values {
                    vals.insert(k.clone(), v.clone());
                }
                ActionItemPreview {
                    index: st.order.saturating_sub(1),
                    command_id: st.command_id.clone(),
                    label: format!("{} · {}", st.command_label, st.target_label),
                    danger: st.danger,
                    valid: st.precheck_error.is_none() && st.field_errors.is_empty(),
                    values: vals,
                    errors,
                    target: None,
                }
            })
            .collect();
    }
    Vec::new()
}

fn fallback_composite_spec(audit: &domain::CommandActionAudit) -> FormSpec {
    let mode = if audit.kind == "composite" {
        "plan"
    } else {
        "batch"
    };
    FormSpec {
        mode: Some(mode.to_string()),
        title: if audit.title.is_empty() {
            audit.command_id.clone()
        } else {
            audit.title.clone()
        },
        submit_label: "提交".to_string(),
        danger: audit.danger,
        ..Default::default()
    }
}

fn extract_outcomes(result_data: &Option<Value>) -> Vec<ActionItemOutcome> {
    result_data
        .as_ref()
        .and_then(|v| v.get("outcomes"))
        .and_then(|v| serde_json::from_value::<Vec<ActionItemOutcome>>(v.clone()).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{
        f_num, f_readonly, f_text, str_val, CmdResult, CommandResult, Permission,
    };
    use crate::store::memory::MemoryStore;
    use async_trait::async_trait;
    use std::sync::Mutex;

    struct FakeItem {
        name: String,
        score: i64,
        note: String,
    }

    struct FakeUpdateCmd {
        db: Arc<Mutex<HashMap<String, FakeItem>>>,
        fail_id: Option<String>,
    }

    #[async_trait]
    impl Command for FakeUpdateCmd {
        fn meta(&self) -> Meta {
            Meta {
                id: "fake.update".into(),
                domain: "project".into(),
                label: "编辑条目".into(),
                mode: MODE_WRITE.into(),
                batchable: true,
                permission: Permission::new("PUT", "/api/v1/fake/{id}"),
                submit_label: "保存修改".into(),
                ..Default::default()
            }
        }

        async fn fields(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<Vec<FormField>> {
            let id = str_val(v, "item_id");
            let guard = self.db.lock().unwrap();
            let ex = if id.is_empty() {
                None
            } else {
                Some(
                    guard
                        .get(&id)
                        .ok_or_else(|| CommandError::new(404, format!("对象 {id} 不存在")))?,
                )
            };
            Ok(vec![
                f_readonly("item_id", "条目 ID"),
                f_text(
                    "name",
                    "名称",
                    "基础",
                    true,
                    ex.map(|e| json!(e.name)),
                    60,
                    "",
                ),
                f_num(
                    "score",
                    "评分",
                    "基础",
                    false,
                    ex.map(|e| json!(e.score)),
                    true,
                    Some(0.0),
                    Some(100.0),
                    "",
                ),
                f_text(
                    "note",
                    "备注",
                    "基础",
                    false,
                    ex.map(|e| json!(e.note)),
                    200,
                    "",
                ),
            ])
        }

        async fn precheck(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<()> {
            let id = str_val(v, "item_id");
            if !self.db.lock().unwrap().contains_key(&id) {
                return Err(CommandError::new(404, format!("对象 {id} 不存在")));
            }
            Ok(())
        }

        async fn target_info(&self, _cctx: &CommandContext, v: &JsonMap) -> CmdResult<TargetInfo> {
            let id = str_val(v, "item_id");
            let guard = self.db.lock().unwrap();
            let ex = guard
                .get(&id)
                .ok_or_else(|| CommandError::new(404, format!("对象 {id} 不存在")))?;
            let mut refs = JsonMap::new();
            refs.insert("path".into(), json!(format!("/fake/{id}")));
            Ok(TargetInfo {
                items: vec![
                    SummaryItem {
                        label: "名称".into(),
                        value: json!(ex.name),
                    },
                    SummaryItem {
                        label: "备注".into(),
                        value: json!(ex.note),
                    },
                ],
                refs,
                notices: Vec::new(),
            })
        }

        async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
            let id = str_val(p, "item_id");
            if self.fail_id.as_deref() == Some(id.as_str()) {
                return Err(CommandError::new(500, "模拟远端执行失败"));
            }
            let mut guard = self.db.lock().unwrap();
            let entry = guard
                .get_mut(&id)
                .ok_or_else(|| CommandError::new(404, "对象不存在"))?;
            entry.name = str_val(p, "name");
            if let Some(sc) = p.get("score").and_then(Value::as_i64) {
                entry.score = sc;
            }
            entry.note = str_val(p, "note");
            Ok(CommandResult {
                data: Some(
                    json!({ "id": id, "name": entry.name, "score": entry.score, "note": entry.note }),
                ),
                message: format!("已更新 {}", entry.name),
                summary: JsonMap::new(),
            })
        }
    }

    struct FakeTagCmd {
        log: Arc<Mutex<Vec<(String, String)>>>,
    }

    #[async_trait]
    impl Command for FakeTagCmd {
        fn meta(&self) -> Meta {
            Meta {
                id: "fake.tag".into(),
                domain: "project".into(),
                label: "打标签".into(),
                mode: MODE_WRITE.into(),
                danger: true,
                batchable: true,
                permission: Permission::new("POST", "/api/v1/fake/{id}/tag"),
                submit_label: "添加标签".into(),
                ..Default::default()
            }
        }

        async fn fields(&self, _cctx: &CommandContext, _v: &JsonMap) -> CmdResult<Vec<FormField>> {
            Ok(vec![
                f_readonly("item_id", "条目 ID"),
                f_text("tag", "标签", "基础", true, None, 30, ""),
            ])
        }

        async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
            let id = str_val(p, "item_id");
            let tag = str_val(p, "tag");
            self.log.lock().unwrap().push((id.clone(), tag.clone()));
            Ok(CommandResult {
                data: Some(json!({ "id": id, "tag": tag })),
                message: format!("已为 {id} 打上标签 {tag}"),
                summary: JsonMap::new(),
            })
        }
    }

    struct FakeNonBatchableCmd;
    #[async_trait]
    impl Command for FakeNonBatchableCmd {
        fn meta(&self) -> Meta {
            Meta {
                id: "fake.danger_single".into(),
                domain: "project".into(),
                label: "单次高危操作".into(),
                mode: MODE_WRITE.into(),
                danger: true,
                batchable: false,
                permission: Permission::new("DELETE", "/api/v1/fake/{id}"),
                ..Default::default()
            }
        }
        async fn execute(&self, _: &CommandContext, _: &JsonMap) -> CmdResult<CommandResult> {
            Ok(CommandResult::default())
        }
    }

    type FakeServiceFixture = (
        ActionAuditService,
        Arc<Mutex<HashMap<String, FakeItem>>>,
        Arc<Mutex<Vec<(String, String)>>>,
    );

    fn setup_service(fail_id: Option<&str>) -> FakeServiceFixture {
        let mut db = HashMap::new();
        db.insert(
            "a".into(),
            FakeItem {
                name: "项目A".into(),
                score: 10,
                note: "原备注A".into(),
            },
        );
        db.insert(
            "b".into(),
            FakeItem {
                name: "项目B".into(),
                score: 20,
                note: "原备注B".into(),
            },
        );
        let db = Arc::new(Mutex::new(db));
        let tag_log = Arc::new(Mutex::new(Vec::new()));
        let bus = Arc::new(
            Bus::new(
                None,
                vec![
                    Arc::new(FakeUpdateCmd {
                        db: Arc::clone(&db),
                        fail_id: fail_id.map(str::to_string),
                    }),
                    Arc::new(FakeTagCmd {
                        log: Arc::clone(&tag_log),
                    }),
                    Arc::new(FakeNonBatchableCmd),
                ],
            )
            .unwrap(),
        );
        let store: Arc<dyn Store> = Arc::new(MemoryStore::new());
        (ActionAuditService::new(store, bus), db, tag_log)
    }

    #[tokio::test]
    async fn homogeneous_uniform_batch_preserves_original_fields_and_isolates_precheck() {
        let (svc, db, _) = setup_service(None);
        let cctx = CommandContext::default();

        // 传入 2 个有效对象 + 1 个不存在对象，仅修改 score=90（不改 name 和 note）
        let view = svc
            .create_draft(
                &CreateActionDraftRequest {
                    session_id: "s1".into(),
                    command_id: Some("fake.update".into()),
                    values: serde_json::from_value(json!({ "score": 90 })).unwrap(),
                    items: Some(vec![
                        serde_json::from_value(json!({ "item_id": "a" })).unwrap(),
                        serde_json::from_value(json!({ "item_id": "missing" })).unwrap(),
                        serde_json::from_value(json!({ "item_id": "b" })).unwrap(),
                    ]),
                    steps: None,
                    title: Some("批量提分".into()),
                },
                &cctx,
            )
            .await
            .unwrap();

        let spec = view.spec.expect("batch spec must exist");
        assert_eq!(spec.mode.as_deref(), Some("batch"));
        let batch = spec.batch.expect("batch detail must exist");
        assert_eq!(batch.batch_mode, "uniform");
        assert_eq!(batch.active_patch_keys, vec!["score"]);
        assert_eq!(batch.items.len(), 3);
        assert!(batch.items[0].selected);
        assert!(!batch.items[1].selected);
        assert!(batch.items[1].precheck_error.is_some());
        assert!(batch.items[2].selected);
        assert_eq!(batch.items[0].diffs[0].before, "10");
        assert_eq!(batch.items[0].diffs[0].after, "90");
        assert!(spec
            .notices
            .iter()
            .any(|n| n.contains("保留每个对象各自的原值")));

        // 确认时：对 b 做单行微调 score=95，未改字段 name/note 应各自保留原值！
        let submit_payload: JsonMap = serde_json::from_value(json!({
            "kind": "batch",
            "common_values": { "score": 90 },
            "active_patch_keys": ["score"],
            "items": [
                { "item_id": "item-1", "selected": true, "overrides": {} },
                { "item_id": "item-2", "selected": false, "overrides": {} },
                { "item_id": "item-3", "selected": true, "overrides": { "score": 95 } }
            ]
        }))
        .unwrap();

        let res = svc
            .confirm(
                &view.audit.id,
                &ConfirmActionRequest {
                    values: Some(submit_payload),
                    ..Default::default()
                },
                &cctx,
            )
            .await
            .unwrap();
        assert!(res.ok);
        assert_eq!(res.audit.status, "confirmed");
        let guard = db.lock().unwrap();
        assert_eq!(guard["a"].score, 90);
        assert_eq!(guard["a"].name, "项目A");
        assert_eq!(guard["a"].note, "原备注A");
        assert_eq!(guard["b"].score, 95);
        assert_eq!(guard["b"].name, "项目B");
        assert_eq!(guard["b"].note, "原备注B");
    }

    #[tokio::test]
    async fn homogeneous_partial_failure_and_retry_failed_draft() {
        let (svc, db, _) = setup_service(Some("b"));
        let cctx = CommandContext::default();

        let view = svc
            .create_draft(
                &CreateActionDraftRequest {
                    session_id: "s1".into(),
                    command_id: Some("fake.update".into()),
                    values: serde_json::from_value(json!({ "score": 88 })).unwrap(),
                    items: Some(vec![
                        serde_json::from_value(json!({ "item_id": "a" })).unwrap(),
                        serde_json::from_value(json!({ "item_id": "b" })).unwrap(),
                    ]),
                    steps: None,
                    title: None,
                },
                &cctx,
            )
            .await
            .unwrap();

        let res = svc
            .confirm(&view.audit.id, &ConfirmActionRequest::default(), &cctx)
            .await
            .unwrap();
        assert!(!res.ok);
        assert_eq!(res.audit.status, "partial");
        assert_eq!(
            res.audit.result_data.as_ref().unwrap()["succeeded_count"],
            1
        );
        assert_eq!(res.audit.result_data.as_ref().unwrap()["failed_count"], 1);
        assert_eq!(
            res.audit.result_data.as_ref().unwrap()["can_retry_failed"],
            true
        );
        assert_eq!(db.lock().unwrap()["a"].score, 88);
        assert_eq!(db.lock().unwrap()["b"].score, 20);

        // 生成仅包含失败项 b 的新重试草稿
        let retry_view = svc.retry_failed(&view.audit.id, &cctx).await.unwrap();
        assert_ne!(retry_view.audit.id, view.audit.id);
        assert!(retry_view.audit.title.contains("重试失败项"));
        let retry_batch = retry_view.spec.unwrap().batch.unwrap();
        assert_eq!(retry_batch.items.len(), 1);
        assert_eq!(retry_batch.items[0].target_values["item_id"], json!("b"));
        assert_eq!(retry_batch.common_values["score"], json!(88));
    }

    #[tokio::test]
    async fn heterogeneous_plan_executes_multiple_commands_and_enforces_batchable() {
        let (svc, db, tag_log) = setup_service(None);
        let cctx = CommandContext::default();

        // 不可批量命令必须被拒绝
        let err = svc
            .create_draft(
                &CreateActionDraftRequest {
                    session_id: "s1".into(),
                    command_id: None,
                    values: JsonMap::new(),
                    items: None,
                    steps: Some(vec![CompositeStepDraft {
                        command_id: "fake.danger_single".into(),
                        values: JsonMap::new(),
                    }]),
                    title: None,
                },
                &cctx,
            )
            .await
            .unwrap_err();
        assert_eq!(err.status_code, 400);
        assert!(err.message.contains("不支持通用批量/组合调用"));

        // 正常异构组合计划：步骤1 更新评分 + 步骤2 打标签
        let view = svc
            .create_draft(
                &CreateActionDraftRequest {
                    session_id: "s1".into(),
                    command_id: None,
                    values: JsonMap::new(),
                    items: None,
                    steps: Some(vec![
                        CompositeStepDraft {
                            command_id: "fake.update".into(),
                            values: serde_json::from_value(json!({ "item_id": "a", "score": 77 }))
                                .unwrap(),
                        },
                        CompositeStepDraft {
                            command_id: "fake.tag".into(),
                            values: serde_json::from_value(
                                json!({ "item_id": "b", "tag": "smoke" }),
                            )
                            .unwrap(),
                        },
                    ]),
                    title: Some("更新并打标".into()),
                },
                &cctx,
            )
            .await
            .unwrap();

        let spec = view.spec.expect("plan spec must exist");
        assert_eq!(spec.mode.as_deref(), Some("plan"));
        assert!(spec.danger);
        let plan = spec.plan.expect("plan detail must exist");
        assert_eq!(plan.steps.len(), 2);
        assert_eq!(plan.steps[0].command_id, "fake.update");
        assert_eq!(plan.steps[1].command_id, "fake.tag");

        let res = svc
            .confirm(&view.audit.id, &ConfirmActionRequest::default(), &cctx)
            .await
            .unwrap();
        assert!(res.ok);
        assert_eq!(res.audit.status, "confirmed");
        assert_eq!(db.lock().unwrap()["a"].score, 77);
        assert_eq!(db.lock().unwrap()["a"].note, "原备注A");
        assert_eq!(
            tag_log.lock().unwrap().as_slice(),
            &[("b".to_string(), "smoke".to_string())]
        );
    }
}
