use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use serde_json::{json, Value};

use crate::domain::RequestIdentity;
use crate::workspace::guardrail::guard_machine_command;

use super::workspace_sessions::load_owned_session;
use super::{err_resp, ApiResult, AppState};

// --- 审批卡片联动（透传 testx-ng 并把结果记录为会话 `platform_action` 自定义条目） ---

pub(super) async fn ws_action_get(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path((id, audit_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let _ = load_owned_session(&state, &id, &ident).await?;
    let res = state
        .orchestrator
        .core_client
        .get_action_audit(ident.delegated_auth.as_deref(), &audit_id)
        .await
        .map_err(|(code, m)| {
            err_resp(
                StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                m,
            )
        })?;
    Ok(Json(res))
}

pub(super) async fn ws_action_resolve(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path((id, audit_id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let _ = load_owned_session(&state, &id, &ident).await?;
    let vals = body.get("values").cloned().unwrap_or_else(|| json!({}));
    let res = state
        .orchestrator
        .core_client
        .resolve_action_form(ident.delegated_auth.as_deref(), &audit_id, &vals)
        .await
        .map_err(|(code, m)| {
            err_resp(
                StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                m,
            )
        })?;
    Ok(Json(res))
}

fn format_action_confirm_summary(title: &str, msg: &str, res: &Value) -> String {
    let kind = res["audit"]["kind"].as_str().unwrap_or("single");
    if kind != "batch" && kind != "composite" {
        return format!("{title}：{msg}");
    }
    let mut lines = vec![msg.to_string()];
    if let Some(items) = res["audit"]["result_data"]["items"].as_array() {
        let failed: Vec<&Value> = items
            .iter()
            .filter(|it| it.get("status").and_then(Value::as_str) == Some("failed"))
            .collect();
        if !failed.is_empty() {
            lines.push("失败明细：".to_string());
            for item in failed.iter().take(15) {
                let label = item["key_label"]
                    .as_str()
                    .or_else(|| item["id"].as_str())
                    .unwrap_or("");
                let item_title = item["title"].as_str().unwrap_or("");
                let reason = item["message"].as_str().unwrap_or("执行失败");
                lines.push(
                    format!("- {label} {item_title}：{reason}")
                        .trim()
                        .to_string(),
                );
            }
            if failed.len() > 15 {
                lines.push(format!(
                    "- 其余 {} 条失败明细请参考卡片结果",
                    failed.len() - 15
                ));
            }
        }
    }
    lines.join("\n")
}

pub(super) async fn ws_action_confirm(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path((id, audit_id)): Path<(String, String)>,
    Json(mut body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let sess = load_owned_session(&state, &id, &ident).await?;

    // 绑定目标机器与工作目录的会话：对审批卡片中可能被编辑的提交字段再次执行后端硬护栏校验
    if sess.target_machine_code.is_some() && sess.target_work_dir.is_some() {
        if let Ok(audit_view) = state
            .orchestrator
            .core_client
            .get_action_audit(ident.delegated_auth.as_deref(), &audit_id)
            .await
        {
            let kind = audit_view["audit"]["kind"].as_str().unwrap_or("single");
            let cmd_id = audit_view["audit"]["command_id"].as_str().unwrap_or("");
            if kind == "single" && cmd_id.starts_with("machine.") {
                let mut merged = audit_view["audit"]["request_data"]
                    .get("values")
                    .or_else(|| audit_view["spec"].get("values"))
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                if let Some(sub_obj) = body.get("values").and_then(Value::as_object) {
                    for (k, v) in sub_obj {
                        merged.insert(k.clone(), v.clone());
                    }
                }
                let checked = guard_machine_command(
                    cmd_id,
                    "write",
                    Value::Object(merged),
                    sess.target_machine_code.as_deref(),
                    sess.target_work_dir.as_deref(),
                )
                .map_err(|m| err_resp(StatusCode::BAD_REQUEST, m))?;
                if let Some(bobj) = body.as_object_mut() {
                    bobj.insert("values".to_string(), checked);
                }
            } else if kind == "batch" && cmd_id.starts_with("machine.") {
                if let Some(overrides) = body.get("item_overrides").and_then(Value::as_object) {
                    let base_vals = body
                        .get("values")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    for ov in overrides.values() {
                        let mut merged = base_vals.clone();
                        if let Some(obj) = ov.as_object() {
                            for (k, v) in obj {
                                merged.insert(k.clone(), v.clone());
                            }
                        }
                        guard_machine_command(
                            cmd_id,
                            "write",
                            Value::Object(merged),
                            sess.target_machine_code.as_deref(),
                            sess.target_work_dir.as_deref(),
                        )
                        .map_err(|m| err_resp(StatusCode::BAD_REQUEST, m))?;
                    }
                }
            }
        }
    }

    let res = state
        .orchestrator
        .core_client
        .confirm_action_audit_with_errors(ident.delegated_auth.as_deref(), &audit_id, &body)
        .await
        .map_err(|(code, m, fe)| {
            let status = StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST);
            let mut payload = json!({ "ok": false, "detail": m });
            if let Some(errs) = fe {
                payload["field_errors"] = errs;
            }
            (status, Json(payload))
        })?;
    let status = res["audit"]["status"].as_str().unwrap_or("confirmed");
    let title = res["audit"]["title"].as_str().unwrap_or("写操作");
    let msg = res["message"].as_str().unwrap_or("已确认执行");
    let summary = format_action_confirm_summary(title, msg, &res);
    let _ = state
        .orchestrator
        .append_platform_action(
            &sess,
            json!({
                "audit_id": audit_id,
                "status": status,
                "title": title,
                "summary": summary,
                "outcomes": res["outcomes"],
            }),
        )
        .await;
    Ok(Json(res))
}

pub(super) async fn ws_action_retry_failed(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path((id, audit_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let sess = load_owned_session(&state, &id, &ident).await?;
    let view = state
        .orchestrator
        .core_client
        .retry_failed_action_audit(ident.delegated_auth.as_deref(), &audit_id)
        .await
        .map_err(|(code, m)| {
            err_resp(
                StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                m,
            )
        })?;
    let hub = state.orchestrator.hub_for(&sess.id);
    hub.emit("action_card", view.clone());
    Ok(Json(view))
}

pub(super) async fn ws_action_cancel(
    State(state): State<AppState>,
    Extension(ident): Extension<RequestIdentity>,
    Path((id, audit_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let sess = load_owned_session(&state, &id, &ident).await?;
    let res = state
        .orchestrator
        .core_client
        .cancel_action_audit(ident.delegated_auth.as_deref(), &audit_id)
        .await
        .map_err(|(code, m)| {
            err_resp(
                StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                m,
            )
        })?;
    let title = res["title"].as_str().unwrap_or("写操作");
    let _ = state
        .orchestrator
        .append_platform_action(
            &sess,
            json!({
                "audit_id": audit_id,
                "status": "cancelled",
                "title": title,
                "summary": format!("用户取消了「{title}」审批操作"),
            }),
        )
        .await;
    Ok(Json(res))
}
