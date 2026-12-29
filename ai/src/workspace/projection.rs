use std::collections::HashMap;

use rpi_agent::message::AgentMessage;
use rpi_ai::types::{Content, UserContent};
use rpi_harness::session::types::{Entry, SessionStorage};
use serde_json::{json, Value};

use crate::session_store::DbSessionStorage;
use crate::workspace::budget;
use crate::workspace::hub::TOOL_PREVIEW_MAX_CHARS;
use crate::workspace::subagent_bridge::upsert_persisted_subagent_trace;
use crate::workspace::ContextMention;

pub(super) async fn project_session_view(
    storage: &DbSessionStorage,
    session_id: &str,
) -> Result<
    (
        Vec<Value>,
        Vec<Value>,
        Option<String>,
        Vec<Entry>,
        serde_json::Map<String, Value>,
    ),
    String,
> {
    let lanes = storage.get_lanes().await.unwrap_or_default();
    let active_leaf = lanes
        .iter()
        .find(|l| l.lane == "main")
        .and_then(|l| l.leaf_id.clone());

    let state = storage.snapshot_state();
    let all_entries = state
        .find_entries(&rpi_harness::session::types::EntryQuery::default())
        .unwrap_or_default();

    let by_id: HashMap<String, Entry> = all_entries
        .iter()
        .map(|e| (e.id().to_string(), e.clone()))
        .collect();

    // 重建激活分支链（从 active_leaf 沿 parent_id 溯源到根）
    let mut branch: Vec<Entry> = Vec::new();
    let mut cursor = active_leaf.clone();
    while let Some(id) = cursor {
        if let Some(e) = by_id.get(&id) {
            branch.push(e.clone());
            cursor = e.parent_id().map(str::to_string);
        } else {
            break;
        }
    }
    branch.reverse();

    let mut persisted_subagent_runs = serde_json::Map::new();
    for e in &branch {
        match e {
            Entry::Message(m) => match &m.message {
                AgentMessage::ToolResult(tr) if tr.tool_name == "subagent" => {
                    if let Some(trace) = tr.details.as_ref().and_then(|d| d.get("subagent_trace")) {
                        upsert_persisted_subagent_trace(&mut persisted_subagent_runs, trace);
                    }
                }
                AgentMessage::Custom(_) => {
                    if let Some(cd) = rpi_harness::messages::custom_data(&m.message) {
                        if cd.custom_type == "subagent_message" {
                            if let Some(trace) =
                                cd.details.as_ref().and_then(|d| d.get("subagent_trace"))
                            {
                                upsert_persisted_subagent_trace(
                                    &mut persisted_subagent_runs,
                                    trace,
                                );
                            }
                        }
                    }
                }
                _ => {}
            },
            Entry::Custom(c) if c.custom_type == "subagent_trace_update" => {
                if let Some(ref data) = c.data {
                    upsert_persisted_subagent_trace(&mut persisted_subagent_runs, data);
                }
            }
            _ => {}
        }
    }

    let messages: Vec<Value> = branch
        .iter()
        .filter_map(|e| entry_to_display_message(e, session_id))
        .collect();
    let tree_nodes: Vec<Value> = all_entries
        .iter()
        .map(|e| {
            let preview = entry_preview_text(e);
            json!({
                "id": e.id(),
                "parent_id": e.parent_id(),
                "seq": e.seq(),
                "timestamp": e.base().timestamp,
                "kind": entry_kind_label(e),
                "preview": preview,
            })
        })
        .collect();

    Ok((
        messages,
        tree_nodes,
        active_leaf,
        branch,
        persisted_subagent_runs,
    ))
}

/// 计算主分支上截至 `base_leaf`（含）为止的可展示消息条数，用于前端在运行期间精确隔离历史消息与本轮活跃消息。
pub(super) fn count_display_messages_up_to_leaf(
    branch: &[Entry],
    session_id: &str,
    base_leaf: &str,
) -> Option<usize> {
    if base_leaf.is_empty() {
        return Some(0);
    }
    let mut count = 0usize;
    for e in branch {
        if entry_to_display_message(e, session_id).is_some() {
            count += 1;
        }
        if e.id() == base_leaf {
            return Some(count);
        }
    }
    None
}

pub(super) fn rewrite_urls_for_public_share(val: &mut Value, session_id: &str, share_token: &str) {
    let entry_prefix = format!("/api/v1/ai/workspace/sessions/{session_id}/entries/");
    let public_entry_prefix = format!("/api/v1/ai/public/shares/{share_token}/entries/");
    let att_prefix = "/api/v1/ai/workspace/attachments/";
    let public_att_prefix = format!("/api/v1/ai/public/shares/{share_token}/attachments/");
    rewrite_urls_walk(
        val,
        &entry_prefix,
        &public_entry_prefix,
        att_prefix,
        &public_att_prefix,
    );
}

