use chrono::{DateTime, Utc};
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
use crate::store::Store;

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
        let mono_delta_ms = mono_now.saturating_duration_since(self.last_mono).as_millis() as i64;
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
            .timeout(Duration::from_secs(15))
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
            clock_guard: RwLock::new(ClockJumpGuard::new()),
        }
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
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = self.wake.notified() => {
                    self.reconcile_once().await;
                }
                _ = ticker.tick() => {
                    self.reconcile_once().await;
                }
            }
        }
    }

    /// 执行一轮完整对账：失联机器回收 → 分布式完成态收敛 → 空闲机器派发。
    pub async fn reconcile_once(&self) {
        let _guard = self.reconcile_mu.lock().await;
        self.reap_stale_machines().await;
        self.reconcile_distributed_completion().await;
        self.dispatch_pending_tasks().await;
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

    async fn reap_stale_machines(&self) {
        let now = Utc::now();
        let mono_now = Instant::now();
        let (in_clock_grace, jump_ms) = self
            .clock_guard
            .write()
            .unwrap()
            .check_and_update(mono_now, now, self.heartbeat_timeout);
        if let Some(skew_ms) = jump_ms {
            warn!(
                forward_skew_ms = skew_ms,
                grace_secs = self.heartbeat_timeout.as_secs(),
                "检测到宿主机系统时钟向前跳变，已自动顺延心跳超时检测宽限窗口"
            );
        }
        if in_clock_grace {
            return;
        }

        let Ok(machines) = self.repo.list_machines().await else {
            return;
        };
        let timeout_ms = self.heartbeat_timeout.as_millis() as i64;
        let mut stale_set = HashSet::new();

        for mut m in machines {
            let elapsed_ms = (now - m.last_heartbeat_at).num_milliseconds();
            if m.agent_status == "online" && elapsed_ms > timeout_ms {
                let code = m.machine_code.clone();
                stale_set.insert(code.clone());
                m.agent_status = "offline".to_string();
                if m.execution_status != "deleting" {
                    m.execution_status = "unknown".to_string();
                }
                m.current_execution_id.clear();
                m.current_task_id.clear();
                m.hci_idle_since = None;
                let _ = self.repo.upsert_machine(m).await;
                warn!(
                    machine_code = %code,
                    elapsed_ms,
                    timeout_ms,
                    "检测到 PZAgent 心跳超时，已置为 offline"
                );
            }
        }
        if stale_set.is_empty() {
            return;
        }

        let Ok(active_allocs) = self.repo.list_active_allocations().await else {
            return;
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
                        let _ = self.repo.update_task(task.clone()).await;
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
                continue;
            }

            if let Ok(mut task) = self.repo.get_task(&task_id).await {
                if !domain::is_terminal_task_status(&task.status) {
                    task.status = "error".to_string();
                    task.result = "error".to_string();
                    task.error_message = format!("执行机 {machine_code} Agent 心跳超时");
                    task.completed_at = Some(now);
                    let _ = self.repo.update_task(task.clone()).await;
                    let _ = self.tokens.revoke_task(&task.id, "heartbeat_timeout").await;
                    self.notify_terminal(task).await;
                }
            }
        }
    }

    async fn reconcile_distributed_completion(&self) {
        let Ok(tasks) = self.repo.list_tasks().await else {
            return;
        };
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
                let _ = self.repo.update_task(task.clone()).await;
                let _ = self.tokens.revoke_task(&tid, "queue_empty").await;
                self.collector_allocs.write().unwrap().remove(&tid);
                self.notify_terminal(task).await;
                continue;
            }

            let Ok(cases) = self.repo.list_cases_by_task(&task.id).await else {
                continue;
            };
            if cases.is_empty() {
                continue;
            }

            let mut all_terminal = true;
            let (mut passed, mut failed, mut errored, mut skipped) = (0, 0, 0, 0);
            for c in &cases {
                if domain::case_status_rank(&c.status) < 2 {
                    all_terminal = false;
                    break;
                }
                match c.status.as_str() {
                    "passed" => passed += 1,
                    "failed" => failed += 1,
                    "error" => errored += 1,
                    "skipped" => skipped += 1,
                    _ => {}
                }
            }
            if !all_terminal {
                continue;
            }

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
                                let total = cases.len() as i32;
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
                                let _ = self.repo.update_task(task).await;
                                info!(
                                    task_id = %tid,
                                    allure_server_url = %url,
                                    "全部用例已终态，启动平台内置 Allure 报告服务器聚合推送"
                                );
                                self.spawn_allure_server_aggregation(tid, url, version);
                            }
                            continue;
                        }
                    }
                    domain::EffectiveAggregateMode::Command => {
                        if !has_aggregator_alloc {
                            let total = cases.len() as i32;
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
                            let _ = self.repo.update_task(task).await;
                            info!(
                                task_id = %tid,
                                "全部用例已终态且配置了 aggregate 命令，转入后置聚合阶段"
                            );
                            continue;
                        }
                    }
                    domain::EffectiveAggregateMode::None => {}
                }
            }

            let total = cases.len() as i32;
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
            let _ = self.repo.update_task(task.clone()).await;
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

    async fn dispatch_pending_tasks(&self) {
        let Ok(tasks) = self.repo.list_tasks().await else {
            return;
        };
        if tasks.is_empty() {
            return;
        }
        let Ok(machines) = self.repo.list_machines().await else {
            return;
        };
        if machines.is_empty() {
            return;
        }
        let Ok(active_allocs) = self.repo.list_active_allocations().await else {
            return;
        };

        let mut busy_machines: HashSet<String> = HashSet::with_capacity(active_allocs.len());
        let mut active_count_by_task: HashMap<String, i32> = HashMap::new();
        for a in &active_allocs {
            busy_machines.insert(a.machine_code.clone());
            *active_count_by_task.entry(a.task_id.clone()).or_insert(0) += 1;
        }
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
                    if let Err(err) = self.post_execution_to_agent(&agent_url, &bridge_req).await {
                        warn!(
                            task_id = %task.id,
                            machine = %m.machine_code,
                            error = %err,
                            "派发 aggregator 到 PZAgent 失败，待重试"
                        );
                        alloc.status = "cancelled".to_string();
                        alloc.failure_reason = err;
                        let _ = self.repo.update_allocation(alloc).await;
                        let _ = self
                            .tokens
                            .revoke_allocation(&alloc_id, "dispatch_failed")
                            .await;
                        continue;
                    }
                    busy_machines.insert(m.machine_code.clone());
                    *active_count_by_task.entry(task.id.clone()).or_insert(0) += 1;
                    let mut updated_m = self
                        .repo
                        .get_machine(&m.machine_code)
                        .await
                        .unwrap_or_else(|_| m.clone());
                    updated_m.execution_status = "preparing".to_string();
                    updated_m.current_execution_id = alloc_id.clone();
                    updated_m.current_task_id = task.id.clone();
                    updated_m.hci_idle_since = None;
                    let _ = self.repo.upsert_machine(updated_m).await;
                    info!(
                        task_id = %task.id,
                        allocation_id = %alloc_id,
                        machine = %m.machine_code,
                        "已向 PZAgent 派发后置聚合阶段 (aggregator)"
                    );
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
                    let _ = self.repo.update_task(task.clone()).await;
                    let _ = self.tokens.revoke_task(&tid, "task_completed").await;
                    self.collector_allocs.write().unwrap().remove(&tid);
                    self.notify_terminal(task).await;
                }
                continue;
            }

            let use_batch_queue = fw.capabilities.case_queue_distributed;
            let mut desired = task.parallelism.max(1);

            // 若队列已就绪，动态扩容上限不超过剩余未认领用例数
            if use_batch_queue && task.queue_state == "ready" {
                if let Ok(cases) = self.repo.list_cases_by_task(&task.id).await {
                    let pending = cases
                        .iter()
                        .filter(|c| c.status == "pending" && c.lease_batch_id.is_empty())
                        .count() as i32;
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
            let mut has_ever_allocated = !all_task_allocs.is_empty();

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
            let pref_failed = !pref.is_empty()
                && failed_worker_machines
                    .iter()
                    .any(|code| code.eq_ignore_ascii_case(&pref));

            for m in &machines {
                if *active_count_by_task.get(&task.id).unwrap_or(&0) >= desired {
                    break;
                }
                if use_batch_queue && failed_worker_machines.contains(&m.machine_code) {
                    continue;
                }
                if !is_machine_eligible(m, &proj, &task, &busy_machines) {
                    continue;
                }
                if !pref.is_empty()
                    && (desired == 1 || (!has_ever_allocated && !pref_failed))
                    && !m.machine_code.eq_ignore_ascii_case(&pref)
                {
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
                if self.repo.create_allocation(alloc.clone()).await.is_err() {
                    continue;
                }

                let ttl = Duration::from_secs((task.timeout_seconds.max(0) as u64) + 1800);
                let Ok((raw_token, _)) = self
                    .tokens
                    .issue(&task.id, &alloc_id, &m.machine_code, role, ttl)
                    .await
                else {
                    alloc.status = "cancelled".to_string();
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

                if let Err(err) = self.post_execution_to_agent(&agent_url, &bridge_req).await {
                    warn!(
                        task_id = %task.id,
                        machine = %m.machine_code,
                        error = %err,
                        "派发执行到 PZAgent 失败，回收租约待重试"
                    );
                    alloc.status = "cancelled".to_string();
                    alloc.failure_reason = err;
                    let _ = self.repo.update_allocation(alloc).await;
                    let _ = self
                        .tokens
                        .revoke_allocation(&alloc_id, "dispatch_failed")
                        .await;
                    continue;
                }

                busy_machines.insert(m.machine_code.clone());
                active_task_machines.insert(m.machine_code.clone());
                *active_count_by_task.entry(task.id.clone()).or_insert(0) += 1;
                has_ever_allocated = true;
                if assign_collector {
                    self.collector_allocs
                        .write()
                        .unwrap()
                        .insert(task.id.clone(), alloc_id.clone());
                    has_active_collector = true;
                }

                let mut updated_m = self
                    .repo
                    .get_machine(&m.machine_code)
                    .await
                    .unwrap_or_else(|_| m.clone());
                updated_m.execution_status = "preparing".to_string();
                updated_m.current_execution_id = alloc_id.clone();
                updated_m.current_task_id = task.id.clone();
                updated_m.hci_idle_since = None;
                let _ = self.repo.upsert_machine(updated_m).await;

                if task.status == "queued" {
                    task.status = "preparing".to_string();
                    let _ = self.repo.update_task(task.clone()).await;
                }
                info!(
                    task_id = %task.id,
                    allocation_id = %alloc_id,
                    machine = %m.machine_code,
                    role = role,
                    dispatch_mode = dispatch_mode,
                    has_collect = !collect_cmd.is_empty(),
                    "已向 PZAgent 派发执行指令"
                );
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
                    let _ = self.repo.update_task(task.clone()).await;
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
                    continue;
                }
            }

            if *active_count_by_task.get(&task.id).unwrap_or(&0) < desired {
                self.notify_hci();
            }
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
        if let Ok(cases) = self.repo.list_cases_by_task(&task.id).await {
            if !cases.is_empty() {
                let (mut passed, mut failed, mut errored, mut skipped) = (0, 0, 0, 0);
                for c in &cases {
                    match c.status.as_str() {
                        "passed" => passed += 1,
                        "failed" => failed += 1,
                        "error" => errored += 1,
                        "skipped" => skipped += 1,
                        _ => {}
                    }
                }
                return (cases.len() as i32, passed, failed, errored, skipped);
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

    fn spawn_allure_server_aggregation(&self, task_id: String, server_url: String, version: String) {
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
                match repo.list_cases_by_task(&task_id).await {
                    Ok(cases) if !cases.is_empty() => {
                        let (mut p, mut f, mut e, mut s) = (0, 0, 0, 0);
                        for c in &cases {
                            match c.status.as_str() {
                                "passed" => p += 1,
                                "failed" => f += 1,
                                "error" => e += 1,
                                "skipped" => s += 1,
                                _ => {}
                            }
                        }
                        (cases.len() as i32, p, f, e, s)
                    }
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
                }) => {
                    if task.framework_snapshot.capabilities.report_link {
                        task.result_url = url.clone();
                    }
                    task.summary = format!(
                        "{base_summary}（已聚合 {shard_count} 份分片 / {file_count} 个文件并生成 Allure 报告）"
                    );
                    info!(
                        task_id = %task_id,
                        result_url = %url,
                        shard_count,
                        file_count,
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
                    task.summary = format!(
                        "{base_summary}；报告合并失败（不影响任务结果）：{err}"
                    );
                }
            }

            let _ = repo.update_task(task.clone()).await;
            let _ = tokens.revoke_task(&task_id, "task_completed").await;
            collector_allocs.write().unwrap().remove(&task_id);
            if let Some(n) = notifier {
                n.notify_task_terminal(task).await;
            }
        });
    }

    async fn post_execution_to_agent(&self, agent_url: &str, payload: &Value) -> Result<(), String> {
        let url = format!("{}/api/v1/agent/executions", agent_url.trim_end_matches('/'));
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
        let rendered_setup =
            render_command_template(&task.setup_script, &task.params, &task.retry_targets, &task.branch);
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
        let rendered_setup_env =
            render_env_map(&task.setup_env, &task.params, &task.retry_targets, &task.branch);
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

    let mut req = json!({
        "execution_id": alloc_id,
        "task_id": task.id,
        "role": role,
        "dispatch_mode": dispatch_mode,
        "project": proj.name,
        "repository": nullable_json_str(&proj.repository),
        "branch": nullable_json_str(&task.branch),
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
        "timeout_seconds": task.timeout_seconds,
        "graceful_cancel_timeout_seconds": cmds.graceful_cancel_timeout,
        "open_api_base_url": open_api_base_url,
        "run_token": raw_token,
        "env": cmds.env,
        "setup_env": setup_env,
        "collect_env": cmds.collect_env,
        "run_env": cmds.run_env,
        "teardown_env": teardown_env,
        "spec": {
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
            },
            "params": task.params,
            "retry_targets": task.retry_targets,
        }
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
    if !proj.machine_codes.iter().any(|code| code == &m.machine_code) {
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
    if !proj.machine_codes.iter().any(|code| code == &m.machine_code) {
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
