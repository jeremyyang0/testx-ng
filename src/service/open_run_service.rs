use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha1::{Digest as Sha1Digest, Sha1};
use sha2::Sha256;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::domain;
use crate::hci::CloneService;
use crate::service::{
    is_safe_http_url, Dispatcher, NotifierService, ReportArchiveMeta, ReportStorage,
    ReportUploadOptions, ServiceError, ServiceResult, TokenService,
};
use crate::store::{Store, StoreError};

/// OpenRunService 处理所有来自测试框架与 PZAgent 认领循环的 Open Run Protocol v1.1.0 接口。
pub struct OpenRunService {
    repo: Arc<dyn Store>,
    tokens: Arc<TokenService>,
    dispatcher: RwLock<Option<Arc<Dispatcher>>>,
    notifier: RwLock<Option<Arc<NotifierService>>>,
    hci_clone: RwLock<Option<Arc<CloneService>>>,
    reports: RwLock<Option<Arc<dyn ReportStorage>>>,
}

#[derive(Debug, Clone, Default)]
pub struct StatusUpdateInput {
    pub status: String,
    pub phase: String,
    pub progress: Option<i32>,
    pub summary: String,
    pub result_url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct RunAck {
    pub task_id: String,
    pub status: String,
    pub accepted: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ignored_reason: String,
}

#[derive(Debug, Clone, Default)]
pub struct FinishInput {
    pub status: String,
    pub result: String,
    pub summary: String,
    pub error_message: String,
    pub result_url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct CaseRegisterOutput {
    pub task_id: String,
    pub registered: i32,
    pub total_cases: i32,
    pub queue_state: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct BatchReleaseOutput {
    pub batch_id: String,
    pub requeued_cases: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct CaseBatchOutput {
    pub task_id: String,
    pub upserted: i32,
    pub ignored: i32,
    pub total_cases: i32,
    pub passed_cases: i32,
    pub failed_cases: i32,
    pub error_cases: i32,
    pub skipped_cases: i32,
    pub progress: i32,
}

impl OpenRunService {
    pub fn new(repo: Arc<dyn Store>, tokens: Arc<TokenService>) -> Self {
        Self {
            repo,
            tokens,
            dispatcher: RwLock::new(None),
            notifier: RwLock::new(None),
            hci_clone: RwLock::new(None),
            reports: RwLock::new(None),
        }
    }

    pub fn set_dispatcher(&self, d: Arc<Dispatcher>) {
        *self.dispatcher.write().unwrap() = Some(d);
    }

    pub fn set_notifier(&self, n: Arc<NotifierService>) {
        *self.notifier.write().unwrap() = Some(n);
    }

    pub fn set_hci_clone(&self, cs: Arc<CloneService>) {
        *self.hci_clone.write().unwrap() = Some(cs);
    }

    pub fn set_report_storage(&self, r: Arc<dyn ReportStorage>) {
        *self.reports.write().unwrap() = Some(r);
    }

    fn notify_dispatcher(&self) {
        if let Some(d) = self.dispatcher.read().unwrap().as_ref() {
            d.notify();
        }
    }

    /// 接收框架或 aggregator 上传的 HTML 报告压缩包并托管至 `/reports/{task_id}/`。
    pub async fn upload_report_archive(
        &self,
        tok: &domain::RunToken,
        zip_bytes: &[u8],
    ) -> ServiceResult<(String, i32)> {
        let meta = self
            .upload_report_archive_with_options(
                tok,
                zip_bytes,
                ReportUploadOptions {
                    report_type: "allure".to_string(),
                    entry_file: String::new(),
                },
            )
            .await?;
        Ok((meta.entry_url, meta.file_count))
    }

    pub async fn upload_report_archive_with_options(
        &self,
        tok: &domain::RunToken,
        zip_bytes: &[u8],
        opts: ReportUploadOptions,
    ) -> ServiceResult<ReportArchiveMeta> {
        if !is_task_finalizer_role(&tok.role) {
            return Err(ServiceError::ForbiddenRole);
        }
        let reports = self
            .reports
            .read()
            .unwrap()
            .clone()
            .ok_or_else(|| ServiceError::InvalidInput("平台未启用报告托管存储".to_string()))?;
        let task = self.repo.get_task(&tok.task_id).await?;
        if !task.framework_snapshot.capabilities.report_link {
            return Err(ServiceError::CapabilityDisabled);
        }
        let meta = reports.save_report_archive_with_options(&task.id, zip_bytes, opts)?;
        self.repo
            .update_task_result_url(&task.id, &meta.entry_url)
            .await?;
        Ok(meta)
    }

    pub async fn update_status(
        &self,
        tok: &domain::RunToken,
        input: StatusUpdateInput,
    ) -> ServiceResult<RunAck> {
        if !is_status_writer_role(&tok.role) {
            return Err(ServiceError::ForbiddenRole);
        }
        let mut task = self.repo.get_task(&tok.task_id).await?;
        if domain::is_terminal_task_status(&task.status) {
            return Err(ServiceError::TaskAlreadyClosed);
        }

        if !input.result_url.is_empty() {
            if !task.framework_snapshot.capabilities.report_link {
                return Err(ServiceError::CapabilityDisabled);
            }
            if !is_safe_http_url(&input.result_url) {
                return Err(ServiceError::InvalidReportUrl);
            }
            task.result_url = input.result_url.trim().to_string();
        }

        if !input.status.is_empty() {
            if domain::task_status_rank(&input.status) < 0 {
                return Err(ServiceError::InvalidInput(format!(
                    "不支持的任务状态: {}",
                    input.status
                )));
            }
            if !domain::can_transition_task_status(&task.status, &input.status) {
                return Err(ServiceError::TaskAlreadyClosed);
            }
            if (input.status == "running" || input.status == "collecting")
                && task.started_at.is_none()
            {
                task.started_at = Some(Utc::now());
            }
            task.status = input.status;
        }
        if let Some(p) = input.progress {
            task.progress = p.clamp(0, 100);
        }
        if !input.summary.trim().is_empty() {
            task.summary = input.summary.trim().to_string();
        }

        let task_id = task.id.clone();
        let status = task.status.clone();
        match self.repo.update_task(task).await {
            Ok(()) => {}
            Err(StoreError::Conflict) => return Err(ServiceError::TaskAlreadyClosed),
            Err(err) => return Err(err.into()),
        }
        Ok(RunAck {
            task_id,
            status,
            accepted: true,
            ignored_reason: String::new(),
        })
    }

    pub async fn finish_run(
        &self,
        tok: &domain::RunToken,
        input: FinishInput,
    ) -> ServiceResult<RunAck> {
        if !is_task_finalizer_role(&tok.role) {
            return Err(ServiceError::ForbiddenRole);
        }
        let mut task = self.repo.get_task(&tok.task_id).await?;
        if domain::is_terminal_task_status(&task.status) {
            return Ok(RunAck {
                task_id: task.id,
                status: task.status,
                accepted: false,
                ignored_reason: "task_already_terminal".to_string(),
            });
        }

        if !input.result_url.is_empty() {
            if !task.framework_snapshot.capabilities.report_link {
                return Err(ServiceError::CapabilityDisabled);
            }
            if !is_safe_http_url(&input.result_url) {
                return Err(ServiceError::InvalidReportUrl);
            }
            task.result_url = input.result_url.trim().to_string();
        }

        let now = Utc::now();
        let is_aggregator = tok.role == "aggregator";
        let agg_reported_failure = is_aggregator
            && !input.status.eq_ignore_ascii_case("completed")
            && !input.status.eq_ignore_ascii_case("cancelled");

        if agg_reported_failure {
            // 报告合并失败不算任务失败：按纯通过率语义收敛为 completed
            task.status = "completed".to_string();
            task.framework_finalized = true;
            task.completed_at = Some(now);
            task.result = domain::completed_case_task_result(task.failed_cases, task.error_cases);
            task.progress = 100;
            let fail_detail = if !input.error_message.trim().is_empty() {
                input.error_message.trim().to_string()
            } else if !input.summary.trim().is_empty() {
                input.summary.trim().to_string()
            } else {
                format!("聚合节点上报状态 {}", input.status)
            };
            let base_summary = domain::format_case_summary(
                task.total_cases,
                task.passed_cases,
                task.failed_cases,
                task.error_cases,
                task.skipped_cases,
            );
            task.summary = format!("{base_summary}；报告合并失败（不影响任务结果）：{fail_detail}");
        } else {
            task.status = input.status.clone();
            task.framework_finalized = true;
            task.completed_at = Some(now);
            if !input.summary.trim().is_empty() {
                task.summary = input.summary.trim().to_string();
            } else if task.status == "completed"
                && task.framework_snapshot.capabilities.case_results
                && task.total_cases > 0
            {
                task.summary = domain::format_case_summary(
                    task.total_cases,
                    task.passed_cases,
                    task.failed_cases,
                    task.error_cases,
                    task.skipped_cases,
                );
            }
            if !input.error_message.trim().is_empty() {
                task.error_message = input.error_message.trim().to_string();
            }

            if !is_aggregator && !input.result.trim().is_empty() {
                task.result = input.result.trim().to_string();
            } else if task.framework_snapshot.capabilities.case_results {
                if !is_aggregator && matches!(input.status.as_str(), "failed" | "error" | "timeout")
                {
                    task.result = if input.status == "timeout" {
                        "error".to_string()
                    } else {
                        input.status.clone()
                    };
                } else if input.status == "cancelled" {
                    task.result = "failed".to_string();
                } else {
                    task.result =
                        domain::completed_case_task_result(task.failed_cases, task.error_cases);
                }
            } else if input.status == "completed" {
                task.result = "passed".to_string();
            } else {
                task.result = input.status.clone();
            }
            if task.status == "completed" && task.progress < 100 {
                task.progress = 100;
            }
        }

        let task_id = task.id.clone();
        let status = task.status.clone();
        match self.repo.update_task(task.clone()).await {
            Ok(()) => {}
            Err(StoreError::Conflict) => {
                let latest = self.repo.get_task(&task_id).await?;
                return Ok(RunAck {
                    task_id: latest.id,
                    status: latest.status,
                    accepted: false,
                    ignored_reason: "task_already_terminal".to_string(),
                });
            }
            Err(err) => return Err(err.into()),
        }
        let _ = self.tokens.revoke_task(&task_id, "task_terminal").await;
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
        Ok(RunAck {
            task_id,
            status,
            accepted: true,
            ignored_reason: String::new(),
        })
    }

    // --- 平台原生 xrun（CaseQueue） ---

    pub async fn register_cases(
        &self,
        tok: &domain::RunToken,
        items: Vec<domain::CaseResult>,
        is_final: bool,
    ) -> ServiceResult<CaseRegisterOutput> {
        if !is_collector_role(&tok.role) {
            return Err(ServiceError::ForbiddenRole);
        }
        let task = self.repo.get_task(&tok.task_id).await?;
        if !task.framework_snapshot.capabilities.case_results {
            return Err(ServiceError::CapabilityDisabled);
        }
        if domain::is_terminal_task_status(&task.status) {
            return Err(ServiceError::TaskAlreadyClosed);
        }

        let normalized: Vec<domain::CaseResult> = items
            .into_iter()
            .map(|mut item| {
                item.case_key = item.case_key.trim().to_string();
                if item.case_id.is_empty() {
                    item.case_id = derive_case_id(&item.case_key);
                }
                item.status = "pending".to_string();
                item
            })
            .collect();

        let (registered, total_cases, queue_state) = match self
            .repo
            .register_cases(&task.id, &normalized, is_final)
            .await
        {
            Ok(v) => v,
            Err(StoreError::Conflict) => return Err(ServiceError::TaskAlreadyClosed),
            Err(err) => return Err(err.into()),
        };
        if is_final {
            self.notify_dispatcher();
        }
        Ok(CaseRegisterOutput {
            task_id: task.id,
            registered: registered as i32,
            total_cases: total_cases as i32,
            queue_state,
        })
    }

    pub async fn claim_batch(
        &self,
        tok: &domain::RunToken,
        max_batch_size: i32,
        lease_seconds: i32,
    ) -> ServiceResult<domain::BatchClaimResult> {
        if tok.role != "worker" && tok.role != "standalone" && tok.role != "collector" {
            return Err(ServiceError::ForbiddenRole);
        }
        let task = self.repo.get_task(&tok.task_id).await?;
        if !task.framework_snapshot.capabilities.case_queue_distributed
            && !task.framework_snapshot.capabilities.case_results
        {
            return Err(ServiceError::CapabilityDisabled);
        }
        let lease_secs = if lease_seconds <= 0 {
            600
        } else {
            lease_seconds
        };
        Ok(self
            .repo
            .claim_batch(
                &task.id,
                &tok.allocation_id,
                &tok.machine_code,
                max_batch_size.max(0) as usize,
                Duration::from_secs(lease_secs as u64),
            )
            .await?)
    }

    pub async fn heartbeat_batch(
        &self,
        tok: &domain::RunToken,
        batch_id: &str,
        extend_seconds: i32,
        watchdog: domain::BatchWatchdogLimits,
    ) -> ServiceResult<domain::BatchHeartbeatResult> {
        let extend_secs = if extend_seconds <= 0 {
            600
        } else {
            extend_seconds
        };
        Ok(self
            .repo
            .heartbeat_batch(
                &tok.task_id,
                batch_id,
                &tok.allocation_id,
                Duration::from_secs(extend_secs as u64),
                watchdog,
            )
            .await?)
    }

    pub async fn settle_batch(
        &self,
        tok: &domain::RunToken,
        batch_id: &str,
        input: domain::BatchSettleInput,
    ) -> ServiceResult<domain::BatchSettleResult> {
        let task = self.repo.get_task(&tok.task_id).await?;
        if domain::is_terminal_task_status(&task.status) {
            return Ok(domain::BatchSettleResult {
                batch_id: batch_id.to_string(),
                ..Default::default()
            });
        }

        let (res, summary) = self.repo.settle_batch(&task.id, batch_id, &input).await?;
        match self
            .repo
            .update_task_case_progress(&task.id, &summary, false)
            .await
        {
            Ok(()) | Err(StoreError::Conflict) => {}
            Err(err) => return Err(err.into()),
        }

        if summary.all_terminal() || res.requeued_cases > 0 {
            self.notify_dispatcher();
        }
        Ok(res)
    }

    pub async fn release_batch(
        &self,
        tok: &domain::RunToken,
        batch_id: &str,
        only_unfinished: bool,
    ) -> ServiceResult<BatchReleaseOutput> {
        let requeued = self
            .repo
            .release_batch(&tok.task_id, batch_id, only_unfinished)
            .await?;
        Ok(BatchReleaseOutput {
            batch_id: batch_id.to_string(),
            requeued_cases: requeued as i32,
        })
    }

    // --- 用例执行明细上报 ---

    pub async fn batch_upsert_cases(
        &self,
        tok: &domain::RunToken,
        batch_id: &str,
        items: Vec<domain::CaseResult>,
    ) -> ServiceResult<CaseBatchOutput> {
        let task = self.repo.get_task(&tok.task_id).await?;
        if !task.framework_snapshot.capabilities.case_results {
            return Err(ServiceError::CapabilityDisabled);
        }
        if domain::is_terminal_task_status(&task.status) {
            return Err(ServiceError::TaskAlreadyClosed);
        }

        let normalized: Vec<domain::CaseResult> = items
            .into_iter()
            .map(|mut item| {
                item.case_key = item.case_key.trim().to_string();
                if item.case_id.is_empty() {
                    item.case_id = derive_case_id(&item.case_key);
                }
                if item.machine_code.is_empty() {
                    item.machine_code = tok.machine_code.clone();
                }
                if item.lease_batch_id.is_empty() && !batch_id.is_empty() {
                    item.lease_batch_id = batch_id.to_string();
                }
                item
            })
            .collect();

        let (upserted, ignored, summary) =
            self.repo.batch_upsert_cases(&task.id, &normalized).await?;
        let progress = summary.progress();
        let task_id = task.id.clone();
        match self
            .repo
            .update_task_case_progress(&task_id, &summary, true)
            .await
        {
            Ok(()) => {}
            Err(StoreError::Conflict) => return Err(ServiceError::TaskAlreadyClosed),
            Err(err) => return Err(err.into()),
        }

        if summary.all_terminal() {
            self.notify_dispatcher();
        }
        Ok(CaseBatchOutput {
            task_id,
            upserted: upserted as i32,
            ignored: ignored as i32,
            total_cases: summary.total,
            passed_cases: summary.passed,
            failed_cases: summary.failed,
            error_cases: summary.errored,
            skipped_cases: summary.skipped,
            progress,
        })
    }

    // --- 多机分片产物上传与聚合下载 ---

    pub async fn save_shard(
        &self,
        tok: &domain::RunToken,
        kind: &str,
        shard_name: &str,
        batch_id: &str,
        payload: &[u8],
    ) -> ServiceResult<domain::ShardMeta> {
        let task = self.repo.get_task(&tok.task_id).await?;
        if !task.framework_snapshot.capabilities.shard_artifacts {
            return Err(ServiceError::CapabilityDisabled);
        }
        if domain::is_terminal_task_status(&task.status) {
            return Err(ServiceError::TaskAlreadyClosed);
        }

        let shard_id = Uuid::new_v4().to_string();
        let sum = Sha256::digest(payload);
        let shard_name = if shard_name.trim().is_empty() {
            format!("{}-{}.bin", kind, &shard_id[..8])
        } else {
            shard_name.trim().to_string()
        };
        let meta = domain::ShardMeta {
            shard_id: shard_id.clone(),
            task_id: task.id.clone(),
            batch_id: batch_id.trim().to_string(),
            machine_code: tok.machine_code.clone(),
            kind: kind.trim().to_string(),
            shard_name,
            sha256: hex::encode(sum),
            download_path: format!("/api/v1/open/runs/{}/shards/{}/download", task.id, shard_id),
            ..Default::default()
        };
        Ok(self.repo.save_shard(meta, payload).await?)
    }

    pub async fn list_shards(
        &self,
        tok: &domain::RunToken,
        kind: &str,
    ) -> ServiceResult<Vec<domain::ShardMeta>> {
        let task = self.repo.get_task(&tok.task_id).await?;
        if !task.framework_snapshot.capabilities.shard_artifacts {
            return Err(ServiceError::CapabilityDisabled);
        }
        Ok(self.repo.list_shards(&task.id, kind.trim()).await?)
    }

    pub async fn get_shard(
        &self,
        tok: &domain::RunToken,
        shard_id: &str,
    ) -> ServiceResult<(domain::ShardMeta, Vec<u8>)> {
        let task = self.repo.get_task(&tok.task_id).await?;
        if !task.framework_snapshot.capabilities.shard_artifacts {
            return Err(ServiceError::CapabilityDisabled);
        }
        Ok(self.repo.get_shard(&task.id, shard_id).await?)
    }

    // --- 自定义协调分布式（custom_coordinator 预留扩展） ---

    pub async fn report_coordinator(
        &self,
        tok: &domain::RunToken,
        mut info: domain::CoordinatorInfo,
    ) -> ServiceResult<domain::CoordinatorInfo> {
        if tok.role != "master" {
            return Err(ServiceError::ForbiddenRole);
        }
        let task = self.repo.get_task(&tok.task_id).await?;
        if !task.framework_snapshot.capabilities.custom_coordinator {
            return Err(ServiceError::CapabilityDisabled);
        }
        if domain::is_terminal_task_status(&task.status) {
            return Err(ServiceError::TaskAlreadyClosed);
        }
        info.updated_at = Some(Utc::now());
        if info.remaining_work == Some(0) {
            info.accept_more_workers = false;
        }
        match self
            .repo
            .update_task_coordinator_info(&task.id, &info)
            .await
        {
            Ok(()) => {}
            Err(StoreError::Conflict) => return Err(ServiceError::TaskAlreadyClosed),
            Err(err) => return Err(err.into()),
        }
        Ok(info)
    }

    pub async fn get_coordinator(
        &self,
        tok: &domain::RunToken,
    ) -> ServiceResult<domain::CoordinatorInfo> {
        if tok.role != "worker" && tok.role != "master" {
            return Err(ServiceError::ForbiddenRole);
        }
        let task = self.repo.get_task(&tok.task_id).await?;
        if !task.framework_snapshot.capabilities.custom_coordinator {
            return Err(ServiceError::CapabilityDisabled);
        }
        Ok(task.coordinator_info)
    }

    pub async fn report_worker_status(
        &self,
        tok: &domain::RunToken,
        allocation_id: &str,
        status: &str,
        reason: &str,
    ) -> ServiceResult<RunAck> {
        if tok.role != "master" && (tok.role != "worker" || tok.allocation_id != allocation_id) {
            return Err(ServiceError::ForbiddenRole);
        }
        let mut alloc = self.repo.get_allocation(allocation_id).await?;
        if alloc.task_id != tok.task_id {
            return Err(ServiceError::NotFound("租约不属于该任务".to_string()));
        }

        let now = Utc::now();
        match status {
            "registered" => {
                alloc.status = "running".to_string();
                if alloc.joined_at.is_none() {
                    alloc.joined_at = Some(now);
                }
            }
            "failed" => {
                alloc.status = "failed".to_string();
                alloc.failure_reason = reason.to_string();
                alloc.released_at = Some(now);
                let _ = self
                    .tokens
                    .revoke_allocation(allocation_id, "worker_failed")
                    .await;
            }
            "released" => {
                alloc.status = "released".to_string();
                alloc.released_at = Some(now);
                let _ = self
                    .tokens
                    .revoke_allocation(allocation_id, "worker_released")
                    .await;
            }
            _ => {}
        }
        let next_status = alloc.status.clone();
        self.repo.update_allocation(alloc).await?;
        Ok(RunAck {
            task_id: tok.task_id.clone(),
            status: next_status,
            accepted: true,
            ignored_reason: String::new(),
        })
    }
}

fn is_status_writer_role(role: &str) -> bool {
    matches!(
        role,
        "standalone" | "collector" | "aggregator" | "master" | "external"
    )
}

fn is_task_finalizer_role(role: &str) -> bool {
    matches!(role, "standalone" | "aggregator" | "master" | "external")
}

fn is_collector_role(role: &str) -> bool {
    matches!(
        role,
        "collector" | "standalone" | "worker" | "master" | "external"
    )
}

pub(crate) fn derive_case_id(case_key: &str) -> String {
    let sum = Sha1::digest(case_key.as_bytes());
    hex::encode(sum)[..24].to_string()
}