fn rewrite_urls_walk(
    val: &mut Value,
    entry_prefix: &str,
    public_entry_prefix: &str,
    att_prefix: &str,
    public_att_prefix: &str,
) {
    match val {
        Value::String(s) => {
            if let Some(rest) = s.strip_prefix(entry_prefix) {
                *s = format!("{public_entry_prefix}{rest}");
            } else if let Some(rest) = s.strip_prefix(att_prefix) {
                *s = format!("{public_att_prefix}{rest}");
            }
        }
        Value::Array(arr) => {
            for item in arr {
                rewrite_urls_walk(
                    item,
                    entry_prefix,
                    public_entry_prefix,
                    att_prefix,
                    public_att_prefix,
                );
            }
        }
        Value::Object(map) => {
            for v in map.values_mut() {
                rewrite_urls_walk(
                    v,
                    entry_prefix,
                    public_entry_prefix,
                    att_prefix,
                    public_att_prefix,
                );
            }
        }
        _ => {}
    }
}

fn entry_kind_label(entry: &Entry) -> &'static str {
    match entry {
        Entry::Message(m) => match &m.message {
            AgentMessage::User(_) => "user",
            AgentMessage::Assistant(_) => "assistant",
            AgentMessage::ToolResult(_) => "tool",
            AgentMessage::Custom(_) => {
                if rpi_harness::messages::custom_data(&m.message)
                    .is_some_and(|cd| cd.custom_type == "subagent_message")
                {
                    "subagent_message"
                } else {
                    "custom"
                }
            }
        },
        Entry::Custom(c) => {
            if c.custom_type == "platform_action" {
                "platform_action"
            } else {
                "custom"
            }
        }
        Entry::Compaction(_) => "compaction",
        Entry::BranchSummary(_) => "branch_summary",
        _ => "meta",
    }
}

