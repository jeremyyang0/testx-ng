use chrono::{DateTime, Utc};
use futures_util::stream::{self, StreamExt};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, Notify};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use uuid::Uuid;

use crate::domain;
use crate::hci::{ensure_rustls_provider, CloneService};
use crate::service::bridge_service::clone_clean_string_map;
use crate::service::framework_service::{render_command_template, render_env_map};
use crate::service::{
    aggregate_shards_to_allure_server, inject_credentials_into_repo_url,
    resolve_execution_commands_with_extra, AllureServerOutcome, CredentialService, NotifierService,
    ResolvedCommands, TokenService,
};
use crate::store::{MachineExecutionPatch, Store};

const DISPATCH_BACKOFF_BASE_SECS: u64 = 5;
const DISPATCH_BACKOFF_MAX_SECS: u64 = 300;
const DISPATCH_MAX_CONCURRENT_HTTP: usize = 16;

/// 单台机器派发不可达指数退避状态（避免不可达测试机每 500ms 产生海量失败分配记录并阻塞全局调度锁）。
#[derive(Debug, Clone)]
struct MachineDispatchBackoff {
    failures: u32,
    next_retry_at: Instant,
    _last_error: String,
}

/// 在全局调度锁内已完成数据库租约预留、待锁外并发发送 HTTP 派发指令的任务项。
struct ReservedDispatch {
    task: domain::Task,
    alloc: domain::Allocation,
    agent_url: String,
    machine_code: String,
    role: String,
    dispatch_mode: String,
    has_collect: bool,
    assign_collector: bool,
    bridge_req: Value,
}

type WakeFn = Arc<dyn Fn() + Send + Sync>;

/// 宿主机系统时钟前跳保护状态（防止 NTP 校时向前跳变触发全池误判心跳超时）。
struct ClockJumpGuard {
    last_mono: Instant,
    last_wall: DateTime<Utc>,
    grace_until: Option<Instant>,
}

impl ClockJumpGuard {
    fn new() -> Self {
        Self {
            last_mono: Instant::now(),
            last_wall: Utc::now(),
            grace_until: None,
        }
    }

    /// 检测墙钟是否相对单调时钟大幅向前跳变（>5s）；若命中或在宽限期内返回 `true`。
    fn check_and_update(
        &mut self,
        mono_now: Instant,
        wall_now: DateTime<Utc>,
        grace_duration: Duration,
    ) -> (bool, Option<i64>) {
        let mono_delta_ms = mono_now
            .saturating_duration_since(self.last_mono)
            .as_millis() as i64;
        let wall_delta_ms = (wall_now - self.last_wall).num_milliseconds();
        self.last_mono = mono_now;
        self.last_wall = wall_now;

        let forward_skew_ms = wall_delta_ms - mono_delta_ms;
        if forward_skew_ms > 5_000 {
            let until = mono_now + grace_duration;
            self.grace_until = Some(match self.grace_until {
                Some(prev) if prev > until => prev,
                _ => until,
            });
            return (true, Some(forward_skew_ms));
        }

        if let Some(until) = self.grace_until {
            if mono_now < until {
                return (true, None);
            }
            self.grace_until = None;
        }
        (false, None)
    }
}

/// Dispatcher 负责将待执行任务分配给空闲在线的 PZAgent、转发取消指令、
/// 监控心跳超时自动重排批次，以及在平台原生 xrun 队列全部终态时自动收敛任务。
pub struct Dispatcher {
    repo: Arc<dyn Store>,
    tokens: Arc<TokenService>,
    credentials: RwLock<Option<Arc<CredentialService>>>,
    notifier: RwLock<Option<Arc<NotifierService>>>,
    open_api_base_url: String,
    heartbeat_timeout: Duration,
    http_client: reqwest::Client,
    wake: Arc<Notify>,
    hci_wake: RwLock<Option<WakeFn>>,
    hci_clone: RwLock<Option<Arc<CloneService>>>,
    reconcile_mu: Mutex<()>,
    collector_allocs: Arc<RwLock<HashMap<String, String>>>,
    server_aggregating: Arc<RwLock<HashSet<String>>>,
    dispatch_backoff: RwLock<HashMap<String, MachineDispatchBackoff>>,
    clock_guard: RwLock<ClockJumpGuard>,
}

