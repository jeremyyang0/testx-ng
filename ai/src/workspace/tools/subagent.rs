use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use rpi_agent::events::{AgentEmitter, AgentEvent};
use rpi_agent::message::AgentMessage;
use rpi_agent::types::{AgentToolResult, ToolResultPartial};
use rpi_agent::{AgentError, AgentTool};
use rpi_ai::types::{Content, Tool};
use rpi_harness::agent_harness::{AgentLane, HarnessRunOutcome, WeakAgentHarness};
use rpi_harness::session::memory::{InMemorySessionStorage, SystemClock};
use rpi_harness::session::session::{DefaultIdGenerator, Session};
use rpi_harness::session::types::SessionMetadata;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::workspace::budget::clip_chars;
use crate::workspace::subagent_trace::{SubagentMailboxItem, SubagentRunStore};

use super::{
    text_result, ChildScopeIdentity, EventCallback, LiveSubagentHandle, ToolRuntimeContext,
};

// 16. subagent（基于 rpi-harness 独立子运行上下文的异步后台子 Agent 委派工具，配合 send_message 实现完整双向邮箱）
const SUBAGENT_DEFAULT_MAX_TURNS: u32 = 20;
const SUBAGENT_MAX_TURNS_UPPER: u32 = 32;
const SUBAGENT_IDLE_TTL_SECS: u64 = 900;
const SUBAGENT_MAX_MESSAGE_CHARS: usize = 32_000;

struct ReadonlyScopeGuard {
    scopes: Arc<StdMutex<HashSet<usize>>>,
    key: usize,
}

