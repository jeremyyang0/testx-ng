use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use base64::engine::general_purpose::STANDARD as B64_STD;
use base64::Engine as _;
use chrono::Utc;
use regex::Regex;
use rpi_agent::message::AgentMessage;
use rpi_ai::types::{Content, ThinkingLevel, UserContent, UserMessage, UserRole};
use rpi_harness::agent_harness::{AgentHarness, AgentLane, CompactionOutcome};
use rpi_harness::session::session::Session;
use rpi_harness::session::types::{Entry, ForkOptions, SessionStorage};
use rpi_harness::types::AgentHarnessOptions;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::domain::{AiSessionRecord, RequestIdentity};
use crate::session_store::DbSessionStorage;
use crate::workspace::projection::{
    count_display_messages_up_to_leaf, project_session_view, rewrite_urls_for_public_share,
};
use crate::workspace::prompt::{
    build_compaction_settings, build_entry_projectors, build_gateway_provider, build_rpi_model,
    compute_context_usage, extract_user_text,
};
use crate::workspace::subagent_bridge::merge_subagent_runs_maps;
use crate::workspace::WorkspaceOrchestrator;

impl WorkspaceOrchestrator {
    pub async fn get_session_detail(
        &self,
        session: &AiSessionRecord,
        ident: &RequestIdentity,
    ) -> Result<Value, String> {
        let auth = ident.delegated_auth.as_deref();
        let storage = self.load_session_storage_for_read(session).await?;

        let (messages, tree_nodes, active_leaf, branch, persisted_subagent_runs) =
            project_session_view(&storage, &session.id).await?;
        let hub = self.hub_for(&session.id);
        let merged_subagent_runs =
            merge_subagent_runs_maps(persisted_subagent_runs, hub.subagent_runs.snapshot_map());

        // 结合当前会话绑定模型（或工作台默认模型）计算活跃上下文窗口占用，自动遵循最新压缩边界与过期工具结果
        let agent_cfg = self.store.get_agent_config().await.unwrap_or_default();
        let proj_model = match session.project_id.as_deref() {
            Some(pid) if !pid.is_empty() => self
                .store
                .get_project(pid)
                .await
                .ok()
                .and_then(|p| p.default_model_id),
            _ => None,
        };
        let requested_model = session
            .model_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or(proj_model.as_deref())
            .or(agent_cfg.default_model_id.as_deref());
        let context_window: u64 = self
            .gateway
            .resolve_chat_model(requested_model)
            .await
            .map(|m| m.context_window.max(4096) as u64)
            .unwrap_or(128_000);
        let context_usage = compute_context_usage(&branch, context_window);

        let audits: Value = {
            let raw = self
                .core_client
                .list_session_audits(auth, &session.id)
                .await
                .ok()
                .and_then(|v| v.get("items").cloned())
                .unwrap_or_else(|| json!([]));
            // 兜底过滤 Bypass 免审批直执行审计行（direct=true / entry_point=submit|execute），仅保留审批卡片记录
            if let Value::Array(items) = raw {
                let filtered: Vec<Value> = items
                    .into_iter()
                    .filter(|it| {
                        let req = it.get("request_data").and_then(Value::as_object);
                        let is_direct = req.is_some_and(|obj| {
                            obj.get("direct").and_then(Value::as_bool) == Some(true)
                                || matches!(
                                    obj.get("entry_point").and_then(Value::as_str),
                                    Some("submit" | "execute")
                                )
                        });
                        !is_direct
                    })
                    .collect();
                Value::Array(filtered)
            } else {
                raw
            }
        };

        let attachments = self
            .store
            .list_attachments(&session.user_id, &session.id)
            .await
            .unwrap_or_default();

        let running = hub.is_running();
        let run_base_message_count: Option<usize> = if running {
            match hub.run_base_leaf_id() {
                Some(base) => count_display_messages_up_to_leaf(&branch, &session.id, &base),
                None => Some(messages.len()),
            }
        } else {
            None
        };
        let evidences = self
            .collect_session_evidences(ident, &messages, &merged_subagent_runs)
            .await;
        let workspace_skills = self.ensure_workspace_skills(session, ident, false).await;
        Ok(json!({
            "session": session,
            "running": running,
            "run_started_at": if running { hub.run_started_at() } else { None },
            "run_base_message_count": run_base_message_count,
            "server_time_ms": Utc::now().timestamp_millis(),
            "tool_timings": hub.tool_timings_snapshot(),
            "subagent_runs": merged_subagent_runs,
            "evidences": evidences,
            "workspace_skills": workspace_skills,
            "pending_steers": hub.pending_steers_snapshot(),
            "pending_ui": hub.pending_ui_snapshot().await,
            "active_leaf_id": active_leaf,
            "context_usage": context_usage,
            "messages": messages,
            "tree": tree_nodes,
            "audits": audits,
            "cards": hub.cards_snapshot(),
            "attachments": attachments,
        }))
    }

