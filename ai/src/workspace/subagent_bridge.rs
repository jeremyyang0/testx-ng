use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

use async_trait::async_trait;
use chrono::Utc;
use rpi_agent::message::AgentMessage;
use rpi_ai::types::UserContent;
use rpi_harness::session::session::Session;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::session_store::DbSessionStorage;
use crate::workspace::hub::{ParentRunProfile, SessionHub};
use crate::workspace::subagent_trace::{SubagentMailboxItem, SubagentRunRecord};
use crate::workspace::tools::{LiveSubagentHandle, SubagentMailboxBridge};
use crate::workspace::WorkspaceOrchestrator;

pub(super) struct OrchestratorSubagentBridge {
    pub(super) orch: Weak<WorkspaceOrchestrator>,
    pub(super) session_id: String,
    pub(super) hub: Arc<SessionHub>,
}

#[async_trait]
impl SubagentMailboxBridge for OrchestratorSubagentBridge {
    async fn deliver_to_parent(&self, item: SubagentMailboxItem) -> Result<Value, String> {
        let mut sse_payload = serde_json::to_value(&item).unwrap_or_else(|_| json!({}));
        if let Some(obj) = sse_payload.as_object_mut() {
            obj.remove("subagent_trace");
        }

        let wake_plan: Option<(Arc<WorkspaceOrchestrator>, ParentRunProfile, String)> = {
            let _mb = self.hub.mailbox_mu.lock().await;
            self.hub.push_subagent_inbox(item.clone());
            if self.hub.is_running() {
                if let Some(obj) = sse_payload.as_object_mut() {
                    obj.insert("waking_parent".to_string(), json!(false));
                }
                self.hub.emit("subagent_message", sse_payload);
                None
            } else {
                let maybe_orch = self.orch.upgrade();
                let maybe_profile = self
                    .hub
                    .last_run_profile
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if let (Some(orch), Some(profile)) = (maybe_orch, maybe_profile) {
                    if self
                        .hub
                        .running
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok()
                    {
                        self.hub.begin_run();
                        if let Some(obj) = sse_payload.as_object_mut() {
                            obj.insert("waking_parent".to_string(), json!(true));
                        }
                        self.hub.emit("subagent_message", sse_payload);
                        let ts = self
                            .hub
                            .run_started_at()
                            .unwrap_or_else(|| Utc::now().timestamp_millis());
                        self.hub.emit("agent_start", json!({ "ts": ts }));
                        Some((orch, profile, Uuid::new_v4().to_string()))
                    } else {
                        if let Some(obj) = sse_payload.as_object_mut() {
                            obj.insert("waking_parent".to_string(), json!(false));
                        }
                        self.hub.emit("subagent_message", sse_payload);
                        None
                    }
                } else {
                    if let Some(obj) = sse_payload.as_object_mut() {
                        obj.insert("waking_parent".to_string(), json!(false));
                    }
                    self.hub.emit("subagent_message", sse_payload);
                    None
                }
            }
        };

        let waking_parent = wake_plan.is_some();
        if let Some((orch, profile, run_id)) = wake_plan {
            orch.spawn_parent_loop(profile, None, Arc::clone(&self.hub), run_id);
        }

        Ok(json!({
            "ok": true,
            "id": item.id,
            "waking_parent": waking_parent,
        }))
    }

    async fn send_to_child(&self, recipient: &str, message: &str) -> Result<Value, String> {
        let needle = recipient.trim();
        let target: Option<LiveSubagentHandle> = {
            let map = self
                .hub
                .live_subagents
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(h) = map.get(needle) {
                Some(h.clone())
            } else if let Some(h) = map.values().find(|h| h.tool_call_id == needle) {
                Some(h.clone())
            } else {
                let role_matches: Vec<&LiveSubagentHandle> = map
                    .values()
                    .filter(|h| h.role.eq_ignore_ascii_case(needle))
                    .collect();
                if role_matches.len() == 1 {
                    Some(role_matches[0].clone())
                } else {
                    None
                }
            }
        };

        let Some(handle) = target else {
            let active_list: Vec<String> = self
                .hub
                .live_subagents
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .values()
                .map(|h| format!("{} ({})", h.subagent_id, h.role))
                .collect();
            let hint = if active_list.is_empty() {
                "当前无活跃存活的子 Agent，如需继续排查请调用 `subagent` 启动新的子 Agent。"
                    .to_string()
            } else {
                format!("当前可通信的子 Agent：{}", active_list.join("、"))
            };
            return Err(format!("未找到活跃的子 Agent `{needle}`。{hint}"));
        };

        if handle.cancel.is_cancelled() {
            return Err(format!(
                "子 Agent `{}` ({}) 已中止，无法继续发送消息，请重新调用 `subagent`。",
                handle.subagent_id, handle.role
            ));
        }

        if let Some((rec, ev)) = self
            .hub
            .subagent_runs
            .resume_run(&handle.tool_call_id, message)
        {
            self.hub.emit_ephemeral("subagent_event", ev);
            if let Ok(payload) = serde_json::to_value(&rec) {
                self.hub.emit("subagent_start", payload);
            }
        }

        handle
            .inbox_tx
            .send(message.to_string())
            .map_err(|_| format!("子 Agent `{}` 已退出，无法投递消息。", handle.subagent_id))?;

        Ok(json!({
            "ok": true,
            "direction": "parent_to_child",
            "subagent_id": handle.subagent_id,
            "tool_call_id": handle.tool_call_id,
            "role": handle.role,
        }))
    }