impl Dispatcher {
    pub fn new(
        repo: Arc<dyn Store>,
        tokens: Arc<TokenService>,
        open_api_base_url: &str,
        heartbeat_timeout: Duration,
    ) -> Self {
        ensure_rustls_provider();
        let heartbeat_timeout = if heartbeat_timeout < Duration::from_secs(3) {
            Duration::from_secs(45)
        } else {
            heartbeat_timeout
        };
        let http_client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            repo,
            tokens,
            credentials: RwLock::new(None),
            notifier: RwLock::new(None),
            open_api_base_url: open_api_base_url.trim_end_matches('/').to_string(),
            heartbeat_timeout,
            http_client,
            wake: Arc::new(Notify::new()),
            hci_wake: RwLock::new(None),
            hci_clone: RwLock::new(None),
            reconcile_mu: Mutex::new(()),
            collector_allocs: Arc::new(RwLock::new(HashMap::new())),
            server_aggregating: Arc::new(RwLock::new(HashSet::new())),
            dispatch_backoff: RwLock::new(HashMap::new()),
            clock_guard: RwLock::new(ClockJumpGuard::new()),
        }
    }

    /// 清除指定测试机的派发不可达退避状态（例如 Agent 重新注册更新 IP/端口或派发成功后调用）。
    pub fn clear_machine_backoff(&self, machine_code: &str) {
        self.dispatch_backoff.write().unwrap().remove(machine_code);
    }

    /// 检查机器当前是否处于派发不可达退避冷却窗口内。
    pub fn is_machine_backed_off(&self, machine_code: &str) -> bool {
        let now = Instant::now();
        self.dispatch_backoff
            .read()
            .unwrap()
            .get(machine_code)
            .is_some_and(|b| now < b.next_retry_at)
    }

    fn snapshot_backed_off_machines(&self) -> HashSet<String> {
        let now = Instant::now();
        self.dispatch_backoff
            .read()
            .unwrap()
            .iter()
            .filter(|&(_code, b)| now < b.next_retry_at)
            .map(|(code, _b)| code.clone())
            .collect()
    }

    fn record_dispatch_failure(&self, machine_code: &str, err: &str) -> (u32, Duration) {
        let mut map = self.dispatch_backoff.write().unwrap();
        let failures = map
            .get(machine_code)
            .map(|b| b.failures.saturating_add(1))
            .unwrap_or(1);
        let shift = failures.saturating_sub(1).min(6);
        let delay_secs = (DISPATCH_BACKOFF_BASE_SECS.saturating_mul(1u64 << shift))
            .min(DISPATCH_BACKOFF_MAX_SECS);
        let delay = Duration::from_secs(delay_secs);
        map.insert(
            machine_code.to_string(),
            MachineDispatchBackoff {
                failures,
                next_retry_at: Instant::now() + delay,
                _last_error: err.to_string(),
            },
        );
        (failures, delay)
    }

    pub fn set_hci_wake<F>(&self, f: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        *self.hci_wake.write().unwrap() = Some(Arc::new(f));
    }

    fn notify_hci(&self) {
        if let Some(fn_wake) = self.hci_wake.read().unwrap().as_ref() {
            fn_wake();
        }
    }

    pub fn set_credentials(&self, c: Arc<CredentialService>) {
        *self.credentials.write().unwrap() = Some(c);
    }

    pub fn set_notifier(&self, n: Arc<NotifierService>) {
        *self.notifier.write().unwrap() = Some(n);
    }

    pub fn set_hci_clone(&self, cs: Arc<CloneService>) {
        *self.hci_clone.write().unwrap() = Some(cs);
    }

    async fn notify_terminal(&self, task: domain::Task) {
        let hci_clone = self.hci_clone.read().unwrap().clone();
        if let Some(cs) = hci_clone {
            let destroy_claimed = domain::is_aborted_task_status(&task.status);
            let reason = if !task.error_message.trim().is_empty() {
                task.error_message.trim().to_string()
            } else {
                format!("任务状态变更为 {}", task.status)
            };
            cs.on_task_stopped(&task.id, destroy_claimed, &reason).await;
        }
        let notifier = self.notifier.read().unwrap().clone();
        if let Some(n) = notifier {
            n.notify_task_terminal(task).await;
        }
    }

    /// 返回内部唤醒句柄，供 HCI Orchestrator 双向联动。
    pub fn wake_handle(&self) -> Arc<Notify> {
        Arc::clone(&self.wake)
    }

    /// 非阻塞唤醒调度器立即执行一次对账与派发。
    pub fn notify(&self) {
        self.wake.notify_one();
    }

    /// 启动后台调度与心跳超时监控循环，随 cancel 取消优雅退出。
    pub async fn run(self: Arc<Self>, cancel: CancellationToken) {
        let mut ticker = tokio::time::interval(Duration::from_millis(500));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut tick_count: u64 = 0;
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = self.wake.notified() => {
                    self.reconcile_dispatch_only().await;
                }
                _ = ticker.tick() => {
                    tick_count = tick_count.wrapping_add(1);
                    if tick_count % 2 == 1 {
                        self.reconcile_once().await;
                    } else {
                        self.reconcile_dispatch_only().await;
                    }
                }
            }
        }
    }

    /// 执行一轮完整对账：失联机器回收 → 分布式完成态收敛 → 锁内预留租约 → 锁外并发派发。
    pub async fn reconcile_once(&self) {
        let reserved = {
            let _guard = self.reconcile_mu.lock().await;
            let prefetched_machines = self.reap_stale_machines().await;
            self.reconcile_distributed_completion().await;
            self.plan_and_reserve_dispatches(prefetched_machines).await
        };
        self.execute_reserved_dispatches(reserved).await;
    }

    /// 事件唤醒轻量化对账：跳过心跳超时全池扫描，锁内收敛并预留租约，锁外并发派发。
    async fn reconcile_dispatch_only(&self) {
        let reserved = {
            let _guard = self.reconcile_mu.lock().await;
            self.reconcile_distributed_completion().await;
            self.plan_and_reserve_dispatches(None).await
        };
        self.execute_reserved_dispatches(reserved).await;
    }

    /// 向任务所有活跃租约的 PZAgent 并发发送取消命令。
    pub async fn cancel_task_agents(&self, task_id: &str, reason: &str) {
        self.collector_allocs.write().unwrap().remove(task_id);
        let Ok(allocs) = self.repo.list_allocations_by_task(task_id).await else {
            return;
        };
        let body = json!({ "reason": reason });
        let mut handles = Vec::new();
        for alloc in allocs {
            if !is_allocation_active(&alloc.status) || alloc.agent_url.trim().is_empty() {
                continue;
            }
            let repo = Arc::clone(&self.repo);
            let client = self.http_client.clone();
            let payload = body.clone();
            handles.push(tokio::spawn(async move {
                let mut a = alloc;
                let url = format!(
                    "{}/api/v1/agent/executions/{}/cancel",
                    a.agent_url.trim_end_matches('/'),
                    a.id
                );
                match client.post(&url).json(&payload).send().await {
                    Err(err) => {
                        warn!(
                            allocation_id = %a.id,
                            error = %err,
                            "转发取消指令到 PZAgent 失败，直接回收租约"
                        );
                        a.status = "cancelled".to_string();
                        a.failure_reason = "任务已取消且 Agent 不可达".to_string();
                        a.released_at = Some(Utc::now());
                        let task_id = a.task_id.clone();
                        let alloc_id = a.id.clone();
                        let _ = repo.update_allocation(a).await;
                        let _ = repo.release_allocation_batches(&task_id, &alloc_id).await;
                    }
                    Ok(resp) => {
                        if resp.status() == reqwest::StatusCode::NOT_FOUND {
                            a.status = "cancelled".to_string();
                            a.released_at = Some(Utc::now());
                            let task_id = a.task_id.clone();
                            let alloc_id = a.id.clone();
                            let _ = repo.update_allocation(a).await;
                            let _ = repo.release_allocation_batches(&task_id, &alloc_id).await;
                        }
                    }
                }
            }));
        }
        for h in handles {
            let _ = h.await;
        }
    }

    async fn reap_stale_machines(&self) -> Option<Vec<domain::Machine>> {
        let now = Utc::now();
        let mono_now = Instant::now();
        let (in_clock_grace, jump_ms) = self.clock_guard.write().unwrap().check_and_update(
            mono_now,
            now,
            self.heartbeat_timeout,
        );
        if let Some(skew_ms) = jump_ms {
            warn!(
                forward_skew_ms = skew_ms,
                grace_secs = self.heartbeat_timeout.as_secs(),
                "检测到宿主机系统时钟向前跳变，已自动顺延心跳超时检测宽限窗口"
            );
        }
        if in_clock_grace {
            return None;
        }

        let Ok(mut machines) = self.repo.list_machines().await else {
            return None;
        };
        let timeout_ms = self.heartbeat_timeout.as_millis() as i64;
        let cutoff = now - chrono::Duration::milliseconds(timeout_ms);
        let mut stale_set = HashSet::new();

        for m in &mut machines {
            let elapsed_ms = (now - m.last_heartbeat_at).num_milliseconds();
            if m.agent_status == "online" && elapsed_ms > timeout_ms {
                let code = m.machine_code.clone();
                let updated = self
                    .repo
                    .update_machine_execution_state(
                        &code,
                        MachineExecutionPatch {
                            agent_status: Some("offline".to_string()),
                            execution_status: Some("unknown".to_string()),
                            current_execution_id: Some(String::new()),
                            current_task_id: Some(String::new()),
                            hci_idle_since: Some(None),
                            preserve_deleting: true,
                            preserve_maintenance: true,
                            preserve_ai_diag: true,
                            require_heartbeat_before: Some(cutoff),
                            ..Default::default()
                        },
                    )
                    .await
                    .unwrap_or(false);
                if !updated {
                    continue;
                }
                stale_set.insert(code.clone());
                m.agent_status = "offline".to_string();
                if m.execution_status != "deleting" && m.execution_status != "maintenance" {
                    m.execution_status = "unknown".to_string();
                }
                m.current_execution_id.clear();
                m.current_task_id.clear();
                m.hci_idle_since = None;
                warn!(
                    machine_code = %code,
                    elapsed_ms,
                    timeout_ms,
                    "检测到 PZAgent 心跳超时，已置为 offline"
                );
            }
        }
        if stale_set.is_empty() {
            return Some(machines);
        }

        let Ok(active_allocs) = self.repo.list_active_allocations().await else {
            return Some(machines);
        };
        for mut alloc in active_allocs {
            if !stale_set.contains(&alloc.machine_code) {
                continue;
            }
            let alloc_id = alloc.id.clone();
            let task_id = alloc.task_id.clone();
            let machine_code = alloc.machine_code.clone();
            let role = alloc.role.clone();
            alloc.status = "failed".to_string();
            alloc.failure_reason = "Agent 心跳超时".to_string();
            alloc.released_at = Some(now);
            let _ = self.repo.update_allocation(alloc).await;
            let _ = self
                .tokens
                .revoke_allocation(&alloc_id, "heartbeat_timeout")
                .await;

            if role == "worker" {
                let requeued = self
                    .repo
                    .release_allocation_batches(&task_id, &alloc_id)
                    .await
                    .unwrap_or(0);
                warn!(
                    task_id = %task_id,
                    machine_code = %machine_code,
                    requeued_cases = requeued,
                    "Worker 心跳超时，已重排未完成批次"
                );
                continue;
            }

            // 报告合并失败不算任务失败：aggregator 心跳超时仍按用例统计收敛为 completed
            if role == "aggregator" {
                if let Ok(mut task) = self.repo.get_task(&task_id).await {
                    if !domain::is_terminal_task_status(&task.status) {
                        let (total, passed, failed, errored, skipped) =
                            self.resolve_case_counts(&task).await;
                        task.total_cases = total;
                        task.passed_cases = passed;
                        task.failed_cases = failed;
                        task.error_cases = errored;
                        task.skipped_cases = skipped;
                        task.status = "completed".to_string();
                        task.result = if failed > 0 || errored > 0 {
                            "failed".to_string()
                        } else {
                            "passed".to_string()
                        };
                        task.progress = 100;
                        task.summary = format!(
                            "共 {total} 条用例：通过 {passed}，失败 {failed}，错误 {errored}，跳过 {skipped}；报告合并失败（不影响任务结果）：聚合执行机 {machine_code} 心跳超时"
                        );
                        task.completed_at = Some(now);
                        let tid = task.id.clone();
                        if self.repo.update_task(task.clone()).await.is_ok() {
                            let _ = self
                                .tokens
                                .revoke_task(&tid, "aggregator_heartbeat_timeout")
                                .await;
                            self.collector_allocs.write().unwrap().remove(&tid);
                            self.notify_terminal(task).await;
                            warn!(
                                task_id = %tid,
                                machine_code = %machine_code,
                                "Aggregator 心跳超时，报告合并失败但不影响任务完成状态"
                            );
                        }
                    }
                }
                continue;
            }

            if let Ok(mut task) = self.repo.get_task(&task_id).await {
                if !domain::is_terminal_task_status(&task.status) {
                    task.status = "error".to_string();
                    task.result = "error".to_string();
                    task.error_message = format!("执行机 {machine_code} Agent 心跳超时");
                    task.completed_at = Some(now);
                    if self.repo.update_task(task.clone()).await.is_ok() {
                        let _ = self.tokens.revoke_task(&task.id, "heartbeat_timeout").await;
                        self.notify_terminal(task).await;
                    }
                }
            }
        }
        Some(machines)
    }

    async fn reconcile_distributed_completion(&self) {
        let Ok(tasks) = self.repo.list_active_tasks().await else {
            return;
        };
        if tasks.is_empty() {
            return;
        }
        let now = Utc::now();

        for mut task in tasks {
            if domain::is_terminal_task_status(&task.status) {
                continue;
            }
            if task.queue_state != "ready" && task.queue_state != "empty" {
                continue;
            }

            if task.queue_state == "empty" {
                task.status = "completed".to_string();
                task.result = "passed".to_string();
                task.progress = 100;
                task.summary = "用例收集为空（0 条待执行用例）".to_string();
                task.completed_at = Some(now);
                let tid = task.id.clone();
                if self.repo.update_task(task.clone()).await.is_ok() {
                    let _ = self.tokens.revoke_task(&tid, "queue_empty").await;
                    self.collector_allocs.write().unwrap().remove(&tid);
                    self.notify_terminal(task).await;
                }
                continue;
            }

            let Ok(summary) = self.repo.summarize_task_cases(&task.id).await else {
                continue;
            };
            if !summary.all_terminal() {
                continue;
            }
            let total = summary.total;
            let passed = summary.passed;
            let failed = summary.failed;
            let errored = summary.errored;
            let skipped = summary.skipped;

            let allocs = self
                .repo
                .list_allocations_by_task(&task.id)
                .await
                .unwrap_or_default();
            let mut has_active_worker = false;
            let mut has_aggregator_alloc = false;
            let mut has_active_aggregator = false;
            let mut aggregator_failure_reason = String::new();
            for a in &allocs {
                if a.role == "worker" && is_allocation_active(&a.status) {
                    has_active_worker = true;
                }
                if a.role == "aggregator" {
                    has_aggregator_alloc = true;
                    if is_allocation_active(&a.status) {
                        has_active_aggregator = true;
                    } else if matches!(a.status.as_str(), "failed" | "cancelled")
                        && !a.failure_reason.trim().is_empty()
                    {
                        aggregator_failure_reason = a.failure_reason.trim().to_string();
                    }
                }
            }

            if task.framework_snapshot.capabilities.shard_artifacts && has_active_worker {
                continue;
            }

            if task.framework_snapshot.capabilities.shard_artifacts {
                if has_active_aggregator
                    || self.server_aggregating.read().unwrap().contains(&task.id)
                {
                    continue;
                }
                match self.resolve_aggregate_mode(&task).await {
                    domain::EffectiveAggregateMode::AllureServer { url, version } => {
                        if task.result_url.is_empty() {
                            let inserted = self
                                .server_aggregating
                                .write()
                                .unwrap()
                                .insert(task.id.clone());
                            if inserted {
                                task.total_cases = total;
                                task.passed_cases = passed;
                                task.failed_cases = failed;
                                task.error_cases = errored;
                                task.skipped_cases = skipped;
                                if task.progress < 99 {
                                    task.progress = 99;
                                }
                                task.status = "aggregating".to_string();
                                task.summary = format!(
                                    "共 {total} 条用例已执行完毕（通过 {passed}，失败 {failed}，错误 {errored}，跳过 {skipped}），正在向 Allure 报告服务器生成报告..."
                                );
                                let tid = task.id.clone();
                                if self.repo.update_task(task).await.is_ok() {
                                    info!(
                                        task_id = %tid,
                                        allure_server_url = %url,
                                        "全部用例已终态，启动平台内置 Allure 报告服务器聚合推送"
                                    );
                                    self.spawn_allure_server_aggregation(tid, url, version);
                                } else {
                                    self.server_aggregating.write().unwrap().remove(&tid);
                                }
                            }
                            continue;
                        }
                    }
                    domain::EffectiveAggregateMode::Command => {
                        if !has_aggregator_alloc {
                            task.total_cases = total;
                            task.passed_cases = passed;
                            task.failed_cases = failed;
                            task.error_cases = errored;
                            task.skipped_cases = skipped;
                            if task.progress < 99 {
                                task.progress = 99;
                            }
                            task.status = "aggregating".to_string();
                            task.summary = format!(
                                "共 {total} 条用例已执行完毕（通过 {passed}，失败 {failed}，错误 {errored}，跳过 {skipped}），正在聚合分片报告..."
                            );
                            let tid = task.id.clone();
                            if self.repo.update_task(task).await.is_ok() {
                                info!(
                                    task_id = %tid,
                                    "全部用例已终态且配置了 aggregate 命令，转入后置聚合阶段"
                                );
                            }
                            continue;
                        }
                    }
                    domain::EffectiveAggregateMode::None => {}
                }
            }

            task.status = "completed".to_string();
            task.result = if failed > 0 || errored > 0 {
                "failed".to_string()
            } else {
                "passed".to_string()
            };
            task.total_cases = total;
            task.passed_cases = passed;
            task.failed_cases = failed;
            task.error_cases = errored;
            task.skipped_cases = skipped;
            task.progress = 100;
            let base_summary = format!(
                "共 {total} 条用例：通过 {passed}，失败 {failed}，错误 {errored}，跳过 {skipped}"
            );
            task.summary = if has_aggregator_alloc
                && task.result_url.is_empty()
                && !aggregator_failure_reason.is_empty()
            {
                format!(
                    "{base_summary}；报告合并失败（不影响任务结果）：{aggregator_failure_reason}"
                )
            } else {
                base_summary
            };
            task.completed_at = Some(now);
            let tid = task.id.clone();
            let result_label = task.result.clone();
            if self.repo.update_task(task.clone()).await.is_ok() {
                let _ = self.tokens.revoke_task(&tid, "task_completed").await;
                self.collector_allocs.write().unwrap().remove(&tid);
                self.notify_terminal(task).await;
                info!(
                    task_id = %tid,
                    result = %result_label,
                    "平台原生 xrun 任务全部用例终态，已自动收敛"
                );
            }
        }
    }

    async fn plan_and_reserve_dispatches(
        &self,
        prefetched_machines: Option<Vec<domain::Machine>>,
    ) -> Vec<ReservedDispatch> {
        let mut reserved = Vec::new();
        let Ok(tasks) = self.repo.list_active_tasks().await else {
            return reserved;
        };
        if tasks.is_empty() {
            return reserved;
        }
        let machines = match prefetched_machines {
            Some(m) => m,
            None => match self.repo.list_machines().await {
                Ok(m) => m,
                Err(_) => return reserved,
            },
        };
        if machines.is_empty() {
            return reserved;
        }
        let Ok(active_allocs) = self.repo.list_active_allocations().await else {
            return reserved;
        };

        let mut busy_machines: HashSet<String> = HashSet::with_capacity(active_allocs.len());
        let mut active_count_by_task: HashMap<String, i32> = HashMap::new();
        for a in &active_allocs {
            busy_machines.insert(a.machine_code.clone());
            *active_count_by_task.entry(a.task_id.clone()).or_insert(0) += 1;
        }
        // 跳过处于派发不可达指数退避冷却期的机器，避免每 500ms 重复尝试并制造海量无效分配记录
        let backed_off = self.snapshot_backed_off_machines();
        busy_machines.extend(backed_off.iter().cloned());

        // 正在执行「模板机预命令」或克隆中的源模板机暂不参与常规任务派发，避免刚拉起即被抢占
        if let Ok(active_clones) = self.repo.list_active_hci_clone_operations().await {
            let preparing_sources: HashSet<(&str, &str)> = active_clones
                .iter()
                .filter(|op| {
                    op.action == "clone"
                        && matches!(
                            op.status.as_str(),
                            "pending" | "preparing_template" | "cloning"
                        )
                        && !op.source_vm_id.is_empty()
                })
                .map(|op| (op.cluster_id.as_str(), op.source_vm_id.as_str()))
                .collect();
            if !preparing_sources.is_empty() {
                for m in &machines {
                    if m.is_hci_managed()
                        && preparing_sources
                            .contains(&(m.hci_cluster_id.as_str(), m.hci_vm_id.as_str()))
                    {
                        busy_machines.insert(m.machine_code.clone());
                    }
                }
            }
        }

        for mut task in tasks {
            if domain::is_terminal_task_status(&task.status) {
                continue;
            }
            let Ok(proj) = self.repo.get_project(&task.project_id).await else {
                continue;
            };
            let Ok(fw) = self.repo.get_framework(&task.framework_name).await else {
                continue;
            };

            // 后置聚合阶段：仅 command 聚合模式需要派发 1 台空闲机以 role=aggregator + dispatch_mode=oneshot 执行 commands.aggregate
            if task.status == "aggregating" {
                let effective_mode = fw
                    .execution_spec
                    .merge_with(&proj.execution_spec_override)
                    .effective_aggregate_mode();
                if !matches!(effective_mode, domain::EffectiveAggregateMode::Command) {
                    continue;
                }
                let all_task_allocs = self
                    .repo
                    .list_allocations_by_task(&task.id)
                    .await
                    .unwrap_or_default();
                if all_task_allocs.iter().any(|a| a.role == "aggregator") {
                    continue;
                }
                let mut eligible_count = 0usize;
                let mut resolve_failed_count = 0usize;
                let mut last_resolve_err = String::new();
                for m in &machines {
                    if !is_machine_eligible(m, &proj, &task, &busy_machines) {
                        continue;
                    }
                    eligible_count += 1;
                    let mut cmds = match resolve_execution_commands_with_extra(
                        &fw,
                        &proj,
                        "aggregate",
                        &m.os_type,
                        &task.params,
                        &task.retry_targets,
                        &task.branch,
                        &task.extra_cli_args,
                    ) {
                        Ok(c) => c,
                        Err(err) => {
                            resolve_failed_count += 1;
                            last_resolve_err = err.to_string();
                            warn!(
                                task_id = %task.id,
                                machine = %m.machine_code,
                                error = %err,
                                "解析 aggregate 命令失败，跳过派发"
                            );
                            continue;
                        }
                    };
                    let alloc_id = Uuid::new_v4().to_string();
                    let agent_url = format!("http://{}:{}", m.advertise_host, m.api_port);
                    let mut alloc = domain::Allocation {
                        id: alloc_id.clone(),
                        task_id: task.id.clone(),
                        machine_code: m.machine_code.clone(),
                        role: "aggregator".to_string(),
                        status: "allocated".to_string(),
                        agent_url: agent_url.clone(),
                        allocated_at: Utc::now(),
                        ..Default::default()
                    };
                    // 数据库层原子校验任务未终态并独占机器活跃租约，防止已取消任务被重新拉起
                    if self.repo.create_allocation(alloc.clone()).await.is_err() {
                        continue;
                    }
                    let ttl = Duration::from_secs((task.timeout_seconds.max(0) as u64) + 1800);
                    let Ok((raw_token, _)) = self
                        .tokens
                        .issue(&task.id, &alloc_id, &m.machine_code, "aggregator", ttl)
                        .await
                    else {
                        alloc.status = "cancelled".to_string();
                        alloc.released_at = Some(Utc::now());
                        let _ = self.repo.update_allocation(alloc).await;
                        continue;
                    };
                    let dispatch_proj = self.with_resolved_git_credential(&proj, &mut cmds).await;
                    let bridge_req = build_bridge_execution_payload(
                        &task,
                        &dispatch_proj,
                        &alloc_id,
                        "aggregator",
                        "aggregate",
                        "oneshot",
                        &cmds,
                        "",
                        &self.open_api_base_url,
                        &raw_token,
                    );
                    busy_machines.insert(m.machine_code.clone());
                    *active_count_by_task.entry(task.id.clone()).or_insert(0) += 1;
                    reserved.push(ReservedDispatch {
                        task: task.clone(),
                        alloc,
                        agent_url,
                        machine_code: m.machine_code.clone(),
                        role: "aggregator".to_string(),
                        dispatch_mode: "oneshot".to_string(),
                        has_collect: false,
                        assign_collector: false,
                        bridge_req,
                    });
                    break;
                }
                // 所有可用候选执行机都无法解析 aggregate 命令时，不卡死在 aggregating，直接按用例结果收敛
                if eligible_count > 0 && resolve_failed_count == eligible_count {
                    let (total, passed, failed, errored, skipped) =
                        self.resolve_case_counts(&task).await;
                    task.total_cases = total;
                    task.passed_cases = passed;
                    task.failed_cases = failed;
                    task.error_cases = errored;
                    task.skipped_cases = skipped;
                    task.status = "completed".to_string();
                    task.result = if failed > 0 || errored > 0 {
                        "failed".to_string()
                    } else {
                        "passed".to_string()
                    };
                    task.progress = 100;
                    task.completed_at = Some(Utc::now());
                    task.summary = format!(
                        "共 {total} 条用例：通过 {passed}，失败 {failed}，错误 {errored}，跳过 {skipped}；报告合并失败（不影响任务结果）：{last_resolve_err}"
                    );
                    let tid = task.id.clone();
                    if self.repo.update_task(task.clone()).await.is_ok() {
                        let _ = self.tokens.revoke_task(&tid, "task_completed").await;
                        self.collector_allocs.write().unwrap().remove(&tid);
                        self.notify_terminal(task).await;
                    }
                }
                continue;
            }

            let use_batch_queue = fw.capabilities.case_queue_distributed;
            let mut desired = task.parallelism.max(1);

            // 若队列已就绪，动态扩容上限不超过剩余未认领用例数
            if use_batch_queue && task.queue_state == "ready" {
                if let Ok(summary) = self.repo.summarize_task_cases(&task.id).await {
                    let pending = summary.unclaimed_pending;
                    if pending == 0 {
                        continue;
                    }
                    let active_cnt = *active_count_by_task.get(&task.id).unwrap_or(&0);
                    desired = desired.min(active_cnt + pending);
                }
            }

            if *active_count_by_task.get(&task.id).unwrap_or(&0) >= desired {
                continue;
            }

            let all_task_allocs = self
                .repo
                .list_allocations_by_task(&task.id)
                .await
                .unwrap_or_default();

            // 记录当前任务已失败的 worker 机器（禁止同任务无限重派同一坏机），以及仍在活跃的租约/收集者
            let mut failed_worker_machines: HashSet<String> = HashSet::new();
            let mut active_task_alloc_ids: HashSet<String> = HashSet::new();
            let mut active_task_machines: HashSet<String> = HashSet::new();
            let mut last_failure_reason = String::new();
            for a in &all_task_allocs {
                if is_allocation_active(&a.status) {
                    active_task_alloc_ids.insert(a.id.clone());
                    active_task_machines.insert(a.machine_code.clone());
                } else if a.role == "worker" && a.status == "failed" {
                    failed_worker_machines.insert(a.machine_code.clone());
                    if !a.failure_reason.trim().is_empty() {
                        last_failure_reason = a.failure_reason.trim().to_string();
                    }
                }
            }
            let mut has_active_collector = if use_batch_queue && task.queue_state == "collecting" {
                let recorded = self.collector_allocs.read().unwrap().get(&task.id).cloned();
                match recorded {
                    Some(cid) => active_task_alloc_ids.contains(&cid),
                    None => !active_task_alloc_ids.is_empty(),
                }
            } else {
                true
            };

            let pref = task.preferred_machine_code.trim().to_string();
            // 多机并行模式（desired > 1）指定主节点时按“优先调度”语义将主节点前置排序：
            // 主节点可用时优先由其承担首机收集与执行；若主节点离线/关机/退避/忙碌，则平滑降级到其余就绪机器，杜绝克隆机全部空闲死锁。
            // 单机模式（desired == 1）保持严格等待指定机器的约束。
            let ordered_machines: Vec<&domain::Machine> = if !pref.is_empty() && desired > 1 {
                let mut preferred_first = Vec::with_capacity(machines.len());
                for m in &machines {
                    if m.machine_code.eq_ignore_ascii_case(&pref) {
                        preferred_first.push(m);
                    }
                }
                for m in &machines {
                    if !m.machine_code.eq_ignore_ascii_case(&pref) {
                        preferred_first.push(m);
                    }
                }
                preferred_first
            } else {
                machines.iter().collect()
            };

            for m in ordered_machines {
                if *active_count_by_task.get(&task.id).unwrap_or(&0) >= desired {
                    break;
                }
                if use_batch_queue && failed_worker_machines.contains(&m.machine_code) {
                    continue;
                }
                if !is_machine_eligible(m, &proj, &task, &busy_machines) {
                    continue;
                }
                if !pref.is_empty() && desired == 1 && !m.machine_code.eq_ignore_ascii_case(&pref) {
                    continue;
                }

                let (role, stage, mut dispatch_mode, assign_collector) = if use_batch_queue {
                    (
                        "worker",
                        "execute",
                        "batch_worker",
                        task.queue_state == "collecting" && !has_active_collector,
                    )
                } else {
                    ("standalone", "standalone", "oneshot", false)
                };

                let mut cmds = match resolve_execution_commands_with_extra(
                    &fw,
                    &proj,
                    stage,
                    &m.os_type,
                    &task.params,
                    &task.retry_targets,
                    &task.branch,
                    &task.extra_cli_args,
                ) {
                    Ok(c) => c,
                    Err(err) => {
                        warn!(
                            task_id = %task.id,
                            machine = %m.machine_code,
                            error = %err,
                            "解析框架命令失败，跳过派发"
                        );
                        continue;
                    }
                };
                if use_batch_queue && cmds.batch_mode == "framework_loop" {
                    dispatch_mode = "oneshot";
                }

                let alloc_id = Uuid::new_v4().to_string();
                let agent_url = format!("http://{}:{}", m.advertise_host, m.api_port);
                let mut alloc = domain::Allocation {
                    id: alloc_id.clone(),
                    task_id: task.id.clone(),
                    machine_code: m.machine_code.clone(),
                    role: role.to_string(),
                    status: "allocated".to_string(),
                    agent_url: agent_url.clone(),
                    allocated_at: Utc::now(),
                    ..Default::default()
                };
                // 原子校验任务未终态并占用活跃机器租约：若任务刚被取消则直接中止该任务后续派发
                if self.repo.create_allocation(alloc.clone()).await.is_err() {
                    if let Ok(fresh) = self.repo.get_task(&task.id).await {
                        if domain::is_terminal_task_status(&fresh.status) {
                            break;
                        }
                    }
                    continue;
                }

                let ttl = Duration::from_secs((task.timeout_seconds.max(0) as u64) + 1800);
                let Ok((raw_token, _)) = self
                    .tokens
                    .issue(&task.id, &alloc_id, &m.machine_code, role, ttl)
                    .await
                else {
                    alloc.status = "cancelled".to_string();
                    alloc.released_at = Some(Utc::now());
                    let _ = self.repo.update_allocation(alloc).await;
                    continue;
                };

                let collect_cmd = if assign_collector {
                    cmds.collect_command.as_str()
                } else {
                    ""
                }
                .to_string();

                let dispatch_proj = self.with_resolved_git_credential(&proj, &mut cmds).await;
                let bridge_req = build_bridge_execution_payload(
                    &task,
                    &dispatch_proj,
                    &alloc_id,
                    role,
                    stage,
                    dispatch_mode,
                    &cmds,
                    &collect_cmd,
                    &self.open_api_base_url,
                    &raw_token,
                );

                busy_machines.insert(m.machine_code.clone());
                active_task_machines.insert(m.machine_code.clone());
                *active_count_by_task.entry(task.id.clone()).or_insert(0) += 1;
                if assign_collector {
                    self.collector_allocs
                        .write()
                        .unwrap()
                        .insert(task.id.clone(), alloc_id.clone());
                    has_active_collector = true;
                }
                reserved.push(ReservedDispatch {
                    task: task.clone(),
                    alloc,
                    agent_url,
                    machine_code: m.machine_code.clone(),
                    role: role.to_string(),
                    dispatch_mode: dispatch_mode.to_string(),
                    has_collect: !collect_cmd.is_empty(),
                    assign_collector,
                    bridge_req,
                });
            }

            // 失败熔断：若已有 worker 失败且不再存在任何未失败的潜在可用候选机，
            // 立即将任务收敛为 error（避免无限重派坏机或让其他 worker 死等 collecting）。
            if use_batch_queue && !failed_worker_machines.is_empty() {
                let active_cnt = *active_count_by_task.get(&task.id).unwrap_or(&0);
                let has_remaining_candidate = machines.iter().any(|m| {
                    is_machine_potential_candidate(
                        m,
                        &proj,
                        &task,
                        desired,
                        &pref,
                        &failed_worker_machines,
                        &active_task_machines,
                    )
                });
                let no_active_and_no_candidate = active_cnt == 0 && !has_remaining_candidate;
                let collector_deadlocked = task.queue_state == "collecting"
                    && !has_active_collector
                    && !has_remaining_candidate;

                if no_active_and_no_candidate || collector_deadlocked {
                    let now = Utc::now();
                    let reason = if last_failure_reason.is_empty() {
                        format!(
                            "全部可用执行机均执行失败（已失败 {} 台），任务已自动中止",
                            failed_worker_machines.len()
                        )
                    } else {
                        format!(
                            "全部可用执行机均执行失败（已失败 {} 台），最后错误: {}",
                            failed_worker_machines.len(),
                            last_failure_reason
                        )
                    };
                    task.status = "error".to_string();
                    task.result = "error".to_string();
                    task.error_message = reason.clone();
                    task.completed_at = Some(now);
                    let tid = task.id.clone();
                    if self.repo.update_task(task.clone()).await.is_ok() {
                        let _ = self.tokens.revoke_task(&tid, "all_workers_failed").await;
                        self.collector_allocs.write().unwrap().remove(&tid);
                        if collector_deadlocked && active_cnt > 0 {
                            self.cancel_task_agents(&tid, &reason).await;
                        }
                        self.notify_terminal(task).await;
                        warn!(
                            task_id = %tid,
                            failed_machines = failed_worker_machines.len(),
                            reason = %reason,
                            "所有候选执行机均已失败，已熔断收敛任务为 error"
                        );
                    }
                    continue;
                }
            }

            if *active_count_by_task.get(&task.id).unwrap_or(&0) < desired {
                self.notify_hci();
            }
        }
        reserved
    }

    /// 锁外并发向 PZAgent 下发已预留的派发指令，杜绝单台不可达机器串行阻塞全局调度锁。
    async fn execute_reserved_dispatches(&self, reserved: Vec<ReservedDispatch>) {
        if reserved.is_empty() {
            return;
        }
        stream::iter(reserved)
            .for_each_concurrent(DISPATCH_MAX_CONCURRENT_HTTP, |item| async move {
                self.execute_single_reserved_dispatch(item).await;
            })
            .await;
    }

    async fn execute_single_reserved_dispatch(&self, mut item: ReservedDispatch) {
        // 下发 HTTP 前二次校验任务是否刚被取消，避免对已取消任务发起真实执行
        if let Ok(fresh) = self.repo.get_task(&item.task.id).await {
            if domain::is_terminal_task_status(&fresh.status) {
                self.abort_reserved_dispatch(item, "派发前任务已进入终态", false)
                    .await;
                return;
            }
        }

        if let Err(err) = self
            .post_execution_to_agent(&item.agent_url, &item.bridge_req)
            .await
        {
            let (failures, delay) = self.record_dispatch_failure(&item.machine_code, &err);
            warn!(
                task_id = %item.task.id,
                machine = %item.machine_code,
                role = %item.role,
                consecutive_failures = failures,
                backoff_secs = delay.as_secs(),
                error = %err,
                "派发执行到 PZAgent 失败，已回收租约并进入指数退避冷却"
            );
            self.abort_reserved_dispatch(item, &err, false).await;
            return;
        }

        self.clear_machine_backoff(&item.machine_code);

        // 下发成功后再次核对任务终态：若在 HTTP 往返窗口内用户取消了任务，立即通知 PZAgent 强杀并回收租约，绝不回退任务终态
        let fresh_task = match self.repo.get_task(&item.task.id).await {
            Ok(t) => t,
            Err(_) => {
                self.abort_reserved_dispatch(item, "派发期间任务已被删除", true)
                    .await;
                return;
            }
        };
        if domain::is_terminal_task_status(&fresh_task.status) {
            warn!(
                task_id = %item.task.id,
                allocation_id = %item.alloc.id,
                machine = %item.machine_code,
                status = %fresh_task.status,
                "派发 HTTP 往返期间任务已进入终态，立即取消远端执行并回收租约"
            );
            self.abort_reserved_dispatch(item, "派发期间任务已终止", true)
                .await;
            return;
        }

        let _ = self
            .repo
            .update_machine_execution_state(
                &item.machine_code,
                MachineExecutionPatch {
                    execution_status: Some("preparing".to_string()),
                    current_execution_id: Some(item.alloc.id.clone()),
                    current_task_id: Some(item.task.id.clone()),
                    hci_idle_since: Some(None),
                    preserve_deleting: true,
                    preserve_maintenance: true,
                    preserve_ai_diag: true,
                    ..Default::default()
                },
            )
            .await;

        if item.role != "aggregator" && fresh_task.status == "queued" {
            let mut next_task = fresh_task;
            next_task.status = "preparing".to_string();
            if self.repo.update_task(next_task).await.is_err() {
                if let Ok(rechecked) = self.repo.get_task(&item.task.id).await {
                    if domain::is_terminal_task_status(&rechecked.status) {
                        self.abort_reserved_dispatch(item, "派发后任务已进入终态", true)
                            .await;
                        return;
                    }
                }
            }
        }

        info!(
            task_id = %item.task.id,
            allocation_id = %item.alloc.id,
            machine = %item.machine_code,
            role = %item.role,
            dispatch_mode = %item.dispatch_mode,
            has_collect = item.has_collect,
            "已向 PZAgent 派发执行指令"
        );
        let _ = &mut item;
    }

    async fn abort_reserved_dispatch(
        &self,
        mut item: ReservedDispatch,
        reason: &str,
        cancel_remote_agent: bool,
    ) {
        if item.assign_collector {
            let mut map = self.collector_allocs.write().unwrap();
            if map
                .get(&item.task.id)
                .is_some_and(|id| id == &item.alloc.id)
            {
                map.remove(&item.task.id);
            }
        }
        let alloc_id = item.alloc.id.clone();
        let task_id = item.task.id.clone();
        item.alloc.status = "cancelled".to_string();
        item.alloc.failure_reason = reason.to_string();
        item.alloc.released_at = Some(Utc::now());
        let _ = self.repo.update_allocation(item.alloc).await;
        let _ = self
            .tokens
            .revoke_allocation(&alloc_id, "dispatch_aborted")
            .await;
        let _ = self
            .repo
            .release_allocation_batches(&task_id, &alloc_id)
            .await;

        if cancel_remote_agent && !item.agent_url.trim().is_empty() {
            let url = format!(
                "{}/api/v1/agent/executions/{}/cancel",
                item.agent_url.trim_end_matches('/'),
                alloc_id
            );
            let _ = self
                .http_client
                .post(&url)
                .json(&json!({ "reason": reason }))
                .send()
                .await;
        }
    }

    async fn resolve_aggregate_mode(&self, task: &domain::Task) -> domain::EffectiveAggregateMode {
        let Ok(fw) = self.repo.get_framework(&task.framework_name).await else {
            return domain::EffectiveAggregateMode::None;
        };
        let mut spec = fw.execution_spec;
        if let Ok(proj) = self.repo.get_project(&task.project_id).await {
            spec = spec.merge_with(&proj.execution_spec_override);
        }
        spec.effective_aggregate_mode()
    }

    async fn resolve_case_counts(&self, task: &domain::Task) -> (i32, i32, i32, i32, i32) {
        if let Ok(summary) = self.repo.summarize_task_cases(&task.id).await {
            if summary.total > 0 {
                return (
                    summary.total,
                    summary.passed,
                    summary.failed,
                    summary.errored,
                    summary.skipped,
                );
            }
        }
        (
            task.total_cases,
            task.passed_cases,
            task.failed_cases,
            task.error_cases,
            task.skipped_cases,
        )
    }

    fn spawn_allure_server_aggregation(
        &self,
        task_id: String,
        server_url: String,
        version: String,
    ) {
        let repo = Arc::clone(&self.repo);
        let tokens = Arc::clone(&self.tokens);
        let notifier = self.notifier.read().unwrap().clone();
        let collector_allocs = Arc::clone(&self.collector_allocs);
        let server_aggregating = Arc::clone(&self.server_aggregating);

        tokio::spawn(async move {
            struct Guard {
                set: Arc<RwLock<HashSet<String>>>,
                tid: String,
            }
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.set.write().unwrap().remove(&self.tid);
                }
            }
            let _guard = Guard {
                set: server_aggregating,
                tid: task_id.clone(),
            };

            let outcome =
                aggregate_shards_to_allure_server(&repo, &task_id, &server_url, &version).await;

            let Ok(mut task) = repo.get_task(&task_id).await else {
                return;
            };
            if domain::is_terminal_task_status(&task.status) {
                return;
            }

            let (total, passed, failed, errored, skipped) =
                match repo.summarize_task_cases(&task_id).await {
                    Ok(s) if s.total > 0 => (s.total, s.passed, s.failed, s.errored, s.skipped),
                    _ => (
                        task.total_cases,
                        task.passed_cases,
                        task.failed_cases,
                        task.error_cases,
                        task.skipped_cases,
                    ),
                };

            let base_summary = format!(
                "共 {total} 条用例：通过 {passed}，失败 {failed}，错误 {errored}，跳过 {skipped}"
            );

            // 报告合并失败不算任务失败：任务状态与通过/失败始终以用例结果为准
            task.status = "completed".to_string();
            task.result = if failed > 0 || errored > 0 {
                "failed".to_string()
            } else {
                "passed".to_string()
            };
            task.total_cases = total;
            task.passed_cases = passed;
            task.failed_cases = failed;
            task.error_cases = errored;
            task.skipped_cases = skipped;
            task.progress = 100;
            task.completed_at = Some(Utc::now());

            match outcome {
                Ok(AllureServerOutcome::Published {
                    url,
                    shard_count,
                    file_count,
                    synthetic_count,
                }) => {
                    if task.framework_snapshot.capabilities.report_link {
                        task.result_url = url.clone();
                    }
                    let synthetic_note = if synthetic_count > 0 {
                        format!("，自动补写 {synthetic_count} 条缺失用例")
                    } else {
                        String::new()
                    };
                    task.summary = format!(
                        "{base_summary}（已聚合 {shard_count} 份分片 / {file_count} 个文件{synthetic_note}并生成 Allure 报告）"
                    );
                    info!(
                        task_id = %task_id,
                        result_url = %url,
                        shard_count,
                        file_count,
                        synthetic_count,
                        "Allure 报告服务器聚合完成"
                    );
                }
                Ok(AllureServerOutcome::NoShards) => {
                    task.summary = format!("{base_summary}（未收到 Allure 分片，未生成报告）");
                    info!(
                        task_id = %task_id,
                        "任务未上传 allure_results 分片，跳过 Allure 报告服务器推送"
                    );
                }
                Err(err) => {
                    warn!(
                        task_id = %task_id,
                        error = %err,
                        "Allure 报告服务器聚合失败（不影响任务状态与结果）"
                    );
                    task.summary = format!("{base_summary}；报告合并失败（不影响任务结果）：{err}");
                }
            }

            if repo.update_task(task.clone()).await.is_ok() {
                let _ = tokens.revoke_task(&task_id, "task_completed").await;
                collector_allocs.write().unwrap().remove(&task_id);
                if let Some(n) = notifier {
                    n.notify_task_terminal(task).await;
                }
            }
        });
    }

    async fn post_execution_to_agent(
        &self,
        agent_url: &str,
        payload: &Value,
    ) -> Result<(), String> {
        let url = format!(
            "{}/api/v1/agent/executions",
            agent_url.trim_end_matches('/')
        );
        let resp = self
            .http_client
            .post(&url)
            .json(payload)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        if !status.is_success() {
            let msg = resp.text().await.unwrap_or_default();
            let short: String = msg.trim().chars().take(1024).collect();
            return Err(format!("HTTP {}: {}", status.as_u16(), short));
        }
        Ok(())
    }

    async fn with_resolved_git_credential(
        &self,
        proj: &domain::Project,
        cmds: &mut ResolvedCommands,
    ) -> domain::Project {
        let creds = self.credentials.read().unwrap().clone();
        let Some(creds) = creds else {
            return proj.clone();
        };
        if proj.repository.trim().is_empty() {
            return proj.clone();
        }
        let Some((user, secret)) = creds.resolve_for_project(proj).await else {
            return proj.clone();
        };
        if secret.is_empty() {
            return proj.clone();
        }
        let mut cloned = proj.clone();
        cloned.repository = inject_credentials_into_repo_url(&proj.repository, &user, &secret);
        if !user.is_empty() {
            cmds.env.insert("TESTX_GIT_USERNAME".to_string(), user);
        }
        cloned
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_bridge_execution_payload(
    task: &domain::Task,
    proj: &domain::Project,
    alloc_id: &str,
    role: &str,
    stage: &str,
    dispatch_mode: &str,
    cmds: &ResolvedCommands,
    collect_cmd: &str,
    open_api_base_url: &str,
    raw_token: &str,
) -> Value {
    let mut batch_cfg = cmds.batch_config.clone();
    if batch_cfg.max_batch_size <= 0 {
        batch_cfg.max_batch_size = 10;
    }
    if batch_cfg.lease_seconds <= 0 {
        batch_cfg.lease_seconds = 600;
    }
    if batch_cfg.heartbeat_interval_seconds <= 0 {
        batch_cfg.heartbeat_interval_seconds = 30;
    }
    if batch_cfg.between_cases_stall_seconds <= 0 {
        batch_cfg.between_cases_stall_seconds = 180;
    }
    if batch_cfg.max_collect_wait_seconds <= 0 {
        batch_cfg.max_collect_wait_seconds = 600;
    }
    let continue_on_fail = batch_cfg.continue_on_batch_failure.unwrap_or(true);

    let mut setup_cmd = cmds.setup_command.clone();
    let mut teardown_cmd = cmds.teardown_command.clone();
    let mut setup_shell = cmds.setup_shell.clone();
    let mut teardown_shell = cmds.teardown_shell.clone();
    let mut setup_env = clone_clean_string_map(&cmds.setup_env);
    let mut teardown_env = clone_clean_string_map(&cmds.teardown_env);

    if stage != "aggregate" {
        let rendered_setup = render_command_template(
            &task.setup_script,
            &task.params,
            &task.retry_targets,
            &task.branch,
        );
        if !rendered_setup.is_empty() {
            setup_cmd = rendered_setup;
        }
        let sh = domain::normalize_shell(&task.setup_shell);
        if !sh.is_empty() {
            setup_shell = sh.to_string();
        }
        let rendered_td = render_command_template(
            &task.teardown_script,
            &task.params,
            &task.retry_targets,
            &task.branch,
        );
        if !rendered_td.is_empty() {
            teardown_cmd = rendered_td;
        }
        let sh = domain::normalize_shell(&task.teardown_shell);
        if !sh.is_empty() {
            teardown_shell = sh.to_string();
        }
        let rendered_setup_env = render_env_map(
            &task.setup_env,
            &task.params,
            &task.retry_targets,
            &task.branch,
        );
        if !rendered_setup_env.is_empty() {
            setup_env = merge_string_maps(&setup_env, &rendered_setup_env);
        }
        let rendered_td_env = render_env_map(
            &task.teardown_env,
            &task.params,
            &task.retry_targets,
            &task.branch,
        );
        if !rendered_td_env.is_empty() {
            teardown_env = merge_string_maps(&teardown_env, &rendered_td_env);
        }
    }

    let spec = json!({
        "protocol_version": "open_http_v1",
        "task_id": task.id,
        "allocation_id": alloc_id,
        "role": role,
        "stage": stage,
        "batch_mode": cmds.batch_mode,
        "framework": task.framework_name,
        "capabilities": task.framework_snapshot.capabilities,
        "project": {
            "name": proj.name,
            "repository": nullable_json_str(&proj.repository),
            "branch": nullable_json_str(&task.branch),
            "git_commit": nullable_json_str(&task.git_commit),
        },
        "params": task.params,
        "retry_targets": task.retry_targets,
    });

    let mut req = json!({
        "execution_id": alloc_id,
        "task_id": task.id,
        "role": role,
        "dispatch_mode": dispatch_mode,
        "project": proj.name,
        "repository": nullable_json_str(&proj.repository),
        "branch": nullable_json_str(&task.branch),
        "git_commit": nullable_json_str(&task.git_commit),
        "workdir": cmds.workdir,
        "shell": cmds.shell,
        "setup_shell": nullable_json_str(&setup_shell),
        "collect_shell": nullable_json_str(&cmds.collect_shell),
        "run_shell": nullable_json_str(&cmds.run_shell),
        "teardown_shell": nullable_json_str(&teardown_shell),
        "setup_command": nullable_json_str(&setup_cmd),
        "collect_command": nullable_json_str(collect_cmd),
        "run_command": cmds.run_command,
        "teardown_command": nullable_json_str(&teardown_cmd),
        "shard_artifact_kind": nullable_json_str(&cmds.shard_artifact_kind),
        "timeout_seconds": task.timeout_seconds,
        "graceful_cancel_timeout_seconds": cmds.graceful_cancel_timeout,
        "open_api_base_url": open_api_base_url,
        "run_token": raw_token,
        "env": cmds.env,
        "setup_env": setup_env,
        "collect_env": cmds.collect_env,
        "run_env": cmds.run_env,
        "teardown_env": teardown_env,
        "spec": spec,
    });

    if dispatch_mode == "batch_worker" {
        req["batch_config"] = json!({
            "max_batch_size": batch_cfg.max_batch_size,
            "lease_seconds": batch_cfg.lease_seconds,
            "heartbeat_interval_seconds": batch_cfg.heartbeat_interval_seconds,
            "active_case_stall_seconds": batch_cfg.active_case_stall_seconds,
            "between_cases_stall_seconds": batch_cfg.between_cases_stall_seconds,
            "batch_timeout_seconds": batch_cfg.batch_timeout_seconds,
            "continue_on_batch_failure": continue_on_fail,
            "fatal_exit_codes": batch_cfg.fatal_exit_codes,
            "max_collect_wait_seconds": batch_cfg.max_collect_wait_seconds,
        });
    }
    req
}

fn is_machine_eligible(
    m: &domain::Machine,
    proj: &domain::Project,
    task: &domain::Task,
    busy: &HashSet<String>,
) -> bool {
    if m.execution_status == "deleting"
        || m.agent_status != "online"
        || m.execution_status != "idle"
        || busy.contains(&m.machine_code)
    {
        return false;
    }
    if m.is_hci_managed()
        && (m.hci_power_state == domain::HCI_POWER_STOPPING
            || m.hci_power_state == domain::HCI_POWER_STOPPED)
    {
        return false;
    }
    if task
        .params
        .get("require_screen")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        && !m.screen_available
    {
        return false;
    }
    if !proj
        .machine_codes
        .iter()
        .any(|code| code == &m.machine_code)
    {
        return false;
    }
    if !task.target_os_types.is_empty()
        && !task
            .target_os_types
            .iter()
            .any(|os| os.trim().eq_ignore_ascii_case(m.os_type.trim()))
    {
        return false;
    }
    true
}

/// 判断机器是否仍有潜力承接当前任务（排除已在本任务失败的机器和已持有本任务活跃租约的机器；
/// 暂时正忙于其他任务的在线机或可按需唤醒的 HCI 关机 VM 仍计为潜在候选）。
fn is_machine_potential_candidate(
    m: &domain::Machine,
    proj: &domain::Project,
    task: &domain::Task,
    desired: i32,
    pref: &str,
    failed_machines: &HashSet<String>,
    active_task_machines: &HashSet<String>,
) -> bool {
    if m.execution_status == "deleting" {
        return false;
    }
    if failed_machines.contains(&m.machine_code) || active_task_machines.contains(&m.machine_code) {
        return false;
    }
    if !pref.is_empty() && desired == 1 && !m.machine_code.eq_ignore_ascii_case(pref) {
        return false;
    }
    if !proj
        .machine_codes
        .iter()
        .any(|code| code == &m.machine_code)
    {
        return false;
    }
    if !task.target_os_types.is_empty()
        && !task
            .target_os_types
            .iter()
            .any(|os| os.trim().eq_ignore_ascii_case(m.os_type.trim()))
    {
        return false;
    }
    let require_screen = task
        .params
        .get("require_screen")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if m.agent_status == "online" {
        if m.execution_status == "maintenance" {
            return false;
        }
        if require_screen && !m.screen_available {
            return false;
        }
        if m.is_hci_managed()
            && (m.hci_power_state == domain::HCI_POWER_STOPPING
                || m.hci_power_state == domain::HCI_POWER_STOPPED)
        {
            return false;
        }
        return true;
    }
    // 离线但受超融合按需开机托管的 VM 仍可被自动唤醒接盘
    m.is_hci_managed()
        && m.effective_hci_power_policy() != domain::HCI_POLICY_UNMANAGED
        && matches!(
            m.hci_power_state.as_str(),
            domain::HCI_POWER_STOPPED | domain::HCI_POWER_STARTING | domain::HCI_POWER_RUNNING
        )
}

fn is_allocation_active(status: &str) -> bool {
    matches!(status, "allocated" | "preparing" | "running" | "releasing")
}

fn nullable_json_str(v: &str) -> Value {
    let trimmed = v.trim();
    if trimmed.is_empty() {
        Value::Null
    } else {
        Value::String(trimmed.to_string())
    }
}

fn merge_string_maps(
    base: &BTreeMap<String, String>,
    override_map: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut out = base.clone();
    for (k, v) in override_map {
        out.insert(k.clone(), v.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration as ChronoDuration;

    #[test]
    fn clock_jump_guard_grants_grace_window_on_forward_wall_jump() {
        let t0 = Instant::now();
        let w0 = Utc::now();
        let mut guard = ClockJumpGuard {
            last_mono: t0,
            last_wall: w0,
            grace_until: None,
        };

        // 正常推进 500ms：不进入宽限期
        let (in_grace, skew) = guard.check_and_update(
            t0 + Duration::from_millis(500),
            w0 + ChronoDuration::milliseconds(500),
            Duration::from_secs(45),
        );
        assert!(!in_grace);
        assert!(skew.is_none());

        // 模拟 NTP 墙钟向前跳变 +60s（单调时钟仅过 500ms）：应触发 45s 宽限期
        let t2 = t0 + Duration::from_millis(1000);
        let w2 = w0 + ChronoDuration::seconds(61);
        let (in_grace, skew) = guard.check_and_update(t2, w2, Duration::from_secs(45));
        assert!(in_grace);
        assert!(skew.is_some_and(|ms| ms >= 55_000));

        // 宽限期内继续跳过超时误杀
        let (still_in_grace, _) = guard.check_and_update(
            t2 + Duration::from_secs(10),
            w2 + ChronoDuration::seconds(10),
            Duration::from_secs(45),
        );
        assert!(still_in_grace);

        // 宽限期结束后恢复正常检测
        let (after_grace, _) = guard.check_and_update(
            t2 + Duration::from_secs(46),
            w2 + ChronoDuration::seconds(46),
            Duration::from_secs(45),
        );
        assert!(!after_grace);
    }
}