fn entry_preview_text(entry: &Entry) -> String {
    match entry {
        Entry::Message(m) => match &m.message {
            AgentMessage::User(u) => {
                let raw = match &u.content {
                    UserContent::Text(t) => t.clone(),
                    UserContent::Blocks(parts) => parts
                        .iter()
                        .filter_map(|p| match p {
                            Content::Text(t) => Some(t.text.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join(" "),
                };
                strip_page_context(&raw).chars().take(60).collect()
            }
            AgentMessage::Assistant(a) => a
                .content
                .iter()
                .filter_map(|c| match c {
                    Content::Text(t) => Some(t.text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(60)
                .collect(),
            AgentMessage::ToolResult(tr) => format!("工具结果: {}", tr.tool_name),
            AgentMessage::Custom(_) => {
                if let Some(cd) = rpi_harness::messages::custom_data(&m.message) {
                    if cd.custom_type == "subagent_message" {
                        let role = cd
                            .details
                            .as_ref()
                            .and_then(|d| d.get("role").and_then(Value::as_str))
                            .unwrap_or("子 Agent");
                        let title = cd
                            .details
                            .as_ref()
                            .and_then(|d| d.get("title").and_then(Value::as_str))
                            .filter(|s| !s.trim().is_empty());
                        return match title {
                            Some(t) => format!("来自 {role}: {t}").chars().take(60).collect(),
                            None => format!("来自 {role} 的消息"),
                        };
                    }
                }
                "自定义消息".to_string()
            }
        },
        Entry::Custom(c) => c
            .data
            .as_ref()
            .and_then(|d| d.get("summary").and_then(Value::as_str))
            .unwrap_or(&c.custom_type)
            .chars()
            .take(60)
            .collect(),
        Entry::Compaction(c) => format!(
            "上下文压缩：{}",
            c.summary.chars().take(50).collect::<String>()
        ),
        _ => String::new(),
    }
}

fn extract_xml_block<'a>(raw: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = raw.find(open)?;
    let inner_start = start + open.len();
    let rel_end = raw[inner_start..].find(close)?;
    Some(raw[inner_start..inner_start + rel_end].trim())
}

pub(super) fn extract_user_context_tags(raw: &str) -> Vec<Value> {
    let mut tags: Vec<Value> = Vec::new();
    if let Some(ks_json) =
        extract_xml_block(raw, "<testx-knowledge-scope>", "</testx-knowledge-scope>")
    {
        if let Ok(val) = serde_json::from_str::<Value>(ks_json) {
            if let Some(labels) = val.get("labels").and_then(Value::as_array) {
                for l in labels {
                    if let Some(s) = l.as_str() {
                        let trimmed = s.trim();
                        if !trimmed.is_empty() {
                            tags.push(json!({
                                "kind": "knowledge",
                                "label": trimmed,
                            }));
                        }
                    }
                }
            }
        }
    }
    if let Some(cm_json) =
        extract_xml_block(raw, "<testx-context-mentions>", "</testx-context-mentions>")
    {
        if let Ok(mentions) = serde_json::from_str::<Vec<ContextMention>>(cm_json) {
            for m in mentions {
                tags.push(json!({
                    "kind": m.kind,
                    "id": m.id,
                    "label": m.label,
                    "subtitle": m.subtitle,
                    "route": m.route,
                }));
            }
        }
    }
    tags
}

const USER_ATTACHMENTS_HEADER: &str = "[随消息附带的文本/文档附件]";

fn parse_user_attachment_line(line: &str) -> Option<Value> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("- 附件 `")?;
    let sep = rest.find("` (attachment_id=")?;
    let filename = rest[..sep].trim();
    if filename.is_empty() {
        return None;
    }
    let meta_start = sep + "` (".len();
    let meta_rest = &rest[meta_start..];
    let meta_end = meta_rest.find(')')?;
    let meta = &meta_rest[..meta_end];

    let mut attachment_id = "";
    let mut kind = "text";
    let mut size_bytes: u64 = 0;

    for part in meta.split(',').map(str::trim) {
        if let Some(id) = part.strip_prefix("attachment_id=") {
            attachment_id = id.trim();
        } else if let Some(k) = part.strip_prefix("kind=") {
            kind = k.trim();
        } else if let Some(bytes_str) = part.strip_suffix('B') {
            if let Ok(parsed) = bytes_str.trim().parse::<u64>() {
                size_bytes = parsed;
            }
        }
    }

    if attachment_id.is_empty() {
        return None;
    }

    let content_url = format!("/api/v1/ai/workspace/attachments/{attachment_id}/content");
    let download_url = format!("{content_url}?download=1");
    Some(json!({
        "attachment_id": attachment_id,
        "filename": filename,
        "kind": kind,
        "size_bytes": size_bytes,
        "content_url": content_url,
        "download_url": download_url,
    }))
}

fn split_user_attachments_section(raw: &str) -> (&str, Vec<Value>) {
    let Some(header_pos) = raw.rfind(USER_ATTACHMENTS_HEADER) else {
        return (raw, Vec::new());
    };
    let after_header = &raw[header_pos + USER_ATTACHMENTS_HEADER.len()..];
    let items: Vec<Value> = after_header
        .lines()
        .filter_map(parse_user_attachment_line)
        .collect();
    if items.is_empty() {
        return (raw, Vec::new());
    }
    (raw[..header_pos].trim_end(), items)
}

pub(super) fn extract_user_attachments(raw: &str) -> Vec<Value> {
    split_user_attachments_section(raw).1
}

fn is_rpi_image_hint_line(line: &str) -> bool {
    let t = line.trim();
    (t.starts_with("[Image converted from ") && t.ends_with(".]"))
        || (t.starts_with("[Image resized from ") && t.ends_with(".]"))
}

pub(super) fn strip_page_context(raw: &str) -> String {
    let (without_att, _) = split_user_attachments_section(raw);
    let s = without_att.trim();
    for (open, close) in [
        ("<testx-page-context>", "</testx-page-context>"),
        ("<testx-knowledge-scope>", "</testx-knowledge-scope>"),
        ("<testx-context-mentions>", "</testx-context-mentions>"),
    ] {
        if let Some(start) = s.find(open) {
            if let Some(rel_end) = s[start..].find(close) {
                let before = s[..start].trim();
                let after = s[start + rel_end + close.len()..].trim();
                let owned = if before.is_empty() {
                    after.to_string()
                } else if after.is_empty() {
                    before.to_string()
                } else {
                    format!("{before}\n{after}")
                };
                return strip_page_context(&owned);
            }
        }
    }
    let cleaned: Vec<&str> = s
        .lines()
        .filter(|line| !is_rpi_image_hint_line(line))
        .collect();
    cleaned.join("\n").trim().to_string()
}

fn entry_to_display_message(entry: &Entry, session_id: &str) -> Option<Value> {
    match entry {
        Entry::Message(m) => match &m.message {
            AgentMessage::User(u) => {
                let mut text = String::new();
                let mut raw_full = String::new();
                let mut has_image = false;
                let mut images: Vec<Value> = Vec::new();
                match &u.content {
                    UserContent::Text(t) => {
                        raw_full.push_str(t);
                        text = strip_page_context(t);
                    }
                    UserContent::Blocks(parts) => {
                        for p in parts {
                            match p {
                                Content::Text(t) => {
                                    if !raw_full.is_empty() {
                                        raw_full.push('\n');
                                    }
                                    raw_full.push_str(&t.text);
                                    let stripped = strip_page_context(&t.text);
                                    if !stripped.is_empty() {
                                        if !text.is_empty() {
                                            text.push('\n');
                                        }
                                        text.push_str(&stripped);
                                    }
                                }
                                Content::Image(img) => {
                                    has_image = true;
                                    let idx = images.len();
                                    images.push(json!({
                                        "index": idx,
                                        "mime_type": img.mime_type,
                                        "url": format!(
                                            "/api/v1/ai/workspace/sessions/{}/entries/{}/images/{}",
                                            session_id, m.base.id, idx
                                        ),
                                    }));
                                }
                                _ => {}
                            }
                        }
                    }
                }
                let context_tags = extract_user_context_tags(&raw_full);
                let attachments = extract_user_attachments(&raw_full);
                let mut obj = json!({
                    "id": m.base.id,
                    "role": "user",
                    "text": text,
                    "has_image": has_image,
                    "timestamp": m.base.timestamp,
                });
                if !images.is_empty() {
                    obj["images"] = Value::Array(images);
                }
                if !attachments.is_empty() {
                    obj["attachments"] = Value::Array(attachments);
                }
                if !context_tags.is_empty() {
                    obj["context_tags"] = Value::Array(context_tags);
                }
                Some(obj)
            }
            AgentMessage::Assistant(a) => {
                let mut text = String::new();
                let mut thinking = String::new();
                let mut tool_calls = Vec::new();
                for block in &a.content {
                    match block {
                        Content::Text(t) => text.push_str(&t.text),
                        Content::Thinking(th) => thinking.push_str(&th.thinking),
                        Content::ToolCall(tc) => tool_calls.push(json!({
                            "id": tc.id,
                            "name": tc.name,
                            "arguments": tc.arguments,
                        })),
                        _ => {}
                    }
                }
                Some(json!({
                    "id": m.base.id,
                    "role": "assistant",
                    "text": text,
                    "thinking": thinking,
                    "tool_calls": tool_calls,
                    "timestamp": m.base.timestamp,
                    "usage": {
                        "input": a.usage.input,
                        "output": a.usage.output,
                        "context_tokens": a.usage.context_tokens(),
                        "total_tokens": a.usage.total_tokens,
                    }
                }))
            }
            AgentMessage::ToolResult(tr) => {
                let txt = tr
                    .content
                    .iter()
                    .filter_map(|c| match c {
                        Content::Text(t) => Some(t.text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                Some(json!({
                    "id": m.base.id,
                    "role": "tool",
                    "tool_call_id": tr.tool_call_id,
                    "tool_name": tr.tool_name,
                    "is_error": tr.is_error,
                    "text": txt.chars().take(TOOL_PREVIEW_MAX_CHARS).collect::<String>(),
                    "details": tr.details.as_ref().map(budget::strip_internal_details),
                    "timestamp": m.base.timestamp,
                }))
            }
            AgentMessage::Custom(_) => {
                let cd = rpi_harness::messages::custom_data(&m.message)?;
                if cd.custom_type != "subagent_message" {
                    return None;
                }
                let mut details = cd.details?;
                if let Some(obj) = details.as_object_mut() {
                    obj.remove("subagent_trace");
                }
                let text = details
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                Some(json!({
                    "id": m.base.id,
                    "role": "subagent_message",
                    "text": text,
                    "data": details,
                    "timestamp": m.base.timestamp,
                }))
            }
        },
        Entry::Custom(c) if c.custom_type == "platform_action" => Some(json!({
            "id": c.base.id,
            "role": "platform_action",
            "text": c.data.as_ref().and_then(|d| d.get("summary").and_then(Value::as_str)).unwrap_or(""),
            "data": c.data,
            "timestamp": c.base.timestamp,
        })),
        Entry::Compaction(c) => Some(json!({
            "id": c.base.id,
            "role": "compaction",
            "text": c.summary,
            "data": { "tokens_before": c.tokens_before },
            "timestamp": c.base.timestamp,
        })),
        _ => None,
    }
}
