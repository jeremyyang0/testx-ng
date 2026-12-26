use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use rpi_agent::types::{AgentToolResult, ToolResultPartial};
use rpi_agent::{AgentError, AgentTool};
use rpi_ai::types::Tool;
use serde_json::{json, Value};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::domain::RequestIdentity;
use crate::knowledge::domain::KbChunkRecord;
use crate::workspace::subagent_trace::SubagentRunStore;

use super::knowledge::select_readable_chunks;
use super::{
    text_result, CreateDownloadableFileTool, NoopSubagentMailboxBridge, TimeoutAgentTool,
    ToolRuntimeContext,
};

fn mk_chunk(id: &str, kind: &str, idx: i32, parent_id: Option<&str>) -> KbChunkRecord {
    let now = chrono::Utc::now();
    KbChunkRecord {
        id: id.to_string(),
        doc_id: "doc-1".to_string(),
        kb_id: "kb-1".to_string(),
        space_id: "sp-1".to_string(),
        parent_id: parent_id.map(str::to_string),
        chunk_kind: kind.to_string(),
        chunk_index: idx,
        heading_path: String::new(),
        page_no: None,
        char_start: 0,
        char_end: 10,
        content: format!("content-{idx}"),
        search_text: String::new(),
        asset_ids: vec![],
        token_count: 10,
        is_enabled: true,
        embedding: None,
        embedding_dim: 0,
        version: 1,
        updated_by: String::new(),
        created_at: now,
        updated_at: now,
    }
}

#[test]
fn select_readable_chunks_resolves_child_to_parent_and_expands_context() {
    let chunks = vec![
        mk_chunk("p1", "parent", 1, None),
        mk_chunk("c1", "child", 2, Some("p1")),
        mk_chunk("p2", "parent", 3, None),
        mk_chunk("c2", "child", 4, Some("p2")),
        mk_chunk("c3", "child", 5, Some("p2")),
        mk_chunk("p3", "parent", 6, None),
        mk_chunk("p4", "parent", 7, None),
    ];

    // around_chunk=5 (child of p2) with context=1 => p1, p2, p3
    let around = select_readable_chunks(&chunks, Some(5), 1, 1, 10);
    let around_ids: Vec<&str> = around.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(around_ids, vec!["p1", "p2", "p3"]);

    // start_chunk=4 (child of p2) => starts from p2 rather than skipping to p3
    let paged = select_readable_chunks(&chunks, None, 2, 4, 2);
    let paged_ids: Vec<&str> = paged.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(paged_ids, vec!["p2", "p3"]);
}

#[tokio::test]
async fn timeout_agent_tool_cancels_slow_execution() {
    struct SlowTool {
        schema: Tool,
    }

    #[async_trait]
    impl AgentTool for SlowTool {
        fn schema(&self) -> &Tool {
            &self.schema
        }
        fn label(&self) -> &str {
            "slow"
        }
        async fn execute(
            &self,
            _tool_call_id: &str,
            _params: Value,
            signal: CancellationToken,
            _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
        ) -> Result<AgentToolResult, AgentError> {
            tokio::select! {
                _ = signal.cancelled() => Err(AgentError::Abort),
                _ = tokio::time::sleep(Duration::from_secs(5)) => Ok(text_result("done".into(), json!({}))),
            }
        }
    }

    let slow = Arc::new(SlowTool {
        schema: Tool {
            name: "slow_demo".into(),
            description: "demo".into(),
            parameters: json!({ "type": "object" }).into(),
            constrained_sampling: None,
        },
    });
    let wrapped = TimeoutAgentTool::new(slow, Duration::from_millis(40));
    let err = wrapped
        .execute(
            "call-1",
            json!({}),
            CancellationToken::new(),
            Arc::new(|_| {}),
        )
        .await
        .expect_err("slow tool must time out");
    let msg = err.to_string();
    assert!(
        msg.contains("slow_demo") && msg.contains("超时"),
        "got: {msg}"
    );
}

