//! 子 Agent 运行轨迹存储与增量事件投影（供主对话右侧分栏实时观看与历史持久化回放）。
//!
//! 设计要点：
//! - 每次 `subagent` 工具调用以父级 `tool_call_id` 唯一索引，维护有序的时间线块（思考 / 子工具 / 回复）；
//! - 实时运行期间每条 `AgentEvent` 同步写入内存状态并生成轻量增量帧（含单调 `sub_seq`），通过无环缓冲的
//!   ephemeral SSE 通道推送，既实现 token 级实时流式展示，又不挤占主会话 4096 帧环形缓冲；
//! - 页面切换/断线重连时，通过 `session_state.subagent_runs` 与 `GET /sessions/{id}` 下发完整快照，
//!   前端按 `last_sub_seq` 去重续接；
//! - 子 Agent 结束后将有界裁剪后的 `SubagentRunRecord` 写入 `ToolResult.details.subagent_trace`，
//!   随会话树落入 PostgreSQL，刷新与公开分享页均可完整打开右侧子 Agent 对话窗口。

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex as StdMutex;

use chrono::Utc;
use rpi_agent::events::AgentEvent;
use rpi_agent::message::AgentMessage;
use rpi_agent::types::{AgentToolResult, TextContentOrImage};
use rpi_ai::types::{AssistantMessageEvent, Content};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::workspace::budget;

