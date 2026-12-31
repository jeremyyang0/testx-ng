//! 智测工作台编排引擎（封装 `rpi-harness::AgentHarness` + 内存 SSE RingBuffer + PostgreSQL 会话树），
//! 按职责拆分为独立子模块：
//! - `hub`：`SessionHub` 实时事件流、工具耗时与子 Agent 邮箱状态
//! - `prompt`：模型/网关 Provider 构造、系统提示词组装、上下文压缩阈值与使用量估算
//! - `projection`：会话树分支投影、消息视图序列化、上下文标签解析与公开分享 URL 重写
//! - `subagent_bridge`：主/子 Agent 异步邮箱桥接与终态轨迹持久化
//! - `session_ops`：会话查询、引导/中止、审批写回、回溯/分叉/压缩与导出
//! - `tools`：内置平台/分析/附件/知识库/子 Agent 工具集
//! - `budget` / `subagent_trace`：上下文预算治理与子 Agent 实时轨迹存储

pub mod budget;
pub mod guardrail;
mod hub;
mod projection;
mod prompt;
mod session_ops;
mod subagent_bridge;
pub mod subagent_trace;
#[cfg(test)]
mod tests;
pub mod tools;

pub use hub::{PendingUiMap, SessionHub, StreamEvent};
pub(crate) use prompt::{build_gateway_provider, build_rpi_model};
pub use prompt::build_compaction_settings;

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use rpi_agent::message::AgentMessage;
use rpi_agent::AgentTool;
use rpi_ai::types::{ImageContent, ImageContentType};
use rpi_harness::agent_harness::{AgentHarness, AgentLane, HarnessRunOutcome};
use rpi_harness::session::session::Session;
use rpi_harness::session::types::SessionStorage;
use rpi_harness::types::{AgentHarnessOptions, HarnessTool, ToolReplay};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::attachments::AttachmentService;
use crate::domain::{
    normalize_default_thinking_level, normalize_permission_mode, normalize_thinking_levels,
    AiSessionRecord, RequestIdentity, WorkspaceSkillsSnapshot, MAX_TOOL_TIMEOUT_SECS_UPPER,
    MAX_TOOL_TURNS_UPPER,
};
use crate::gateway::vision::compress_image_bytes;
use crate::gateway::ModelGateway;
use crate::knowledge::KnowledgeService;
use crate::mcp_client::RemoteMcpClient;
use crate::session_store::DbSessionStorage;
use crate::skills::{merge_active_skills, resolve_active_skills};
use crate::store::{AiStore, SessionPromptStartUpdate};
use crate::testx_client::TestXCoreClient;
use crate::workspace_skills::scan_workspace_skills;
use crate::workspace::hub::{HubEmitter, ParentRunProfile};
use crate::workspace::prompt::{
    build_entry_projectors, build_system_prompt, parse_thinking_level,
};
use crate::workspace::subagent_bridge::{
    build_subagent_custom_message, OrchestratorSubagentBridge,
};
use crate::workspace::tools::{
    AnalyticsMetaTool, AnalyticsQueryTool, AskUserTool, CapabilityDescribeTool,
    CapabilityInvokeTool, CapabilitySearchTool, CodeDiffTool, CodeEnterTool, CodeReadGuideTool,
    CodeReadTool, CodeSearchTool, CodeSymbolTool, CodeUiTool, CreateDownloadableFileTool,
    GrepAttachmentTool, KnowledgeCatalogTool, KnowledgeReadDocumentTool, KnowledgeReadImageTool,
    KnowledgeSearchTool, ListAttachmentsTool, LoadSkillTool, QueryAttachmentJsonTool,
    ReadAttachmentTool, SendMessageTool, SubagentMailboxBridge, SubagentTool, TimeoutAgentTool,
    ToolRuntimeContext,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ContextMention {
    /// 实体类型：project | task | machine | template | framework | hci_cluster
    pub kind: String,
    /// 实体主标识（如 project_id / task_id / machine_code / template_id / framework_name / cluster_id）
    pub id: String,
    /// 展示名称
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PromptRequest {
    pub text: String,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
    #[serde(default)]
    pub page_context: Option<Value>,
    #[serde(default)]
    pub knowledge_scope: Option<Value>,
    #[serde(default)]
    pub context_mentions: Vec<ContextMention>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub thinking_level: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub target_machine_code: Option<String>,
    #[serde(default)]
    pub target_work_dir: Option<String>,
}

pub struct WorkspaceOrchestrator {
    pub store: Arc<dyn AiStore>,
    pub gateway: Arc<ModelGateway>,
    pub core_client: TestXCoreClient,
    pub mcp_client: RemoteMcpClient,
    pub attachments: Arc<AttachmentService>,
    pub knowledge: Arc<KnowledgeService>,
    pub(super) gateway_base_url: String,
    pub(super) internal_token: String,
    hubs: StdMutex<HashMap<String, Arc<SessionHub>>>,
}

impl WorkspaceOrchestrator {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        store: Arc<dyn AiStore>,
        gateway: Arc<ModelGateway>,
        core_client: TestXCoreClient,
        attachments: Arc<AttachmentService>,
        knowledge: Arc<KnowledgeService>,
        gateway_base_url: String,
        internal_token: String,
    ) -> Self {
        Self {
            store,
            gateway,
            core_client,
            mcp_client: RemoteMcpClient::new(),
            attachments,
            knowledge,
            gateway_base_url: gateway_base_url.trim_end_matches('/').to_string(),
            internal_token,
            hubs: StdMutex::new(HashMap::new()),
        }
    }

    pub fn hub_for(&self, session_id: &str) -> Arc<SessionHub> {
        let mut guard = self.hubs.lock().unwrap();
        guard
            .entry(session_id.to_string())
            .or_insert_with(|| Arc::new(SessionHub::new()))
            .clone()
    }

    pub fn remove_hub(&self, session_id: &str) {
        if let Some(hub) = self.hubs.lock().unwrap().remove(session_id) {
            hub.cancel_all_subagents();
        }
    }

    /// 确保当前会话的临时工作目录技能索引与 `(target_machine_code, target_work_dir)` 同步。
    /// - 仅在同时绑定机器与工作目录时触发扫描，未指定工作目录或切回平台时自动清空内存态；
    /// - 同目标刷新时保留当前会话已关闭的目录技能偏好（剔除已不存在的 ID）。
    pub async fn ensure_workspace_skills(
        &self,
        session: &AiSessionRecord,
        ident: &RequestIdentity,
        force_refresh: bool,
    ) -> WorkspaceSkillsSnapshot {
        let hub = self.hub_for(&session.id);
        let mc_opt = session
            .target_machine_code
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let wd_opt = session
            .target_work_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let (Some(mc), Some(wd)) = (mc_opt, wd_opt) else {
            hub.clear_workspace_skills().await;
            return WorkspaceSkillsSnapshot::default();
        };

        let prev = hub.workspace_skills_snapshot().await;
        if !force_refresh && prev.matches_target(mc, wd) {
            return prev;
        }

        let mut fresh =
            scan_workspace_skills(&self.core_client, ident.delegated_auth.as_deref(), mc, wd).await;
        if prev.machine_code.as_deref() == Some(mc) && prev.work_dir.as_deref() == Some(wd) {
            let valid_ids: std::collections::HashSet<&str> =
                fresh.skills.iter().map(|s| s.id.as_str()).collect();
            fresh.disabled_skill_ids = prev
                .disabled_skill_ids
                .into_iter()
                .filter(|id| valid_ids.contains(id.as_str()))
                .collect();
        }
        hub.set_workspace_skills(fresh.clone()).await;
        fresh
    }

    pub async fn clear_workspace_skills(&self, session_id: &str) {
        let hub = self.hub_for(session_id);
        hub.clear_workspace_skills().await;
    }

    pub async fn set_workspace_skills_disabled(
        &self,
        session: &AiSessionRecord,
        ident: &RequestIdentity,
        disabled_ids: Vec<String>,
    ) -> WorkspaceSkillsSnapshot {
        let _ = self.ensure_workspace_skills(session, ident, false).await;
        let hub = self.hub_for(&session.id);
        hub.set_disabled_workspace_skill_ids(disabled_ids).await
    }

    pub(in crate::workspace) async fn load_session_storage_for_read(
        &self,
        session: &AiSessionRecord,
    ) -> Result<Arc<DbSessionStorage>, String> {
        let hub = self.hub_for(&session.id);
        if let Some(active) = hub.active_storage.lock().await.clone() {
            return Ok(active);
        }
        let storage = DbSessionStorage::load_or_new_with_lock(
            Arc::clone(&self.store),
            &session.id,
            session.created_at.timestamp_millis(),
            Arc::clone(&hub.storage_mu),
        )
        .await
        .map_err(|e| format!("加载会话树失败: {e}"))?;
        Ok(Arc::new(storage))
    }

    /// 启动新一轮对话（立即返回 `accepted`，实际推理与工具执行在后台异步流式推进）。
    pub async fn start_prompt(
        self: &Arc<Self>,
        session: AiSessionRecord,
        ident: RequestIdentity,
        req: PromptRequest,
    ) -> Result<Value, String> {
        let hub = self.hub_for(&session.id);
        {
            let _mb = hub.mailbox_mu.lock().await;
            if hub
                .running
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return Err(
                    "当前会话正在运行中，请等待完成、发送引导 (steer) 或中止 (abort)".to_string(),
                );
            }
            hub.begin_run();
        }

        // 解析所选模型与默认配置
        let agent_cfg = self.store.get_agent_config().await.unwrap_or_default();
        let proj_opt = match session.project_id.as_deref() {
            Some(pid) if !pid.is_empty() => self.store.get_project(pid).await.ok(),
            _ => None,
        };
        let requested_model = req
            .model_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or(session.model_id.as_deref())
            .or_else(|| {
                proj_opt
                    .as_ref()
                    .and_then(|p| p.default_model_id.as_deref())
            })
            .or(agent_cfg.default_model_id.as_deref());

        let model_rec = match self.gateway.resolve_chat_model(requested_model).await {
            Ok(m) => m,
            Err(e) => {
                hub.end_run();
                return Err(e);
            }
        };

        let allowed_levels =
            normalize_thinking_levels(&model_rec.thinking_levels, model_rec.supports_reasoning);
        let candidate_thinking = req
            .thinking_level
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                if session.thinking_level.trim().is_empty() {
                    None
                } else {
                    Some(session.thinking_level.as_str())
                }
            })
            .unwrap_or(&model_rec.default_thinking_level);
        let thinking_str = if !model_rec.supports_reasoning {
            "off".to_string()
        } else if allowed_levels
            .iter()
            .any(|lvl| lvl.eq_ignore_ascii_case(candidate_thinking.trim()))
        {
            candidate_thinking.trim().to_ascii_lowercase()
        } else {
            normalize_default_thinking_level(
                &model_rec.default_thinking_level,
                &allowed_levels,
                model_rec.supports_reasoning,
            )
        };

        let permission_mode = normalize_permission_mode(
            req.permission_mode
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    if session.permission_mode.trim().is_empty() {
                        &agent_cfg.default_permission_mode
                    } else {
                        &session.permission_mode
                    }
                }),
        );

        // 仅空白首轮允许随提问同步目标测试机与工作目录，且必须是在线测试机
        let (prompt_target_machine, prompt_target_work_dir) = if session.message_count == 0 {
            let next_mc = req
                .target_machine_code
                .as_deref()
                .map(|s| (!s.trim().is_empty()).then(|| s.trim().to_string()));
            let next_wd = req
                .target_work_dir
                .as_deref()
                .map(|s| (!s.trim().is_empty()).then(|| s.trim().to_string()));
            let effective_mc = match &next_mc {
                Some(opt) => opt.as_deref(),
                None => session.target_machine_code.as_deref(),
            };
            if let Some(Some(ref wd)) = next_wd {
                if effective_mc.is_none() && !wd.is_empty() {
                    hub.end_run();
                    return Err("平台模式下不能指定机器工作目录，请先选择在线测试机".to_string());
                }
            }
            if let Some(code) = effective_mc {
                match self
                    .core_client
                    .get_machine(ident.delegated_auth.as_deref(), code)
                    .await
                {
                    Ok(m) => {
                        let st = m.get("agent_status").and_then(Value::as_str).unwrap_or("");
                        let ex = m
                            .get("execution_status")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if st != "online" || ex == "deleting" {
                            hub.end_run();
                            return Err(format!(
                                "目标测试机 `{code}` 当前离线或不可用，请选择在线测试机或切回 TestX 平台"
                            ));
                        }
                    }
                    Err((404, _)) => {
                        hub.end_run();
                        return Err(format!("目标测试机 `{code}` 不存在"));
                    }
                    Err((_, msg)) => {
                        hub.end_run();
                        return Err(format!("校验目标测试机状态失败: {msg}"));
                    }
                }
            }
            (next_mc, next_wd)
        } else {
            (None, None)
        };

        // 若是新会话的默认标题，自动以首条提问前 28 字命名；使用局部原子 UPDATE 绝不覆写并发修改的分享链接或归档状态
        let auto_title = {
            let t: String = req.text.trim().chars().take(28).collect();
            (!t.is_empty()).then_some(t)
        };
        let updated_session = match self
            .store
            .apply_prompt_session_update(
                &session.id,
                SessionPromptStartUpdate {
                    auto_title,
                    model_id: Some(model_rec.id.clone()),
                    thinking_level: thinking_str.clone(),
                    permission_mode: permission_mode.clone(),
                    target_machine_code: prompt_target_machine,
                    target_work_dir: prompt_target_work_dir,
                },
            )
            .await
        {
            Ok(s) => s,
            Err(err) => {
                hub.end_run();
                return Err(format!("更新会话状态失败: {err}"));
            }
        };

        let profile = ParentRunProfile {
            session: updated_session,
            ident,
            model_rec,
            agent_cfg,
            proj_opt,
            thinking_str,
        };
        *hub.last_run_profile
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(profile.clone());

        let run_id = Uuid::new_v4().to_string();
        self.spawn_parent_loop(profile, Some(req), hub, run_id.clone());

        Ok(json!({
            "accepted": true,
            "run_id": run_id,
            "session_id": session.id,
        }))
    }

    pub(in crate::workspace) fn spawn_parent_loop(
        self: &Arc<Self>,
        mut profile: ParentRunProfile,
        initial_req: Option<PromptRequest>,
        hub: Arc<SessionHub>,
        run_id: String,
    ) {
        let orch = Arc::clone(self);
        tokio::spawn(async move {
            let mut next_req = initial_req;

            loop {
                // 续跑时同步最新会话元数据（若会话已被删除则立即终止，避免幽灵复活）
                if next_req.is_none() {
                    match orch.store.get_session(&profile.session.id).await {
                        Ok(fresh) => profile.session = fresh,
                        Err(_) => {
                            hub.cancel_all_subagents();
                            let _mb = hub.mailbox_mu.lock().await;
                            hub.active_harness.lock().await.take();
                            hub.active_storage.lock().await.take();
                            hub.end_run();
                            break;
                        }
                    }
                }
                let final_outcome = orch
                    .execute_turn(&profile, next_req.take(), Arc::clone(&hub), run_id.clone())
                    .await;
                let was_aborted = match &final_outcome {
                    Ok((summary, _)) => summary["status"].as_str() == Some("aborted"),
                    Err(_) => false,
                };

                // 在同一把 mailbox_mu 下检查收件箱并原子释放运行态，彻底消除“漏唤醒”竞态窗口
                let _mb = hub.mailbox_mu.lock().await;
                if !was_aborted && final_outcome.is_ok() && hub.has_pending_subagent_inbox() {
                    continue;
                }

                let fallback_reclaimed: Vec<String> = {
                    let maybe_h = hub.active_harness.lock().await.take();
                    if let Some(h) = maybe_h {
                        match h.clear_queue().await {
                            Ok(q) => q
                                .steering
                                .into_iter()
                                .chain(q.follow_up)
                                .map(|m| m.text.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect(),
                            Err(_) => Vec::new(),
                        }
                    } else {
                        Vec::new()
                    }
                };
                hub.active_storage.lock().await.take();
                let run_duration_ms = hub.end_run();
                drop(_mb);

                match final_outcome {
                    Ok((summary, mut reclaimed)) => {
                        reclaimed.extend(fallback_reclaimed);
                        hub.emit(
                            "run_completed",
                            json!({
                                "run_id": run_id,
                                "duration_ms": run_duration_ms,
                                "outcome": summary,
                                "reclaimed_steer": reclaimed,
                            }),
                        );
                    }
                    Err(err) => {
                        hub.emit(
                            "run_error",
                            json!({
                                "run_id": run_id,
                                "duration_ms": run_duration_ms,
                                "message": err,
                                "reclaimed_steer": fallback_reclaimed,
                            }),
                        );
                    }
                }
                break;
            }
        });
    }

    async fn execute_turn(
        self: &Arc<Self>,
        profile: &ParentRunProfile,
        initial_req: Option<PromptRequest>,
        hub: Arc<SessionHub>,
        _run_id: String,
    ) -> Result<(Value, Vec<String>), String> {
        let session_rec = &profile.session;
        let ident = &profile.ident;
        let model_rec = &profile.model_rec;
        let agent_cfg = &profile.agent_cfg;
        let proj_opt = profile.proj_opt.as_ref();
        let thinking_str = &profile.thinking_str;

        let storage = {
            let _lock = hub.storage_mu.lock().await;
            let loaded = DbSessionStorage::load_or_new_with_lock(
                Arc::clone(&self.store),
                &session_rec.id,
                session_rec.created_at.timestamp_millis(),
                Arc::clone(&hub.storage_mu),
            )
            .await
            .map_err(|e| format!("加载会话存储失败: {e}"))?;
            let shared = Arc::new(loaded);
            if hub.run_base_leaf_id().is_none() {
                let base_leaf = shared
                    .get_lanes()
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .find(|l| l.lane == "main")
                    .and_then(|l| l.leaf_id)
                    .unwrap_or_default();
                hub.set_run_base_leaf_id_if_unset(base_leaf);
            }
            *hub.active_storage.lock().await = Some(Arc::clone(&shared));
            shared
        };
        let has_existing = storage.history_revision().await.unwrap_or(0) > 0;
        let rpi_session = Session::new(storage, None);

        // 1. 构造 rpi-ai Model + Provider（统一路由至本机内置 Model Gateway `/v1`）
        let rpi_model = build_rpi_model(model_rec, &self.gateway_base_url);
        let provider = build_gateway_provider(
            model_rec,
            rpi_model.clone(),
            &self.internal_token,
            ident,
            session_rec,
            thinking_str,
        )?;

        // 2. 组装活动技能（合并临时工作目录技能 + 平台/个人技能，同名由目录技能覆盖）、用户可见知识库目录与系统提示词
        let platform_skills =
            resolve_active_skills(&self.store, &ident.user_id, agent_cfg.allow_user_skills).await;
        let workspace_snap = self.ensure_workspace_skills(session_rec, ident, false).await;
        let active_skills = merge_active_skills(platform_skills, workspace_snap.enabled_skills());
        let kb_tree = self.knowledge.get_tree(ident).await.unwrap_or_default();
        let permission_mode = normalize_permission_mode(&session_rec.permission_mode);
        let system_prompt = build_system_prompt(
            agent_cfg,
            proj_opt,
            &active_skills,
            &kb_tree,
            &permission_mode,
            session_rec.target_machine_code.as_deref(),
            session_rec.target_work_dir.as_deref(),
        );

        // 3. 装配内置平台工具 + 远程 Streamable HTTP MCP 工具
        let hub_for_tools = Arc::clone(&hub);
        let emit_cb: tools::EventCallback = Arc::new(move |ev, data| {
            hub_for_tools.emit(ev, data);
        });
        let hub_for_live_tools = Arc::clone(&hub);
        let emit_live_cb: tools::EventCallback = Arc::new(move |ev, data| {
            hub_for_live_tools.emit_ephemeral(ev, data);
        });
        let parent_harness_slot = Arc::new(StdMutex::new(None));
        let tool_timeout_secs = agent_cfg
            .tool_timeout_secs
            .clamp(10, MAX_TOOL_TIMEOUT_SECS_UPPER) as u64;
        let subagent_bridge: Arc<dyn SubagentMailboxBridge> =
            Arc::new(OrchestratorSubagentBridge {
                orch: Arc::downgrade(self),
                session_id: session_rec.id.clone(),
                hub: Arc::clone(&hub),
            });
        let tool_ctx = ToolRuntimeContext {
            session_id: session_rec.id.clone(),
            user_id: ident.user_id.clone(),
            identity: ident.clone(),
            permission_mode,
            target_machine_code: session_rec.target_machine_code.clone(),
            target_work_dir: session_rec.target_work_dir.clone(),
            delegated_auth: ident.delegated_auth.clone(),
            core_client: self.core_client.clone(),
            store: Arc::clone(&self.store),
            attachments: Arc::clone(&self.attachments),
            knowledge: Arc::clone(&self.knowledge),
            active_skills: active_skills.clone(),
            emit_event: emit_cb,
            emit_live_event: emit_live_cb,
            pending_ui: Arc::clone(&hub.pending_ui),
            parent_harness: Arc::clone(&parent_harness_slot),
            readonly_child_scopes: Arc::clone(&hub.readonly_child_scopes),
            scope_identities: Arc::clone(&hub.scope_identities),
            live_subagents: Arc::clone(&hub.live_subagents),
            subagent_semaphore: Arc::clone(&hub.subagent_semaphore),
            subagent_runs: Arc::clone(&hub.subagent_runs),
            subagents_cancel: hub.current_subagents_cancel(),
            subagent_bridge,
            tool_timeout_secs,
        };

        let max_tool_turns = agent_cfg.max_tool_turns.clamp(1, MAX_TOOL_TURNS_UPPER) as u32;
        let tool_timeout = Duration::from_secs(tool_timeout_secs);
        let timed = |tool: Arc<dyn AgentTool>| -> Arc<dyn AgentTool> {
            Arc::new(TimeoutAgentTool::new(tool, tool_timeout))
        };

        let mut harness_tools: Vec<HarnessTool> = vec![
            HarnessTool::new(timed(Arc::new(CapabilitySearchTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(CapabilityDescribeTool::new(
                tool_ctx.clone(),
            ))))
            .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(CapabilityInvokeTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Never),
            HarnessTool::new(timed(Arc::new(AnalyticsMetaTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(AnalyticsQueryTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            // ask_user 等待人工交互回复，不施加工具执行超时
            HarnessTool::new(Arc::new(AskUserTool::new(tool_ctx.clone())))
                .with_replay(ToolReplay::Never),
            HarnessTool::new(timed(Arc::new(LoadSkillTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(ListAttachmentsTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(GrepAttachmentTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(QueryAttachmentJsonTool::new(
                tool_ctx.clone(),
            ))))
            .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(ReadAttachmentTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(CreateDownloadableFileTool::new(
                tool_ctx.clone(),
            ))))
            .with_replay(ToolReplay::Never),
            HarnessTool::new(timed(Arc::new(KnowledgeCatalogTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(KnowledgeSearchTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(KnowledgeReadDocumentTool::new(
                tool_ctx.clone(),
            ))))
            .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(KnowledgeReadImageTool::new(
                tool_ctx.clone(),
            ))))
            .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(CodeEnterTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(CodeReadGuideTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(CodeSearchTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(CodeSymbolTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(CodeUiTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(CodeReadTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(CodeDiffTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Safe),
            HarnessTool::new(timed(Arc::new(SubagentTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Never),
            HarnessTool::new(timed(Arc::new(SendMessageTool::new(tool_ctx.clone()))))
                .with_replay(ToolReplay::Never),
        ];

        // 加载已启用的远程 Streamable HTTP MCP 工具（失败自动跳过，不影响主流程）
        let mcp_tools = self
            .mcp_client
            .load_user_mcp_tools(
                &self.store,
                Arc::clone(&self.attachments),
                self.gateway.secret_key(),
                &ident.user_id,
                &session_rec.id,
                agent_cfg.allow_user_mcp,
                &agent_cfg.mcp_allowed_hosts,
            )
            .await;
        for t in mcp_tools {
            harness_tools.push(HarnessTool::new(timed(t)).with_replay(ToolReplay::Never));
        }

        let active_tool_names: Vec<String> = harness_tools
            .iter()
            .map(|t| t.tool.schema().name.clone())
            .collect();

        // 4. 构造 AgentHarness（注入 `platform_action` 投影器、自适应压缩阈值、单轮步数上限与实时 HubEmitter）
        let opts = AgentHarnessOptions {
            compaction: build_compaction_settings(rpi_model.context_window),
            model: rpi_model,
            thinking_level: parse_thinking_level(thinking_str, model_rec.supports_reasoning),
            system_prompt: Some(system_prompt),
            session: rpi_session.clone(),
            allow_existing_session: has_existing,
            models: vec![provider],
            tools: harness_tools,
            active_tool_names,
            max_turns: Some(max_tool_turns),
            agent_emitter: Some(Arc::new(HubEmitter {
                hub: Arc::clone(&hub),
            })),
            entry_projectors: build_entry_projectors(),
            ..Default::default()
        };

        let harness = AgentHarness::create(opts)
            .await
            .map_err(|e| format!("创建 AgentHarness 失败: {e}"))?;
        *parent_harness_slot
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(harness.downgrade());
        *hub.active_harness.lock().await = Some(harness.clone());

        let mut last_outcome: Option<HarnessRunOutcome> = None;
        let mut last_was_aborted = false;

        // 5. 若由用户发问触发，先执行本轮用户消息；若由子 Agent 邮箱自动唤醒，直接进入下方邮箱消费循环
        if let Some(req) = initial_req {
            let mut prompt_text = String::new();
            if let Some(ref ctx_val) = req.page_context {
                if !ctx_val.is_null() {
                    prompt_text.push_str("<testx-page-context>\n");
                    prompt_text.push_str(&ctx_val.to_string());
                    prompt_text.push_str("\n</testx-page-context>\n\n");
                }
            }
            if let Some(ref ks_val) = req.knowledge_scope {
                if !ks_val.is_null() {
                    prompt_text.push_str("<testx-knowledge-scope>\n");
                    prompt_text.push_str(&ks_val.to_string());
                    prompt_text.push_str("\n</testx-knowledge-scope>\n\n");
                }
            }
            if !req.context_mentions.is_empty() {
                let capped: Vec<&ContextMention> = req.context_mentions.iter().take(50).collect();
                if let Ok(serialized) = serde_json::to_string(&capped) {
                    prompt_text.push_str("<testx-context-mentions>\n");
                    prompt_text.push_str(&serialized);
                    prompt_text.push_str("\n</testx-context-mentions>\n\n");
                }
            }
            prompt_text.push_str(req.text.trim());

            let mut images: Vec<ImageContent> = Vec::new();
            let mut text_att_notes: Vec<String> = Vec::new();
            for att_id in &req.attachment_ids {
                if let Ok(rec) = self.store.get_attachment(att_id).await {
                    if rec.user_id != ident.user_id {
                        continue;
                    }
                    if rec.kind == "image" {
                        if let Ok(raw) = self.attachments.read_bytes(&rec).await {
                            if let Ok(comp) = compress_image_bytes(&raw, &rec.mime_type) {
                                images.push(ImageContent {
                                    kind: ImageContentType,
                                    data: comp.data_b64.into(),
                                    mime_type: comp.mime_type,
                                });
                            }
                        }
                    } else {
                        text_att_notes.push(format!(
                            "- 附件 `{}` (attachment_id={}, kind={}, {}B)，大文件优先用 `grep_attachment` / `query_attachment_json` 定位，必要时用 `read_attachment` 分页阅读。预览：{}",
                            rec.filename,
                            rec.id,
                            rec.kind,
                            rec.size_bytes,
                            rec.text_preview.chars().take(200).collect::<String>()
                        ));
                    }
                }
            }
            if !text_att_notes.is_empty() {
                prompt_text.push_str("\n\n[随消息附带的文本/文档附件]\n");
                prompt_text.push_str(&text_att_notes.join("\n"));
            }

            let run_res = harness
                .prompt_text(&prompt_text, images)
                .await
                .map_err(|e| format!("对话执行失败: {e:?}"))?;
            let _ = self
                .store
                .increment_session_message_count(&session_rec.id, 1)
                .await;
            last_was_aborted = matches!(run_res.outcome, HarnessRunOutcome::Aborted { .. });
            last_outcome = Some(run_res.outcome);
        }

        // 6. 持续消费运行期间到达（或触发本次自动唤醒）的子 Agent 邮箱消息
        loop {
            if last_was_aborted {
                break;
            }
            let batch = {
                let _mb = hub.mailbox_mu.lock().await;
                let items = hub.drain_subagent_inbox();
                if items.is_empty() {
                    // 刷入挂起的子 Agent 终态轨迹，避免与活跃工具批次交错
                    for rec in hub.drain_trace_updates() {
                        if let Ok(val) = serde_json::to_value(&rec) {
                            let _ = rpi_session
                                .append_custom_entry("subagent_trace_update", Some(val))
                                .await;
                        }
                    }
                    break;
                }
                items
            };

            let custom_msgs: Vec<AgentMessage> =
                batch.iter().map(build_subagent_custom_message).collect();
            let run_res = harness
                .prompt_messages(custom_msgs)
                .await
                .map_err(|e| format!("处理子 Agent 邮箱消息失败: {e:?}"))?;
            let _ = self
                .store
                .increment_session_message_count(&session_rec.id, 1)
                .await;
            last_was_aborted = matches!(run_res.outcome, HarnessRunOutcome::Aborted { .. });
            last_outcome = Some(run_res.outcome);
        }

        // 原子摘除 active_harness 后回收竞态窗口内落入但未被本轮消费的 steer / follow_up，彻底避免丢消息
        let reclaimed_steer: Vec<String> = {
            let taken = hub.active_harness.lock().await.take();
            let target = taken.as_ref().unwrap_or(&harness);
            match target.clear_queue().await {
                Ok(q) => q
                    .steering
                    .into_iter()
                    .chain(q.follow_up)
                    .map(|m| m.text.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect(),
                Err(_) => Vec::new(),
            }
        };

        let summary = match last_outcome {
            Some(HarnessRunOutcome::Completed {
                leaf_id,
                final_entry_id,
                final_message,
            }) => json!({
                "status": "completed",
                "leaf_id": leaf_id,
                "final_entry_id": final_entry_id,
                "usage": {
                    "input": final_message.usage.input,
                    "output": final_message.usage.output,
                    "total_tokens": final_message.usage.total_tokens,
                }
            }),
            Some(HarnessRunOutcome::Aborted {
                leaf_id,
                final_entry_id,
                ..
            }) => json!({
                "status": "aborted",
                "leaf_id": leaf_id,
                "final_entry_id": final_entry_id,
            }),
            Some(HarnessRunOutcome::Failed { leaf_id, error, .. }) => {
                return Err(format!("模型执行异常 (leaf={leaf_id}): {}", error.message));
            }
            Some(HarnessRunOutcome::Suspended { leaf_id, .. }) => json!({
                "status": "suspended",
                "leaf_id": leaf_id,
            }),
            None => json!({ "status": "completed" }),
        };
        Ok((summary, reclaimed_steer))
    }
}
