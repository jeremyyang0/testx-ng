use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::Arc;

use crate::command::{
    clamp_int, clip_text, int_val, map_service_error, require_fields, str_val, CmdResult, Command,
    CommandContext, CommandError, CommandResult, Deps, JsonMap, Meta, Permission, MODE_READ,
};

const READ_MAX_PAGE_SIZE: i32 = 50;
const READ_MAX_LOG_CHARS: i32 = 8000;
const READ_MAX_ERR_RUNES: usize = 300;

fn read_meta(
    id: &str,
    dom: &str,
    label: &str,
    summary: &str,
    path: &str,
    kw: &[&str],
    props: Value,
    req: &[&str],
) -> Meta {
    let mut schema = json!({
        "type": "object",
        "properties": props,
    });
    if !req.is_empty() {
        schema["required"] = json!(req);
    }
    Meta {
        id: id.to_string(),
        domain: dom.to_string(),
        label: label.to_string(),
        summary: summary.to_string(),
        keywords: kw.iter().map(|s| (*s).to_string()).collect(),
        mode: MODE_READ.to_string(),
        batchable: true,
        permission: Permission::new("GET", path),
        read_schema: Some(schema),
        ..Default::default()
    }
}

fn ok_data(v: Value) -> CommandResult {
    CommandResult {
        data: Some(v),
        message: "OK".to_string(),
        summary: JsonMap::new(),
    }
}

struct ExecutionListCmd(Deps);
#[async_trait]
impl Command for ExecutionListCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "execution.list",
            "execution",
            "查询测试任务列表",
            "按项目、状态或关键词检索最近的测试执行任务",
            "/api/v1/tasks",
            &["任务列表", "最近任务", "测试记录", "tasks"],
            json!({
                "project_id": { "type": "string" },
                "status": { "type": "string" },
                "keyword": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
            }),
            &[],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let items = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .list_tasks()
            .await
            .map_err(|e| CommandError::new(500, format!("查询任务列表失败: {e}")))?;
        let pf = str_val(p, "project_id");
        let sf = str_val(p, "status").to_ascii_lowercase();
        let kw = str_val(p, "keyword").to_ascii_lowercase();
        let limit = clamp_int(int_val(p, "limit", 20), 1, READ_MAX_PAGE_SIZE, 20) as usize;

        let mut filtered = Vec::with_capacity(limit);
        let mut total = 0usize;
        for t in items {
            if (!pf.is_empty() && t.project_id != pf)
                || (!sf.is_empty() && t.status.to_ascii_lowercase() != sf)
                || (!kw.is_empty()
                    && !format!("{} {}", t.name, t.id)
                        .to_ascii_lowercase()
                        .contains(&kw))
            {
                continue;
            }
            total += 1;
            if filtered.len() < limit {
                filtered.push(json!({
                    "id": t.id,
                    "name": t.name,
                    "project_id": t.project_id,
                    "framework_name": t.framework_name,
                    "status": t.status,
                    "result": t.result,
                    "progress": t.progress,
                    "total_cases": t.total_cases,
                    "passed_cases": t.passed_cases,
                    "failed_cases": t.failed_cases,
                    "error_cases": t.error_cases,
                    "result_url": t.result_url,
                    "created_at": t.created_at,
                    "completed_at": t.completed_at,
                }));
            }
        }
        Ok(ok_data(json!({ "total": total, "items": filtered })))
    }
}

struct ExecutionGetCmd(Deps);
#[async_trait]
impl Command for ExecutionGetCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "execution.get",
            "execution",
            "查看任务详情",
            "获取单个测试任务的完整状态、统计计数、框架能力快照和报告链接",
            "/api/v1/tasks/{task_id}",
            &["任务详情", "查看任务", "task detail"],
            json!({ "task_id": { "type": "string" } }),
            &["task_id"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少必填查询参数", &[("task_id", "请填写 task_id")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let t = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .get_task(&str_val(p, "task_id"))
            .await
            .map_err(|e| map_service_error(e, "任务不存在", ""))?;
        Ok(ok_data(json!(t)))
    }
}