    /// 聚合本会话全部可点击知识库证据（主会话工具结果 + 子 Agent 轨迹证据 + 对文中引用的 `#evidence:kb:doc:chunk` 实时权限校验补全）。
    async fn collect_session_evidences(
        &self,
        ident: &RequestIdentity,
        messages: &[Value],
        subagent_runs: &Value,
    ) -> Value {
        let mut map = serde_json::Map::new();
        let mut referenced_kb: Vec<(String, i32)> = Vec::new();
        let mut referenced_code: Vec<(String, String, usize, usize)> = Vec::new();

        // 1. 收集主会话工具结果中的证据与正文引用
        for m in messages {
            if m.get("role").and_then(Value::as_str) == Some("tool") {
                if let Some(arr) = m
                    .get("details")
                    .and_then(|d| d.get("evidences"))
                    .and_then(Value::as_array)
                {
                    for ev in arr {
                        if let Some(r) = ev.get("ref").and_then(Value::as_str) {
                            if !r.is_empty() {
                                map.insert(r.to_string(), ev.clone());
                            }
                        }
                    }
                }
            }
            if let Some(txt) = m.get("text").and_then(Value::as_str) {
                extract_kb_evidence_refs(txt, &mut referenced_kb);
                extract_code_evidence_refs(txt, &mut referenced_code);
            }
            if let Some(msg) = m
                .get("data")
                .and_then(|d| d.get("message"))
                .and_then(Value::as_str)
            {
                extract_kb_evidence_refs(msg, &mut referenced_kb);
                extract_code_evidence_refs(msg, &mut referenced_code);
            }
        }

        // 2. 收集子 Agent 轨迹中持久化的证据及子对话/汇报里的引用
        if let Some(runs_obj) = subagent_runs.as_object() {
            for run in runs_obj.values() {
                if let Some(arr) = run.get("evidences").and_then(Value::as_array) {
                    for ev in arr {
                        if let Some(r) = ev.get("ref").and_then(Value::as_str) {
                            if !r.is_empty() {
                                map.entry(r.to_string()).or_insert_with(|| ev.clone());
                            }
                        }
                    }
                }
                if let Some(blocks) = run.get("blocks").and_then(Value::as_array) {
                    for blk in blocks {
                        if let Some(txt) = blk.get("text").and_then(Value::as_str) {
                            extract_kb_evidence_refs(txt, &mut referenced_kb);
                            extract_code_evidence_refs(txt, &mut referenced_code);
                        }
                    }
                }
                if let Some(fb) = run.get("fallback_text").and_then(Value::as_str) {
                    extract_kb_evidence_refs(fb, &mut referenced_kb);
                    extract_code_evidence_refs(fb, &mut referenced_code);
                }
            }
        }

        // 3. 对仍缺席的 `kb:<doc_id>:<chunk_index>` 引用（如历史子 Agent 会话或压缩后旧消息）按权限校验并补全
        let missing: Vec<(String, i32)> = referenced_kb
            .into_iter()
            .filter(|(doc_id, cidx)| {
                let key = format!("kb:{doc_id}:{cidx}");
                !map.contains_key(&key)
            })
            .collect();
        if !missing.is_empty() {
            let hydrated = self.knowledge.resolve_evidence_refs(ident, &missing).await;
            for (k, v) in hydrated {
                map.entry(k).or_insert(v);
            }
        }

        // 4. 对仍缺席的 `code:<kb_id>:<path>#L<start>-L<end>` 代码证据按权限与子目录边界校验并补全
        let missing_code: Vec<(String, String, usize, usize)> = referenced_code
            .into_iter()
            .filter(|(kb_id, path, ls, le)| {
                let key = crate::knowledge::domain::make_code_evidence_ref(kb_id, path, *ls, *le);
                !map.contains_key(&key)
            })
            .collect();
        if !missing_code.is_empty() {
            let hydrated = self
                .knowledge
                .resolve_code_evidence_refs(ident, &missing_code)
                .await;
            for (k, v) in hydrated {
                map.entry(k).or_insert(v);
            }
        }

        Value::Object(map)
    }

