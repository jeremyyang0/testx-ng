use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use chrono::Utc;
use rpi_agent::events::{AgentEmitter, AgentEvent};
use rpi_agent::message::AgentMessage;
use rpi_agent::types::AgentToolResult;
use rpi_ai::types::AssistantMessageEvent;
use rpi_harness::agent_harness::AgentHarness;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{broadcast, oneshot, Mutex, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::domain::{AiModelRecord, AiSessionRecord, RequestIdentity, WorkspaceSkillsSnapshot};
use crate::session_store::DbSessionStorage;
use crate::workspace::prompt::extract_user_text;
use crate::workspace::subagent_trace::{
    extract_tool_preview, SubagentMailboxItem, SubagentRunRecord, SubagentRunStore,
};
use crate::workspace::tools::{ChildScopeIdentity, LiveSubagentHandle};

const RING_BUFFER_CAPACITY: usize = 4096;
pub(super) const TOOL_PREVIEW_MAX_CHARS: usize = 6000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamEvent {
    pub seq: u64,
    pub event: String,
    pub data: Value,
    pub timestamp: i64,
}

/// 挂起的 `ask_user` 交互条目：同时保存展示载荷与应答通道，供重连/刷新后无损恢复卡片。
pub type PendingUiMap = Arc<Mutex<HashMap<String, (Value, oneshot::Sender<Value>)>>>;

/// 工具调用时间戳记录：(started_at_ms, ended_at_ms, duration_ms)。
type ToolTimingEntry = (i64, Option<i64>, Option<i64>);

/// 最近一次用户运行会话的上下文配置，供后台子 Agent 回传消息时自动唤醒空闲主会话。
#[derive(Clone)]
pub(super) struct ParentRunProfile {
    pub(super) session: AiSessionRecord,
    pub(super) ident: RequestIdentity,
    pub(super) model_rec: AiModelRecord,
    pub(super) agent_cfg: crate::domain::WorkspaceAgentConfig,
    pub(super) proj_opt: Option<crate::domain::WorkspaceProject>,
    pub(super) thinking_str: String,
}

pub struct SessionHub {
    seq: AtomicU64,
    run_start_seq: AtomicU64,
    run_started_at: AtomicI64,
    pub(super) running: AtomicBool,
    tx: broadcast::Sender<StreamEvent>,
    ring: StdMutex<VecDeque<StreamEvent>>,
    pub(super) active_harness: Mutex<Option<AgentHarness>>,
    /// 单会话级存储串行锁，保证同会话的所有快照读写/审批写入/回溯/压缩严格串行，彻底杜绝整包快照互相覆写。
    pub(super) storage_mu: Arc<Mutex<()>>,
    /// 活跃运行/压缩期间共享的唯一 `DbSessionStorage` 实例，审批卡片等并发写入直接落入同一内存树再刷盘。
    pub(super) active_storage: Mutex<Option<Arc<DbSessionStorage>>>,
    /// 当前活跃 run 开始前主分支最后一条 entry ID（空会话为 `""`，空闲为 `None`），
    /// 供 `get_session_detail` 计算本轮起始边界，避免前端把本轮已落盘条目与 SSE 实时时间线重复渲染。
    run_base_leaf_id: StdMutex<Option<String>>,
    pub(super) pending_ui: PendingUiMap,
    /// 记录已入队尚未被模型消费的 steer（entry_id, text），用于匹配 `MessageStart(User)` 触发 `steer_delivered`
    pending_steers: StdMutex<VecDeque<(String, String)>>,
    /// 记录当前回合附加在会话上的非消息 UI 卡片（审批卡片 / 数据视图 / 截图），供页面刷新后快速呈现
    ephemeral_cards: StdMutex<Vec<Value>>,
    /// 记录工具真实起止时间与耗时（按 tool_call_id 索引，有界保留最近 512 条），供切换页面/重连后还原准确时长
    tool_timings: StdMutex<HashMap<String, ToolTimingEntry>>,
    tool_timing_order: StdMutex<VecDeque<String>>,
    /// 记录子 Agent 实时对话轨迹（按父 tool_call_id 索引），支持右侧分栏实时流式观看与切页无损恢复
    pub(super) subagent_runs: Arc<SubagentRunStore>,
    /// 串行化主会话 `running` 状态转换与子 Agent 异步邮箱队列，彻底消除“刚判空就置 idle 漏唤醒”竞态。
    pub(super) mailbox_mu: Mutex<()>,
    pending_subagent_inbox: StdMutex<VecDeque<SubagentMailboxItem>>,
    pending_trace_updates: StdMutex<Vec<SubagentRunRecord>>,
    pub(super) last_run_profile: StdMutex<Option<ParentRunProfile>>,
    /// 会话级共享子 Agent 运行时状态（跨父级多轮次存活，直到子 Agent 退出/中止/超时回收）
    pub(super) readonly_child_scopes: Arc<StdMutex<HashSet<usize>>>,
    pub(super) scope_identities: Arc<StdMutex<HashMap<usize, ChildScopeIdentity>>>,
    pub(super) live_subagents: Arc<StdMutex<HashMap<String, LiveSubagentHandle>>>,
    pub(super) subagent_semaphore: Arc<Semaphore>,
    subagents_cancel: StdMutex<CancellationToken>,
    /// 会话级临时注册的远程工作目录技能快照（纯内存态，不落全局/个人技能表）
    workspace_skills: Mutex<WorkspaceSkillsSnapshot>,
}

impl SessionHub {
    pub(super) fn new() -> Self {
        let (tx, _) = broadcast::channel(1024);
        Self {
            seq: AtomicU64::new(0),
            run_start_seq: AtomicU64::new(0),
            run_started_at: AtomicI64::new(0),
            running: AtomicBool::new(false),
            tx,
            ring: StdMutex::new(VecDeque::with_capacity(RING_BUFFER_CAPACITY)),
            active_harness: Mutex::new(None),
            storage_mu: Arc::new(Mutex::new(())),
            active_storage: Mutex::new(None),
            run_base_leaf_id: StdMutex::new(None),
            pending_ui: Arc::new(Mutex::new(HashMap::new())),
            pending_steers: StdMutex::new(VecDeque::new()),
            ephemeral_cards: StdMutex::new(Vec::new()),
            tool_timings: StdMutex::new(HashMap::new()),
            tool_timing_order: StdMutex::new(VecDeque::new()),
            subagent_runs: Arc::new(SubagentRunStore::new()),
            mailbox_mu: Mutex::new(()),
            pending_subagent_inbox: StdMutex::new(VecDeque::new()),
            pending_trace_updates: StdMutex::new(Vec::new()),
            last_run_profile: StdMutex::new(None),
            readonly_child_scopes: Arc::new(StdMutex::new(HashSet::new())),
            scope_identities: Arc::new(StdMutex::new(HashMap::new())),
            live_subagents: Arc::new(StdMutex::new(HashMap::new())),
            subagent_semaphore: Arc::new(Semaphore::new(4)),
            subagents_cancel: StdMutex::new(CancellationToken::new()),
            workspace_skills: Mutex::new(WorkspaceSkillsSnapshot::default()),
        }
    }

    pub async fn workspace_skills_snapshot(&self) -> WorkspaceSkillsSnapshot {
        self.workspace_skills.lock().await.clone()
    }

    pub async fn set_workspace_skills(&self, snap: WorkspaceSkillsSnapshot) {
        *self.workspace_skills.lock().await = snap;
    }

    pub async fn clear_workspace_skills(&self) {
        *self.workspace_skills.lock().await = WorkspaceSkillsSnapshot::default();
    }

    pub async fn set_disabled_workspace_skill_ids(
        &self,
        disabled_ids: Vec<String>,
    ) -> WorkspaceSkillsSnapshot {
        let mut guard = self.workspace_skills.lock().await;
        let valid: HashSet<&str> = guard.skills.iter().map(|s| s.id.as_str()).collect();
        let mut dedup = Vec::new();
        let mut seen = HashSet::new();
        for id in disabled_ids {
            let trimmed = id.trim().to_string();
            if valid.contains(trimmed.as_str()) && seen.insert(trimmed.clone()) {
                dedup.push(trimmed);
            }
        }
        guard.disabled_skill_ids = dedup;
        guard.clone()
    }

    pub(super) fn current_subagents_cancel(&self) -> CancellationToken {
        self.subagents_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(super) fn cancel_all_subagents(&self) {
        let old = {
            let mut guard = self
                .subagents_cancel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            std::mem::replace(&mut *guard, CancellationToken::new())
        };
        old.cancel();
        self.pending_subagent_inbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub(super) fn push_subagent_inbox(&self, item: SubagentMailboxItem) {
        self.pending_subagent_inbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(item);
    }

    pub(super) fn has_pending_subagent_inbox(&self) -> bool {
        !self
            .pending_subagent_inbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    pub(super) fn drain_subagent_inbox(&self) -> Vec<SubagentMailboxItem> {
        self.pending_subagent_inbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }

    pub(super) fn push_trace_update(&self, rec: SubagentRunRecord) {
        let mut q = self
            .pending_trace_updates
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = q.iter().position(|x| x.tool_call_id == rec.tool_call_id) {
            q[pos] = rec;
        } else {
            q.push(rec);
        }
    }

    pub(super) fn drain_trace_updates(&self) -> Vec<SubagentRunRecord> {
        let mut q = self
            .pending_trace_updates
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *q)
    }

    pub fn record_tool_start(&self, tool_call_id: &str, started_at: i64) {
        if tool_call_id.is_empty() {
            return;
        }
        let mut map = self.tool_timings.lock().unwrap();
        let mut order = self.tool_timing_order.lock().unwrap();
        if !map.contains_key(tool_call_id) {
            if order.len() >= 512 {
                if let Some(old_id) = order.pop_front() {
                    map.remove(&old_id);
                }
            }
            order.push_back(tool_call_id.to_string());
        }
        map.insert(tool_call_id.to_string(), (started_at, None, None));
    }

    pub fn record_tool_end(&self, tool_call_id: &str, ended_at: i64) -> (Option<i64>, Option<i64>) {
        if tool_call_id.is_empty() {
            return (None, None);
        }
        let mut map = self.tool_timings.lock().unwrap();
        if let Some(entry) = map.get_mut(tool_call_id) {
            let dur = ended_at.saturating_sub(entry.0).max(0);
            entry.1 = Some(ended_at);
            entry.2 = Some(dur);
            (Some(entry.0), Some(dur))
        } else {
            (None, None)
        }
    }

    pub fn tool_timings_snapshot(&self) -> Value {
        let map = self.tool_timings.lock().unwrap();
        let mut out = serde_json::Map::with_capacity(map.len());
        for (id, (started_at, ended_at, duration_ms)) in map.iter() {
            let mut item = json!({ "started_at": started_at });
            if let Some(e) = ended_at {
                item["ended_at"] = json!(e);
            }
            if let Some(d) = duration_ms {
                item["duration_ms"] = json!(d);
            }
            out.insert(id.clone(), item);
        }
        Value::Object(out)
    }

    pub fn run_started_at(&self) -> Option<i64> {
        let v = self.run_started_at.load(Ordering::SeqCst);
        (v > 0).then_some(v)
    }

    pub async fn pending_ui_snapshot(&self) -> Vec<Value> {
        self.pending_ui
            .lock()
            .await
            .values()
            .map(|(payload, _)| payload.clone())
            .collect()
    }

    pub async fn state_snapshot(&self, resync_required: bool) -> Value {
        let running = self.is_running();
        let run_started_at = if running { self.run_started_at() } else { None };
        json!({
            "running": running,
            "run_started_at": run_started_at,
            "server_time_ms": Utc::now().timestamp_millis(),
            "current_seq": self.seq.load(Ordering::SeqCst),
            "run_start_seq": self.run_start_seq.load(Ordering::SeqCst),
            "resync_required": resync_required,
            "pending_steers": self.pending_steers_snapshot(),
            "pending_ui": self.pending_ui_snapshot().await,
            "tool_timings": self.tool_timings_snapshot(),
            "subagent_runs": self.subagent_runs.snapshot_map(),
        })
    }

    pub(super) fn begin_run(&self) {
        self.run_start_seq
            .store(self.seq.load(Ordering::Relaxed), Ordering::SeqCst);
        self.run_started_at
            .store(Utc::now().timestamp_millis(), Ordering::SeqCst);
        *self
            .run_base_leaf_id
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.pending_steers.lock().unwrap().clear();
    }

    pub(super) fn set_run_base_leaf_id_if_unset(&self, leaf_id: String) {
        let mut guard = self
            .run_base_leaf_id
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(leaf_id);
        }
    }

    pub(super) fn run_base_leaf_id(&self) -> Option<String> {
        self.run_base_leaf_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(super) fn end_run(&self) -> Option<i64> {
        let started = self.run_started_at.swap(0, Ordering::SeqCst);
        *self
            .run_base_leaf_id
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.clear_pending_steers();
        self.running.store(false, Ordering::SeqCst);
        (started > 0).then_some(Utc::now().timestamp_millis().saturating_sub(started).max(0))
    }

    pub(super) fn push_pending_steer(&self, entry_id: String, text: String) {
        self.pending_steers
            .lock()
            .unwrap()
            .push_back((entry_id, text));
    }

    pub(super) fn take_matching_steer(&self, raw_text: &str) -> Option<(String, String)> {
        let target = raw_text.trim();
        let mut q = self.pending_steers.lock().unwrap();
        if let Some(pos) = q.iter().position(|(_, t)| t.trim() == target) {
            return q.remove(pos);
        }
        None
    }

    pub(super) fn clear_pending_steers(&self) {
        self.pending_steers.lock().unwrap().clear();
    }

    pub fn pending_steers_snapshot(&self) -> Vec<Value> {
        self.pending_steers
            .lock()
            .unwrap()
            .iter()
            .map(|(id, text)| json!({ "entry_id": id, "text": text }))
            .collect()
    }

    pub fn emit(&self, event: &str, data: Value) -> u64 {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let ev = StreamEvent {
            seq,
            event: event.to_string(),
            data: data.clone(),
            timestamp: Utc::now().timestamp_millis(),
        };
        if matches!(event, "data_view" | "screenshot_captured") {
            let mut cards = self.ephemeral_cards.lock().unwrap();
            cards.push(json!({ "type": event, "data": data, "timestamp": ev.timestamp }));
            if cards.len() > 64 {
                cards.remove(0);
            }
        }
        {
            let mut ring = self.ring.lock().unwrap();
            if ring.len() >= RING_BUFFER_CAPACITY {
                ring.pop_front();
            }
            ring.push_back(ev.clone());
        }
        let _ = self.tx.send(ev);
        seq
    }

    /// 仅向在线 SSE 订阅者实时推送高频事件（如子 Agent token 增量），不递增 `seq` 且不占用主会话环形缓冲。
    pub fn emit_ephemeral(&self, event: &str, data: Value) {
        let ev = StreamEvent {
            seq: 0,
            event: event.to_string(),
            data,
            timestamp: Utc::now().timestamp_millis(),
        };
        let _ = self.tx.send(ev);
    }

    pub fn subscribe(
        &self,
        after_seq: u64,
    ) -> (bool, Vec<StreamEvent>, broadcast::Receiver<StreamEvent>) {
        let rx = self.tx.subscribe();
        let current_seq = self.seq.load(Ordering::SeqCst);
        let ring = self.ring.lock().unwrap();
        let oldest_seq = ring.front().map(|e| e.seq).unwrap_or(0);

        // 客户端持有的 after_seq > 服务端当前 seq（说明服务端刚重启），或 ring 已淘汰所需帧 -> 要求前端立即全量对账
        let run_start = self.run_start_seq.load(Ordering::SeqCst);
        let resync_required = if after_seq > current_seq {
            true
        } else if after_seq > 0 {
            oldest_seq > after_seq.saturating_add(1)
        } else if self.is_running() {
            oldest_seq > run_start.saturating_add(1)
        } else {
            false
        };

        // `after_seq == 0` 表示首次建立连接：空闲时不再重放已结束的历史流事件（前端已由 GET /sessions/{id} 拉取持久化消息）；
        // 运行中则仅重放当前活跃回合的流事件，避免旧回合事件（如历史 steer/text_delta）污染新连接。
        let min_seq = if after_seq > 0 && after_seq <= current_seq {
            after_seq
        } else if self.is_running() {
            run_start
        } else {
            return (resync_required, Vec::new(), rx);
        };
        let replay: Vec<StreamEvent> = ring.iter().filter(|e| e.seq > min_seq).cloned().collect();
        (resync_required, replay, rx)
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn cards_snapshot(&self) -> Vec<Value> {
        self.ephemeral_cards.lock().unwrap().clone()
    }
}

fn extract_tool_result_preview(result: &AgentToolResult, max_chars: usize) -> String {
    extract_tool_preview(result, max_chars)
}

pub(super) struct HubEmitter {
    pub(super) hub: Arc<SessionHub>,
}

impl HubEmitter {
    pub(super) fn forward(&self, ev: &AgentEvent) {
        match ev {
            AgentEvent::AgentStart => {
                let ts = self
                    .hub
                    .run_started_at()
                    .unwrap_or_else(|| Utc::now().timestamp_millis());
                self.hub.emit("agent_start", json!({ "ts": ts }));
            }
            AgentEvent::TurnStart => {
                self.hub
                    .emit("turn_start", json!({ "ts": Utc::now().timestamp_millis() }));
            }
            AgentEvent::MessageStart {
                message: AgentMessage::User(u),
                ..
            } => {
                if let Some(txt) = extract_user_text(&AgentMessage::User(u.clone())) {
                    if let Some((entry_id, text)) = self.hub.take_matching_steer(&txt) {
                        self.hub.emit(
                            "steer_delivered",
                            json!({ "entry_id": entry_id, "text": text }),
                        );
                    }
                }
            }
            AgentEvent::MessageUpdate {
                assistant_message_event,
                ..
            } => match &**assistant_message_event {
                AssistantMessageEvent::ThinkingDelta { delta, .. } => {
                    self.hub.emit("thinking_delta", json!({ "delta": delta }));
                }
                AssistantMessageEvent::TextDelta { delta, .. } => {
                    self.hub.emit("text_delta", json!({ "delta": delta }));
                }
                _ => {}
            },
            AgentEvent::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
                ..
            } => {
                let started_at = Utc::now().timestamp_millis();
                self.hub.record_tool_start(tool_call_id, started_at);
                self.hub.emit(
                    "tool_start",
                    json!({
                        "tool_call_id": tool_call_id,
                        "tool_name": tool_name,
                        "args": args,
                        "started_at": started_at,
                    }),
                );
            }
            AgentEvent::ToolExecutionUpdate {
                tool_call_id,
                tool_name,
                partial_result,
                ..
            } => {
                let preview = extract_tool_result_preview(partial_result, TOOL_PREVIEW_MAX_CHARS);
                if !preview.is_empty() {
                    self.hub.emit(
                        "tool_update",
                        json!({
                            "tool_call_id": tool_call_id,
                            "tool_name": tool_name,
                            "preview": preview,
                        }),
                    );
                }
            }
            AgentEvent::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                result,
                is_error,
            } => {
                let ended_at = Utc::now().timestamp_millis();
                let (started_at, duration_ms) = self.hub.record_tool_end(tool_call_id, ended_at);
                let preview = extract_tool_result_preview(result, TOOL_PREVIEW_MAX_CHARS);
                self.hub.emit(
                    "tool_end",
                    json!({
                        "tool_call_id": tool_call_id,
                        "tool_name": tool_name,
                        "is_error": is_error,
                        "preview": preview,
                        "started_at": started_at,
                        "ended_at": ended_at,
                        "duration_ms": duration_ms,
                    }),
                );
            }
            AgentEvent::TurnEnd { message, .. } => {
                let mut payload = json!({});
                if let AgentMessage::Assistant(a) = message {
                    let ctx_tokens = a.usage.context_tokens();
                    if ctx_tokens > 0 || a.usage.total_tokens > 0 {
                        payload["usage"] = json!({
                            "input": a.usage.input,
                            "output": a.usage.output,
                            "cache_read": a.usage.cache_read,
                            "cache_write": a.usage.cache_write,
                            "context_tokens": ctx_tokens,
                            "total_tokens": a.usage.total_tokens,
                        });
                    }
                }
                self.hub.emit("turn_end", payload);
            }
            AgentEvent::AgentEnd { .. } => {
                self.hub.emit("agent_end", json!({}));
            }
            _ => {}
        }
    }
}

impl AgentEmitter for HubEmitter {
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
