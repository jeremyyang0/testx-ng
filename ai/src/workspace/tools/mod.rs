//! 内置智测工作台工具集（直接挂载到 `rpi-harness`），按职责拆分为独立子模块：
//! - `capabilities`：`capability_search` / `capability_describe` / `capability_invoke`
//! - `analytics`：`analytics_meta` / `analytics_query`
//! - `interaction`：`ask_user` / `load_skill`
//! - `attachments`：`list_attachments` / `grep_attachment` / `query_attachment_json` / `read_attachment` / `create_downloadable_file`
//! - `knowledge`：`knowledge_catalog` / `knowledge_search` / `knowledge_read_document` / `knowledge_read_image`
//! - `subagent`：`subagent` 后台异步委派与 `send_message` 双向邮箱

mod analytics;
mod attachments;
mod capabilities;
mod code_knowledge;
mod interaction;
mod knowledge;
mod subagent;
#[cfg(test)]
mod tests;

pub use analytics::{AnalyticsMetaTool, AnalyticsQueryTool};
pub use attachments::{
    CreateDownloadableFileTool, GrepAttachmentTool, ListAttachmentsTool, QueryAttachmentJsonTool,
    ReadAttachmentTool,
};
pub use capabilities::{CapabilityDescribeTool, CapabilityInvokeTool, CapabilitySearchTool};
pub use code_knowledge::{
    CodeDiffTool, CodeEnterTool, CodeReadGuideTool, CodeReadTool, CodeSearchTool, CodeSymbolTool,
    CodeUiTool,
};
pub use interaction::{AskUserTool, LoadSkillTool};
pub use knowledge::{
    KnowledgeCatalogTool, KnowledgeReadDocumentTool, KnowledgeReadImageTool, KnowledgeSearchTool,
};
pub use subagent::{SendMessageTool, SubagentTool};

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use rpi_agent::types::{AgentToolResult, TextContentOrImage, ToolResultPartial};
use rpi_agent::{AgentError, AgentTool};
use rpi_ai::types::{TextContent, TextContentType, Tool};
use rpi_harness::agent_harness::WeakAgentHarness;
use serde_json::{json, Value};
use tokio::sync::{mpsc, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::attachments::AttachmentService;
use crate::domain::{RequestIdentity, SkillRecord};
use crate::knowledge::KnowledgeService;
use crate::store::AiStore;
use crate::testx_client::TestXCoreClient;
use crate::workspace::subagent_trace::{SubagentMailboxItem, SubagentRunRecord, SubagentRunStore};

pub type EventCallback = Arc<dyn Fn(&str, Value) + Send + Sync>;

/// 运行中子 Agent 的作用域身份信息（按 `ToolExecutionScope` 指针索引，区分主/子调用者）。
#[derive(Debug, Clone)]
pub struct ChildScopeIdentity {
    pub tool_call_id: String,
    pub subagent_id: String,
    pub role: String,
    pub mode: String,
    pub sent_to_parent_this_cycle: Arc<AtomicBool>,
}

/// 存活子 Agent 句柄（支持主 Agent 通过 `send_message` 向已启动子 Agent 续发指令，并在中止/删除会话时级联取消）。
#[derive(Clone)]
pub struct LiveSubagentHandle {
    pub tool_call_id: String,
    pub subagent_id: String,
    pub role: String,
    pub mode: String,
    pub inbox_tx: mpsc::UnboundedSender<String>,
    pub cancel: CancellationToken,
    pub sent_to_parent_this_cycle: Arc<AtomicBool>,
}

/// 异步子 Agent 邮箱桥接接口（解耦工具层与编排层：负责子→主投递与唤醒、主→子续发、以及终态轨迹落盘）。
#[async_trait]
pub trait SubagentMailboxBridge: Send + Sync {
    async fn deliver_to_parent(&self, item: SubagentMailboxItem) -> Result<Value, String>;
    async fn send_to_child(&self, recipient: &str, message: &str) -> Result<Value, String>;
    async fn persist_trace_snapshot(&self, record: SubagentRunRecord);
}

#[derive(Default)]
pub struct NoopSubagentMailboxBridge;

#[async_trait]
impl SubagentMailboxBridge for NoopSubagentMailboxBridge {
    async fn deliver_to_parent(&self, item: SubagentMailboxItem) -> Result<Value, String> {
        Ok(json!({ "ok": true, "id": item.id, "waking_parent": false }))
    }

    async fn send_to_child(&self, recipient: &str, _message: &str) -> Result<Value, String> {
        Err(format!("未找到活跃的子 Agent `{recipient}`"))
    }

    async fn persist_trace_snapshot(&self, _record: SubagentRunRecord) {}
}

#[derive(Clone)]
pub struct ToolRuntimeContext {
    pub session_id: String,
    pub user_id: String,
    pub identity: RequestIdentity,
    pub permission_mode: String,
    pub target_machine_code: Option<String>,
    pub target_work_dir: Option<String>,
    pub delegated_auth: Option<String>,
    pub core_client: TestXCoreClient,
    pub store: Arc<dyn AiStore>,
    pub attachments: Arc<AttachmentService>,
    pub knowledge: Arc<KnowledgeService>,
    pub active_skills: Vec<SkillRecord>,
    pub emit_event: EventCallback,
    pub emit_live_event: EventCallback,
    pub pending_ui: crate::workspace::PendingUiMap,
    pub parent_harness: Arc<StdMutex<Option<WeakAgentHarness>>>,
    pub readonly_child_scopes: Arc<StdMutex<HashSet<usize>>>,
    pub scope_identities: Arc<StdMutex<HashMap<usize, ChildScopeIdentity>>>,
    pub live_subagents: Arc<StdMutex<HashMap<String, LiveSubagentHandle>>>,
    pub subagent_semaphore: Arc<Semaphore>,
    pub subagent_runs: Arc<SubagentRunStore>,
    pub subagents_cancel: CancellationToken,
    pub subagent_bridge: Arc<dyn SubagentMailboxBridge>,
    pub tool_timeout_secs: u64,
}

/// 为单个工具调用强制施加执行超时，并在超时时级联取消子 `CancellationToken`。
pub struct TimeoutAgentTool {
    inner: Arc<dyn AgentTool>,
    timeout: Duration,
}

impl TimeoutAgentTool {
    pub fn new(inner: Arc<dyn AgentTool>, timeout: Duration) -> Self {
        Self { inner, timeout }
    }
}

#[async_trait]
impl AgentTool for TimeoutAgentTool {
    fn schema(&self) -> &Tool {
        self.inner.schema()
    }

    fn label(&self) -> &str {
        self.inner.label()
    }

    async fn execute(
        &self,
        tool_call_id: &str,
        params: Value,
        signal: CancellationToken,
        on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let child_signal = signal.child_token();
        let fut = self
            .inner
            .execute(tool_call_id, params, child_signal.clone(), on_update);
        match tokio::time::timeout(self.timeout, fut).await {
            Ok(res) => res,
            Err(_) => {
                child_signal.cancel();
                Err(AgentError::Tool(format!(
                    "工具 `{}` 执行超时（超过 {} 秒）",
                    self.inner.schema().name,
                    self.timeout.as_secs()
                )))
            }
        }
    }
}

pub(super) fn text_result(text: String, details: Value) -> AgentToolResult {
    AgentToolResult {
        content: vec![TextContentOrImage::Text(TextContent {
            kind: TextContentType,
            text,
            text_signature: None,
        })],
        details,
        usage: None,
        added_tool_names: vec![],
        terminate: false,
    }
}
