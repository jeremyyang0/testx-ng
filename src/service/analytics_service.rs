use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use crate::domain;
use crate::service::{is_safe_http_url, ServiceError, ServiceResult};
use crate::store::{Store, StoreError};

const ANALYTICS_OVERVIEW_CACHE_TTL: Duration = Duration::from_secs(10);

/// AnalyticsService 负责失败分析处理闭环、每日通过率趋势与跨任务不稳定用例（Flaky）统计。
pub struct AnalyticsService {
    repo: Arc<dyn Store>,
    overview_cache: RwLock<HashMap<(i32, String), (Instant, domain::AnalyticsOverview)>>,
}

impl AnalyticsService {
    pub fn new(repo: Arc<dyn Store>) -> Self {
        Self {
            repo,
            overview_cache: RwLock::new(HashMap::new()),
        }
    }

    pub fn invalidate_overview_cache(&self) {
        self.overview_cache.write().unwrap().clear();
    }

    pub async fn get_failure_analysis(&self, task_id: &str) -> ServiceResult<domain::FailureAnalysis> {
        let _ = self.repo.get_task(task_id).await?;
        match self.repo.get_failure_analysis(task_id).await {
            Ok(fa) => Ok(fa),
            Err(StoreError::NotFound) => Ok(domain::FailureAnalysis {
                task_id: task_id.to_string(),
                status: "pending".to_string(),
                category: "other".to_string(),
                ..Default::default()
            }),
            Err(err) => Err(err.into()),
        }
    }

    pub async fn save_failure_analysis(
        &self,
        mut fa: domain::FailureAnalysis,
    ) -> ServiceResult<domain::FailureAnalysis> {
        let _ = self.repo.get_task(&fa.task_id).await?;

        fa.status = fa.status.trim().to_ascii_lowercase();
        if fa.status.is_empty() {
            fa.status = "pending".to_string();
        }
        match fa.status.as_str() {
            "pending" | "in_progress" | "resolved" | "ignored" => {}
            _ => {
                return Err(ServiceError::InvalidInput(
                    "status 仅支持 pending / in_progress / resolved / ignored".to_string(),
                ));
            }
        }

        fa.category = fa.category.trim().to_ascii_lowercase();
        if fa.category.is_empty() {
            fa.category = "other".to_string();
        }
        match fa.category.as_str() {
            "product_bug" | "test_script" | "environment" | "flaky" | "infra" | "other" => {}
            _ => return Err(ServiceError::InvalidInput("category 不合法".to_string())),
        }

        if !fa.issue_url.is_empty() && !is_safe_http_url(&fa.issue_url) {
            return Err(ServiceError::InvalidInput(
                "issue_url 必须为 http:// 或 https:// 协议".to_string(),
            ));
        }

        fa.owner = fa.owner.trim().to_string();
        fa.root_cause = fa.root_cause.trim().to_string();
        fa.resolution = fa.resolution.trim().to_string();
        fa.issue_url = fa.issue_url.trim().to_string();
        let saved = self.repo.upsert_failure_analysis(fa).await?;
        self.invalidate_overview_cache();
        Ok(saved)
    }

    /// 返回所有需要失败分析的终态任务及其当前处理状态。
    pub async fn list_failure_triage_items(
        &self,
        status_filter: &str,
        project_id: &str,
    ) -> ServiceResult<Vec<domain::FailureTriageItem>> {
        let tasks = self.repo.list_tasks().await?;
        let analyses = self.repo.list_failure_analyses().await?;
        let by_task: HashMap<String, domain::FailureAnalysis> = analyses
            .into_iter()
            .map(|a| (a.task_id.clone(), a))
            .collect();

        let status_filter = status_filter.trim().to_ascii_lowercase();
        let project_id = project_id.trim();

        let mut out = Vec::new();
        for task in tasks {
            if !project_id.is_empty() && task.project_id != project_id {
                continue;
            }
            if !domain::task_needs_failure_triage(&task) {
                continue;
            }
            let (effective_status, analysis) = match by_task.get(&task.id) {
                Some(fa) => (fa.status.as_str(), Some(fa.clone())),
                None => ("pending", None),
            };
            if !status_filter.is_empty() && status_filter != "all" && effective_status != status_filter
            {
                continue;
            }
            out.push(domain::FailureTriageItem { task, analysis });
        }
        out.sort_by(|a, b| b.task.created_at.cmp(&a.task.created_at));
        Ok(out)
    }

    /// 计算时间窗口内的通过率趋势、待处理失败数、框架分布及不稳定用例 Top 榜。
    /// 底层通过单次 SQL 聚合取代 N+1 查询，并叠加短 TTL 内存缓存防工作台高频轮询打穿数据库。
    pub async fn overview(
        &self,
        days: i32,
        project_id: &str,
    ) -> ServiceResult<domain::AnalyticsOverview> {
        let days = if days <= 0 {
            14
        } else if days > 90 {
            90
        } else {
            days
        };
        let pid = project_id.trim().to_string();
        let key = (days, pid.clone());
        if let Some((ts, cached)) = self.overview_cache.read().unwrap().get(&key).cloned() {
            if ts.elapsed() < ANALYTICS_OVERVIEW_CACHE_TTL {
                return Ok(cached);
            }
        }
        let overview = self.repo.compute_analytics_overview(days, &pid).await?;
        self.overview_cache
            .write()
            .unwrap()
            .insert(key, (Instant::now(), overview.clone()));
        Ok(overview)
    }
}
