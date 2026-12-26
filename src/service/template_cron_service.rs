use chrono::{DateTime, Duration as ChronoDuration, Local, TimeZone, Timelike, Utc};
use croner::parser::{CronParser, Seconds, Year};
use croner::Cron;
use serde_json::Value;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use uuid::Uuid;

use crate::domain;
use crate::service::bridge_service::clone_clean_string_map;
use crate::service::{BridgeService, CreateTaskInput, ServiceError, ServiceResult};
use crate::store::{Store, StoreError};

fn cron5_parser() -> &'static CronParser {
    static PARSER: OnceLock<CronParser> = OnceLock::new();
    PARSER.get_or_init(|| {
        CronParser::builder()
            .seconds(Seconds::Disallowed)
            .year(Year::Disallowed)
            .dom_and_dow(true)
            .build()
    })
}

/// TemplateService 管理可复用执行模板与定时触发调度（支持手动 / 固定间隔分钟 / 5 段 Cron）。
pub struct TemplateService {
    repo: Arc<dyn Store>,
    bridge: Arc<BridgeService>,
}

impl TemplateService {
    pub fn new(repo: Arc<dyn Store>, bridge: Arc<BridgeService>) -> Self {
        Self { repo, bridge }
    }

    pub async fn create(
        &self,
        mut tpl: domain::TaskTemplate,
    ) -> ServiceResult<domain::TaskTemplate> {
        self.validate(&mut tpl).await?;
        tpl.id = Uuid::new_v4().to_string();
        tpl.next_run_at = compute_next_run_at(
            &tpl.schedule_type,
            &tpl.cron_expr,
            tpl.interval_minutes,
            tpl.cron_enabled,
            Local::now(),
        );
        Ok(self.repo.create_template(tpl).await?)
    }

    pub async fn update(
        &self,
        mut tpl: domain::TaskTemplate,
    ) -> ServiceResult<domain::TaskTemplate> {
        self.validate(&mut tpl).await?;
        if tpl.last_triggered_at.is_none() {
            if let Ok(existing) = self.repo.get_template(&tpl.id).await {
                tpl.last_triggered_at = existing.last_triggered_at;
            }
        }
        tpl.next_run_at = compute_next_run_at(
            &tpl.schedule_type,
            &tpl.cron_expr,
            tpl.interval_minutes,
            tpl.cron_enabled,
            Local::now(),
        );
        Ok(self.repo.update_template(tpl).await?)
    }

    pub async fn get(&self, id: &str) -> ServiceResult<domain::TaskTemplate> {
        Ok(self.repo.get_template(id).await?)
    }

    pub async fn list(&self) -> ServiceResult<Vec<domain::TaskTemplate>> {
        Ok(self.repo.list_templates().await?)
    }

    pub async fn delete(&self, id: &str) -> ServiceResult<()> {
        Ok(self.repo.delete_template(id).await?)
    }

    pub async fn list_tasks(&self, template_id: &str) -> ServiceResult<Vec<domain::Task>> {
        let _ = self.repo.get_template(template_id).await?;
        Ok(self.repo.list_tasks_by_template(template_id).await?)
    }

    pub async fn run_template(&self, id: &str, custom_name: &str) -> ServiceResult<domain::Task> {
        self.run_template_with_options(id, custom_name, "").await
    }

    /// 支持覆盖本次任务的自定义名称与描述，并记录模板来源与下次定时时间。
    pub async fn run_template_with_options(
        &self,
        id: &str,
        custom_name: &str,
        custom_description: &str,
    ) -> ServiceResult<domain::Task> {
        let mut tpl = self.repo.get_template(id).await?;
        let now = Local::now();
        let name = if custom_name.trim().is_empty() {
            format!("{} ({})", tpl.name, now.format("%m-%d %H:%M"))
        } else {
            custom_name.trim().to_string()
        };
        let desc = if custom_description.trim().is_empty() {
            tpl.description.clone()
        } else {
            custom_description.trim().to_string()
        };
        let mut params = tpl.params.clone();
        if tpl.require_screen {
            params.insert("require_screen".to_string(), Value::Bool(true));
        }

        let task = self
            .bridge
            .create_task(CreateTaskInput {
                name,
                description: desc,
                template_id: tpl.id.clone(),
                project_id: tpl.project_id.clone(),
                parallelism: tpl.parallelism,
                preferred_machine_code: tpl.preferred_machine_code.clone(),
                target_os_types: tpl.target_os_types.clone(),
                branch: tpl.branch.clone(),
                params,
                extra_cli_args: tpl.extra_cli_args.clone(),
                template_pre_clone_script: tpl.template_pre_clone_script.clone(),
                template_pre_clone_shell: tpl.template_pre_clone_shell.clone(),
                setup_script: tpl.setup_script.clone(),
                setup_shell: tpl.setup_shell.clone(),
                setup_env: tpl.setup_env.clone(),
                teardown_script: tpl.teardown_script.clone(),
                teardown_shell: tpl.teardown_shell.clone(),
                teardown_env: tpl.teardown_env.clone(),
                timeout_seconds: tpl.timeout_seconds,
                ..Default::default()
            })
            .await?;

        tpl.last_triggered_at = Some(now.with_timezone(&Utc));
        tpl.next_run_at = compute_next_run_at(
            &tpl.schedule_type,
            &tpl.cron_expr,
            tpl.interval_minutes,
            tpl.cron_enabled,
            now,
        );
        let _ = self.repo.update_template(tpl).await;
        Ok(task)
    }