struct ExecutionCasesCmd(Deps);
#[async_trait]
impl Command for ExecutionCasesCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "execution.cases",
            "execution",
            "查看任务用例明细",
            "列出某个任务的用例执行结果与失败报错，支持按状态和 NodeID 过滤与分页",
            "/api/v1/tasks/{task_id}/cases",
            &["用例", "失败用例", "报错", "失败原因", "nodeid", "case"],
            json!({
                "task_id": { "type": "string" },
                "status": { "type": "string" },
                "case_key": { "type": "string" },
                "page": { "type": "integer", "minimum": 1, "default": 1 },
                "page_size": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
            }),
            &["task_id"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少必填查询参数", &[("task_id", "请填写 task_id")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let tid = str_val(p, "task_id");
        let bridge = self.0.bridge.as_ref().unwrap();
        let _ = bridge
            .get_task(&tid)
            .await
            .map_err(|e| map_service_error(e, "任务不存在", ""))?;
        let cases = bridge
            .list_cases_by_task(&tid)
            .await
            .map_err(|e| CommandError::new(500, format!("查询用例明细失败: {e}")))?;

        let sf = str_val(p, "status").to_ascii_lowercase();
        let kf = {
            let ck = str_val(p, "case_key");
            if ck.is_empty() {
                str_val(p, "nodeid")
            } else {
                ck
            }
        }
        .to_ascii_lowercase();
        let page = clamp_int(int_val(p, "page", 1), 1, 10000, 1) as usize;
        let ps = clamp_int(int_val(p, "page_size", 20), 1, READ_MAX_PAGE_SIZE, 20) as usize;

        let mut matched = Vec::new();
        for cs in cases {
            if (!sf.is_empty() && cs.status.to_ascii_lowercase() != sf)
                || (!kf.is_empty() && !cs.case_key.to_ascii_lowercase().contains(&kf))
            {
                continue;
            }
            matched.push(json!({
                "case_id": cs.case_id,
                "case_key": cs.case_key,
                "display_name": cs.display_name,
                "status": cs.status,
                "machine_code": cs.machine_code,
                "execution_time": cs.execution_time,
                "error_type": cs.error_type,
                "error_message": clip_text(&cs.error_message, READ_MAX_ERR_RUNES),
            }));
        }
        let total = matched.len();
        let start = ((page - 1) * ps).min(total);
        let end = (start + ps).min(total);
        Ok(ok_data(json!({
            "task_id": tid,
            "total": total,
            "page": page,
            "page_size": ps,
            "items": &matched[start..end],
        })))
    }
}

struct ExecutionLogsCmd(Deps);
#[async_trait]
impl Command for ExecutionLogsCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "execution.logs",
            "execution",
            "查看任务机器日志",
            "读取任务在某台机器上最近的输出日志（自动裁剪长度，便于快速定位失败原因）",
            "/api/v1/tasks/{task_id}/logs",
            &["日志", "输出", "log", "排查"],
            json!({
                "task_id": { "type": "string" },
                "machine_code": { "type": "string" },
                "max_chars": { "type": "integer", "minimum": 500, "maximum": 20000, "default": 8000 }
            }),
            &["task_id"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(p, "缺少必填查询参数", &[("task_id", "请填写 task_id")])
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let tid = str_val(p, "task_id");
        let bridge = self.0.bridge.as_ref().unwrap();
        let _ = bridge
            .get_task(&tid)
            .await
            .map_err(|e| map_service_error(e, "任务不存在", ""))?;
        let batches = bridge
            .list_logs_by_task(&tid)
            .await
            .map_err(|e| CommandError::new(500, format!("查询任务日志失败: {e}")))?;

        let cf = str_val(p, "machine_code");
        let max_chars = clamp_int(
            int_val(p, "max_chars", READ_MAX_LOG_CHARS),
            500,
            20000,
            READ_MAX_LOG_CHARS,
        ) as usize;
        let mut mset = BTreeSet::new();
        let mut buf = String::new();
        for b in batches {
            if !b.machine_code.is_empty() {
                mset.insert(b.machine_code.clone());
            }
            if cf.is_empty() || b.machine_code == cf {
                for it in b.items {
                    buf.push_str(&it.content);
                }
            }
        }
        let machines: Vec<String> = mset.into_iter().collect();
        let chars: Vec<char> = buf.chars().collect();
        let (text, truncated) = if chars.len() > max_chars {
            let tail: String = chars[chars.len() - max_chars..].iter().collect();
            (format!("…（已省略前部日志）…\n{tail}"), true)
        } else {
            (buf, false)
        };
        Ok(ok_data(json!({
            "task_id": tid,
            "machine_code": cf,
            "machines": machines,
            "truncated": truncated,
            "content": text,
        })))
    }
}

