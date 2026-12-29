use std::sync::atomic::Ordering;
use std::sync::Arc;

use rpi_agent::events::AgentEvent;
use rpi_agent::types::AgentToolResult;
use serde_json::json;

use super::hub::{HubEmitter, SessionHub};
use super::projection::{
    count_display_messages_up_to_leaf, extract_user_attachments, extract_user_context_tags,
    strip_page_context,
};
use super::prompt::{build_compaction_settings, build_system_prompt};

#[test]
fn strip_and_extract_context_mentions_and_knowledge_scope() {
    let raw = r#"<testx-page-context>
{"route":"/agent"}
</testx-page-context>

<testx-knowledge-scope>
{"kb_ids":["kb-1"],"labels":["知识库：研发规范","文件：output.md"]}
</testx-knowledge-scope>

<testx-context-mentions>
[{"kind":"project","id":"proj-1","label":"核心接口测试","subtitle":"pytest","route":"/project/management"},{"kind":"machine","id":"WIN-01","label":"测试机01 (WIN-01)","subtitle":"windows","route":"/test/machines"}]
</testx-context-mentions>

帮我排查一下这个机器上的失败原因"#;

    assert_eq!(strip_page_context(raw), "帮我排查一下这个机器上的失败原因");
    let tags = extract_user_context_tags(raw);
    assert_eq!(tags.len(), 4);
    assert_eq!(tags[0]["kind"], "knowledge");
    assert_eq!(tags[0]["label"], "知识库：研发规范");
    assert_eq!(tags[1]["label"], "文件：output.md");
    assert_eq!(tags[2]["kind"], "project");
    assert_eq!(tags[2]["id"], "proj-1");
    assert_eq!(tags[3]["kind"], "machine");
    assert_eq!(tags[3]["id"], "WIN-01");
}

#[test]
fn session_hub_scopes_initial_replay_and_tracks_steer_delivery() {
    let hub = SessionHub::new();

    // 回合 1 完成后的历史事件在空闲状态下不应被 after_seq=0 新连接重放
    hub.running.store(true, Ordering::SeqCst);
    hub.begin_run();
    hub.emit("text_delta", json!({ "delta": "old" }));
    hub.running.store(false, Ordering::SeqCst);
    hub.emit("run_completed", json!({}));

    let (idle_resync, idle_replay, _) = hub.subscribe(0);
    assert!(!idle_resync);
    assert!(idle_replay.is_empty());

    // 模拟服务端重启后客户端携旧 after_seq 重连，应触发 resync_required=true
    let (restart_resync, restart_replay, _) = hub.subscribe(9999);
    assert!(restart_resync);
    assert!(restart_replay.is_empty());

    // 回合 2 运行中：after_seq=0 仅重放回合 2 的事件，不含回合 1
    hub.running.store(true, Ordering::SeqCst);
    hub.begin_run();
    let seq_turn2 = hub.emit("agent_start", json!({}));
    hub.push_pending_steer("e-1".into(), "只回复总数即可".into());
    hub.emit(
        "steer_enqueued",
        json!({ "entry_id": "e-1", "text": "只回复总数即可" }),
    );

    let (active_resync, active_replay, _) = hub.subscribe(0);
    assert!(!active_resync);
    assert_eq!(active_replay.len(), 2);
    assert_eq!(active_replay[0].seq, seq_turn2);
    assert_eq!(hub.pending_steers_snapshot().len(), 1);

    // 匹配消费 steer 后从 pending_steers 移除
    assert_eq!(
        hub.take_matching_steer("  只回复总数即可 "),
        Some(("e-1".to_string(), "只回复总数即可".to_string()))
    );
    assert!(hub.pending_steers_snapshot().is_empty());
    assert!(hub.take_matching_steer("只回复总数即可").is_none());
}

#[test]
fn adaptive_compaction_settings_scale_with_context_window() {
    let s200k = build_compaction_settings(200_000);
    assert!(s200k.enabled);
    assert_eq!(s200k.reserve_tokens, 44_000);
    assert_eq!(s200k.keep_recent_tokens, 24_000);

    let s128k = build_compaction_settings(128_000);
    assert_eq!(s128k.reserve_tokens, 28_160);
    assert_eq!(s128k.keep_recent_tokens, 15_360);

    let s64k = build_compaction_settings(64_000);
    assert_eq!(s64k.reserve_tokens, 16_384);
    assert_eq!(s64k.keep_recent_tokens, 8_192);

    let s8k = build_compaction_settings(8_192);
    assert_eq!(s8k.reserve_tokens, 4_096);
    assert!(s8k.keep_recent_tokens <= 2_730);
}