impl Drop for ReadonlyScopeGuard {
    fn drop(&mut self) {
        self.scopes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

struct ScopeIdentityGuard {
    identities: Arc<StdMutex<HashMap<usize, ChildScopeIdentity>>>,
    key: usize,
}

impl Drop for ScopeIdentityGuard {
    fn drop(&mut self) {
        self.identities
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

struct LiveSubagentGuard {
    live_subagents: Arc<StdMutex<HashMap<String, LiveSubagentHandle>>>,
    subagent_id: String,
}

impl Drop for LiveSubagentGuard {
    fn drop(&mut self) {
        self.live_subagents
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.subagent_id);
    }
}

struct SubagentProgressState {
    turns: usize,
    tool_calls: usize,
    last_assistant_text: String,
}

struct SubagentProgressEmitter {
    run_key: String,
    state: StdMutex<SubagentProgressState>,
    subagent_runs: Arc<SubagentRunStore>,
    emit_live_event: EventCallback,
}

impl SubagentProgressEmitter {
    fn new(
        run_key: String,
        subagent_runs: Arc<SubagentRunStore>,
        emit_live_event: EventCallback,
    ) -> Self {
        Self {
            run_key,
            state: StdMutex::new(SubagentProgressState {
                turns: 0,
                tool_calls: 0,
                last_assistant_text: String::new(),
            }),
            subagent_runs,
            emit_live_event,
        }
    }

    fn reset_cycle_output(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.last_assistant_text.clear();
    }

    fn snapshot_summary(&self) -> (usize, usize, String) {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        (st.turns, st.tool_calls, st.last_assistant_text.clone())
    }

    fn forward(&self, ev: &AgentEvent) {
        if let Some(delta_payload) = self.subagent_runs.apply_agent_event(&self.run_key, ev) {
            (self.emit_live_event)("subagent_event", delta_payload);
        }
        match ev {
            AgentEvent::TurnStart => {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.turns += 1;
            }
            AgentEvent::ToolExecutionStart { .. } => {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.tool_calls += 1;
            }
            AgentEvent::TurnEnd {
                message: AgentMessage::Assistant(a),
                ..
            } => {
                let txt = extract_assistant_message_text(&a.content);
                if !txt.trim().is_empty() {
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.last_assistant_text = txt;
                }
            }
            _ => {}
        }
    }
}

impl AgentEmitter for SubagentProgressEmitter {
    fn emit(
        &self,
        event: AgentEvent,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        self.forward(&event);
        Box::pin(async {})
    }

    fn try_emit(&self, event: AgentEvent) {
        self.forward(&event);
    }
}

fn extract_assistant_message_text(content: &[Content]) -> String {
    content
        .iter()
        .filter_map(|c| match c {
            Content::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub struct SubagentTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl SubagentTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "subagent".into(),
                description: "在后台异步启动一个拥有独立上下文窗口的子 Agent（立即返回 subagent_id，不阻塞主对话）。适合多台测试机并行排障、多类失败用例分头分析、海量日志/附件深挖、知识库专项查证、或在 Bypass 模式下按框架命令复现单条失败用例。子 Agent 完成、遇到阶段进展或阻塞时会主动通过 `send_message` 回传消息并自动唤醒主 Agent，无需轮询；如需给已启动的子 Agent 补充指令，请调用 `send_message(recipient=subagent_id, message=...)` 复用其上下文，无需重新创建。不支持子 Agent 递归嵌套。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "role": {
                            "type": "string",
                            "description": "子 Agent 角色短称（如“日志分析专家”“测试机排障员”“用例复现专家”“知识库核查员”）"
                        },
                        "task": {
                            "type": "string",
                            "description": "明确、独立、自包含的子任务目标与期望返回格式（子 Agent 不共享主对话历史，必须写清 task_id、machine_code、case_key、attachment_id、框架运行命令等关键信息）"
                        },
                        "context": {
                            "type": "string",
                            "description": "可选：补充背景材料（如已查到的任务详情、框架命令、报错摘要、约束条件）"
                        },
                        "mode": {
                            "type": "string",
                            "enum": ["readonly", "full"],
                            "default": "readonly",
                            "description": "权限模式：readonly（默认，仅允许只读查询、日志/文件检索、截屏、附件与知识库分析）；full（仅当主会话为 Bypass 模式时生效，额外允许直接执行 machine.exec / machine.file_edit 等写工具，仍严禁擅自重跑整个任务）"
                        },
                        "tools": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "可选：限定子 Agent 可用的工具名称子集（留空则继承主 Agent 除 subagent 和 ask_user 外的全部工具；send_message 始终保留）"
                        },
                        "max_turns": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 32,
                            "default": 20,
                            "description": "子 Agent 单轮唤醒的最大模型轮次（1..=32，默认 20）"
                        }
                    },
                    "required": ["role", "task"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for SubagentTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }

    fn label(&self) -> &str {
        "派遣子 Agent"
    }

    async fn execute(
        &self,
        tool_call_id: &str,
        params: Value,
        signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        if signal.is_cancelled() {
            return Err(AgentError::Abort);
        }
        if rpi_agent::tool_execution_scope::is_child_execution() {
            return Err(AgentError::Tool(
                "子 Agent 内不允许再次递归派遣子 Agent，请直接使用当前可用工具完成任务。".into(),
            ));
        }

        let role = params["role"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("专项分析助手")
            .chars()
            .take(40)
            .collect::<String>();
        let task = params["task"]
            .as_str()
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        if task.is_empty() {
            return Err(AgentError::Tool("请提供子 Agent 的具体 task 目标".into()));
        }
        let extra_ctx = params["context"]
            .as_str()
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        let requested_mode = params["mode"]
            .as_str()
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_else(|| "readonly".to_string());
        let parent_is_bypass = self.ctx.permission_mode == "bypass";
        let downgraded_from_full = requested_mode == "full" && !parent_is_bypass;
        let effective_mode = if requested_mode == "full" && parent_is_bypass {
            "full"
        } else {
            "readonly"
        };
        let max_turns = params["max_turns"]
            .as_u64()
            .map(|v| (v as u32).clamp(1, SUBAGENT_MAX_TURNS_UPPER))
            .unwrap_or(SUBAGENT_DEFAULT_MAX_TURNS);

        let parent = {
            let guard = self
                .ctx
                .parent_harness
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.as_ref().and_then(WeakAgentHarness::upgrade)
        }
        .ok_or_else(|| AgentError::Tool("当前主 Agent 上下文不可用，无法创建子 Agent".into()))?;

        let parent_ctx = parent
            .execution_context()
            .map_err(|e| AgentError::Tool(format!("读取主 Agent 工具上下文失败: {e}")))?;
        let parent_tools: Vec<String> = parent_ctx["tools"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .filter(|name| *name != "subagent" && *name != "ask_user")
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let parent_has_send_message = parent_tools.iter().any(|n| n == "send_message");
        let mut allowed_tools = parent_tools;

        if let Some(req_arr) = params.get("tools").and_then(Value::as_array) {
            let requested_set: HashSet<String> = req_arr
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && s != "subagent" && s != "ask_user")
                .collect();
            if !requested_set.is_empty() {
                allowed_tools.retain(|name| requested_set.contains(name));
                if parent_has_send_message && !allowed_tools.iter().any(|n| n == "send_message") {
                    allowed_tools.push("send_message".to_string());
                }
            }
        }

        let subagent_id = format!("sub-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let run_key = if tool_call_id.trim().is_empty() {
            subagent_id.clone()
        } else {
            tool_call_id.to_string()
        };
        let started_at = chrono::Utc::now().timestamp_millis();
        let initial_record = self.ctx.subagent_runs.start_run(
            &run_key,
            &subagent_id,
            &role,
            &task,
            &extra_ctx,
            effective_mode,
            downgraded_from_full,
            started_at,
        );
        if let Ok(payload) = serde_json::to_value(&initial_record) {
            (self.ctx.emit_event)("subagent_start", payload);
        }

        let child_session = Session::new(
            Arc::new(InMemorySessionStorage::new(
                SessionMetadata {
                    id: subagent_id.clone(),
                    created_at: started_at,
                    parent_session_id: Some(self.ctx.session_id.clone()),
                },
                Arc::new(SystemClock),
                Arc::new(DefaultIdGenerator::new()),
            )),
            None,
        );

        let progress = Arc::new(SubagentProgressEmitter::new(
            run_key.clone(),
            Arc::clone(&self.ctx.subagent_runs),
            Arc::clone(&self.ctx.emit_live_event),
        ));

        let child = match parent
            .create_independent_run(
                child_session,
                Arc::clone(&progress) as Arc<dyn AgentEmitter>,
                max_turns,
                Some(allowed_tools),
            )
            .await
        {
            Ok(c) => c,
            Err(e) => {
                let err_msg = format!("启动子 Agent `{role}` 失败: {e}");
                if let Some(done_rec) = self.ctx.subagent_runs.finish_run(
                    &run_key,
                    "failed",
                    "启动失败",
                    None,
                    None,
                    None,
                    Some(err_msg.clone()),
                ) {
                    if let Ok(payload) = serde_json::to_value(&done_rec) {
                        (self.ctx.emit_event)("subagent_end", payload);
                    }
                }
                return Err(AgentError::Tool(err_msg));
            }
        };

        let scope_ptr = Arc::as_ptr(&child.execution_scope) as usize;
        let sent_flag = Arc::new(AtomicBool::new(false));
        let child_cancel = self.ctx.subagents_cancel.child_token();
        let (inbox_tx, mut inbox_rx) = mpsc::unbounded_channel::<String>();

        let readonly_guard = if effective_mode == "readonly" {
            self.ctx
                .readonly_child_scopes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(scope_ptr);
            Some(ReadonlyScopeGuard {
                scopes: Arc::clone(&self.ctx.readonly_child_scopes),
                key: scope_ptr,
            })
        } else {
            None
        };

        self.ctx
            .scope_identities
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                scope_ptr,
                ChildScopeIdentity {
                    tool_call_id: run_key.clone(),
                    subagent_id: subagent_id.clone(),
                    role: role.clone(),
                    mode: effective_mode.to_string(),
                    sent_to_parent_this_cycle: Arc::clone(&sent_flag),
                },
            );
        let identity_guard = ScopeIdentityGuard {
            identities: Arc::clone(&self.ctx.scope_identities),
            key: scope_ptr,
        };

        self.ctx
            .live_subagents
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                subagent_id.clone(),
                LiveSubagentHandle {
                    tool_call_id: run_key.clone(),
                    subagent_id: subagent_id.clone(),
                    role: role.clone(),
                    mode: effective_mode.to_string(),
                    inbox_tx,
                    cancel: child_cancel.clone(),
                    sent_to_parent_this_cycle: Arc::clone(&sent_flag),
                },
            );
        let live_guard = LiveSubagentGuard {
            live_subagents: Arc::clone(&self.ctx.live_subagents),
            subagent_id: subagent_id.clone(),
        };

        let mode_rule = if effective_mode == "full" {
            "当前子 Agent 处于全权限模式（Bypass）：允许直接调用 `machine.diagnostic_acquire` / `machine.power_on` / `machine.terminal_open` / `machine.terminal_exec` / `machine.terminal_send` / `machine.terminal_close` / `machine.exec` / `machine.file_edit` / `machine.file_write` 等工具完成单用例复现或诊断；复现前必须先读懂任务 `execution.get` 返回的 `execution_pipeline`（位于对应项目目录 `effective_cwd_relative`、**先核对测试机仓库 `git rev-parse HEAD` 是否与任务记录的 `git_commit` 一致，若不一致必须先 `git fetch --all --prune && git checkout --force <git_commit>` 对齐代码版本**、先理解 `setup` 做了哪些环境准备动作并检查现场是否具备——缺失按 setup 补齐、已有则复用/激活、严格使用任务绑定驱动框架且非 pytest 框架严禁改用裸 pytest）；获取排障机时若原测试机仅关机休眠但尚未销毁，应直接开启唤醒该测试机排查（`machine.diagnostic_acquire` 会自动优先唤醒关机原机，返回 `booting_in_progress` 时轮询 `machine.diagnostic_status` 等待上线），不要克隆新机；排查具体用例失败时应按 `load_skill(slug=\"case-live-debugging\")` 像人一样精准恢复现场：先探测驱动框架是否提供可导入运行的原生 SDK 接口（如 Python 框架的 `Run` 类）以进程内打 `pdb` 断点单步排障；无法走导入接口时在报错步骤前与报错后（`teardown` 前）插入阻塞暂停函数（`input()`/文件门闩）配合前后双截屏与测试报告联动排查，结束后清理所有临时调试代码与文件（`_ai_debug_*`），并仅在由本子 Agent 独立申请排障机时调用 `machine.diagnostic_release` 释放会话占用（克隆机无需主动销毁）；**严禁重跑整个测试任务**（`execution.retry` 默认/full、`template.run`、`execution.create`），除非下方任务目标明确转达了用户要求。"
        } else {
            "当前子 Agent 处于只读模式（readonly）：只允许执行只读查询、日志/文件检索、截屏、附件分析和知识库检索；严禁调用写操作命令。如需写操作，请在报告中给出明确建议供主 Agent 处理。"
        };
        let mut initial_prompt = format!(
            "你是主 Agent 委派的独立后台子 Agent（subagent_id=`{subagent_id}`），拥有独立上下文窗口。\n\
             - 角色：{role}\n\
             - 权限规则：{mode_rule}\n\
             - 异步汇报规范：\n\
               1. 直接自主调用可用工具完成任务，绝不要向用户直接提问；\n\
               2. 完成排查、遇到需要主 Agent 拍板的阻塞点或有关键阶段结论时，**请务必调用 `send_message(recipient=\"parent\", title=\"简短标题\", message=\"结构化 Markdown 报告\", status=\"done\"|\"progress\"|\"blocked\")` 将结论发回主 Agent**；\n\
               3. 报告必须带可验证依据（任务 ID、机器码、文件路径、行号、命令与报错片段）；调用 `send_message` 回传最终结果后，用一句话简短收尾即可结束本轮。\n\n\
             ## 子任务目标\n\
             {task}"
        );
        if !extra_ctx.is_empty() {
            initial_prompt.push_str("\n\n## 补充上下文\n");
            initial_prompt.push_str(&extra_ctx);
        }
        if let Some(mc) = self
            .ctx
            .target_machine_code
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            initial_prompt.push_str(&format!(
                "\n\n## 会话绑定的目标测试机与工作目录约束\n- 目标测试机：`{mc}`\n"
            ));
            if let Some(wd) = self
                .ctx
                .target_work_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                initial_prompt.push_str(&format!(
                    "- 绑定工作目录：`{wd}`\n\
                     - 硬约束：所有 `machine.*` 写操作、远程终端与命令执行强制锁定在 `{mc}` 的 `{wd}` 目录内，禁止向其他测试机或目录外执行写操作/命令；当前会话已加载的工作目录技能同样可通过 `load_skill` 按需只读加载，脚本仅限在 `{mc}` 上运行。\n"
                ));
            }
        }

        // 后台异步运行子 Agent，并在完成后等待主 Agent 可能的 send_message 续发指令
        let semaphore = Arc::clone(&self.ctx.subagent_semaphore);
        let subagent_runs = Arc::clone(&self.ctx.subagent_runs);
        let subagent_bridge = Arc::clone(&self.ctx.subagent_bridge);
        let emit_event = Arc::clone(&self.ctx.emit_event);
        let emit_live_event = Arc::clone(&self.ctx.emit_live_event);
        let run_key_bg = run_key.clone();
        let subagent_id_bg = subagent_id.clone();
        let role_bg = role.clone();
        let mode_bg = effective_mode.to_string();
        let cycle_timeout_secs = self
            .ctx
            .tool_timeout_secs
            .saturating_mul(max_turns.clamp(1, 16) as u64)
            .clamp(300, 3600);

        tokio::spawn(async move {
            // RAII 护栏随后台子 Agent 整个生命周期持有，确保退出/中止/panic 时自动清理
            let _readonly_guard = readonly_guard;
            let _identity_guard = identity_guard;
            let _live_guard = live_guard;
            let _keep_scope_alive = child.execution_scope;

            let mut current_prompt = initial_prompt;
            loop {
                sent_flag.store(false, Ordering::SeqCst);
                progress.reset_cycle_output();

                let permit = tokio::select! {
                    biased;
                    _ = child_cancel.cancelled() => break,
                    res = Arc::clone(&semaphore).acquire_owned() => match res {
                        Ok(p) => p,
                        Err(_) => break,
                    }
                };

                let cycle_started = chrono::Utc::now().timestamp_millis();
                let run_fut = child.harness.prompt_text(&current_prompt, vec![]);
                let run_res = tokio::select! {
                    biased;
                    _ = child_cancel.cancelled() => {
                        let _ = child.harness.abort().await;
                        let (turns, tool_calls, fallback_text) = progress.snapshot_summary();
                        if let Some(done_rec) = subagent_runs.finish_run(
                            &run_key_bg,
                            "aborted",
                            "已中止",
                            Some(turns),
                            Some(tool_calls),
                            Some(&fallback_text),
                            None,
                        ) {
                            if let Ok(payload) = serde_json::to_value(&done_rec) {
                                (emit_event)("subagent_end", payload);
                            }
                            subagent_bridge.persist_trace_snapshot(done_rec).await;
                        }
                        drop(permit);
                        break;
                    }
                    res = tokio::time::timeout(Duration::from_secs(cycle_timeout_secs), run_fut) => res,
                };
                drop(permit);

                let (turns, tool_calls, fallback_text) = progress.snapshot_summary();
                let (status_key, status_label, raw_answer, run_err, was_cancelled) = match run_res {
                    Ok(Ok(done)) => match done.outcome {
                        HarnessRunOutcome::Completed { final_message, .. } => {
                            let txt = extract_assistant_message_text(&final_message.content);
                            let answer = if txt.trim().is_empty() {
                                fallback_text
                            } else {
                                txt
                            };
                            ("done", "已完成", answer, None, false)
                        }
                        HarnessRunOutcome::Aborted { final_message, .. } => {
                            if child_cancel.is_cancelled() {
                                ("aborted", "已中止", fallback_text, None, true)
                            } else {
                                let txt = extract_assistant_message_text(&final_message.content);
                                let answer = if txt.trim().is_empty() {
                                    fallback_text
                                } else {
                                    txt
                                };
                                ("aborted", "已中止（部分结论）", answer, None, false)
                            }
                        }
                        HarnessRunOutcome::Failed {
                            error,
                            final_message,
                            ..
                        } => {
                            let partial = final_message
                                .as_ref()
                                .map(|m| extract_assistant_message_text(&m.content))
                                .unwrap_or_default();
                            let body = if !partial.trim().is_empty() {
                                format!(
                                    "执行中途出错：{}\n\n已获取的阶段性结论：\n{partial}",
                                    error.message
                                )
                            } else if !fallback_text.trim().is_empty() {
                                format!(
                                    "执行中途出错：{}\n\n已获取的阶段性结论：\n{fallback_text}",
                                    error.message
                                )
                            } else {
                                format!("子 Agent `{role_bg}` 执行失败：{}", error.message)
                            };
                            ("failed", "执行失败", body, Some(error.message), false)
                        }
                        HarnessRunOutcome::Suspended { .. } => {
                            ("aborted", "已挂起（部分结论）", fallback_text, None, false)
                        }
                    },
                    Ok(Err(err)) => {
                        let msg = format!("子 Agent `{role_bg}` 运行异常：{err}");
                        ("failed", "运行异常", msg, Some(err.to_string()), false)
                    }
                    Err(_) => {
                        let _ = child.harness.abort().await;
                        let msg = format!(
                            "子 Agent `{role_bg}` 单轮执行超时（超过 {cycle_timeout_secs} 秒）"
                        );
                        ("failed", "执行超时", msg.clone(), Some(msg), false)
                    }
                };

                let did_explicit_send = sent_flag.load(Ordering::SeqCst);
                let body = if raw_answer.trim().is_empty() {
                    if did_explicit_send {
                        String::new()
                    } else {
                        "（子 Agent 已完成本轮运行或达到轮次上限，但未产出文本结论，可点击右侧对话查看详情）"
                            .to_string()
                    }
                } else {
                    raw_answer
                };

                let done_rec = subagent_runs.finish_run(
                    &run_key_bg,
                    status_key,
                    status_label,
                    Some(turns),
                    Some(tool_calls),
                    (!body.is_empty()).then_some(body.as_str()),
                    run_err,
                );
                if let Some(ref rec) = done_rec {
                    if let Ok(payload) = serde_json::to_value(rec) {
                        (emit_event)("subagent_end", payload);
                    }
                }

                // 自动兜底投递：若子 Agent 未主动调用 send_message 且未被用户主动中止，自动将其最终结论/错误发回主 Agent 并唤醒
                if !was_cancelled && !did_explicit_send {
                    let now = chrono::Utc::now().timestamp_millis();
                    let msg_id = format!("smsg-{}", &Uuid::new_v4().simple().to_string()[..12]);
                    let auto_body = clip_chars(&body, SUBAGENT_MAX_MESSAGE_CHARS);
                    if let Some((_, ev)) = subagent_runs.record_report_sent(
                        &run_key_bg,
                        &msg_id,
                        "",
                        &auto_body,
                        status_key,
                        now,
                    ) {
                        (emit_live_event)("subagent_event", ev);
                    }
                    let latest_trace = subagent_runs.get_run(&run_key_bg).or(done_rec.clone());
                    let item = SubagentMailboxItem {
                        id: msg_id,
                        tool_call_id: run_key_bg.clone(),
                        subagent_id: subagent_id_bg.clone(),
                        role: role_bg.clone(),
                        mode: mode_bg.clone(),
                        title: String::new(),
                        message: auto_body,
                        status: status_key.to_string(),
                        turns,
                        tool_calls,
                        duration_ms: latest_trace
                            .as_ref()
                            .and_then(|r| r.duration_ms)
                            .or_else(|| Some(now.saturating_sub(cycle_started).max(0))),
                        timestamp: now,
                        subagent_trace: latest_trace,
                    };
                    let _ = subagent_bridge.deliver_to_parent(item).await;
                } else if let Some(rec) = done_rec {
                    subagent_bridge.persist_trace_snapshot(rec).await;
                }

                if was_cancelled {
                    break;
                }

                // 保持子 Agent 上下文存活一段时间，等待主 Agent 通过 send_message 续发指令
                let next_msg = tokio::select! {
                    biased;
                    _ = child_cancel.cancelled() => None,
                    _ = tokio::time::sleep(Duration::from_secs(SUBAGENT_IDLE_TTL_SECS)) => None,
                    msg = inbox_rx.recv() => msg,
                };
                match next_msg {
                    Some(followup) => {
                        current_prompt = format!(
                            "[来自主 Agent 的后续指令]\n{followup}\n\n（请基于已有上下文继续处理，完成后务必通过 `send_message(recipient=\"parent\", ...)` 回传结果。）"
                        );
                    }
                    None => break,
                }
            }

            let _ = child.harness.close().await;
        });

        let downgrade_note = if downgraded_from_full {
            "（注：主会话非 Bypass 模式，已自动以 readonly 启动）"
        } else {
            ""
        };
        let immediate_text = format!(
            "已启动后台子 Agent「{role}」(subagent_id={subagent_id}, mode={effective_mode}){downgrade_note}。\n\
             该子 Agent 正在后台独立运行，完成后会通过 `send_message` 主动汇报并自动唤醒你，无需轮询。你可以继续并行启动其他子 Agent、执行其他工作，或简短告知用户当前派发情况并结束本轮等待通知；后续若需向该子 Agent 补充指令，可调用 `send_message(recipient=\"{subagent_id}\", message=\"...\")`。"
        );

        let mut details = json!({
            "tool_call_id": run_key,
            "child_session_id": subagent_id,
            "subagent_id": subagent_id,
            "role": role,
            "mode": effective_mode,
            "downgraded_from_full": downgraded_from_full,
            "status": "running",
            "status_label": "运行中",
            "async": true,
        });
        if let Ok(trace_val) = serde_json::to_value(&initial_record) {
            if let Some(obj) = details.as_object_mut() {
                obj.insert("subagent_trace".to_string(), trace_val);
            }
        }
        Ok(text_result(immediate_text, details))
    }
}

