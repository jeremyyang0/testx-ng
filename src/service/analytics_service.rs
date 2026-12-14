use chrono::{DateTime, Duration as ChronoDuration, TimeZone, Utc};
use std::collections::HashMap;
use std::sync::Arc;

use crate::domain;
use crate::service::{is_safe_http_url, ServiceError, ServiceResult};
use crate::store::{Store, StoreError};

/// AnalyticsService 负责失败分析处理闭环、每日通过率趋势与跨任务不稳定用例（Flaky）统计。
pub struct AnalyticsService {
    repo: Arc<dyn Store>,
}

impl AnalyticsService {
    pub fn new(repo: Arc<dyn Store>) -> Self {
        Self { repo }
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
        Ok(self.repo.upsert_failure_analysis(fa).await?)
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

        let tasks = self.repo.list_tasks().await?;
        let analyses = self.repo.list_failure_analyses().await?;
        let analysis_by_task: HashMap<String, domain::FailureAnalysis> = analyses
            .into_iter()
            .map(|a| (a.task_id.clone(), a))
            .collect();

        let now = Utc::now();
        let today_start = Utc
            .with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
            .single()
            .unwrap_or(now);
        let start_day = today_start - ChronoDuration::days((days - 1) as i64);

        let mut trend_map: HashMap<String, domain::DailyTrendPoint> = HashMap::new();
        let mut ordered_dates = Vec::with_capacity(days as usize);
        for i in 0..days {
            let d = (start_day + ChronoDuration::days(i as i64))
                .format("%Y-%m-%d")
                .to_string();
            trend_map.insert(
                d.clone(),
                domain::DailyTrendPoint {
                    date: d.clone(),
                    ..Default::default()
                },
            );
            ordered_dates.push(d);
        }

        let mut fw_map: HashMap<String, domain::FrameworkUsageStat> = HashMap::new();
        let project_id = project_id.trim();

        let mut overview = domain::AnalyticsOverview {
            window_days: days,
            ..Default::default()
        };

        let mut window_tasks = Vec::new();
        for task in tasks {
            if !project_id.is_empty() && task.project_id != project_id {
                continue;
            }
            if task.created_at < start_day {
                continue;
            }
            overview.total_tasks += 1;

            let date_key = task.created_at.format("%Y-%m-%d").to_string();
            let fw = fw_map
                .entry(task.framework_name.clone())
                .or_insert_with(|| domain::FrameworkUsageStat {
                    framework_name: task.framework_name.clone(),
                    ..Default::default()
                });
            fw.total_tasks += 1;

            if domain::is_terminal_task_status(&task.status) && task.status != "cancelled" {
                overview.completed_tasks += 1;
                if let Some(day_pt) = trend_map.get_mut(&date_key) {
                    day_pt.total += 1;
                    day_pt.case_total += task.total_cases;
                }
                let is_passed = task.status == "completed"
                    && task.result != "failed"
                    && task.result != "error"
                    && task.failed_cases == 0
                    && task.error_cases == 0;
                if is_passed {
                    overview.passed_tasks += 1;
                    fw.passed_tasks += 1;
                    if let Some(day_pt) = trend_map.get_mut(&date_key) {
                        day_pt.passed += 1;
                    }
                } else if task.status == "error" || task.status == "timeout" || task.result == "error"
                {
                    overview.failed_tasks += 1;
                    if let Some(day_pt) = trend_map.get_mut(&date_key) {
                        day_pt.errored += 1;
                    }
                } else {
                    overview.failed_tasks += 1;
                    if let Some(day_pt) = trend_map.get_mut(&date_key) {
                        day_pt.failed += 1;
                    }
                }

                if domain::task_needs_failure_triage(&task) {
                    match analysis_by_task.get(&task.id) {
                        None => overview.pending_failures += 1,
                        Some(fa) if fa.status == "pending" || fa.status == "in_progress" => {
                            overview.pending_failures += 1;
                        }
                        _ => {}
                    }
                }
            }
            window_tasks.push(task);
        }

        if overview.completed_tasks > 0 {
            overview.task_pass_rate =
                round1(overview.passed_tasks as f64 * 100.0 / overview.completed_tasks as f64);
        }

        // 汇总最近最多 120 个任务的用例结果识别跨任务不稳定用例
        window_tasks.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        window_tasks.truncate(120);

        struct CaseAgg {
            display_name: String,
            total: i32,
            passed: i32,
            failed: i32,
            last_failed_at: Option<DateTime<Utc>>,
            last_task_id: String,
        }
        let mut case_stats: HashMap<String, CaseAgg> = HashMap::new();

        for task in &window_tasks {
            if !task.framework_snapshot.capabilities.case_results {
                continue;
            }
            let Ok(cases) = self.repo.list_cases_by_task(&task.id).await else {
                continue;
            };
            for c in cases {
                if c.status != "passed" && c.status != "failed" && c.status != "error" {
                    continue;
                }
                let agg = case_stats
                    .entry(c.case_key.clone())
                    .or_insert_with(|| CaseAgg {
                        display_name: c.display_name.clone(),
                        total: 0,
                        passed: 0,
                        failed: 0,
                        last_failed_at: None,
                        last_task_id: String::new(),
                    });
                if agg.display_name.is_empty() && !c.display_name.is_empty() {
                    agg.display_name = c.display_name.clone();
                }
                agg.total += 1;
                if c.status == "passed" {
                    agg.passed += 1;
                } else {
                    agg.failed += 1;
                    let ts = c.completed_at.unwrap_or(task.created_at);
                    if agg.last_failed_at.is_none_or(|prev| ts > prev) {
                        agg.last_failed_at = Some(ts);
                        agg.last_task_id = task.id.clone();
                    }
                }
            }
        }

        overview.daily_trends = ordered_dates
            .into_iter()
            .filter_map(|d| trend_map.remove(&d))
            .map(|mut pt| {
                if pt.total > 0 {
                    pt.pass_rate = round1(pt.passed as f64 * 100.0 / pt.total as f64);
                }
                pt
            })
            .collect();

        let mut fw_list: Vec<domain::FrameworkUsageStat> = fw_map
            .into_values()
            .map(|mut item| {
                if item.total_tasks > 0 {
                    item.pass_rate =
                        round1(item.passed_tasks as f64 * 100.0 / item.total_tasks as f64);
                }
                item
            })
            .collect();
        fw_list.sort_by(|a, b| b.total_tasks.cmp(&a.total_tasks));
        overview.framework_breakdown = fw_list;

        let mut flaky: Vec<domain::FlakyCaseStat> = case_stats
            .into_iter()
            .filter(|(_, agg)| agg.passed > 0 && agg.failed > 0)
            .map(|(key, agg)| domain::FlakyCaseStat {
                case_key: key,
                display_name: agg.display_name,
                total_runs: agg.total,
                passed_runs: agg.passed,
                failed_runs: agg.failed,
                failure_rate: round1(agg.failed as f64 * 100.0 / agg.total as f64),
                last_failed_at: agg.last_failed_at,
                last_task_id: agg.last_task_id,
            })
            .collect();
        flaky.sort_by(|a, b| {
            b.failed_runs.cmp(&a.failed_runs).then_with(|| {
                b.failure_rate
                    .partial_cmp(&a.failure_rate)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        });
        flaky.truncate(20);
        overview.flaky_cases = flaky;

        Ok(overview)
    }
}

use chrono::Datelike;

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}