    /// 构造免鉴权公开分享只读视图：
    /// - 仅暴露激活主分支对话消息、截图/图表/可下载文件卡片与基础会话信息（不泄露内部 user_id / 审批编辑入口）；
    /// - 将用户图片、测试机截屏与生成文件下载 URL 统一重写为绑定当前 `share_token` 的免鉴权公开路径。
    pub async fn get_shared_session_view(
        &self,
        session: &AiSessionRecord,
        share_token: &str,
    ) -> Result<Value, String> {
        let storage = self
            .load_session_storage_for_read(session)
            .await
            .map_err(|e| format!("加载分享会话失败: {e}"))?;

        let (mut messages, _, _, _, persisted_subagent_runs) =
            project_session_view(&storage, &session.id).await?;
        let agent_cfg = self.store.get_agent_config().await.unwrap_or_default();
        let model_name = match session.model_id.as_deref() {
            Some(mid) if !mid.trim().is_empty() => {
                self.store.get_model(mid).await.ok().map(|m| m.name)
            }
            _ => None,
        };

        for msg in &mut messages {
            rewrite_urls_for_public_share(msg, &session.id, share_token);
        }

        let hub = self.hub_for(&session.id);
        let mut subagent_runs =
            merge_subagent_runs_maps(persisted_subagent_runs, hub.subagent_runs.snapshot_map());
        rewrite_urls_for_public_share(&mut subagent_runs, &session.id, share_token);
        let mut cards = hub.cards_snapshot();
        for card in &mut cards {
            rewrite_urls_for_public_share(card, &session.id, share_token);
        }

        Ok(json!({
            "read_only": true,
            "share_token": share_token,
            "export_url": format!("/api/v1/ai/public/shares/{share_token}/export"),
            "session": {
                "id": session.id,
                "title": session.title,
                "username": session.username,
                "agent_name": if agent_cfg.name.trim().is_empty() { "小测" } else { agent_cfg.name.trim() },
                "model_name": model_name,
                "thinking_level": session.thinking_level,
                "target_machine_code": session.target_machine_code,
                "target_work_dir": session.target_work_dir,
                "message_count": session.message_count,
                "shared_at": session.shared_at,
                "created_at": session.created_at,
                "updated_at": session.updated_at,
            },
            "running": hub.is_running(),
            "subagent_runs": subagent_runs,
            "messages": messages,
            "cards": cards,
        }))
    }