#[tokio::test]
async fn create_downloadable_file_saves_patch_and_csv_with_bom_and_blocks_binaries() {
    use crate::attachments::AttachmentService;
    use crate::store::memory::MemoryAiStore;
    use crate::testx_client::TestXCoreClient;

    let tmp = std::env::temp_dir().join(format!("testx-ai-genfile-{}", Uuid::new_v4()));
    let store: Arc<dyn crate::store::AiStore> = Arc::new(MemoryAiStore::new());
    let attachments = Arc::new(AttachmentService::new(
        Arc::clone(&store),
        tmp.clone(),
        24,
        String::new(),
        String::new(),
    ));
    let kb_store: Arc<dyn crate::knowledge::store::KbStore> =
        Arc::new(crate::knowledge::store::MemoryKbStore::new());
    let gateway = Arc::new(crate::gateway::ModelGateway::new(
        Arc::clone(&store),
        "secret-key",
    ));
    let bm25 = Arc::new(crate::knowledge::bm25::TantivyBm25Index::open_in_ram().unwrap());
    let knowledge = Arc::new(crate::knowledge::KnowledgeService::new(
        kb_store,
        gateway,
        bm25,
        tmp.join("kb"),
        "secret-key",
    ));
    let emitted: Arc<StdMutex<Vec<(String, Value)>>> = Arc::new(StdMutex::new(Vec::new()));
    let emitted_cb = Arc::clone(&emitted);
    let ctx = ToolRuntimeContext {
        session_id: "sess-gen-1".into(),
        user_id: "u1".into(),
        identity: RequestIdentity {
            user_id: "u1".into(),
            username: "tester".into(),
            is_superuser: false,
            delegated_auth: None,
        },
        permission_mode: "request_review".into(),
        delegated_auth: None,
        core_client: TestXCoreClient::new("http://127.0.0.1:1"),
        store: Arc::clone(&store),
        attachments: Arc::clone(&attachments),
        knowledge,
        active_skills: Vec::new(),
        emit_event: Arc::new(move |ev, data| {
            emitted_cb.lock().unwrap().push((ev.to_string(), data));
        }),
        emit_live_event: Arc::new(|_, _| {}),
        pending_ui: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
        parent_harness: Arc::new(StdMutex::new(None)),
        readonly_child_scopes: Arc::new(StdMutex::new(HashSet::new())),
        scope_identities: Arc::new(StdMutex::new(HashMap::new())),
        live_subagents: Arc::new(StdMutex::new(HashMap::new())),
        subagent_semaphore: Arc::new(Semaphore::new(4)),
        subagent_runs: Arc::new(SubagentRunStore::new()),
        subagents_cancel: CancellationToken::new(),
        subagent_bridge: Arc::new(NoopSubagentMailboxBridge),
        tool_timeout_secs: 60,
    };

    let tool = CreateDownloadableFileTool::new(ctx);

    // 1) 生成 .patch 文件并推送 file_generated 事件
    let patch_res = tool
            .execute(
                "tc-1",
                json!({
                    "filename": "fix_login.patch",
                    "content": "--- a/login.py\n+++ b/login.py\n@@ -1 +1 @@\n-timeout = 3\n+timeout = 15\n",
                    "description": "修复登录超时配置"
                }),
                CancellationToken::new(),
                Arc::new(|_| {}),
            )
            .await
            .expect("create patch file");
    let card = &patch_res.details["file_card"];
    assert_eq!(card["filename"], "fix_login.patch");
    assert_eq!(card["extension"], "patch");
    assert!(card["download_url"]
        .as_str()
        .unwrap()
        .ends_with("?download=1"));
    assert_eq!(emitted.lock().unwrap().len(), 1);
    assert_eq!(emitted.lock().unwrap()[0].0, "file_generated");

    // 2) 生成 .csv 文件默认带 UTF-8 BOM 方便 Excel 打开中文
    let csv_res = tool
        .execute(
            "tc-2",
            json!({
                "filename": "失败用例汇总.csv",
                "content": "用例,状态,原因\ntest_a,failed,超时\n"
            }),
            CancellationToken::new(),
            Arc::new(|_| {}),
        )
        .await
        .expect("create csv file");
    let csv_id = csv_res.details["attachment_id"].as_str().unwrap();
    let rec = store.get_attachment(csv_id).await.unwrap();
    let raw = attachments.read_bytes(&rec).await.unwrap();
    assert!(
        raw.starts_with(&[0xEF, 0xBB, 0xBF]),
        "csv must include UTF-8 BOM"
    );

    // 3) 拦截二进制扩展名与 NUL 字节
    let bin_err = tool
        .execute(
            "tc-3",
            json!({ "filename": "evil.exe", "content": "MZ" }),
            CancellationToken::new(),
            Arc::new(|_| {}),
        )
        .await
        .unwrap_err();
    assert!(bin_err.to_string().contains("纯文本"));

    let nul_err = tool
        .execute(
            "tc-4",
            json!({ "filename": "fake.txt", "content": "abc\u{0000}def" }),
            CancellationToken::new(),
            Arc::new(|_| {}),
        )
        .await
        .unwrap_err();
    assert!(nul_err.to_string().contains("NUL"));

    let _ = std::fs::remove_dir_all(&tmp);
}