const MAX_STORED_SUBAGENT_RUNS: usize = 64;
const MAX_TRACE_BLOCKS: usize = 120;
const MAX_STORED_SUBAGENT_EVIDENCES: usize = 128;
const MAX_TOOL_PREVIEW_CHARS: usize = 4000;
const MAX_TOOL_ARGS_CHARS: usize = 2000;
const MAX_THINKING_BLOCK_CHARS: usize = 16_000;
const MAX_ASSISTANT_BLOCK_CHARS: usize = 24_000;
const MAX_TASK_CHARS: usize = 8000;
const MAX_CONTEXT_CHARS: usize = 8000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubagentToolStep {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
    pub status: String,
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SubagentTraceBlock {
    User {
        id: String,
        text: String,
        timestamp: i64,
    },
    Thinking {
        id: String,
        text: String,
        #[serde(default)]
        pending: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        started_at: Option<i64>,
    },
    Tool {
        #[serde(flatten)]
        step: SubagentToolStep,
    },
    Assistant {
        id: String,
        text: String,
        #[serde(default)]
        closed: bool,
    },
    Report {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        title: String,
        text: String,
        status: String,
        timestamp: i64,
    },
}

/// 子 Agent 通过 `send_message` 发回主 Agent 的结构化异步邮箱消息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubagentMailboxItem {
    pub id: String,
    pub tool_call_id: String,
    pub subagent_id: String,
    pub role: String,
    pub mode: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    pub message: String,
    pub status: String,
    pub turns: usize,
    pub tool_calls: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    pub timestamp: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent_trace: Option<SubagentRunRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubagentRunRecord {
    pub tool_call_id: String,
    pub child_session_id: String,
    pub role: String,
    pub task: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub context: String,
    pub mode: String,
    #[serde(default)]
    pub downgraded_from_full: bool,
    pub status: String,
    pub status_label: String,
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    pub turns: usize,
    pub tool_calls: usize,
    pub last_sub_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub blocks: Vec<SubagentTraceBlock>,
    /// 子 Agent 执行知识库检索/精读工具产生的证据清单（去重裁剪，随轨迹持久化供主对话与子对话点击跳原文）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidences: Vec<Value>,
}

pub struct SubagentRunStore {
    runs: StdMutex<HashMap<String, SubagentRunRecord>>,
    order: StdMutex<VecDeque<String>>,
}

impl Default for SubagentRunStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SubagentRunStore {
    pub fn new() -> Self {
        Self {
            runs: StdMutex::new(HashMap::new()),
            order: StdMutex::new(VecDeque::new()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_run(
        &self,
        tool_call_id: &str,
        child_session_id: &str,
        role: &str,
        task: &str,
        context: &str,
        mode: &str,
        downgraded_from_full: bool,
        started_at: i64,
    ) -> SubagentRunRecord {
        let key = if tool_call_id.trim().is_empty() {
            child_session_id.to_string()
        } else {
            tool_call_id.to_string()
        };
        let record = SubagentRunRecord {
            tool_call_id: key.clone(),
            child_session_id: child_session_id.to_string(),
            role: role.to_string(),
            task: budget::clip_chars(task, MAX_TASK_CHARS),
            context: budget::clip_chars(context, MAX_CONTEXT_CHARS),
            mode: mode.to_string(),
            downgraded_from_full,
            status: "running".to_string(),
            status_label: "运行中".to_string(),
            started_at,
            ended_at: None,
            duration_ms: None,
            turns: 0,
            tool_calls: 0,
            last_sub_seq: 0,
            error: None,
            blocks: Vec::new(),
            evidences: Vec::new(),
        };
        let mut map = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        let mut order = self.order.lock().unwrap_or_else(|e| e.into_inner());
        if !map.contains_key(&key) {
            if order.len() >= MAX_STORED_SUBAGENT_RUNS {
                if let Some(old_id) = order.pop_front() {
                    map.remove(&old_id);
                }
            }
            order.push_back(key.clone());
        }
        map.insert(key, record.clone());
        record
    }

    pub fn apply_agent_event(&self, tool_call_id: &str, ev: &AgentEvent) -> Option<Value> {
        let mut map = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        let rec = map.get_mut(tool_call_id)?;
        let now = Utc::now().timestamp_millis();

        match ev {
            AgentEvent::TurnStart => {
                rec.turns += 1;
                close_open_thinking(&mut rec.blocks);
                close_open_assistant(&mut rec.blocks);
                rec.last_sub_seq += 1;
                Some(json!({
                    "tool_call_id": rec.tool_call_id,
                    "sub_seq": rec.last_sub_seq,
                    "kind": "turn_start",
                    "turns": rec.turns,
                }))
            }
            AgentEvent::MessageUpdate {
                assistant_message_event,
                ..
            } => match &**assistant_message_event {
                AssistantMessageEvent::ThinkingDelta { delta, .. } => {
                    if delta.is_empty() {
                        return None;
                    }
                    let appended = append_thinking_delta(&mut rec.blocks, delta, now);
                    if !appended {
                        return None;
                    }
                    rec.last_sub_seq += 1;
                    Some(json!({
                        "tool_call_id": rec.tool_call_id,
                        "sub_seq": rec.last_sub_seq,
                        "kind": "thinking_delta",
                        "delta": delta,
                        "ts": now,
                    }))
                }
                AssistantMessageEvent::TextDelta { delta, .. } => {
                    if delta.is_empty() {
                        return None;
                    }
                    close_open_thinking(&mut rec.blocks);
                    let appended = append_assistant_delta(&mut rec.blocks, delta);
                    if !appended {
                        return None;
                    }
                    rec.last_sub_seq += 1;
                    Some(json!({
                        "tool_call_id": rec.tool_call_id,
                        "sub_seq": rec.last_sub_seq,
                        "kind": "text_delta",
                        "delta": delta,
                    }))
                }
                _ => None,
            },
            AgentEvent::ToolExecutionStart {
                tool_call_id: child_tc_id,
                tool_name,
                args,
                ..
            } => {
                rec.tool_calls += 1;
                close_open_thinking(&mut rec.blocks);
                close_open_assistant(&mut rec.blocks);
                let clipped_args = clip_tool_args(args);
                let step = SubagentToolStep {
                    id: child_tc_id.clone(),
                    name: tool_name.clone(),
                    args: clipped_args.clone(),
                    status: "running".to_string(),
                    started_at: now,
                    ended_at: None,
                    duration_ms: None,
                    preview: String::new(),
                };
                if let Some(existing) = find_tool_step_mut(&mut rec.blocks, child_tc_id) {
                    existing.args = existing.args.clone().or(clipped_args.clone());
                } else {
                    push_bounded_block(&mut rec.blocks, SubagentTraceBlock::Tool { step });
                }
                rec.last_sub_seq += 1;
                Some(json!({
                    "tool_call_id": rec.tool_call_id,
                    "sub_seq": rec.last_sub_seq,
                    "kind": "tool_start",
                    "child_tool_call_id": child_tc_id,
                    "tool_name": tool_name,
                    "args": clipped_args,
                    "started_at": now,
                    "tool_calls": rec.tool_calls,
                }))
            }
            AgentEvent::ToolExecutionUpdate {
                tool_call_id: child_tc_id,
                tool_name,
                partial_result,
                ..
            } => {
                let preview = extract_tool_preview(partial_result, MAX_TOOL_PREVIEW_CHARS);
                if preview.is_empty() {
                    return None;
                }
                if let Some(step) = find_tool_step_mut(&mut rec.blocks, child_tc_id) {
                    step.preview = preview.clone();
                }
                rec.last_sub_seq += 1;
                Some(json!({
                    "tool_call_id": rec.tool_call_id,
                    "sub_seq": rec.last_sub_seq,
                    "kind": "tool_update",
                    "child_tool_call_id": child_tc_id,
                    "tool_name": tool_name,
                    "preview": preview,
                }))
            }
            AgentEvent::ToolExecutionEnd {
                tool_call_id: child_tc_id,
                tool_name,
                result,
                is_error,
            } => {
                if !*is_error {
                    if let Some(arr) = result.details.get("evidences").and_then(Value::as_array) {
                        merge_subagent_evidences(&mut rec.evidences, arr);
                    }
                }
                let preview = extract_tool_preview(result, MAX_TOOL_PREVIEW_CHARS);
                let status = if *is_error { "failed" } else { "done" };
                let (started_at, duration_ms) =
                    if let Some(step) = find_tool_step_mut(&mut rec.blocks, child_tc_id) {
                        let dur = now.saturating_sub(step.started_at).max(0);
                        step.status = status.to_string();
                        step.ended_at = Some(now);
                        step.duration_ms = Some(dur);
                        if !preview.is_empty() {
                            step.preview = preview.clone();
                        }
                        (Some(step.started_at), Some(dur))
                    } else {
                        let step = SubagentToolStep {
                            id: child_tc_id.clone(),
                            name: tool_name.clone(),
                            args: None,
                            status: status.to_string(),
                            started_at: now,
                            ended_at: Some(now),
                            duration_ms: Some(0),
                            preview: preview.clone(),
                        };
                        push_bounded_block(&mut rec.blocks, SubagentTraceBlock::Tool { step });
                        (Some(now), Some(0))
                    };
                rec.last_sub_seq += 1;
                Some(json!({
                    "tool_call_id": rec.tool_call_id,
                    "sub_seq": rec.last_sub_seq,
                    "kind": "tool_end",
                    "child_tool_call_id": child_tc_id,
                    "tool_name": tool_name,
                    "is_error": is_error,
                    "preview": preview,
                    "started_at": started_at,
                    "ended_at": now,
                    "duration_ms": duration_ms,
                }))
            }
            AgentEvent::TurnEnd {
                message: AgentMessage::Assistant(a),
                ..
            } => {
                close_open_thinking(&mut rec.blocks);
                let had_open_assistant = matches!(
                    rec.blocks.last(),
                    Some(SubagentTraceBlock::Assistant { closed: false, .. })
                );
                close_open_assistant(&mut rec.blocks);
                // 兼容非流式上游：若本轮未发过 text_delta，则从 TurnEnd 消息补全助手正文
                let mut fallback_text: Option<String> = None;
                if !had_open_assistant {
                    let full_text = a
                        .content
                        .iter()
                        .filter_map(|c| match c {
                            Content::Text(t) => Some(t.text.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !full_text.trim().is_empty() {
                        let clipped = budget::clip_chars(&full_text, MAX_ASSISTANT_BLOCK_CHARS);
                        let id = format!("asst-{}", rec.blocks.len() + 1);
                        push_bounded_block(
                            &mut rec.blocks,
                            SubagentTraceBlock::Assistant {
                                id,
                                text: clipped.clone(),
                                closed: true,
                            },
                        );
                        fallback_text = Some(clipped);
                    }
                }
                rec.last_sub_seq += 1;
                Some(json!({
                    "tool_call_id": rec.tool_call_id,
                    "sub_seq": rec.last_sub_seq,
                    "kind": "turn_end",
                    "text": fallback_text,
                }))
            }
            _ => None,
        }
    }

    pub fn get_run(&self, tool_call_id: &str) -> Option<SubagentRunRecord> {
        let map = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        map.get(tool_call_id).cloned()
    }

    pub fn resume_run(
        &self,
        tool_call_id: &str,
        prompt_text: &str,
    ) -> Option<(SubagentRunRecord, Value)> {
        let mut map = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        let rec = map.get_mut(tool_call_id)?;
        let now = Utc::now().timestamp_millis();
        close_open_thinking(&mut rec.blocks);
        close_open_assistant(&mut rec.blocks);
        let clipped = budget::clip_chars(prompt_text.trim(), MAX_TASK_CHARS);
        let msg_id = format!("parent-msg-{}", rec.last_sub_seq + 1);
        push_bounded_block(
            &mut rec.blocks,
            SubagentTraceBlock::User {
                id: msg_id.clone(),
                text: clipped.clone(),
                timestamp: now,
            },
        );
        rec.status = "running".to_string();
        rec.status_label = "运行中".to_string();
        rec.ended_at = None;
        rec.error = None;
        rec.last_sub_seq += 1;
        let ev = json!({
            "tool_call_id": rec.tool_call_id,
            "sub_seq": rec.last_sub_seq,
            "kind": "parent_message",
            "id": msg_id,
            "text": clipped,
            "timestamp": now,
        });
        Some((rec.clone(), ev))
    }

    pub fn record_report_sent(
        &self,
        tool_call_id: &str,
        report_id: &str,
        title: &str,
        text: &str,
        status: &str,
        ts: i64,
    ) -> Option<(SubagentRunRecord, Value)> {
        let mut map = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        let rec = map.get_mut(tool_call_id)?;
        close_open_thinking(&mut rec.blocks);
        close_open_assistant(&mut rec.blocks);
        let clipped_title = budget::clip_chars(title.trim(), 200);
        let clipped_text = budget::clip_chars(text.trim(), MAX_ASSISTANT_BLOCK_CHARS);
        push_bounded_block(
            &mut rec.blocks,
            SubagentTraceBlock::Report {
                id: report_id.to_string(),
                title: clipped_title.clone(),
                text: clipped_text.clone(),
                status: status.to_string(),
                timestamp: ts,
            },
        );
        rec.last_sub_seq += 1;
        let ev = json!({
            "tool_call_id": rec.tool_call_id,
            "sub_seq": rec.last_sub_seq,
            "kind": "report_sent",
            "id": report_id,
            "title": clipped_title,
            "text": clipped_text,
            "status": status,
            "timestamp": ts,
        });
        Some((rec.clone(), ev))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finish_run(
        &self,
        tool_call_id: &str,
        status: &str,
        status_label: &str,
        turns: Option<usize>,
        tool_calls: Option<usize>,
        fallback_text: Option<&str>,
        error: Option<String>,
    ) -> Option<SubagentRunRecord> {
        let mut map = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        let rec = map.get_mut(tool_call_id)?;
        let now = Utc::now().timestamp_millis();
        close_open_thinking(&mut rec.blocks);
        close_open_assistant(&mut rec.blocks);
        for blk in &mut rec.blocks {
            if let SubagentTraceBlock::Tool { step } = blk {
                if step.status == "running" {
                    step.status = if status == "failed" || status == "aborted" {
                        "failed".to_string()
                    } else {
                        "done".to_string()
                    };
                    step.ended_at = Some(now);
                    step.duration_ms = Some(now.saturating_sub(step.started_at).max(0));
                }
            }
        }
        if let Some(t) = turns {
            rec.turns = rec.turns.max(t);
        }
        if let Some(c) = tool_calls {
            rec.tool_calls = rec.tool_calls.max(c);
        }
        if let Some(txt) = fallback_text.map(str::trim).filter(|s| !s.is_empty()) {
            let has_tail_output = matches!(
                rec.blocks.last(),
                Some(SubagentTraceBlock::Assistant { .. } | SubagentTraceBlock::Report { .. })
            );
            if !has_tail_output {
                let id = format!("asst-final-{}", rec.blocks.len() + 1);
                push_bounded_block(
                    &mut rec.blocks,
                    SubagentTraceBlock::Assistant {
                        id,
                        text: budget::clip_chars(txt, MAX_ASSISTANT_BLOCK_CHARS),
                        closed: true,
                    },
                );
            }
        }
        rec.status = status.to_string();
        rec.status_label = status_label.to_string();
        rec.ended_at = Some(now);
        rec.duration_ms = Some(now.saturating_sub(rec.started_at).max(0));
        rec.error = error;
        rec.last_sub_seq += 1;
        Some(rec.clone())
    }

    pub fn snapshot_map(&self) -> Value {
        let map = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = serde_json::Map::with_capacity(map.len());
        for (id, rec) in map.iter() {
            if let Ok(v) = serde_json::to_value(rec) {
                out.insert(id.clone(), v);
            }
        }
        Value::Object(out)
    }
}

pub fn extract_tool_preview(result: &AgentToolResult, max_chars: usize) -> String {
    let mut text = result
        .content
        .iter()
        .filter_map(|c| match c {
            TextContentOrImage::Text(t) => Some(t.text.as_str()),
            TextContentOrImage::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() && !result.details.is_null() {
        let cleaned = budget::strip_internal_details(&result.details);
        if !cleaned.is_null() {
            text = serde_json::to_string_pretty(&cleaned).unwrap_or_default();
        }
    }
    text.chars().take(max_chars).collect()
}

fn clip_tool_args(args: &Value) -> Option<Value> {
    if args.is_null() {
        return None;
    }
    if let Some(obj) = args.as_object() {
        if obj.is_empty() {
            return None;
        }
    }
    let serialized = serde_json::to_string(args).ok()?;
    if serialized.chars().count() <= MAX_TOOL_ARGS_CHARS {
        Some(args.clone())
    } else {
        Some(Value::String(budget::clip_chars(
            &serialized,
            MAX_TOOL_ARGS_CHARS,
        )))
    }
}

fn push_bounded_block(blocks: &mut Vec<SubagentTraceBlock>, blk: SubagentTraceBlock) {
    if blocks.len() >= MAX_TRACE_BLOCKS {
        blocks.remove(0);
    }
    blocks.push(blk);
}

fn close_open_thinking(blocks: &mut [SubagentTraceBlock]) {
    if let Some(SubagentTraceBlock::Thinking { pending, .. }) = blocks.last_mut() {
        *pending = false;
    }
}

fn close_open_assistant(blocks: &mut [SubagentTraceBlock]) {
    if let Some(SubagentTraceBlock::Assistant { closed, .. }) = blocks.last_mut() {
        *closed = true;
    }
}

fn append_thinking_delta(blocks: &mut Vec<SubagentTraceBlock>, delta: &str, now: i64) -> bool {
    if let Some(SubagentTraceBlock::Thinking {
        text,
        pending: true,
        ..
    }) = blocks.last_mut()
    {
        if text.chars().count() < MAX_THINKING_BLOCK_CHARS {
            text.push_str(delta);
        }
        return true;
    }
    if delta.trim().is_empty() {
        return false;
    }
    let id = format!("think-{}", blocks.len() + 1);
    push_bounded_block(
        blocks,
        SubagentTraceBlock::Thinking {
            id,
            text: delta.to_string(),
            pending: true,
            started_at: Some(now),
        },
    );
    true
}

fn append_assistant_delta(blocks: &mut Vec<SubagentTraceBlock>, delta: &str) -> bool {
    if let Some(SubagentTraceBlock::Assistant {
        text,
        closed: false,
        ..
    }) = blocks.last_mut()
    {
        if text.chars().count() < MAX_ASSISTANT_BLOCK_CHARS {
            text.push_str(delta);
        }
        return true;
    }
    if delta.trim().is_empty() {
        return false;
    }
    let id = format!("asst-{}", blocks.len() + 1);
    push_bounded_block(
        blocks,
        SubagentTraceBlock::Assistant {
            id,
            text: delta.to_string(),
            closed: false,
        },
    );
    true
}

fn find_tool_step_mut<'a>(
    blocks: &'a mut [SubagentTraceBlock],
    child_tc_id: &str,
) -> Option<&'a mut SubagentToolStep> {
    for blk in blocks.iter_mut().rev() {
        if let SubagentTraceBlock::Tool { step } = blk {
            if step.id == child_tc_id {
                return Some(step);
            }
        }
    }
    None
}

fn merge_subagent_evidences(dest: &mut Vec<Value>, incoming: &[Value]) {
    for item in incoming {
        let Some(ref_id) = item
            .get("ref")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let mut compact = item.clone();
        if let Some(obj) = compact.as_object_mut() {
            // 去除体积较大的父块上下文，保留定位与高亮所需的全部字段
            obj.remove("parent_content");
        }
        if let Some(pos) = dest
            .iter()
            .position(|existing| existing.get("ref").and_then(Value::as_str) == Some(ref_id))
        {
            dest[pos] = compact;
        } else if dest.len() < MAX_STORED_SUBAGENT_EVIDENCES {
            dest.push(compact);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpi_ai::types::{
        Api, AssistantMessage, AssistantRole, StopReason, TextContent, TextContentType, Usage,
    };
    use std::sync::Arc;

    #[test]
    fn subagent_run_store_tracks_stream_deltas_tools_and_finish_snapshot() {
        let store = SubagentRunStore::new();
        let rec = store.start_run(
            "call-1",
            "sub-sess-1",
            "日志分析专家",
            "分析 task-42 失败原因",
            "项目 P1",
            "readonly",
            false,
            1_700_000_000_000,
        );
        assert_eq!(rec.status, "running");
        assert_eq!(rec.last_sub_seq, 0);

        let ev1 = store
            .apply_agent_event("call-1", &AgentEvent::TurnStart)
            .unwrap();
        assert_eq!(ev1["kind"], "turn_start");
        assert_eq!(ev1["sub_seq"], 1);

        let ev2 = store
            .apply_agent_event(
                "call-1",
                &AgentEvent::ToolExecutionStart {
                    tool_call_id: "child-tc-1".into(),
                    tool_name: "capability_invoke".into(),
                    args: json!({ "command_id": "execution.get" }),
                },
            )
            .unwrap();
        assert_eq!(ev2["kind"], "tool_start");
        assert_eq!(ev2["sub_seq"], 2);

        let ev3 = store
            .apply_agent_event(
                "call-1",
                &AgentEvent::ToolExecutionUpdate {
                    tool_call_id: "child-tc-1".into(),
                    tool_name: "capability_invoke".into(),
                    args: json!({}),
                    partial_result: Arc::new(AgentToolResult::text("partial log")),
                },
            )
            .unwrap();
        assert_eq!(ev3["kind"], "tool_update");
        assert_eq!(ev3["preview"], "partial log");

        let ev4 = store
            .apply_agent_event(
                "call-1",
                &AgentEvent::ToolExecutionEnd {
                    tool_call_id: "child-tc-1".into(),
                    tool_name: "capability_invoke".into(),
                    result: AgentToolResult::text("full output"),
                    is_error: false,
                },
            )
            .unwrap();
        assert_eq!(ev4["kind"], "tool_end");
        assert_eq!(ev4["is_error"], false);

        let assistant = AssistantMessage {
            role: AssistantRole,
            content: vec![Content::Text(TextContent {
                kind: TextContentType,
                text: "结论：数据库连接超时".into(),
                text_signature: None,
            })],
            api: Api::OpenaiCompletions,
            provider: "openai".into(),
            model: "test".into(),
            response_model: None,
            response_id: None,
            usage: Usage::zero(),
            stop_reason: StopReason::Stop,
            deferred: None,
            error_message: None,
            raw_stop_reason: None,
            end_turn: None,
            timestamp: 1_700_000_005_000,
        };
        let ev5 = store
            .apply_agent_event(
                "call-1",
                &AgentEvent::TurnEnd {
                    message: AgentMessage::Assistant(Box::new(assistant)),
                    tool_results: vec![],
                    pending_messages: 0,
                },
            )
            .unwrap();
        assert_eq!(ev5["kind"], "turn_end");
        assert_eq!(ev5["text"], "结论：数据库连接超时");

        let done = store
            .finish_run(
                "call-1",
                "done",
                "已完成",
                Some(1),
                Some(1),
                Some("结论：数据库连接超时"),
                None,
            )
            .unwrap();
        assert_eq!(done.status, "done");
        assert_eq!(done.turns, 1);
        assert_eq!(done.tool_calls, 1);
        assert_eq!(done.blocks.len(), 2);
        assert!(done.duration_ms.is_some());

        let snap = store.snapshot_map();
        assert_eq!(snap["call-1"]["role"], "日志分析专家");
        assert_eq!(snap["call-1"]["blocks"].as_array().unwrap().len(), 2);

        // 知识库检索工具结束时应将 details.evidences 持久化沉淀到子 Agent 轨迹中（并裁剪 parent_content）
        let mut kb_res = AgentToolResult::text("命中 1 条");
        kb_res.details = json!({
            "evidences": [{
                "ref": "kb:doc-1:1495",
                "doc_id": "doc-1",
                "chunk_index": 1495,
                "char_start": 660769,
                "char_end": 662358,
                "file_name": "output.md",
                "snippet": "CIS tab",
                "parent_content": "very long parent content"
            }]
        });
        let _ = store.apply_agent_event(
            "call-1",
            &AgentEvent::ToolExecutionEnd {
                tool_call_id: "child-kb-1".into(),
                tool_name: "knowledge_search".into(),
                result: kb_res,
                is_error: false,
            },
        );
        let updated = store.get_run("call-1").unwrap();
        assert_eq!(updated.evidences.len(), 1);
        assert_eq!(updated.evidences[0]["ref"], "kb:doc-1:1495");
        assert!(updated.evidences[0].get("parent_content").is_none());
    }
}