struct ProjectListCmd(Deps);
#[async_trait]
impl Command for ProjectListCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "project.list",
            "project",
            "查询项目列表",
            "列出所有自动化测试项目及其绑定的测试框架和代码仓库",
            "/api/v1/projects",
            &["项目列表", "projects"],
            json!({}),
            &[],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, _p: &JsonMap) -> CmdResult<CommandResult> {
        let items = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .list_projects()
            .await
            .map_err(|e| CommandError::new(500, format!("查询项目列表失败: {e}")))?;
        Ok(ok_data(json!({ "items": items })))
    }
}

struct MachineListCmd(Deps);
#[async_trait]
impl Command for MachineListCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "machine.list",
            "machine",
            "查询测试机池列表",
            "列出已注册测试机的在线状态、执行状态、超融合电源状态、OS 类型与资源占用",
            "/api/v1/machines",
            &["机器列表", "测试机", "资源池", "machines"],
            json!({}),
            &[],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, _p: &JsonMap) -> CmdResult<CommandResult> {
        let items = self
            .0
            .bridge
            .as_ref()
            .unwrap()
            .list_machines()
            .await
            .map_err(|e| CommandError::new(500, format!("查询测试机池列表失败: {e}")))?;
        Ok(ok_data(json!({ "items": items })))
    }
}

struct MachineGetCmd(Deps);
#[async_trait]
impl Command for MachineGetCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "machine.get",
            "machine",
            "查看测试机详情",
            "查看单台测试机的三维度状态、MAC、资源趋势、所属项目及超融合绑定详情",
            "/api/v1/machines/{machine_code}",
            &["机器详情", "查看机器", "machine detail"],
            json!({ "machine_code": { "type": "string" } }),
            &["machine_code"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "缺少必填查询参数",
            &[("machine_code", "请填写 machine_code")],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let bridge = self.0.bridge.as_ref().unwrap();
        let m = bridge
            .get_machine(&str_val(p, "machine_code"))
            .await
            .map_err(|e| map_service_error(e, "机器不存在", ""))?;
        let enriched = bridge.enrich_machine("", m.clone()).await.unwrap_or(m);
        Ok(ok_data(json!(enriched)))
    }
}

struct FrameworkListCmd(Deps);
#[async_trait]
impl Command for FrameworkListCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "framework.list",
            "framework",
            "查询测试框架列表",
            "列出平台已注册测试框架及其能力清单与动态参数定义",
            "/api/v1/frameworks",
            &["框架列表", "frameworks"],
            json!({}),
            &[],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, _p: &JsonMap) -> CmdResult<CommandResult> {
        let items = self
            .0
            .frameworks
            .as_ref()
            .unwrap()
            .list()
            .await
            .map_err(|e| CommandError::new(500, format!("查询测试框架列表失败: {e}")))?;
        Ok(ok_data(json!({ "items": items })))
    }
}

struct TemplateListCmd(Deps);
#[async_trait]
impl Command for TemplateListCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "template.list",
            "template",
            "查询任务模板列表",
            "列出平台已配置的可复用任务模板与定时状态",
            "/api/v1/templates",
            &["模板列表", "定时任务列表", "templates"],
            json!({}),
            &[],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, _p: &JsonMap) -> CmdResult<CommandResult> {
        let items = self
            .0
            .templates
            .as_ref()
            .unwrap()
            .list()
            .await
            .map_err(|e| CommandError::new(500, format!("查询任务模板列表失败: {e}")))?;
        Ok(ok_data(json!({ "items": items })))
    }
}