    pub async fn steer(&self, session_id: &str, text: &str) -> Result<Value, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("引导内容不能为空".to_string());
        }
        let hub = self.hub_for(session_id);
        let harness = {
            let guard = hub.active_harness.lock().await;
            guard.clone()
        };
        let Some(harness) = harness else {
            return Ok(json!({
                "ok": false,
                "steered": false,
                "reason": "当前回复已结束",
            }));
        };
        match harness
            .steer(AgentMessage::User(UserMessage {
                role: UserRole,
                content: UserContent::Text(trimmed.to_string()),
                timestamp: Utc::now().timestamp_millis(),
            }))
            .await
        {
            Ok(res) => {
                hub.push_pending_steer(res.entry_id.clone(), trimmed.to_string());
                hub.emit(
                    "steer_enqueued",
                    json!({ "entry_id": res.entry_id, "text": trimmed }),
                );
                Ok(json!({
                    "ok": true,
                    "steered": true,
                    "entry_id": res.entry_id,
                }))
            }
            Err(_) => Ok(json!({
                "ok": false,
                "steered": false,
                "reason": "当前回复已结束",
            })),
        }
    }

    pub async fn abort(&self, session_id: &str) -> Result<Value, String> {
        let hub = self.hub_for(session_id);
        // 级联取消所有后台子 Agent 并清空未消费的邮箱通知，防止中止后再次自动唤醒
        hub.cancel_all_subagents();
        // 清理所有挂起的 ask_user 通道
        let drained: Vec<String> = {
            let mut map = hub.pending_ui.lock().await;
            map.drain().map(|(k, _)| k).collect()
        };
        for req_id in drained {
            hub.emit(
                "ui_resolved",
                json!({ "request_id": req_id, "cancelled": true }),
            );
        }

        let harness = hub.active_harness.lock().await.clone();
        if let Some(h) = harness {
            let aborted = h.abort().await.map_err(|e| format!("中止执行失败: {e}"))?;
            let reclaimed: Vec<String> = aborted
                .steer
                .into_iter()
                .chain(aborted.follow_up)
                .filter_map(|m| extract_user_text(&m))
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            hub.clear_pending_steers();
            hub.emit("aborted", json!({ "reclaimed_steer": reclaimed }));
            return Ok(json!({ "ok": true, "reclaimed_steer": reclaimed }));
        }
        hub.clear_pending_steers();
        Ok(json!({ "ok": true, "reclaimed_steer": [] }))
    }

    pub async fn respond_ui(
        &self,
        session_id: &str,
        request_id: &str,
        answer: Value,
    ) -> Result<Value, String> {
        let hub = self.hub_for(session_id);
        let (_, tx) = hub
            .pending_ui
            .lock()
            .await
            .remove(request_id)
            .ok_or_else(|| "未找到对应的等待确认卡片或已超时取消".to_string())?;
        tx.send(answer)
            .map_err(|_| "该询问卡片已失效".to_string())?;
        Ok(json!({ "ok": true, "request_id": request_id }))
    }

    /// 审批卡片确认/取消后写入 `platform_action` 自定义条目，供下一轮对话自动投影到上下文。
    /// 若会话当前正在运行，直接写入共享的活跃 `DbSessionStorage`（同锁串行），杜绝运行结束或后续刷盘覆盖丢失审批结果。
    pub async fn append_platform_action(
        &self,
        session: &AiSessionRecord,
        payload: Value,
    ) -> Result<(), String> {
        let hub = self.hub_for(&session.id);
        let active_storage = hub.active_storage.lock().await.clone();
        if let Some(shared) = active_storage {
            let rpi_session = Session::new(shared, None);
            rpi_session
                .append_custom_entry("platform_action", Some(payload.clone()))
                .await
                .map_err(|e| format!("写入审批结果条目失败: {e}"))?;
        } else {
            let storage = DbSessionStorage::load_or_new_with_lock(
                Arc::clone(&self.store),
                &session.id,
                session.created_at.timestamp_millis(),
                Arc::clone(&hub.storage_mu),
            )
            .await
            .map_err(|e| format!("加载会话失败: {e}"))?;
            let rpi_session = Session::new(Arc::new(storage), None);
            rpi_session
                .append_custom_entry("platform_action", Some(payload.clone()))
                .await
                .map_err(|e| format!("写入审批结果条目失败: {e}"))?;
        }
        hub.emit("action_updated", payload);
        Ok(())
    }

    pub async fn rewind_session(
        &self,
        session: &AiSessionRecord,
        entry_id: Option<&str>,
    ) -> Result<Value, String> {
        let hub = self.hub_for(&session.id);
        if hub
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("运行中不允许回溯，请先中止当前对话".to_string());
        }
        let res = async {
            let storage = DbSessionStorage::load_or_new_with_lock(
                Arc::clone(&self.store),
                &session.id,
                session.created_at.timestamp_millis(),
                Arc::clone(&hub.storage_mu),
            )
            .await
            .map_err(|e| format!("加载会话失败: {e}"))?;
            storage
                .move_lane("main", entry_id)
                .await
                .map_err(|e| format!("回溯到目标节点失败: {e}"))?;
            Ok(json!({ "ok": true, "active_leaf_id": entry_id }))
        }
        .await;
        hub.running.store(false, Ordering::SeqCst);
        res
    }

    pub async fn fork_session(
        &self,
        source: &AiSessionRecord,
        entry_id: Option<String>,
        new_title: Option<String>,
    ) -> Result<AiSessionRecord, String> {
        let storage = self
            .load_session_storage_for_read(source)
            .await
            .map_err(|e| format!("加载源会话失败: {e}"))?;

        let new_id = Uuid::new_v4().to_string();
        let title = new_title
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("{} (分支)", source.title));
        let created = self
            .store
            .upsert_session(AiSessionRecord {
                id: new_id.clone(),
                user_id: source.user_id.clone(),
                username: source.username.clone(),
                project_id: source.project_id.clone(),
                title,
                model_id: source.model_id.clone(),
                thinking_level: source.thinking_level.clone(),
                permission_mode: source.permission_mode.clone(),
                target_machine_code: source.target_machine_code.clone(),
                target_work_dir: source.target_work_dir.clone(),
                parent_session_id: Some(source.id.clone()),
                is_archived: false,
                share_token: None,
                shared_at: None,
                last_seq: 0,
                message_count: source.message_count,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            })
            .await
            .map_err(|e| format!("创建分叉会话失败: {e}"))?;

        let opts = match entry_id {
            Some(eid) if !eid.trim().is_empty() => ForkOptions::Branch {
                entry_id: Some(eid),
                position: None,
            },
            _ => ForkOptions::Tree,
        };
        let _ = storage
            .fork_to_session(&new_id, &opts)
            .await
            .map_err(|e| format!("复制会话分支历史失败: {e}"))?;

        // 分叉/克隆会话复制目标机器与工作目录绑定时，同步复制内存态临时目录技能快照（保持独立可变）
        if created.target_machine_code.is_some() && created.target_work_dir.is_some() {
            let src_snap = self.hub_for(&source.id).workspace_skills_snapshot().await;
            if src_snap.scanned {
                self.hub_for(&new_id).set_workspace_skills(src_snap).await;
            }
        }

        Ok(created)
    }

    pub async fn compact_session(
        &self,
        session: &AiSessionRecord,
        ident: &RequestIdentity,
        custom_instructions: Option<&str>,
    ) -> Result<Value, String> {
        let hub = self.hub_for(&session.id);
        if hub
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("当前会话正在运行中，无法执行上下文压缩".to_string());
        }

        let res = async {
            let storage = {
                let _lock = hub.storage_mu.lock().await;
                let loaded = DbSessionStorage::load_or_new_with_lock(
                    Arc::clone(&self.store),
                    &session.id,
                    session.created_at.timestamp_millis(),
                    Arc::clone(&hub.storage_mu),
                )
                .await
                .map_err(|e| format!("加载会话失败: {e}"))?;
                let shared = Arc::new(loaded);
                *hub.active_storage.lock().await = Some(Arc::clone(&shared));
                shared
            };
            let has_existing = storage.history_revision().await.unwrap_or(0) > 0;
            if !has_existing {
                return Ok((
                    None,
                    json!({
                        "ok": true,
                        "status": "declined",
                        "message": "当前会话暂无可压缩的历史消息"
                    }),
                ));
            }
            let agent_cfg = self.store.get_agent_config().await.unwrap_or_default();
            let requested_model = session
                .model_id
                .as_deref()
                .or(agent_cfg.default_model_id.as_deref());
            let model_rec = self.gateway.resolve_chat_model(requested_model).await?;
            let rpi_model = build_rpi_model(&model_rec, &self.gateway_base_url);
            let provider = build_gateway_provider(
                &model_rec,
                rpi_model.clone(),
                &self.internal_token,
                ident,
                session,
                "off",
            )?;
            let rpi_session = Session::new(storage, None);
            let opts = AgentHarnessOptions {
                compaction: build_compaction_settings(rpi_model.context_window),
                model: rpi_model,
                thinking_level: ThinkingLevel::Off,
                session: rpi_session,
                allow_existing_session: true,
                models: vec![provider],
                entry_projectors: build_entry_projectors(),
                ..Default::default()
            };

            let harness = AgentHarness::create(opts)
                .await
                .map_err(|e| format!("创建压缩引擎失败: {e}"))?;
            let result = harness
                .compact(custom_instructions)
                .await
                .map_err(|e| format!("执行上下文压缩失败: {e:?}"))?;

            match result.outcome {
                CompactionOutcome::Completed { leaf_id, entry } => {
                    let summary = match &entry {
                        Entry::Compaction(c) => c.summary.clone(),
                        _ => String::new(),
                    };
                    Ok((
                        Some(json!({ "leaf_id": leaf_id, "summary": summary })),
                        json!({
                            "ok": true,
                            "status": "completed",
                            "leaf_id": leaf_id,
                            "summary": summary,
                            "message": "已完成上下文压缩，旧轮次已整理为摘要"
                        }),
                    ))
                }
                CompactionOutcome::Declined { leaf_id } => Ok((
                    None,
                    json!({
                        "ok": true,
                        "status": "declined",
                        "leaf_id": leaf_id,
                        "message": "当前上下文较短，无需压缩"
                    }),
                )),
                CompactionOutcome::Aborted { leaf_id } => Ok((
                    None,
                    json!({
                        "ok": false,
                        "status": "aborted",
                        "leaf_id": leaf_id,
                        "message": "压缩已中止"
                    }),
                )),
                CompactionOutcome::Failed { error, .. } => {
                    Err(format!("压缩失败: {}", error.message))
                }
            }
        }
        .await;

        hub.active_storage.lock().await.take();
        hub.running.store(false, Ordering::SeqCst);
        match res {
            Ok((compacted_ev, body)) => {
                if let Some(ev) = compacted_ev {
                    hub.emit("session_compacted", ev);
                }
                Ok(body)
            }
            Err(e) => Err(e),
        }
    }

    pub async fn read_entry_image(
        &self,
        session: &AiSessionRecord,
        entry_id: &str,
        image_index: usize,
    ) -> Result<(String, Vec<u8>), String> {
        let storage = self.load_session_storage_for_read(session).await?;
        let state = storage.snapshot_state();
        let all_entries = state
            .find_entries(&rpi_harness::session::types::EntryQuery::default())
            .unwrap_or_default();
        let entry = all_entries
            .into_iter()
            .find(|e| e.id() == entry_id)
            .ok_or_else(|| "未找到对应的会话消息".to_string())?;
        let Entry::Message(m) = entry else {
            return Err("该节点不含图片内容".to_string());
        };
        let mut imgs: Vec<(&str, &str)> = Vec::new();
        match &m.message {
            AgentMessage::User(u) => {
                if let UserContent::Blocks(parts) = &u.content {
                    for p in parts {
                        if let Content::Image(img) = p {
                            imgs.push((img.mime_type.as_str(), img.data.as_ref()));
                        }
                    }
                }
            }
            AgentMessage::ToolResult(tr) => {
                for p in &tr.content {
                    if let Content::Image(img) = p {
                        imgs.push((img.mime_type.as_str(), img.data.as_ref()));
                    }
                }
            }
            _ => {}
        }
        let (mime, b64) = imgs
            .get(image_index)
            .copied()
            .ok_or_else(|| "未找到对应索引的图片".to_string())?;
        let bytes = B64_STD
            .decode(b64)
            .map_err(|e| format!("解码图片数据失败: {e}"))?;
        Ok((mime.to_string(), bytes))
    }

    pub async fn export_markdown(&self, session: &AiSessionRecord) -> Result<String, String> {
        let storage = self.load_session_storage_for_read(session).await?;
        let (messages, _, _, _, _) = project_session_view(&storage, &session.id).await?;
        let mut md = format!("# {}\n\n> 会话 ID: `{}`\n\n", session.title, session.id);
        for msg in messages {
            let role = msg["role"].as_str().unwrap_or("unknown");
            let label = match role {
                "user" => "## 用户".to_string(),
                "assistant" => "## 小测".to_string(),
                "platform_action" => "## 平台操作结果".to_string(),
                "subagent_message" => {
                    let sender = msg["data"]["role"].as_str().unwrap_or("子 Agent");
                    format!("### 来自 {sender} 的消息")
                }
                "tool" => "### 工具调用结果".to_string(),
                _ => "## 记录".to_string(),
            };
            md.push_str(&label);
            md.push_str("\n\n");
            if let Some(thinking) = msg["thinking"].as_str().filter(|s| !s.is_empty()) {
                md.push_str("<details><summary>思考过程</summary>\n\n");
                md.push_str(thinking);
                md.push_str("\n\n</details>\n\n");
            }
            if let Some(text) = msg["text"].as_str() {
                md.push_str(text);
                md.push_str("\n\n");
            }
        }
        Ok(md)
    }
}

