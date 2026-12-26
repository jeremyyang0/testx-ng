//! 基于 `AiStore`（PostgreSQL `ai.session_mutations` / 内存仓储）的 `rpi-harness::SessionStorage` 实现。
//!
//! 直接封装 `rpi-harness` 原生 `InMemorySessionStorage`（完整保留序列单调性、分支指针、乐观并发 CAS、
//! `fork_from` 与 `branch_queries`），并在持久化写入点通过 `SessionState` (`indexed-session-v1`) 快照落库：
//! - 零磁盘 JSONL 依赖，重启/多实例可完整恢复会话树；
//! - 零 `rpi-harness` 源码修改；
//! - 瞬时流式帧 (`append_progress`) 仅驻留内存，彻底避免 token 级写库放大。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use rpi_harness::error::{SessionError, SessionResult};
use rpi_harness::session::memory::{InMemorySessionStorage, SystemClock};
use rpi_harness::session::session::DefaultIdGenerator;
use rpi_harness::session::state::SessionState;
use rpi_harness::session::types::{
    AssistantFrameRecord, BranchBounds, Entry, EntryQuery, ForkOptions, HistoryCheckpoint,
    HistoryIdentity, HistoryReplacement, LanePointer, LaneRecord, LogItem, LogOptions,
    MessageSummaryPage, MessageSummaryQuery, MessageWindowPage, MessageWindowQuery,
    OperationStartedRecord, ProvisionedEntry, RecordPage, RecordPageQuery, RecordQuery,
    SessionLaneBranch, SessionMetadata, SessionStats, SessionStorage,
};
use serde_json::Value;

use crate::store::AiStore;

#[derive(Clone)]
pub struct DbSessionStorage {
    session_id: String,
    store: Arc<dyn AiStore>,
    mem: InMemorySessionStorage,
    flush_lock: Arc<tokio::sync::Mutex<()>>,
}

impl DbSessionStorage {
    pub async fn load_or_new(
        store: Arc<dyn AiStore>,
        session_id: impl Into<String>,
        created_ms: i64,
    ) -> SessionResult<Self> {
        Self::load_or_new_with_lock(
            store,
            session_id,
            created_ms,
            Arc::new(tokio::sync::Mutex::new(())),
        )
        .await
    }

    pub async fn load_or_new_with_lock(
        store: Arc<dyn AiStore>,
        session_id: impl Into<String>,
        created_ms: i64,
        flush_lock: Arc<tokio::sync::Mutex<()>>,
    ) -> SessionResult<Self> {
        let sid = session_id.into();
        let rows = store
            .load_session_mutations(&sid)
            .await
            .map_err(|e| SessionError::storage(format!("加载会话状态失败: {e}")))?;

        let state = if let Some((_, last_val)) = rows.into_iter().last() {
            serde_json::from_value::<SessionState>(last_val)
                .map_err(|e| SessionError::storage(format!("反序列化会话快照失败: {e}")))?
        } else {
            SessionState::new()
        };

        let metadata = SessionMetadata {
            id: sid.clone(),
            created_at: created_ms.max(0),
            parent_session_id: None,
        };
        let mem = InMemorySessionStorage::from_state(
            metadata,
            state,
            Arc::new(SystemClock),
            Arc::new(DefaultIdGenerator::new()),
        );
        Ok(Self {
            session_id: sid,
            store,
            mem,
            flush_lock,
        })
    }

    pub async fn fork_to_session(
        &self,
        new_session_id: impl Into<String>,
        options: &ForkOptions,
    ) -> SessionResult<Self> {
        let new_sid = new_session_id.into();
        let meta = SessionMetadata {
            id: new_sid.clone(),
            created_at: chrono::Utc::now().timestamp_millis(),
            parent_session_id: Some(self.session_id.clone()),
        };
        let forked_mem = self.mem.fork_from(
            meta,
            options,
            Arc::new(SystemClock),
            Arc::new(DefaultIdGenerator::new()),
        )?;
        let storage = Self {
            session_id: new_sid,
            store: Arc::clone(&self.store),
            mem: forked_mem,
            flush_lock: Arc::new(tokio::sync::Mutex::new(())),
        };
        storage.flush_snapshot().await?;
        Ok(storage)
    }

    pub fn snapshot_state(&self) -> SessionState {
        self.mem.snapshot_state()
    }