    /// 启动后台定时调度循环（每 30 秒扫描启用了间隔或 Cron 定时的模板）。
    pub async fn run_cron_loop(self: Arc<Self>, cancel: CancellationToken) {
        let mut ticker = tokio::time::interval(Duration::from_secs(30));
        ticker.tick().await;
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = ticker.tick() => {
                    let _ = self.tick_cron(Local::now()).await;
                }
            }
        }
    }

    /// 执行一次定时匹配检查，同时支持固定间隔（interval）与 5 段 Cron（cron），每分钟防重。
    pub async fn tick_cron<Tz: TimeZone>(&self, now: DateTime<Tz>) -> i32
    where
        Tz::Offset: std::fmt::Display,
    {
        let Ok(templates) = self.repo.list_templates().await else {
            return 0;
        };
        if templates.is_empty() {
            return 0;
        }
        let now_utc = now.with_timezone(&Utc);
        let minute_floor_utc = truncate_to_minute(now_utc);
        let mut triggered = 0;

        for tpl in templates {
            if !tpl.cron_enabled {
                continue;
            }
            let stype =
                normalize_schedule_type(&tpl.schedule_type, &tpl.cron_expr, tpl.interval_minutes);
            if stype == "none" {
                continue;
            }
            if let Some(last) = tpl.last_triggered_at {
                if truncate_to_minute(last) >= minute_floor_utc {
                    continue;
                }
            }

            let should_fire = match stype.as_str() {
                "interval" => {
                    if tpl.interval_minutes < 1 {
                        false
                    } else if let Some(next_at) = tpl.next_run_at {
                        now_utc >= next_at
                    } else if let Some(last) = tpl.last_triggered_at {
                        (now_utc - last) >= ChronoDuration::minutes(tpl.interval_minutes as i64)
                    } else {
                        true
                    }
                }
                "cron" => {
                    if tpl.cron_expr.trim().is_empty() {
                        false
                    } else if let Some(next_at) = tpl.next_run_at {
                        if now_utc >= next_at {
                            true
                        } else {
                            match_cron5(&tpl.cron_expr, now.clone()).unwrap_or(false)
                        }
                    } else {
                        match_cron5(&tpl.cron_expr, now.clone()).unwrap_or(false)
                    }
                }
                _ => false,
            };
            if !should_fire {
                continue;
            }

            let custom_name = format!("[定时] {} ({})", tpl.name, now.format("%Y-%m-%d %H:%M"));
            match self
                .run_template_with_options(&tpl.id, &custom_name, &tpl.description)
                .await
            {
                Ok(task) => {
                    triggered += 1;
                    info!(
                        template_id = %tpl.id,
                        task_id = %task.id,
                        schedule_type = %stype,
                        "定时模板已触发测试任务"
                    );
                }
                Err(err) => {
                    warn!(
                        template_id = %tpl.id,
                        name = %tpl.name,
                        error = %err,
                        "定时模板触发任务失败"
                    );
                }
            }
        }
        triggered
    }

    async fn validate(&self, tpl: &mut domain::TaskTemplate) -> ServiceResult<()> {
        tpl.name = tpl.name.trim().to_string();
        tpl.description = tpl.description.trim().to_string();
        tpl.project_id = tpl.project_id.trim().to_string();
        tpl.preferred_machine_code = tpl.preferred_machine_code.trim().to_string();
        tpl.extra_cli_args = tpl.extra_cli_args.trim().to_string();
        tpl.template_pre_clone_script = tpl.template_pre_clone_script.trim().to_string();
        tpl.template_pre_clone_shell =
            domain::normalize_shell(&tpl.template_pre_clone_shell).to_string();
        tpl.setup_script = tpl.setup_script.trim().to_string();
        tpl.setup_env = clone_clean_string_map(&tpl.setup_env);
        tpl.teardown_script = tpl.teardown_script.trim().to_string();
        tpl.teardown_env = clone_clean_string_map(&tpl.teardown_env);
        tpl.cron_expr = tpl.cron_expr.trim().to_string();

        if tpl.name.is_empty() || tpl.project_id.is_empty() {
            return Err(ServiceError::InvalidInput(
                "模板名称与所属项目不能为空".to_string(),
            ));
        }
        if let Err(err) = self.repo.get_project(&tpl.project_id).await {
            return match err {
                StoreError::NotFound => Err(ServiceError::InvalidInput(format!(
                    "所属项目不存在: {}",
                    tpl.project_id
                ))),
                other => Err(ServiceError::from(other)),
            };
        }
        if tpl.parallelism <= 0 {
            tpl.parallelism = 1;
        }
        if tpl.timeout_seconds < 0 {
            tpl.timeout_seconds = 0;
        }

        tpl.schedule_type =
            normalize_schedule_type(&tpl.schedule_type, &tpl.cron_expr, tpl.interval_minutes);
        match tpl.schedule_type.as_str() {
            "none" => {
                if tpl.cron_enabled {
                    return Err(ServiceError::InvalidInput(
                        "启用定时前必须选择触发方式（固定间隔或 Cron）".to_string(),
                    ));
                }
                tpl.cron_expr.clear();
                tpl.interval_minutes = 0;
            }
            "interval" => {
                if tpl.interval_minutes < 1 {
                    return Err(ServiceError::InvalidInput(
                        "固定间隔分钟数必须 >= 1".to_string(),
                    ));
                }
                tpl.cron_expr.clear();
            }
            "cron" => {
                if tpl.cron_expr.is_empty() {
                    return Err(ServiceError::InvalidInput(
                        "选择 Cron 定时时必须填写 5 段 Cron 表达式".to_string(),
                    ));
                }
                parse_cron5(&tpl.cron_expr).map_err(|e| {
                    ServiceError::InvalidInput(format!(
                        "非法 5 段 Cron 表达式 ({}): {e}",
                        tpl.cron_expr
                    ))
                })?;
                tpl.interval_minutes = 0;
            }
            other => {
                return Err(ServiceError::InvalidInput(format!(
                    "不支持的定时类型: {other}"
                )));
            }
        }
        Ok(())
    }
}