struct TemplateGetCmd(Deps);
#[async_trait]
impl Command for TemplateGetCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "template.get",
            "template",
            "查看任务模板详情",
            "查询单个任务模板的完整参数、前后脚本与定时策略",
            "/api/v1/templates/{id}",
            &["模板详情", "查看模板", "template detail"],
            json!({ "template_id": { "type": "string" } }),
            &["template_id"],
        )
    }

    async fn validate(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<()> {
        require_fields(
            p,
            "缺少必填查询参数",
            &[("template_id", "请填写 template_id")],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let tpl = self
            .0
            .templates
            .as_ref()
            .unwrap()
            .get(&str_val(p, "template_id"))
            .await
            .map_err(|e| map_service_error(e, "模板不存在", ""))?;
        Ok(ok_data(json!(tpl)))
    }
}

struct AnalyticsOverviewCmd(Deps);
#[async_trait]
impl Command for AnalyticsOverviewCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "analytics.overview",
            "analytics",
            "查询质量度量概览",
            "统计近 N 天测试通过率趋势、待处理失败任务数、框架分布及不稳定用例榜单",
            "/api/v1/analytics/overview",
            &["统计", "趋势", "通过率", "不稳定用例", "flaky", "analytics"],
            json!({
                "days": { "type": "integer", "minimum": 1, "maximum": 90, "default": 14 },
                "project_id": { "type": "string" }
            }),
            &[],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let days = clamp_int(int_val(p, "days", 14), 1, 90, 14);
        let data = self
            .0
            .analytics
            .as_ref()
            .unwrap()
            .overview(days, &str_val(p, "project_id"))
            .await
            .map_err(|e| CommandError::new(500, format!("计算质量度量概览失败: {e}")))?;
        Ok(ok_data(json!(data)))
    }
}

struct FailureListCmd(Deps);
#[async_trait]
impl Command for FailureListCmd {
    fn meta(&self) -> Meta {
        read_meta(
            "failure.list",
            "execution",
            "查询待处理失败任务清单",
            "列出待归因或历史失败任务及其当前分析状态",
            "/api/v1/failure-analyses",
            &["失败列表", "待处理失败", "failures", "triage"],
            json!({
                "status": { "type": "string" },
                "project_id": { "type": "string" }
            }),
            &[],
        )
    }

    async fn execute(&self, _cctx: &CommandContext, p: &JsonMap) -> CmdResult<CommandResult> {
        let items = self
            .0
            .analytics
            .as_ref()
            .unwrap()
            .list_failure_triage_items(&str_val(p, "status"), &str_val(p, "project_id"))
            .await
            .map_err(|e| CommandError::new(500, format!("查询失败任务清单失败: {e}")))?;
        Ok(ok_data(json!({ "items": items })))
    }
}

pub fn read_commands(deps: &Deps) -> Vec<Arc<dyn Command>> {
    let mut cmds: Vec<Arc<dyn Command>> = Vec::new();
    if deps.bridge.is_some() {
        cmds.extend([
            Arc::new(ExecutionListCmd(deps.clone())) as Arc<dyn Command>,
            Arc::new(ExecutionGetCmd(deps.clone())),
            Arc::new(ExecutionCasesCmd(deps.clone())),
            Arc::new(ExecutionLogsCmd(deps.clone())),
            Arc::new(ProjectListCmd(deps.clone())),
            Arc::new(MachineListCmd(deps.clone())),
            Arc::new(MachineGetCmd(deps.clone())),
        ]);
    }
    if deps.frameworks.is_some() {
        cmds.push(Arc::new(FrameworkListCmd(deps.clone())));
    }
    if deps.templates.is_some() {
        cmds.extend([
            Arc::new(TemplateListCmd(deps.clone())) as Arc<dyn Command>,
            Arc::new(TemplateGetCmd(deps.clone())),
        ]);
    }
    if deps.analytics.is_some() {
        cmds.extend([
            Arc::new(AnalyticsOverviewCmd(deps.clone())) as Arc<dyn Command>,
            Arc::new(FailureListCmd(deps.clone())),
        ]);
    }
    cmds
}