    async fn flush_snapshot_locked(&self) -> SessionResult<()> {
        let snap = self.mem.snapshot_state();
        let val: Value = serde_json::to_value(&snap)
            .map_err(|e| SessionError::storage(format!("序列化会话快照失败: {e}")))?;
        self.store
            .replace_session_mutations(&self.session_id, &[val])
            .await
            .map_err(|e| SessionError::storage(format!("持久化会话快照失败: {e}")))?;
        Ok(())
    }

    async fn flush_snapshot(&self) -> SessionResult<()> {
        let _guard = self.flush_lock.lock().await;
        self.flush_snapshot_locked().await
    }
}

#[async_trait]
impl SessionStorage for DbSessionStorage {
    fn metadata(&self) -> SessionMetadata {
        self.mem.metadata()
    }

    fn is_ephemeral(&self) -> bool {
        false
    }

    async fn get_lanes(&self) -> SessionResult<Vec<LanePointer>> {
        self.mem.get_lanes().await
    }

    async fn lane_branch(&self, lane: &str) -> SessionResult<SessionLaneBranch> {
        self.mem.lane_branch(lane).await
    }

    async fn create_lane(&self, lane: &str, at: Option<&str>) -> SessionResult<()> {
        let _guard = self.flush_lock.lock().await;
        self.mem.create_lane(lane, at).await?;
        self.flush_snapshot_locked().await
    }

    async fn move_lane(&self, lane: &str, to: Option<&str>) -> SessionResult<()> {
        let _guard = self.flush_lock.lock().await;
        self.mem.move_lane(lane, to).await?;
        self.flush_snapshot_locked().await
    }

    async fn append_progress(
        &self,
        records: Vec<AssistantFrameRecord>,
    ) -> SessionResult<Vec<AssistantFrameRecord>> {
        // 瞬时流式帧仅驻留内存，绝不写库
        self.mem.append_progress(records).await
    }

    async fn read_progress(&self, run_id: &str) -> SessionResult<Vec<AssistantFrameRecord>> {
        self.mem.read_progress(run_id).await
    }

    async fn prune_completed_progress(&self) -> SessionResult<usize> {
        self.mem.prune_completed_progress().await
    }

    async fn history_revision(&self) -> SessionResult<u64> {
        self.mem.history_revision().await
    }

    async fn history_generation(&self) -> SessionResult<u64> {
        self.mem.history_generation().await
    }

    async fn history_identity(&self) -> SessionResult<HistoryIdentity> {
        self.mem.history_identity().await
    }

    async fn history_checkpoint(&self) -> SessionResult<Option<HistoryCheckpoint>> {
        self.mem.history_checkpoint().await
    }

    async fn replace_history_if_revision_and_generation(
        &self,
        expected_revision: u64,
        expected_generation: u64,
        replacement: HistoryReplacement,
    ) -> SessionResult<HistoryIdentity> {
        let _guard = self.flush_lock.lock().await;
        let id = self
            .mem
            .replace_history_if_revision_and_generation(
                expected_revision,
                expected_generation,
                replacement,
            )
            .await?;
        self.flush_snapshot_locked().await?;
        Ok(id)
    }

    async fn replace_history_with_checkpoint_if_revision_and_generation(
        &self,
        expected_revision: u64,
        expected_generation: u64,
        checkpoint: HistoryCheckpoint,
    ) -> SessionResult<HistoryIdentity> {
        let _guard = self.flush_lock.lock().await;
        let id = self
            .mem
            .replace_history_with_checkpoint_if_revision_and_generation(
                expected_revision,
                expected_generation,
                checkpoint,
            )
            .await?;
        self.flush_snapshot_locked().await?;
        Ok(id)
    }

    async fn append_entry_if_revision(
        &self,
        entry: ProvisionedEntry,
        lane: &str,
        expected: u64,
    ) -> SessionResult<Entry> {
        let _guard = self.flush_lock.lock().await;
        let e = self
            .mem
            .append_entry_if_revision(entry, lane, expected)
            .await?;
        self.flush_snapshot_locked().await?;
        Ok(e)
    }

    async fn append_record_if_revision(
        &self,
        record: LaneRecord,
        expected: u64,
    ) -> SessionResult<LaneRecord> {
        let _guard = self.flush_lock.lock().await;
        let r = self.mem.append_record_if_revision(record, expected).await?;
        self.flush_snapshot_locked().await?;
        Ok(r)
    }