    async fn persist_trace_snapshot(&self, record: SubagentRunRecord) {
        let should_persist_now = {
            let _mb = self.hub.mailbox_mu.lock().await;
            if self.hub.is_running() {
                self.hub.push_trace_update(record.clone());
                false
            } else {
                true
            }
        };
        if !should_persist_now {
            return;
        }
        let Some(orch) = self.orch.upgrade() else {
            return;
        };
        let Ok(session) = orch.store.get_session(&self.session_id).await else {
            return;
        };
        let Ok(storage) = DbSessionStorage::load_or_new_with_lock(
            Arc::clone(&orch.store),
            &session.id,
            session.created_at.timestamp_millis(),
            Arc::clone(&self.hub.storage_mu),
        )
        .await
        else {
            return;
        };
        if let Ok(val) = serde_json::to_value(&record) {
            let rpi_session = Session::new(Arc::new(storage), None);
            let _ = rpi_session
                .append_custom_entry("subagent_trace_update", Some(val))
                .await;
        }
    }
}

pub(super) fn build_subagent_custom_message(item: &SubagentMailboxItem) -> AgentMessage {
    let status_label = match item.status.as_str() {
        "progress" => "阶段进展",
        "blocked" => "遇到阻塞",
        "failed" => "执行失败",
        "aborted" => "已中止",
        _ => "已完成",
    };
    let mut envelope = format!(
        "[子 Agent 消息回传]\n\
         - 发送者：{} (subagent_id=`{}`, tool_call_id=`{}`, mode={}, status={})\n",
        item.role, item.subagent_id, item.tool_call_id, item.mode, status_label
    );
    if !item.title.trim().is_empty() {
        envelope.push_str(&format!("- 标题：{}\n", item.title.trim()));
    }
    envelope.push_str(&format!(
        "- 提示：如需向该子 Agent 追问或补充任务，可调用 `send_message(recipient=\"{}\", message=\"...\")`；如还有其他并行子 Agent 在运行，可简短向用户同步进展并等待其余通知。\n\n{}",
        item.subagent_id, item.message
    ));
    let details = serde_json::to_value(item).ok();
    rpi_harness::messages::create_custom_message(
        "subagent_message",
        UserContent::Text(envelope),
        true,
        details,
        item.timestamp,
    )
}

pub(super) fn merge_subagent_runs_maps(
    mut persisted: serde_json::Map<String, Value>,
    live_val: Value,
) -> Value {
    if let Value::Object(live_map) = live_val {
        for (id, live_rec) in live_map {
            let replace = match persisted.get(&id) {
                None => true,
                Some(old_rec) => {
                    let live_seq = live_rec
                        .get("last_sub_seq")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let old_seq = old_rec
                        .get("last_sub_seq")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let live_running =
                        live_rec.get("status").and_then(Value::as_str) == Some("running");
                    live_running || live_seq >= old_seq
                }
            };
            if replace {
                persisted.insert(id, live_rec);
            }
        }
    }
    Value::Object(persisted)
}

pub(super) fn upsert_persisted_subagent_trace(
    map: &mut serde_json::Map<String, Value>,
    trace: &Value,
) {
    let Some(id) = trace
        .get("tool_call_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    let incoming_seq = trace
        .get("last_sub_seq")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let incoming_blocks = trace
        .get("blocks")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let should_replace = match map.get(id) {
        None => true,
        Some(prev) => {
            let prev_seq = prev
                .get("last_sub_seq")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let prev_blocks = prev
                .get("blocks")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0);
            incoming_seq > prev_seq || (incoming_seq == prev_seq && incoming_blocks >= prev_blocks)
        }
    };
    if should_replace {
        map.insert(id.to_string(), trace.clone());
    }
}