#[test]
fn hub_emitter_includes_preview_in_tool_end_and_update() {
    let hub = Arc::new(SessionHub::new());
    hub.running.store(true, Ordering::SeqCst);
    hub.begin_run();
    let emitter = HubEmitter {
        hub: Arc::clone(&hub),
    };

    let partial = AgentToolResult::text("partial line 1\npartial line 2");
    emitter.forward(&AgentEvent::ToolExecutionUpdate {
        tool_call_id: "tc-1".into(),
        tool_name: "capability_invoke".into(),
        args: json!({ "command_id": "execution.logs" }),
        partial_result: Arc::new(partial),
    });

    let final_res = AgentToolResult::text("final tool output");
    emitter.forward(&AgentEvent::ToolExecutionEnd {
        tool_call_id: "tc-1".into(),
        tool_name: "capability_invoke".into(),
        result: final_res,
        is_error: false,
    });

    let (_, events, _) = hub.subscribe(0);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].event, "tool_update");
    assert_eq!(events[0].data["preview"], "partial line 1\npartial line 2");
    assert_eq!(events[1].event, "tool_end");
    assert_eq!(events[1].data["tool_call_id"], "tc-1");
    assert_eq!(events[1].data["preview"], "final tool output");
    assert_eq!(events[1].data["is_error"], false);
}

#[test]
fn session_hub_records_tool_timings_and_run_elapsed_snapshot() {
    let hub = Arc::new(SessionHub::new());
    hub.running.store(true, Ordering::SeqCst);
    hub.begin_run();
    let emitter = HubEmitter {
        hub: Arc::clone(&hub),
    };

    let start = hub.run_started_at().expect("run_started_at should be set");
    assert!(start > 0);

    emitter.forward(&AgentEvent::ToolExecutionStart {
        tool_call_id: "tc-timing".into(),
        tool_name: "capability_invoke".into(),
        args: json!({ "command_id": "machines.list" }),
    });
    emitter.forward(&AgentEvent::ToolExecutionEnd {
        tool_call_id: "tc-timing".into(),
        tool_name: "capability_invoke".into(),
        result: AgentToolResult::text("ok"),
        is_error: false,
    });

    let timings = hub.tool_timings_snapshot();
    let rec = &timings["tc-timing"];
    assert!(rec["started_at"].as_i64().unwrap() > 0);
    assert!(rec["ended_at"].as_i64().unwrap() >= rec["started_at"].as_i64().unwrap());
    assert!(rec["duration_ms"].as_i64().unwrap() >= 0);

    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let snap = rt.block_on(hub.state_snapshot(false));
    assert_eq!(snap["running"], true);
    assert_eq!(snap["run_started_at"], start);
    assert!(snap["server_time_ms"].as_i64().unwrap() >= start);
    assert_eq!(
        snap["tool_timings"]["tc-timing"]["started_at"],
        rec["started_at"]
    );

    let dur = hub.end_run();
    assert!(dur.is_some());
    assert!(hub.run_started_at().is_none());
    assert!(!hub.is_running());

    let snap_after = rt.block_on(hub.state_snapshot(false));
    assert_eq!(snap_after["running"], false);
    assert!(snap_after["run_started_at"].is_null());
    // 已完成工具的耗时在当前会话内继续保留，供切回页面后展示
    assert_eq!(
        snap_after["tool_timings"]["tc-timing"]["duration_ms"],
        rec["duration_ms"]
    );
}

#[test]
fn build_system_prompt_injects_target_machine_and_workdir_binding() {
    let cfg = crate::domain::WorkspaceAgentConfig::default();
    let p_platform = build_system_prompt(&cfg, None, &[], &[], "request_review", None, None);
    assert!(!p_platform.contains("当前会话绑定的目标测试机环境"));

    let p_machine = build_system_prompt(
        &cfg,
        None,
        &[],
        &[],
        "bypass",
        Some("WIN-01"),
        Some("F:\\Code\\PzAuto"),
    );
    assert!(p_machine.contains("当前会话绑定的目标测试机环境"));
    assert!(p_machine.contains("WIN-01"));
    assert!(p_machine.contains("F:\\Code\\PzAuto"));
}

#[test]
fn default_agent_config_uses_500_turns_and_3600s_timeout() {
    let cfg = crate::domain::WorkspaceAgentConfig::default();
    assert_eq!(cfg.max_tool_turns, 500);
    assert_eq!(cfg.tool_timeout_secs, 3600);
}