/// 从 Markdown 正文中提取 `#evidence:kb:<doc_id>:<chunk_index>` 知识库证据引用（保序去重）。
pub(super) fn extract_kb_evidence_refs(text: &str, out: &mut Vec<(String, i32)>) {
    if !text.contains("#evidence:kb:") {
        return;
    }
    static RE_KB_EVIDENCE: OnceLock<Regex> = OnceLock::new();
    let re = RE_KB_EVIDENCE.get_or_init(|| {
        Regex::new(r"#evidence:kb:([0-9a-fA-F-]+):(\d+)").expect("valid kb evidence regex")
    });
    for caps in re.captures_iter(text) {
        let doc_id = caps[1].to_string();
        if let Ok(cidx) = caps[2].parse::<i32>() {
            if cidx > 0 && !out.iter().any(|(d, i)| *i == cidx && d == &doc_id) {
                out.push((doc_id, cidx));
            }
        }
    }
}

/// 从 Markdown 正文中提取 `#evidence:code:<kb_id>:<path>#L<start>-L<end>` 代码知识库源码证据引用（保序去重）。
pub(super) fn extract_code_evidence_refs(
    text: &str,
    out: &mut Vec<(String, String, usize, usize)>,
) {
    if !text.contains("#evidence:code:") {
        return;
    }
    static RE_CODE_EVIDENCE: OnceLock<Regex> = OnceLock::new();
    let re = RE_CODE_EVIDENCE.get_or_init(|| {
        Regex::new(r"#evidence:code:([0-9a-fA-F-]+):([^)\s#]+)#L(\d+)(?:-L?(\d+))?")
            .expect("valid code evidence regex")
    });
    for caps in re.captures_iter(text) {
        let kb_id = caps[1].to_string();
        let path = caps[2].to_string();
        let ls = caps[3].parse::<usize>().unwrap_or(1).max(1);
        let le = caps
            .get(4)
            .and_then(|m| m.as_str().parse::<usize>().ok())
            .unwrap_or(ls)
            .max(ls);
        if !out
            .iter()
            .any(|(k, p, s, e)| k == &kb_id && p == &path && *s == ls && *e == le)
        {
            out.push((kb_id, path, ls, le));
        }
    }
}
