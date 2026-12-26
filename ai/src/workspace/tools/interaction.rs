use std::sync::Arc;

use async_trait::async_trait;
use rpi_agent::types::{AgentToolResult, ToolResultPartial};
use rpi_agent::{AgentError, AgentTool};
use rpi_ai::types::Tool;
use serde_json::{json, Value};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{text_result, ToolRuntimeContext};

// 6. ask_user (Async HITL pause)
pub struct AskUserTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl AskUserTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "ask_user".into(),
                description: "当关键业务意图存在多种选择且需要用户决策时，暂停当前思考并在前端弹出轻量交互选择卡片，等待用户回复后继续执行。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "question": { "type": "string", "description": "向用户提出的问题" },
                        "options": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "label": { "type": "string" },
                                    "value": { "type": "string" },
                                    "description": { "type": "string" }
                                },
                                "required": ["label"]
                            },
                            "description": "可选的快捷候选项列表"
                        },
                        "multi_select": { "type": "boolean", "default": false },
                        "allow_custom": { "type": "boolean", "default": true }
                    },
                    "required": ["question"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for AskUserTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "询问用户确认"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let request_id = Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel::<Value>();
        let payload = json!({
            "request_id": request_id,
            "question": params["question"].as_str().unwrap_or("请确认下一步操作"),
            "options": params.get("options").cloned().unwrap_or_else(|| json!([])),
            "multi_select": params.get("multi_select").and_then(Value::as_bool).unwrap_or(false),
            "allow_custom": params.get("allow_custom").and_then(Value::as_bool).unwrap_or(true),
        });
        self.ctx
            .pending_ui
            .lock()
            .await
            .insert(request_id.clone(), (payload.clone(), tx));
        (self.ctx.emit_event)("ui_request", payload);

        let answer = tokio::select! {
            _ = signal.cancelled() => {
                self.ctx.pending_ui.lock().await.remove(&request_id);
                (self.ctx.emit_event)("ui_resolved", json!({ "request_id": request_id, "cancelled": true }));
                return Err(AgentError::Abort);
            }
            res = rx => match res {
                Ok(val) => val,
                Err(_) => return Err(AgentError::Abort),
            }
        };

        (self.ctx.emit_event)(
            "ui_resolved",
            json!({ "request_id": request_id, "answer": answer }),
        );
        let text = format!(
            "用户已回复: {}",
            serde_json::to_string(&answer).unwrap_or_default()
        );
        Ok(text_result(text, answer))
    }
}

// 7. load_skill
pub struct LoadSkillTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl LoadSkillTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "load_skill".into(),
                description: "按需加载指定技能的完整 Markdown 说明（SKILL.md）或其附属参考文档（references/*.md）。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "slug": { "type": "string", "description": "技能标识 slug（也可传 name）" },
                        "name": { "type": "string", "description": "slug 的别名" },
                        "file": { "type": "string", "description": "可选：加载技能内的附属参考文档路径，例如 references/machine-diagnostics.md" }
                    }
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for LoadSkillTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "加载业务技能文档"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let needle = params["slug"]
            .as_str()
            .or_else(|| params["name"].as_str())
            .unwrap_or("")
            .trim();
        let skill = self
            .ctx
            .active_skills
            .iter()
            .find(|s| s.slug.eq_ignore_ascii_case(needle) || s.name.eq_ignore_ascii_case(needle))
            .ok_or_else(|| AgentError::Tool(format!("未找到已启用的技能 `{needle}`")))?;

        let file = params["file"].as_str().unwrap_or("").trim();
        if !file.is_empty() {
            if let Some(doc) = skill.files.get(file) {
                let details = json!({
                    "slug": skill.slug,
                    "name": skill.name,
                    "file": file,
                    "description": skill.description,
                });
                (self.ctx.emit_event)("skill_loaded", details.clone());
                return Ok(text_result(doc.clone(), details));
            }
            let available: Vec<&String> = skill.files.keys().collect();
            return Err(AgentError::Tool(format!(
                "技能 `{}` 中不存在参考文档 `{file}`，可用文件: {:?}",
                skill.slug, available
            )));
        }

        let refs: Vec<&String> = skill.files.keys().collect();
        let details = json!({
            "slug": skill.slug,
            "name": skill.name,
            "file": "SKILL.md",
            "description": skill.description,
            "references": refs,
        });
        (self.ctx.emit_event)("skill_loaded", details.clone());
        Ok(text_result(skill.content.clone(), details))
    }
}