fn normalize_schedule_type(raw: &str, cron_expr: &str, interval_minutes: i32) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "cron" => "cron".to_string(),
        "interval" => "interval".to_string(),
        "none" => "none".to_string(),
        "" => {
            if !cron_expr.trim().is_empty() {
                "cron".to_string()
            } else if interval_minutes > 0 {
                "interval".to_string()
            } else {
                "none".to_string()
            }
        }
        other => other.to_string(),
    }
}

fn parse_cron5(expr: &str) -> Result<Cron, String> {
    let trimmed = expr.trim();
    if trimmed.split_whitespace().count() != 5 {
        return Err("必须为 5 段空格分隔表达式（分 时 日 月 周）".to_string());
    }
    cron5_parser().parse(trimmed).map_err(|e| e.to_string())
}

fn truncate_to_minute<Tz: TimeZone>(t: DateTime<Tz>) -> DateTime<Tz> {
    t.with_second(0)
        .and_then(|d| d.with_nanosecond(0))
        .unwrap_or(t)
}

/// 根据触发方式与基准时间计算下一次触发时间（未启用或手动模式返回 None）。
pub fn compute_next_run_at<Tz: TimeZone>(
    schedule_type: &str,
    cron_expr: &str,
    interval_minutes: i32,
    enabled: bool,
    base: DateTime<Tz>,
) -> Option<DateTime<Utc>> {
    if !enabled {
        return None;
    }
    match normalize_schedule_type(schedule_type, cron_expr, interval_minutes).as_str() {
        "interval" => {
            if interval_minutes < 1 {
                return None;
            }
            Some((base + ChronoDuration::minutes(interval_minutes as i64)).with_timezone(&Utc))
        }
        "cron" => {
            if cron_expr.trim().is_empty() {
                return None;
            }
            next_cron_time(cron_expr, base).map(|dt| dt.with_timezone(&Utc))
        }
        _ => None,
    }
}

