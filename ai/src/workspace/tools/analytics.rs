use std::sync::Arc;

use async_trait::async_trait;
use rpi_agent::types::{AgentToolResult, ToolResultPartial};
use rpi_agent::{AgentError, AgentTool};
use rpi_ai::types::Tool;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::workspace::budget::{
    attach_provider_retention, finalize_json_for_llm, slim_analytics_query_payload,
    AUTO_EXPIRE_RESULT_THRESHOLD_CHARS, DEFAULT_TOOL_OUTPUT_MAX_CHARS, DISCOVERY_TOOL_MAX_CHARS,
};

use super::{text_result, ToolRuntimeContext};

// 4. analytics_meta
pub struct AnalyticsMetaTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl AnalyticsMetaTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "analytics_meta".into(),
                description: "查询 TestX NG 内置语义分析引擎支持的数据集、度量指标与维度列表。执行 `analytics_query` 前必须先调用本工具确认成员名称。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "dataset": { "type": "string", "description": "可选：只查看单个数据集（tasks/task_cases/projects/machines/failure_analyses/templates/alerts）" }
                    }
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for AnalyticsMetaTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "查询分析指标目录"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let ds = params["dataset"].as_str().unwrap_or("");
        let mut val = self
            .ctx
            .core_client
            .analytics_meta(self.ctx.delegated_auth.as_deref(), ds)
            .await
            .map_err(|(_, m)| AgentError::Tool(m))?;
        let (text, _, _) =
            finalize_json_for_llm(None, "analytics_meta", &val, DISCOVERY_TOOL_MAX_CHARS).await;
        attach_provider_retention(
            &mut val,
            "discovery",
            "analytics_meta",
            if ds.is_empty() { "all" } else { ds },
            1,
        );
        Ok(text_result(text, val))
    }
}

// 5. analytics_query
pub struct AnalyticsQueryTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl AnalyticsQueryTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "analytics_query".into(),
                description: "对 TestX NG 业务数据执行受控只读语义统计查询。默认仅返回聚合数据供分析、不在聊天区展示图表；仅当用户明确要求展示图表/趋势图/可视化报表卡片时，才传 show_to_user=true 渲染交互式图表卡片。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "dataset": { "type": "string", "description": "数据集名：tasks / task_cases / projects / machines / failure_analyses / templates / alerts" },
                        "measures": { "type": "array", "items": { "type": "string" } },
                        "dimensions": { "type": "array", "items": { "type": "string" } },
                        "filters": { "type": "array", "items": { "type": "object" } },
                        "time_range": { "type": "object" },
                        "order": { "type": "array", "items": { "type": "object" } },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
                        "title": { "type": "string", "description": "可选：数据视图卡片标题（仅 show_to_user=true 时展示）" },
                        "show_to_user": { "type": "boolean", "default": false, "description": "是否在聊天区渲染可视化图表卡片。默认 false；仅当用户明确要求展示图表、画图或查看可视化报表时才传 true" }
                    },
                    "required": ["dataset"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for AnalyticsQueryTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "执行统计分析查询"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let show = params
            .get("show_to_user")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let title = params["title"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("统计分析结果")
            .to_string();
        let mut val = self
            .ctx
            .core_client
            .analytics_query(self.ctx.delegated_auth.as_deref(), &params)
            .await
            .map_err(|(_, m)| AgentError::Tool(m))?;
        let llm_payload = slim_analytics_query_payload(&val, &title);
        if let Some(obj) = val.as_object_mut() {
            obj.insert("show_to_user".to_string(), json!(show));
        }
        if show {
            let dv = json!({
                "id": Uuid::new_v4().to_string(),
                "title": title,
                "dataset": val["dataset"],
                "columns": val["columns"],
                "rows": val["rows"],
                "truncated": val["truncated"],
                "chart_hint": val["chart_hint"],
            });
            (self.ctx.emit_event)("data_view", dv.clone());
            if let Some(obj) = val.as_object_mut() {
                obj.insert("data_view".to_string(), dv);
            }
        }
        let ds_label = val["dataset"].as_str().unwrap_or("analytics").to_string();
        let (text, truncated, _) = finalize_json_for_llm(
            Some((
                self.ctx.attachments.as_ref(),
                &self.ctx.user_id,
                &self.ctx.session_id,
            )),
            &format!("analytics_{ds_label}"),
            &llm_payload,
            DEFAULT_TOOL_OUTPUT_MAX_CHARS,
        )
        .await;
        if truncated || text.chars().count() > AUTO_EXPIRE_RESULT_THRESHOLD_CHARS {
            attach_provider_retention(&mut val, "analytics", "analytics_query", &ds_label, 4);
        }
        Ok(text_result(text, val))
    }
}