#[test]
fn session_hub_tracks_run_base_leaf_and_counts_pre_run_messages() {
    use rpi_agent::message::AgentMessage;
    use rpi_ai::types::{UserContent, UserMessage, UserRole};
    use rpi_harness::session::types::{CustomEntry, Entry, EntryBase, MessageEntry};

    let hub = SessionHub::new();
    assert!(hub.run_base_leaf_id().is_none());

    hub.running.store(true, Ordering::SeqCst);
    hub.begin_run();
    assert!(hub.run_base_leaf_id().is_none());

    hub.set_run_base_leaf_id_if_unset("e-trace".to_string());
    // 同一 run 内二次调用不覆盖首个边界
    hub.set_run_base_leaf_id_if_unset("e-later".to_string());
    assert_eq!(hub.run_base_leaf_id().as_deref(), Some("e-trace"));

    let make_user = |id: &str, text: &str| {
        Entry::Message(MessageEntry {
            base: EntryBase {
                entry_type: "message".to_string(),
                id: id.to_string(),
                parent_id: None,
                seq: 0,
                timestamp: 1,
            },
            message: AgentMessage::User(UserMessage {
                role: UserRole,
                content: UserContent::Text(text.to_string()),
                timestamp: 1,
            }),
            terminate: None,
        })
    };
    let branch = vec![
        make_user("e-1", "上一轮提问"),
        Entry::Custom(CustomEntry {
            base: EntryBase {
                entry_type: "custom".to_string(),
                id: "e-trace".to_string(),
                parent_id: Some("e-1".to_string()),
                seq: 1,
                timestamp: 2,
            },
            custom_type: "subagent_trace_update".to_string(),
            data: Some(json!({ "tool_call_id": "tc-1" })),
        }),
        make_user("e-2", "本轮提问"),
    ];

    // 即使 run_base_leaf_id 指向非展示条目（如 subagent_trace_update），仍准确统计其前的展示消息数
    assert_eq!(
        count_display_messages_up_to_leaf(&branch, "s-1", "e-trace"),
        Some(1)
    );
    assert_eq!(
        count_display_messages_up_to_leaf(&branch, "s-1", ""),
        Some(0)
    );
    assert_eq!(
        count_display_messages_up_to_leaf(&branch, "s-1", "missing"),
        None
    );

    hub.end_run();
    assert!(hub.run_base_leaf_id().is_none());
}

#[test]
fn extract_kb_evidence_refs_parses_unique_doc_and_chunk_pairs() {
    let mut refs = Vec::new();
    super::session_ops::extract_kb_evidence_refs(
        "结论见 [output.md](#evidence:kb:30c19765-695b-4858-a44f-5d31ed51bd69:1495) 与 [output.md](#evidence:kb:30c19765-695b-4858-a44f-5d31ed51bd69:1508)，重复引用 [output.md](#evidence:kb:30c19765-695b-4858-a44f-5d31ed51bd69:1495) 和无效 [x](#evidence:kb:bad:0) 应去重忽略。",
        &mut refs,
    );
    assert_eq!(
        refs,
        vec![
            ("30c19765-695b-4858-a44f-5d31ed51bd69".to_string(), 1495),
            ("30c19765-695b-4858-a44f-5d31ed51bd69".to_string(), 1508),
        ]
    );
}

#[test]
fn extract_and_strip_user_text_attachments() {
    let raw = "请帮我分析这两份报告\n\n[随消息附带的文本/文档附件]\n\
- 附件 `report (final).html` (attachment_id=att-001, kind=text, 4096B)，大文件优先用 `grep_attachment` / `query_attachment_json` 定位，必要时用 `read_attachment` 分页阅读。预览：<html>\n<body>hi</body>\n\
- 附件 `failures.csv` (attachment_id=att-002, kind=document, 1280B)，大文件优先用 `grep_attachment` / `query_attachment_json` 定位，必要时用 `read_attachment` 分页阅读。预览：case,status";

    assert_eq!(strip_page_context(raw), "请帮我分析这两份报告");
    let atts = extract_user_attachments(raw);
    assert_eq!(atts.len(), 2);
    assert_eq!(atts[0]["attachment_id"], "att-001");
    assert_eq!(atts[0]["filename"], "report (final).html");
    assert_eq!(atts[0]["kind"], "text");
    assert_eq!(atts[0]["size_bytes"], 4096);
    assert_eq!(
        atts[0]["content_url"],
        "/api/v1/ai/workspace/attachments/att-001/content"
    );
    assert_eq!(
        atts[0]["download_url"],
        "/api/v1/ai/workspace/attachments/att-001/content?download=1"
    );
    assert_eq!(atts[1]["attachment_id"], "att-002");
    assert_eq!(atts[1]["filename"], "failures.csv");
    assert_eq!(atts[1]["kind"], "document");
    assert_eq!(atts[1]["size_bytes"], 1280);

    // 不含真实附件条目的普通文本不应被误裁
    let plain = "正文提及 [随消息附带的文本/文档附件] 字样但不含附件条目";
    assert_eq!(strip_page_context(plain), plain);
    assert!(extract_user_attachments(plain).is_empty());
}

#[test]
fn build_system_prompt_includes_machine_file_link_and_html_report_guidance() {
    let cfg = crate::domain::WorkspaceAgentConfig::default();
    let prompt = build_system_prompt(&cfg, None, &[], &[], "bypass", Some("WIN-01"), None);
    assert!(prompt.contains("machine://<machine_code>/<path>"));
    assert!(prompt.contains("machine://WIN-01/"));
    assert!(prompt.contains(".html"));
}