    async fn append_entry(&self, entry: ProvisionedEntry, lane: &str) -> SessionResult<Entry> {
        let _guard = self.flush_lock.lock().await;
        let e = self.mem.append_entry(entry, lane).await?;
        self.flush_snapshot_locked().await?;
        Ok(e)
    }

    async fn append_record(&self, record: LaneRecord) -> SessionResult<LaneRecord> {
        let _guard = self.flush_lock.lock().await;
        let r = self.mem.append_record(record).await?;
        self.flush_snapshot_locked().await?;
        Ok(r)
    }

    async fn append_queue_cancellations(
        &self,
        records: Vec<LaneRecord>,
    ) -> SessionResult<Vec<LaneRecord>> {
        let _guard = self.flush_lock.lock().await;
        let rs = self.mem.append_queue_cancellations(records).await?;
        self.flush_snapshot_locked().await?;
        Ok(rs)
    }

    async fn message_summaries(
        &self,
        lane: &str,
        query: &MessageSummaryQuery,
    ) -> SessionResult<MessageSummaryPage> {
        self.mem.message_summaries(lane, query).await
    }

    async fn message_window(
        &self,
        lane: &str,
        query: &MessageWindowQuery,
    ) -> SessionResult<MessageWindowPage> {
        self.mem.message_window(lane, query).await
    }

    async fn get_entry(&self, id: &str) -> SessionResult<Option<Entry>> {
        self.mem.get_entry(id).await
    }

    async fn find_entries(&self, query: &EntryQuery) -> SessionResult<Vec<Entry>> {
        self.mem.find_entries(query).await
    }

    async fn find_entries_on_branch(
        &self,
        query: &EntryQuery,
        bounds: &BranchBounds,
        start: &str,
    ) -> SessionResult<Vec<Entry>> {
        self.mem.find_entries_on_branch(query, bounds, start).await
    }

    async fn context_on_branch(
        &self,
        bounds: &BranchBounds,
        start: &str,
    ) -> SessionResult<rpi_harness::session::context::SessionContext> {
        self.mem.context_on_branch(bounds, start).await
    }

    async fn find_records(&self, query: &RecordQuery) -> SessionResult<Vec<LaneRecord>> {
        self.mem.find_records(query).await
    }

