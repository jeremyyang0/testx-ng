use chrono::{Duration as ChronoDuration, Local, TimeZone, Utc};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use crate::domain;
use crate::service::template_cron_service::enumerate_schedule_occurrences;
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

    /// 聚合工作台甘特图时间轴：按时间顺序合并最近执行的测试任务、定时模板计划与机器自动化运维操作。
    pub async fn timeline(
        &self,
        window_raw: &str,
        project_id_raw: &str,
        machine_code_raw: &str,
        kind_raw: &str,
    ) -> ServiceResult<domain::WorkbenchTimelineResponse> {
        let now_local = Local::now();
        let now = now_local.with_timezone(&Utc);
        let window_key = match window_raw.trim().to_ascii_lowercase().as_str() {
            "6h" => "6h",
            "24h" => "24h",
            "7d" => "7d",
            _ => "today",
        };
        let (window_start_local, window_end_local, max_occ_per_tpl) = match window_key {
            "6h" => (
                now_local - ChronoDuration::hours(4),
                now_local + ChronoDuration::hours(2),
                12usize,
            ),
            "24h" => (
                now_local - ChronoDuration::hours(18),
                now_local + ChronoDuration::hours(6),
                16usize,
            ),
            "7d" => (
                now_local - ChronoDuration::days(5),
                now_local + ChronoDuration::days(2),
                14usize,
            ),
            _ => {
                let day_start = Local
                    .from_local_datetime(&now_local.date_naive().and_hms_opt(0, 0, 0).unwrap())
                    .earliest()
                    .unwrap_or_else(|| now_local - ChronoDuration::hours(12));
                (day_start, day_start + ChronoDuration::hours(24), 16usize)
            }
        };
        let window_start = window_start_local.with_timezone(&Utc);
        let window_end = window_end_local.with_timezone(&Utc);

        let project_filter = project_id_raw.trim();
        let project_filter = if project_filter == "__all__" {
            ""
        } else {
            project_filter
        };
        let machine_filter = machine_code_raw.trim();
        let machine_filter = if machine_filter == "__all__" {
            ""
        } else {
            machine_filter
        };
        let kind_filter = kind_raw.trim().to_ascii_lowercase();

        let projects = self.repo.list_projects().await.unwrap_or_default();
        let project_name_map: HashMap<String, String> = projects
            .into_iter()
            .map(|p| (p.id, p.name))
            .collect();

        let machines = self.repo.list_machines().await.unwrap_or_default();
        let machine_name_map: HashMap<String, String> = machines
            .iter()
            .map(|m| (m.machine_code.clone(), m.display_name().to_string()))
            .collect();

        let templates = self.repo.list_templates().await.unwrap_or_default();
        let template_map: HashMap<String, &domain::TaskTemplate> = templates
            .iter()
            .map(|t| (t.id.clone(), t))
            .collect();

        let tasks_page = self
            .repo
            .list_tasks_page(&domain::TaskPageQuery {
                page: 1,
                page_size: 200,
                project_id: project_filter.to_string(),
                compact: true,
                ..Default::default()
            })
            .await?;

        let mut tpl_duration_acc: HashMap<String, (i64, i64)> = HashMap::new();
        for t in &tasks_page.items {
            if !t.template_id.is_empty() {
                if let (Some(s), Some(e)) = (t.started_at, t.completed_at) {
                    let secs = (e - s).num_seconds().max(30);
                    let entry = tpl_duration_acc.entry(t.template_id.clone()).or_insert((0, 0));
                    entry.0 += secs;
                    entry.1 += 1;
                }
            }
        }

        let overlapping_tasks: Vec<&domain::Task> = tasks_page
            .items
            .iter()
            .filter(|t| {
                let is_active = !domain::is_terminal_task_status(&t.status);
                let start = t.started_at.unwrap_or(t.created_at);
                let end = t.completed_at.unwrap_or_else(|| {
                    if is_active {
                        now.max(start)
                    } else {
                        t.updated_at.max(start)
                    }
                });
                is_active || (end >= window_start && start <= window_end)
            })
            .collect();

        let task_ids: Vec<String> = overlapping_tasks.iter().map(|t| t.id.clone()).collect();
        let allocs = self
            .repo
            .list_allocations_by_tasks(&task_ids)
            .await
            .unwrap_or_default();
        let mut allocs_by_task: HashMap<String, Vec<String>> = HashMap::new();
        for a in allocs {
            if !a.machine_code.trim().is_empty() {
                let list = allocs_by_task.entry(a.task_id).or_default();
                if !list.contains(&a.machine_code) {
                    list.push(a.machine_code);
                }
            }
        }

        let mut all_items: Vec<domain::WorkbenchTimelineItem> = Vec::new();

        // 1. 最近执行的测试任务（含进行中与排队中）
        for t in overlapping_tasks {
            let is_active = !domain::is_terminal_task_status(&t.status);
            let start_at = t.started_at.unwrap_or(t.created_at);
            let end_at = t.completed_at.unwrap_or_else(|| {
                if is_active {
                    now.max(start_at)
                } else {
                    t.updated_at.max(start_at)
                }
            });
            let mut mcodes = allocs_by_task.remove(&t.id).unwrap_or_default();
            if mcodes.is_empty() && !t.preferred_machine_code.trim().is_empty() {
                mcodes.push(t.preferred_machine_code.trim().to_string());
            }
            if !machine_filter.is_empty() && !mcodes.iter().any(|c| c == machine_filter) {
                continue;
            }
            let machine_label = if mcodes.is_empty() {
                if t.status == "queued" {
                    "排队待分配".to_string()
                } else {
                    "自动分配".to_string()
                }
            } else {
                mcodes
                    .iter()
                    .map(|c| machine_name_map.get(c).cloned().unwrap_or_else(|| c.clone()))
                    .collect::<Vec<_>>()
                    .join("、")
            };
            let project_name = project_name_map
                .get(&t.project_id)
                .cloned()
                .unwrap_or_else(|| t.project_id.clone());
            let tpl = if t.template_id.is_empty() {
                None
            } else {
                template_map.get(&t.template_id).copied()
            };
            let template_name = tpl.map(|x| x.name.clone()).unwrap_or_default();
            let trigger_label = if t.name.starts_with("[定时]") {
                if !template_name.is_empty() {
                    format!("定时触发 · {template_name}")
                } else {
                    "定时触发".to_string()
                }
            } else if !template_name.is_empty() {
                format!("模板 · {template_name}")
            } else {
                "手动执行".to_string()
            };
            let state = classify_task_timeline_state(t);
            let subtitle = format!(
                "{} · {}",
                project_name,
                if !t.framework_snapshot.display_name.is_empty() {
                    t.framework_snapshot.display_name.as_str()
                } else {
                    t.framework_name.as_str()
                }
            );

            all_items.push(domain::WorkbenchTimelineItem {
                id: format!("task:{}", t.id),
                kind: "task".to_string(),
                title: t.name.clone(),
                subtitle,
                state,
                raw_status: t.status.clone(),
                start_at,
                end_at,
                is_ongoing: is_active,
                is_point: false,
                project_id: t.project_id.clone(),
                project_name,
                template_id: t.template_id.clone(),
                template_name,
                task_id: t.id.clone(),
                machine_codes: mcodes,
                machine_label,
                trigger_label,
                progress: t.progress,
                passed_cases: t.passed_cases,
                failed_cases: t.failed_cases + t.error_cases,
                total_cases: t.total_cases,
            });
        }

        // 2. 启用定时调度的模板计划（未来计划触发点）
        let future_start_local = if now_local > window_start_local {
            now_local
        } else {
            window_start_local
        };
        if window_end_local > future_start_local {
            for tpl in &templates {
                if !tpl.cron_enabled {
                    continue;
                }
                if !project_filter.is_empty() && tpl.project_id != project_filter {
                    continue;
                }
                let mut mcodes = Vec::new();
                if !tpl.preferred_machine_code.trim().is_empty() {
                    mcodes.push(tpl.preferred_machine_code.trim().to_string());
                }
                if !machine_filter.is_empty() && !mcodes.iter().any(|c| c == machine_filter) {
                    continue;
                }

                let occurrences = enumerate_schedule_occurrences(
                    &tpl.schedule_type,
                    &tpl.cron_expr,
                    tpl.interval_minutes,
                    tpl.cron_enabled,
                    tpl.next_run_at,
                    tpl.last_triggered_at,
                    future_start_local,
                    window_end_local,
                    max_occ_per_tpl,
                );
                if occurrences.is_empty() {
                    continue;
                }

                let (est_secs, is_point) = match tpl_duration_acc.get(&tpl.id) {
                    Some((sum, cnt)) if *cnt > 0 => ((*sum / *cnt).clamp(180, 3600), false),
                    _ => (600, true),
                };
                let project_name = project_name_map
                    .get(&tpl.project_id)
                    .cloned()
                    .unwrap_or_else(|| tpl.project_id.clone());
                let machine_label = if !mcodes.is_empty() {
                    machine_name_map
                        .get(&mcodes[0])
                        .cloned()
                        .unwrap_or_else(|| mcodes[0].clone())
                } else if !tpl.target_os_types.is_empty() {
                    format!("自动分配 ({})", tpl.target_os_types.join("/"))
                } else {
                    "自动分配".to_string()
                };
                let trigger_label = if tpl.schedule_type == "interval"
                    || (tpl.schedule_type.is_empty() && tpl.interval_minutes > 0)
                {
                    format!("每 {} 分钟", tpl.interval_minutes)
                } else {
                    format!("Cron {}", tpl.cron_expr)
                };

                for (idx, occ) in occurrences.into_iter().enumerate() {
                    let end_at = (occ + ChronoDuration::seconds(est_secs)).min(window_end);
                    all_items.push(domain::WorkbenchTimelineItem {
                        id: format!("sched:{}:{}:{}", tpl.id, occ.timestamp(), idx),
                        kind: "scheduled".to_string(),
                        title: tpl.name.clone(),
                        subtitle: format!("{project_name} · {trigger_label}"),
                        state: "planned".to_string(),
                        raw_status: "planned".to_string(),
                        start_at: occ,
                        end_at: end_at.max(occ),
                        is_ongoing: false,
                        is_point,
                        project_id: tpl.project_id.clone(),
                        project_name: project_name.clone(),
                        template_id: tpl.id.clone(),
                        template_name: tpl.name.clone(),
                        task_id: String::new(),
                        machine_codes: mcodes.clone(),
                        machine_label: machine_label.clone(),
                        trigger_label: trigger_label.clone(),
                        progress: 0,
                        passed_cases: 0,
                        failed_cases: 0,
                        total_cases: 0,
                    });
                }
            }
        }

        // 3. 机器自动化调度 / 超融合电源与动态克隆运维任务
        if project_filter.is_empty() {
            let clusters = self.repo.list_hci_clusters().await.unwrap_or_default();
            let mut seen_op_ids: HashSet<String> = HashSet::new();
            for cluster in clusters {
                let power_ops = self
                    .repo
                    .list_hci_power_operations(&cluster.id, 60)
                    .await
                    .unwrap_or_default();
                for op in power_ops {
                    if !seen_op_ids.insert(format!("p:{}", op.id)) {
                        continue;
                    }
                    if !machine_filter.is_empty() && op.machine_code != machine_filter {
                        continue;
                    }
                    let is_active = domain::is_active_hci_operation_status(&op.status);
                    let start_at = op.started_at.unwrap_or(op.created_at);
                    let end_at = op.completed_at.unwrap_or_else(|| {
                        if is_active {
                            now.max(start_at)
                        } else {
                            op.updated_at.max(start_at)
                        }
                    });
                    if !is_active && (end_at < window_start || start_at > window_end) {
                        continue;
                    }
                    let mlabel = machine_name_map
                        .get(&op.machine_code)
                        .cloned()
                        .unwrap_or_else(|| op.machine_code.clone());
                    let action_cn = match op.action.as_str() {
                        "power_on" | "start" => "自动开机",
                        "power_off" | "stop" | "shutdown" => "电源关机",
                        "reboot" | "restart" => "机器重启",
                        other => other,
                    };
                    let trigger_cn = match op.trigger_source.as_str() {
                        "auto_demand" | "task_demand" => "按需调度",
                        "idle_reclaim" | "auto_idle" => "空闲回收",
                        "warm_standby" => "热备维持",
                        "manual" => "手动触发",
                        other if !other.is_empty() => other,
                        _ => "机器运维",
                    };
                    let state = if is_active {
                        "op_running"
                    } else if matches!(op.status.as_str(), "succeeded" | "completed") {
                        "op_ok"
                    } else {
                        "op_failed"
                    };
                    all_items.push(domain::WorkbenchTimelineItem {
                        id: format!("hci-power:{}", op.id),
                        kind: "machine_op".to_string(),
                        title: format!("{action_cn} · {mlabel}"),
                        subtitle: if op.reason.is_empty() {
                            format!("{} · {}", cluster.name, trigger_cn)
                        } else {
                            op.reason.clone()
                        },
                        state: state.to_string(),
                        raw_status: op.status.clone(),
                        start_at,
                        end_at,
                        is_ongoing: is_active,
                        is_point: false,
                        project_id: String::new(),
                        project_name: String::new(),
                        template_id: String::new(),
                        template_name: String::new(),
                        task_id: op.trigger_task_id.clone(),
                        machine_codes: if op.machine_code.is_empty() {
                            Vec::new()
                        } else {
                            vec![op.machine_code.clone()]
                        },
                        machine_label: mlabel,
                        trigger_label: trigger_cn.to_string(),
                        progress: 0,
                        passed_cases: 0,
                        failed_cases: 0,
                        total_cases: 0,
                    });
                }

                let clone_ops = self
                    .repo
                    .list_hci_clone_operations(&cluster.id, 60)
                    .await
                    .unwrap_or_default();
                for op in clone_ops {
                    if !seen_op_ids.insert(format!("c:{}", op.id)) {
                        continue;
                    }
                    let mcode = op.claimed_machine_code.trim();
                    if !machine_filter.is_empty() && mcode != machine_filter {
                        continue;
                    }
                    let is_active = domain::is_active_hci_clone_status(&op.status);
                    let start_at = op.started_at.unwrap_or(op.created_at);
                    let end_at = op.completed_at.unwrap_or_else(|| {
                        if is_active {
                            now.max(start_at)
                        } else {
                            op.updated_at.max(start_at)
                        }
                    });
                    if !is_active && (end_at < window_start || start_at > window_end) {
                        continue;
                    }
                    let target_label = if !mcode.is_empty() {
                        machine_name_map
                            .get(mcode)
                            .cloned()
                            .unwrap_or_else(|| mcode.to_string())
                    } else if !op.target_vm_name.is_empty() {
                        op.target_vm_name.clone()
                    } else {
                        cluster.name.clone()
                    };
                    let action_cn = match op.action.as_str() {
                        "clone" => "动态克隆",
                        "resize" => "规格改配",
                        "delete" => "空闲销毁",
                        other => other,
                    };
                    let state = if is_active {
                        "op_running"
                    } else if matches!(op.status.as_str(), "succeeded" | "completed") {
                        "op_ok"
                    } else {
                        "op_failed"
                    };
                    all_items.push(domain::WorkbenchTimelineItem {
                        id: format!("hci-clone:{}", op.id),
                        kind: "machine_op".to_string(),
                        title: format!("{action_cn} · {target_label}"),
                        subtitle: if op.reason.is_empty() {
                            cluster.name.clone()
                        } else {
                            op.reason.clone()
                        },
                        state: state.to_string(),
                        raw_status: op.status.clone(),
                        start_at,
                        end_at,
                        is_ongoing: is_active,
                        is_point: false,
                        project_id: String::new(),
                        project_name: String::new(),
                        template_id: String::new(),
                        template_name: String::new(),
                        task_id: op.trigger_task_id.clone(),
                        machine_codes: if mcode.is_empty() {
                            Vec::new()
                        } else {
                            vec![mcode.to_string()]
                        },
                        machine_label: target_label,
                        trigger_label: format!("超融合 · {}", op.trigger_source),
                        progress: 0,
                        passed_cases: 0,
                        failed_cases: 0,
                        total_cases: 0,
                    });
                }
            }
        }

        // 按时间顺序升序排列（甘特图自上而下、由早到晚）
        all_items.sort_by(|a, b| {
            a.start_at
                .cmp(&b.start_at)
                .then_with(|| a.end_at.cmp(&b.end_at))
                .then_with(|| a.id.cmp(&b.id))
        });

        let mut counts = domain::WorkbenchTimelineCounts::default();
        counts.total = all_items.len();
        for item in &all_items {
            match item.kind.as_str() {
                "task" => counts.tasks += 1,
                "scheduled" => counts.scheduled_upcoming += 1,
                "machine_op" => counts.machine_ops += 1,
                _ => {}
            }
            if matches!(item.state.as_str(), "running" | "queued" | "op_running") {
                counts.running += 1;
            }
            if matches!(item.state.as_str(), "failed" | "op_failed") {
                counts.failed += 1;
            }
        }

        let items = if kind_filter.is_empty() || kind_filter == "all" {
            all_items
        } else {
            all_items
                .into_iter()
                .filter(|item| item.kind == kind_filter)
                .collect()
        };

        Ok(domain::WorkbenchTimelineResponse {
            now,
            window_start,
            window_end,
            window: window_key.to_string(),
            items,
            counts,
        })
    }
}

fn classify_task_timeline_state(t: &domain::Task) -> String {
    if t.status == "queued" {
        return "queued".to_string();
    }
    if !domain::is_terminal_task_status(&t.status) {
        return "running".to_string();
    }
    if t.status == "cancelled" {
        return "cancelled".to_string();
    }
    if matches!(t.status.as_str(), "failed" | "error" | "timeout")
        || matches!(t.result.as_str(), "failed" | "error")
        || t.failed_cases > 0
        || t.error_cases > 0
    {
        return "failed".to_string();
    }
    "passed".to_string()
}