// 17. send_message（主 Agent ↔ 子 Agent 双向异步邮箱通信工具）
pub struct SendMessageTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl SendMessageTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "send_message".into(),
                description: "在主 Agent 与子 Agent 之间发送异步邮箱消息（不是直接发给用户的渠道）：\n\
                              - 当你是子 Agent 时：调用 `send_message(recipient=\"parent\", title=\"...\", message=\"...\", status=\"done\"|\"progress\"|\"blocked\")` 将阶段进展、阻塞说明或最终排查报告投递给主 Agent 并自动唤醒主 Agent；\n\
                              - 当你是主 Agent 时：调用 `send_message(recipient=\"<subagent_id>\", message=\"...\")` 向已启动的子 Agent 发送后续追问或补充指令（复用其原有上下文，无需重新创建）。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "recipient": {
                            "type": "string",
                            "description": "接收方标识：子 Agent 向主 Agent 汇报时填 \"parent\"；主 Agent 给子 Agent 发指令时填 `subagent` 返回的 `subagent_id`（如 \"sub-a1b2c3d4\"）"
                        },
                        "message": {
                            "type": "string",
                            "description": "消息正文（支持结构化 Markdown，包含关键 ID、机器码、文件路径、行号、报错与结论）"
                        },
                        "title": {
                            "type": "string",
                            "description": "可选：简短标题（例如“排查报告：task-99 数据库连接超时”），便于主对话卡片预览"
                        },
                        "status": {
                            "type": "string",
                            "enum": ["done", "progress", "blocked"],
                            "default": "done",
                            "description": "可选（仅子 Agent 汇报时生效）：done（已完成任务）/ progress（阶段进展）/ blocked（遇到阻塞需主 Agent 协助）"
                        }
                    },
                    "required": ["recipient", "message"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for SendMessageTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }

    fn label(&self) -> &str {
        "发送 Agent 邮箱消息"
    }

    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let recipient = params["recipient"]
            .as_str()
            .map(str::trim)
            .unwrap_or_default();
        let raw_message = params["message"]
            .as_str()
            .map(str::trim)
            .unwrap_or_default();
        if raw_message.is_empty() {
            return Err(AgentError::Tool("请提供非空的 message 消息内容".into()));
        }
        let title = params["title"]
            .as_str()
            .map(str::trim)
            .unwrap_or_default()
            .chars()
            .take(160)
            .collect::<String>();
        let status = match params["status"]
            .as_str()
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("progress") => "progress",
            Some("blocked") => "blocked",
            _ => "done",
        };
        let message = clip_chars(raw_message, SUBAGENT_MAX_MESSAGE_CHARS);

        let caller_child = rpi_agent::tool_execution_scope::current_scope().and_then(|scope| {
            let ptr = Arc::as_ptr(&scope) as usize;
            self.ctx
                .scope_identities
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&ptr)
                .cloned()
        });

        if let Some(child) = caller_child {
            // 子 Agent -> 主 Agent
            let target_norm = recipient.to_ascii_lowercase();
            if !target_norm.is_empty()
                && target_norm != "parent"
                && target_norm != "main"
                && target_norm != "coordinator"
            {
                return Err(AgentError::Tool(
                    "子 Agent 仅支持向主 Agent 发送消息，请将 recipient 设为 \"parent\"。".into(),
                ));
            }
            let now = chrono::Utc::now().timestamp_millis();
            let msg_id = format!("smsg-{}", &Uuid::new_v4().simple().to_string()[..12]);
            child
                .sent_to_parent_this_cycle
                .store(true, Ordering::SeqCst);

            let trace_snap = if let Some((rec, ev)) = self.ctx.subagent_runs.record_report_sent(
                &child.tool_call_id,
                &msg_id,
                &title,
                &message,
                status,
                now,
            ) {
                (self.ctx.emit_live_event)("subagent_event", ev);
                Some(rec)
            } else {
                self.ctx.subagent_runs.get_run(&child.tool_call_id)
            };

            let turns = trace_snap.as_ref().map(|r| r.turns).unwrap_or(0);
            let tool_calls = trace_snap.as_ref().map(|r| r.tool_calls).unwrap_or(0);
            let duration_ms = trace_snap
                .as_ref()
                .map(|r| now.saturating_sub(r.started_at).max(0));

            let item = SubagentMailboxItem {
                id: msg_id.clone(),
                tool_call_id: child.tool_call_id.clone(),
                subagent_id: child.subagent_id.clone(),
                role: child.role.clone(),
                mode: child.mode.clone(),
                title: title.clone(),
                message,
                status: status.to_string(),
                turns,
                tool_calls,
                duration_ms,
                timestamp: now,
                subagent_trace: trace_snap,
            };

            let delivery = self
                .ctx
                .subagent_bridge
                .deliver_to_parent(item)
                .await
                .map_err(AgentError::Tool)?;

            let reply = if status == "progress" {
                format!("阶段进展已投递给主 Agent（msg_id={msg_id}），请继续执行剩余排查工作。")
            } else {
                format!("报告已投递给主 Agent（msg_id={msg_id}）。若已完成全部委派任务，可用一句话简短确认并结束本轮。")
            };
            Ok(text_result(
                reply,
                json!({
                    "direction": "child_to_parent",
                    "msg_id": msg_id,
                    "status": status,
                    "delivery": delivery,
                }),
            ))
        } else {
            // 主 Agent -> 子 Agent
            if recipient.is_empty() || recipient.eq_ignore_ascii_case("parent") {
                return Err(AgentError::Tool(
                    "当前你是主 Agent：请将 recipient 设为目标子 Agent 的 subagent_id（由 subagent 工具返回）；若要回复用户请直接输出正文，不要调用 send_message。".into(),
                ));
            }
            let res = self
                .ctx
                .subagent_bridge
                .send_to_child(recipient, &message)
                .await
                .map_err(AgentError::Tool)?;
            let role = res["role"].as_str().unwrap_or("子 Agent");
            let sub_id = res["subagent_id"].as_str().unwrap_or(recipient);
            let reply = format!(
                "已向子 Agent「{role}」(subagent_id={sub_id}) 投递后续指令。该子 Agent 已在原有上下文中恢复运行，完成后将通过 send_message 自动通知你，无需轮询。"
            );
            Ok(text_result(reply, res))
        }
    }
}