    async fn operation_counts(&self, lane: &str) -> SessionResult<BTreeMap<&'static str, u64>> {
        self.mem.operation_counts(lane).await
    }

    async fn record_page(&self, query: &RecordPageQuery) -> SessionResult<RecordPage> {
        self.mem.record_page(query).await
    }

    async fn find_open_operations(
        &self,
        lane: &str,
        limit: Option<usize>,
    ) -> SessionResult<Vec<OperationStartedRecord>> {
        self.mem.find_open_operations(lane, limit).await
    }

    async fn get_log(&self, options: &LogOptions) -> SessionResult<Vec<LogItem>> {
        self.mem.get_log(options).await
    }

    async fn get_name(&self) -> SessionResult<Option<String>> {
        self.mem.get_name().await
    }

    async fn set_name(&self, name: Option<&str>) -> SessionResult<()> {
        let _guard = self.flush_lock.lock().await;
        self.mem.set_name(name).await?;
        self.flush_snapshot_locked().await
    }

    async fn get_label(&self, id: &str) -> SessionResult<Option<String>> {
        self.mem.get_label(id).await
    }

    async fn set_label(&self, id: &str, label: Option<&str>) -> SessionResult<()> {
        let _guard = self.flush_lock.lock().await;
        self.mem.set_label(id, label).await?;
        self.flush_snapshot_locked().await
    }

    async fn get_stats(&self) -> SessionResult<SessionStats> {
        self.mem.get_stats().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::AiSessionRecord;
    use crate::store::memory::MemoryAiStore;
    use crate::store::{SessionMetadataPatch, SessionPromptStartUpdate};
    use chrono::Utc;
    use rpi_harness::session::session::Session;
    use serde_json::json;

    #[tokio::test]
    async fn test_partial_session_updates_never_resurrect_revoked_share_or_deleted_session() {
        let store: Arc<dyn AiStore> = Arc::new(MemoryAiStore::new());
        let sess = store
            .upsert_session(AiSessionRecord {
                id: "s-race-1".into(),
                user_id: "u1".into(),
                username: "alice".into(),
                title: "新对话".into(),
                share_token: Some("tok-initial".into()),
                shared_at: Some(Utc::now()),
                ..Default::default()
            })
            .await
            .unwrap();

        // 1) 回合开始使用局部更新，不覆盖 share_token
        let started = store
            .apply_prompt_session_update(
                &sess.id,
                SessionPromptStartUpdate {
                    auto_title: Some("排查登录失败".into()),
                    model_id: Some("m1".into()),
                    thinking_level: "medium".into(),
                    permission_mode: "request_review".into(),
                    target_machine_code: None,
                    target_work_dir: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(started.title, "排查登录失败");
        assert_eq!(started.share_token.as_deref(), Some("tok-initial"));
        assert_eq!(started.message_count, 1);

        // 2) 长运行期间用户撤销公开分享并重命名会话
        store.set_session_share(&sess.id, None, None).await.unwrap();
        store
            .patch_session(
                &sess.id,
                SessionMetadataPatch {
                    title: Some("用户重命名".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        // 3) 回合结束仅原子递增消息数，绝不能复活已撤销的分享链接或覆盖标题
        let updated = store
            .increment_session_message_count(&sess.id, 1)
            .await
            .unwrap();
        assert!(updated);
        let after = store.get_session(&sess.id).await.unwrap();
        assert!(
            after.share_token.is_none(),
            "revoked share link must stay revoked"
        );
        assert_eq!(after.title, "用户重命名");
        assert_eq!(after.message_count, 2);

        // 4) 运行期间删除会话后，回合结束绝不能复活僵尸会话
        store.delete_session(&sess.id).await.unwrap();
        let after_del = store
            .increment_session_message_count(&sess.id, 1)
            .await
            .unwrap();
        assert!(!after_del);
        assert!(store.get_session(&sess.id).await.is_err());

        // 5) 切换回平台（清空 target_machine_code）自动清空 target_work_dir
        let s2 = store
            .upsert_session(AiSessionRecord {
                id: "s-target-1".into(),
                user_id: "u1".into(),
                username: "alice".into(),
                title: "新对话".into(),
                target_machine_code: Some("WIN-01".into()),
                target_work_dir: Some("D:\\work\\PzAuto".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(s2.target_machine_code.as_deref(), Some("WIN-01"));
        assert_eq!(s2.target_work_dir.as_deref(), Some("D:\\work\\PzAuto"));

        let back_to_platform = store
            .patch_session(
                &s2.id,
                SessionMetadataPatch {
                    target_machine_code: Some(None),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(back_to_platform.target_machine_code.is_none());
        assert!(back_to_platform.target_work_dir.is_none());
    }

    #[tokio::test]
    async fn test_shared_storage_preserves_approval_entries_during_active_turn() {
        let store: Arc<dyn AiStore> = Arc::new(MemoryAiStore::new());
        store
            .upsert_session(AiSessionRecord {
                id: "s-approval-1".into(),
                user_id: "u1".into(),
                username: "alice".into(),
                title: "审批并发测试".into(),
                ..Default::default()
            })
            .await
            .unwrap();

        let shared_lock = Arc::new(tokio::sync::Mutex::new(()));
        let active = Arc::new(
            DbSessionStorage::load_or_new_with_lock(
                Arc::clone(&store),
                "s-approval-1",
                Utc::now().timestamp_millis(),
                shared_lock,
            )
            .await
            .unwrap(),
        );
        let storage_dyn: Arc<dyn SessionStorage> = active;
        let turn_session = Session::new(Arc::clone(&storage_dyn), None);
        let approval_session = Session::new(storage_dyn, None);

        // 模拟运行回合写入与审批卡片确认并发落库
        turn_session
            .append_custom_entry("turn_step", Some(json!({ "step": 1 })))
            .await
            .unwrap();
        approval_session
            .append_custom_entry(
                "platform_action",
                Some(json!({ "audit_id": "a1", "status": "succeeded" })),
            )
            .await
            .unwrap();
        turn_session
            .append_custom_entry("turn_step", Some(json!({ "step": 2 })))
            .await
            .unwrap();

        // 重新从存储加载，验证两条回合条目与审批条目全部完好保留
        let reloaded = DbSessionStorage::load_or_new(
            Arc::clone(&store),
            "s-approval-1",
            Utc::now().timestamp_millis(),
        )
        .await
        .unwrap();
        let entries = reloaded.find_entries(&EntryQuery::default()).await.unwrap();
        let custom_types: Vec<&str> = entries
            .iter()
            .filter_map(|e| match e {
                Entry::Custom(c) => Some(c.custom_type.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            custom_types,
            vec!["turn_step", "platform_action", "turn_step"]
        );
    }
}