/// 向前搜索匹配 5 段 Cron 表达式的最近一个触发分钟。
pub fn next_cron_time<Tz: TimeZone>(expr: &str, after: DateTime<Tz>) -> Option<DateTime<Tz>> {
    let cron = parse_cron5(expr).ok()?;
    let base = truncate_to_minute(after);
    cron.find_next_occurrence(&base, false).ok()
}

/// 校验并匹配标准 5 段 Cron 表达式：`分(0-59) 时(0-23) 日(1-31) 月(1-12) 周(0-6)`。
pub fn match_cron5<Tz: TimeZone>(expr: &str, t: DateTime<Tz>) -> Result<bool, String> {
    let cron = parse_cron5(expr)?;
    let floored = truncate_to_minute(t);
    cron.is_time_matching(&floored).map_err(|e| e.to_string())
}

/// 枚举启用定时的模板在 `[range_start, range_end]` 窗口内的所有计划触发时间点（上限 `max_count` 条），
/// 供工作台甘特图看板按时间顺序展示未来计划与机器定时调度。
#[allow(clippy::too_many_arguments)]
pub fn enumerate_schedule_occurrences<Tz: TimeZone>(
    schedule_type: &str,
    cron_expr: &str,
    interval_minutes: i32,
    enabled: bool,
    next_run_at: Option<DateTime<Utc>>,
    last_triggered_at: Option<DateTime<Utc>>,
    range_start: DateTime<Tz>,
    range_end: DateTime<Tz>,
    max_count: usize,
) -> Vec<DateTime<Utc>> {
    if !enabled || max_count == 0 {
        return Vec::new();
    }
    let start_utc = range_start.with_timezone(&Utc);
    let end_utc = range_end.with_timezone(&Utc);
    if end_utc <= start_utc {
        return Vec::new();
    }
    let mut out = Vec::new();
    match normalize_schedule_type(schedule_type, cron_expr, interval_minutes).as_str() {
        "cron" => {
            let Ok(cron) = parse_cron5(cron_expr) else {
                return out;
            };
            // 从 range_start 前 1 分钟开始搜索，使恰好落在 range_start 分钟的触发点也能被命中
            let mut cursor = truncate_to_minute(range_start.clone()) - ChronoDuration::minutes(1);
            for _ in 0..max_count {
                let Ok(next_dt) = cron.find_next_occurrence(&cursor, false) else {
                    break;
                };
                let next_utc = next_dt.with_timezone(&Utc);
                if next_utc > end_utc {
                    break;
                }
                if next_utc >= start_utc {
                    out.push(next_utc);
                }
                cursor = next_dt;
            }
        }
        "interval" => {
            if interval_minutes < 1 {
                return out;
            }
            let step = ChronoDuration::minutes(interval_minutes as i64);
            let mut cursor = if let Some(n) = next_run_at {
                n
            } else if let Some(last) = last_triggered_at {
                last + step
            } else {
                start_utc + step
            };
            if cursor < start_utc {
                let missed = (start_utc - cursor).num_seconds();
                let step_secs = step.num_seconds().max(60);
                let hops = (missed + step_secs - 1) / step_secs;
                cursor += ChronoDuration::seconds(hops * step_secs);
            }
            while cursor <= end_utc && out.len() < max_count {
                if cursor >= start_utc {
                    out.push(cursor);
                }
                cursor += step;
            }
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerate_cron_and_interval_occurrences_within_window() {
        let start = Utc.with_ymd_and_hms(2026, 12, 20, 0, 0, 0).unwrap();
        let end = Utc.with_ymd_and_hms(2026, 12, 20, 12, 0, 0).unwrap();
        let cron_hits = enumerate_schedule_occurrences(
            "cron",
            "0 */3 * * *",
            0,
            true,
            None,
            None,
            start,
            end,
            10,
        );
        // 00:00, 03:00, 06:00, 09:00, 12:00 => 5 hits
        assert_eq!(cron_hits.len(), 5);
        assert_eq!(cron_hits[0], start);
        assert_eq!(cron_hits[4], end);

        let interval_hits = enumerate_schedule_occurrences(
            "interval",
            "",
            120,
            true,
            Some(Utc.with_ymd_and_hms(2026, 12, 20, 1, 30, 0).unwrap()),
            None,
            start,
            end,
            10,
        );
        // 01:30, 03:30, 05:30, 07:30, 09:30, 11:30 => 6 hits
        assert_eq!(interval_hits.len(), 6);
    }
}
