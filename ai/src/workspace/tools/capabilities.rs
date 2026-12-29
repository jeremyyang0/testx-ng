use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use rpi_agent::types::{AgentToolResult, TextContentOrImage, ToolResultPartial};
use rpi_agent::{AgentError, AgentTool};
use rpi_ai::types::{ImageContent, ImageContentType, TextContent, TextContentType, Tool};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::gateway::vision::compress_image_bytes;
use crate::workspace::budget::{
    attach_provider_retention, finalize_json_for_llm, is_persistent_context_command,
    slim_command_describe_payload, slim_command_search_payload, AUTO_EXPIRE_RESULT_THRESHOLD_CHARS,
    DEFAULT_TOOL_OUTPUT_MAX_CHARS, DISCOVERY_TOOL_MAX_CHARS, PERSISTENT_CONTEXT_RETENTION_TURNS,
};
use crate::workspace::guardrail::guard_machine_command;

use super::{text_result, ToolRuntimeContext};

// 1. capability_search
pub struct CapabilitySearchTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl CapabilitySearchTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "capability_search".into(),
                description: "按关键词、业务域或读写模式检索当前用户有权调用的 TestX NG 平台命令（支持中文自然语言模糊匹配，如“查看机器截图”“失败用例”“修改测试机文件”）。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "keyword": { "type": "string", "description": "搜索关键词（中文或命令 ID 片段）" },
                        "domain": { "type": "string", "description": "可选业务域：execution / template / project / framework / machine / analytics" },
                        "mode": { "type": "string", "enum": ["read", "write"], "description": "可选读写模式过滤" }
                    }
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for CapabilitySearchTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "检索平台能力"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let keyword = params["keyword"].as_str().unwrap_or("");
        let domain = params["domain"].as_str().unwrap_or("");
        let mode = params["mode"].as_str().unwrap_or("");
        let mut val = self
            .ctx
            .core_client
            .search_commands(self.ctx.delegated_auth.as_deref(), keyword, domain, mode)
            .await
            .map_err(|(_, m)| AgentError::Tool(m))?;
        let slim = slim_command_search_payload(&val);
        let (text, _, _) =
            finalize_json_for_llm(None, "capability_search", &slim, DISCOVERY_TOOL_MAX_CHARS).await;
        attach_provider_retention(&mut val, "discovery", "capability_search", "catalog", 1);
        Ok(text_result(text, val))
    }
}

// 2. capability_describe
pub struct CapabilityDescribeTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl CapabilityDescribeTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "capability_describe".into(),
                description: "获取单个平台命令的完整参数 Schema、可选枚举值、读写/高危属性及是否支持批量/组合调用（batchable）。调用 `capability_invoke` 前应先查看。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "command_id": { "type": "string", "description": "命令 ID，例如 project.update / machine.file_read / execution.create" },
                        "values": { "type": "object", "description": "可选：已知联动字段值（如 {\"project_id\": \"...\"}），用于按具体项目返回对应测试框架的参数定义与分支/机器选项" }
                    },
                    "required": ["command_id"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for CapabilityDescribeTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "查看命令参数说明"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let cmd_id = params["command_id"].as_str().unwrap_or("").trim();
        if cmd_id.is_empty() {
            return Err(AgentError::Tool("缺少 command_id".into()));
        }
        let mut val = self
            .ctx
            .core_client
            .describe_command(self.ctx.delegated_auth.as_deref(), cmd_id)
            .await
            .map_err(|(_, m)| AgentError::Tool(m))?;

        let mode = val["command"]["mode"]
            .as_str()
            .unwrap_or("write")
            .to_string();
        let batchable = val["command"]["batchable"].as_bool().unwrap_or(false);

        // 若提供了联动字段值且为写命令，刷新一次草稿以返回依赖项目的动态框架参数与实时选项
        if mode == "write" {
            if let Some(vals) = params
                .get("values")
                .filter(|v| v.as_object().is_some_and(|m| !m.is_empty()))
            {
                if let Ok(draft) = self
                    .ctx
                    .core_client
                    .draft_command_form(self.ctx.delegated_auth.as_deref(), cmd_id, vals)
                    .await
                {
                    if let Some(spec) = draft.get("spec") {
                        val["spec"] = spec.clone();
                    }
                }
            }
        }

        let note = if mode == "read" {
            "只读能力免审批直接执行；如需批量查询多个目标对象，也可在 capability_invoke 中传 items（同构批量，共用参数放 values）或传 steps（异构多步只读组合）一次获取聚合结果。"
        } else if batchable {
            "只填入已知字段，不确定字段留空由用户在表单中选择；仅填写上述允许的字段 key。本能力支持同构批量与异构组合（batchable=true）：对多个对象重复执行本能力时，一次调用 capability_invoke 传入 items（共用修改放 values，未修改字段自动保留各对象原值）；组合多个不同写能力时传 steps，合并生成 1 张确认卡片，切勿循环多次调用刷出多张卡片。"
        } else {
            "只填入已知字段，不确定字段留空由用户在表单中选择。注意：本能力声明 batchable=false，不支持通用 items 批量或 steps 组合调用，请直接单独调用或使用平台原生批量命令。"
        };
        if let Some(obj) = val.as_object_mut() {
            obj.insert("batchable".to_string(), json!(batchable));
            obj.insert("note".to_string(), json!(note));
        }

        let slim = slim_command_describe_payload(&val, batchable, note);
        let (text, _, _) = finalize_json_for_llm(
            Some((
                self.ctx.attachments.as_ref(),
                &self.ctx.user_id,
                &self.ctx.session_id,
            )),
            &format!("describe_{cmd_id}"),
            &slim,
            DISCOVERY_TOOL_MAX_CHARS,
        )
        .await;
        attach_provider_retention(&mut val, "discovery", "capability_describe", cmd_id, 1);
        Ok(text_result(text, val))
    }
}

// 3. capability_invoke
pub struct CapabilityInvokeTool {
    ctx: ToolRuntimeContext,
    schema: Tool,
}

impl CapabilityInvokeTool {
    pub fn new(ctx: ToolRuntimeContext) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "capability_invoke".into(),
                description: "执行 capability_search 找到并经 capability_describe 确认的平台能力。支持三种调用形态：(1) 单对象：传 command_id + values/payload；(2) 同构批量：传 command_id + items（最多 50 项）+ 可选共用 values（写操作合并为 1 张批量审批卡片且未改字段自动保留各对象原值；只读能力批量聚合返回）；(3) 异构多步组合：仅传 steps（最多 20 步，不要传 command_id/values/items，写操作合并为 1 张组合审批卡片；全只读步骤聚合返回）。严禁对多个可批量写对象循环调用刷出多张卡片。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "command_id": {
                            "type": "string",
                            "description": "capability_describe 确认过的能力 ID；单对象操作或同构批量（传 items）时必填，异构多步组合（传 steps）时不要传"
                        },
                        "values": {
                            "type": "object",
                            "description": "已知的表单字段值（也可写作 payload）；不确定的字段留空由用户在表单里选择。同时传 items 时，values 作为所有目标对象的统一修改字段（未修改字段自动保留各对象原值）"
                        },
                        "payload": {
                            "type": "object",
                            "description": "values 的别名"
                        },
                        "items": {
                            "type": "array",
                            "minItems": 1,
                            "maxItems": 50,
                            "items": { "type": "object" },
                            "description": "同构批量目标列表（最多 50 项）：对多个对象重复执行同一个能力时传入；每项含目标主键（如 project_id/machine_code/task_id/template_id）及可选该对象独有覆写字段，写操作合并生成 1 张批量审批卡片"
                        },
                        "steps": {
                            "type": "array",
                            "minItems": 1,
                            "maxItems": 20,
                            "items": {
                                "type": "object",
                                "properties": {
                                    "command_id": { "type": "string", "description": "capability_describe 确认过的能力 ID" },
                                    "values": { "type": "object", "description": "该步骤的字段值" }
                                },
                                "required": ["command_id"]
                            },
                            "description": "异构多步组合计划（最多 20 步）：一次组合多个不同能力（无前置新建 ID 依赖），传 steps 时不要传 command_id、values 和 items；写操作合并生成 1 张组合审批卡片"
                        },
                        "title": {
                            "type": "string",
                            "description": "可选：批量或组合确认卡片的自定义标题，如“批量调整项目自动化覆盖率”"
                        }
                    }
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }

    async fn handle_screenshot_result(
        &self,
        res: &Value,
    ) -> Result<Option<(Value, String, ImageContent)>, AgentError> {
        let Some(b64) = res["data"]["image_base64"].as_str() else {
            return Ok(None);
        };
        let Ok(raw_png) = STANDARD.decode(b64) else {
            return Ok(None);
        };
        let machine_code = res["data"]["machine_code"].as_str().unwrap_or("machine");
        let width = res["data"]["width"].as_u64().unwrap_or(0);
        let height = res["data"]["height"].as_u64().unwrap_or(0);
        let backend = res["data"]["backend"].as_str().unwrap_or("unknown");

        let filename = format!("screenshot_{machine_code}.png");
        let saved_att = self
            .ctx
            .attachments
            .save_upload(
                &self.ctx.user_id,
                &self.ctx.session_id,
                &filename,
                "image/png",
                &raw_png,
            )
            .await
            .ok();

        let comp = compress_image_bytes(&raw_png, "image/png").map_err(AgentError::Tool)?;
        let att_id = saved_att.as_ref().map(|a| a.id.clone()).unwrap_or_default();
        let meta_summary = json!({
            "machine_code": machine_code,
            "width": width,
            "height": height,
            "backend": backend,
            "attachment_id": att_id,
            "image_url": if att_id.is_empty() {
                Value::Null
            } else {
                json!(format!("/api/v1/ai/workspace/attachments/{att_id}/content"))
            },
            "compressed_bytes": comp.byte_len,
        });
        (self.ctx.emit_event)("screenshot_captured", meta_summary.clone());

        let caption = format!(
            "已实时截取测试机 `{machine_code}` 的当前屏幕画面（原始分辨率 {width}x{height}，采集引擎 {backend}）。请结合下方画面分析异常或弹窗。"
        );
        let img = ImageContent {
            kind: ImageContentType,
            data: comp.data_b64.into(),
            mime_type: comp.mime_type,
        };
        Ok(Some((meta_summary, caption, img)))
    }
}

#[async_trait]
impl AgentTool for CapabilityInvokeTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "调用平台能力"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let steps_opt = params.get("steps").and_then(Value::as_array);
        let items_opt = params.get("items").and_then(Value::as_array);
        let has_steps = steps_opt.is_some();
        let has_items = items_opt.is_some();
        let cmd_id = params["command_id"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_string();
        let values = params
            .get("values")
            .or_else(|| params.get("payload"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        let values_non_empty = values.as_object().is_some_and(|m| !m.is_empty());

        // 参数互斥与合法性前置校验（对齐旧版 TestX InvokeParameters）
        if has_items && has_steps {
            return Err(AgentError::Tool("items 和 steps 不能同时传入".into()));
        }
        if has_steps {
            if !cmd_id.is_empty() {
                return Err(AgentError::Tool(
                    "传入 steps 组合多个能力时不需要传 command_id".into(),
                ));
            }
            if values_non_empty {
                return Err(AgentError::Tool(
                    "传入 steps 时请把参数写在每个 step 的 values 中".into(),
                ));
            }
        } else if cmd_id.is_empty() {
            return Err(AgentError::Tool(
                "未传入 steps 时必须提供 command_id".into(),
            ));
        }

        let is_readonly_subagent =
            rpi_agent::tool_execution_scope::current_scope().is_some_and(|scope| {
                let ptr = Arc::as_ptr(&scope) as usize;
                self.ctx
                    .readonly_child_scopes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .contains(&ptr)
            });
        let is_bypass = self.ctx.permission_mode == "bypass" && !is_readonly_subagent;

        // 分支 A：同构批量（items）— 只读或 Bypass 模式直接作为工具聚合执行；Request Review 写操作走单卡批量审批
        if let Some(items) = items_opt {
            if items.is_empty() || items.len() > 50 {
                return Err(AgentError::Tool("items 数量需在 1..=50 之间".into()));
            }
            let desc = self
                .ctx
                .core_client
                .describe_command(self.ctx.delegated_auth.as_deref(), &cmd_id)
                .await
                .map_err(|(_, m)| AgentError::Tool(m))?;
            let mode = desc["command"]["mode"].as_str().unwrap_or("write");
            let batchable = desc["command"]["batchable"].as_bool().unwrap_or(false);

            if mode != "read" && is_readonly_subagent {
                return Err(AgentError::Tool(format!(
                    "当前子 Agent 处于只读模式（mode=readonly），禁止执行写操作 `{cmd_id}`。请改用只读诊断能力或将操作建议汇总返回给主 Agent。"
                )));
            }

            if mode == "read" || is_bypass {
                if mode != "read" && !batchable {
                    return Err(AgentError::Tool(format!(
                        "能力 `{cmd_id}` 声明 batchable=false，不支持 items 批量调用，请单独调用"
                    )));
                }
                let mut results = Vec::with_capacity(items.len());
                let mut images: Vec<ImageContent> = Vec::new();
                let mut succeeded = 0usize;
                let mut failed = 0usize;
                let common_map = values.as_object().cloned().unwrap_or_default();

                for (idx, item) in items.iter().enumerate() {
                    let mut merged = common_map.clone();
                    if let Some(obj) = item.as_object() {
                        for (k, v) in obj {
                            merged.insert(k.clone(), v.clone());
                        }
                    }
                    let merged_val = match guard_machine_command(
                        &cmd_id,
                        mode,
                        Value::Object(merged),
                        self.ctx.target_machine_code.as_deref(),
                        self.ctx.target_work_dir.as_deref(),
                    ) {
                        Ok(v) => v,
                        Err(err_msg) => {
                            failed += 1;
                            results.push(json!({
                                "index": idx,
                                "command_id": cmd_id,
                                "ok": false,
                                "error": err_msg,
                            }));
                            continue;
                        }
                    };
                    let call_res = if mode == "read" {
                        self.ctx
                            .core_client
                            .execute_command(
                                self.ctx.delegated_auth.as_deref(),
                                &cmd_id,
                                &merged_val,
                            )
                            .await
                    } else {
                        self.ctx
                            .core_client
                            .submit_command_form_with_session(
                                self.ctx.delegated_auth.as_deref(),
                                Some(self.ctx.session_id.as_str()),
                                &cmd_id,
                                &merged_val,
                            )
                            .await
                    };
                    match call_res {
                        Ok(res) => {
                            succeeded += 1;
                            if mode == "read" && cmd_id == "machine.screenshot" {
                                if let Some((meta, _cap, img)) =
                                    self.handle_screenshot_result(&res).await?
                                {
                                    images.push(img);
                                    results.push(json!({
                                        "index": idx,
                                        "command_id": cmd_id,
                                        "ok": true,
                                        "data": meta,
                                    }));
                                    continue;
                                }
                            }
                            results.push(json!({
                                "index": idx,
                                "command_id": cmd_id,
                                "ok": true,
                                "message": res["message"],
                                "data": res["data"],
                            }));
                        }
                        Err((_, err_msg)) => {
                            failed += 1;
                            results.push(json!({
                                "index": idx,
                                "command_id": cmd_id,
                                "ok": false,
                                "error": err_msg,
                            }));
                        }
                    }
                }
                let batch_mode = if mode == "read" {
                    "batch_read"
                } else {
                    "batch_write"
                };
                let mut summary = json!({
                    "mode": batch_mode,
                    "command_id": cmd_id,
                    "total": items.len(),
                    "succeeded_count": succeeded,
                    "failed_count": failed,
                    "items": results,
                });
                let (text, truncated, _) = finalize_json_for_llm(
                    Some((
                        self.ctx.attachments.as_ref(),
                        &self.ctx.user_id,
                        &self.ctx.session_id,
                    )),
                    &format!("batch_{cmd_id}"),
                    &summary,
                    DEFAULT_TOOL_OUTPUT_MAX_CHARS,
                )
                .await;
                if is_persistent_context_command(&cmd_id) {
                    if truncated {
                        let scope = if mode == "read" { "read" } else { "action" };
                        attach_provider_retention(
                            &mut summary,
                            scope,
                            batch_mode,
                            &cmd_id,
                            PERSISTENT_CONTEXT_RETENTION_TURNS,
                        );
                    }
                } else if truncated || text.chars().count() > AUTO_EXPIRE_RESULT_THRESHOLD_CHARS {
                    let scope = if mode == "read" { "read" } else { "action" };
                    attach_provider_retention(&mut summary, scope, batch_mode, &cmd_id, 4);
                }
                let mut content = vec![TextContentOrImage::Text(TextContent {
                    kind: TextContentType,
                    text,
                    text_signature: None,
                })];
                for img in images {
                    content.push(TextContentOrImage::Image(img));
                }
                return Ok(AgentToolResult {
                    content,
                    details: summary,
                    usage: None,
                    added_tool_names: vec![],
                    terminate: false,
                });
            }
        }

        // 分支 B：异构多步组合（steps）— 全只读或 Bypass 模式直接作为工具按序执行；Request Review 写操作走组合审批卡片
        if let Some(steps) = steps_opt {
            if steps.is_empty() || steps.len() > 20 {
                return Err(AgentError::Tool("steps 数量需在 1..=20 之间".into()));
            }
            let mut mode_cache: HashMap<String, String> = HashMap::new();
            let mut all_read = true;
            for step in steps {
                let scid = step["command_id"].as_str().unwrap_or("").trim();
                if scid.is_empty() {
                    all_read = false;
                    break;
                }
                if !mode_cache.contains_key(scid) {
                    let desc = self
                        .ctx
                        .core_client
                        .describe_command(self.ctx.delegated_auth.as_deref(), scid)
                        .await
                        .map_err(|(_, m)| AgentError::Tool(m))?;
                    let m = desc["command"]["mode"]
                        .as_str()
                        .unwrap_or("write")
                        .to_string();
                    mode_cache.insert(scid.to_string(), m);
                }
                if mode_cache.get(scid).map(String::as_str) != Some("read") {
                    all_read = false;
                }
            }

            if !all_read && is_readonly_subagent {
                return Err(AgentError::Tool(
                    "当前子 Agent 处于只读模式（mode=readonly），禁止执行包含写操作的 steps 计划。请仅执行只读步骤或将写操作建议返回给主 Agent。".into(),
                ));
            }

            if all_read || is_bypass {
                let mut results = Vec::with_capacity(steps.len());
                let mut images: Vec<ImageContent> = Vec::new();
                let mut succeeded = 0usize;
                let mut failed = 0usize;
                for (idx, step) in steps.iter().enumerate() {
                    let scid = step["command_id"].as_str().unwrap_or("").trim();
                    let raw_svals = step
                        .get("values")
                        .or_else(|| step.get("payload"))
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    let step_mode = mode_cache
                        .get(scid)
                        .map(String::as_str)
                        .unwrap_or("write");
                    let step_is_read = step_mode == "read";
                    let svals = match guard_machine_command(
                        scid,
                        step_mode,
                        raw_svals,
                        self.ctx.target_machine_code.as_deref(),
                        self.ctx.target_work_dir.as_deref(),
                    ) {
                        Ok(v) => v,
                        Err(err_msg) => {
                            failed += 1;
                            results.push(json!({
                                "index": idx,
                                "order": idx + 1,
                                "command_id": scid,
                                "ok": false,
                                "error": err_msg,
                            }));
                            continue;
                        }
                    };
                    let call_res = if step_is_read {
                        self.ctx
                            .core_client
                            .execute_command(self.ctx.delegated_auth.as_deref(), scid, &svals)
                            .await
                    } else {
                        self.ctx
                            .core_client
                            .submit_command_form_with_session(
                                self.ctx.delegated_auth.as_deref(),
                                Some(self.ctx.session_id.as_str()),
                                scid,
                                &svals,
                            )
                            .await
                    };
                    match call_res {
                        Ok(res) => {
                            succeeded += 1;
                            if step_is_read && scid == "machine.screenshot" {
                                if let Some((meta, _cap, img)) =
                                    self.handle_screenshot_result(&res).await?
                                {
                                    images.push(img);
                                    results.push(json!({
                                        "index": idx,
                                        "order": idx + 1,
                                        "command_id": scid,
                                        "ok": true,
                                        "data": meta,
                                    }));
                                    continue;
                                }
                            }
                            results.push(json!({
                                "index": idx,
                                "order": idx + 1,
                                "command_id": scid,
                                "ok": true,
                                "message": res["message"],
                                "data": res["data"],
                            }));
                        }
                        Err((_, err_msg)) => {
                            failed += 1;
                            results.push(json!({
                                "index": idx,
                                "order": idx + 1,
                                "command_id": scid,
                                "ok": false,
                                "error": err_msg,
                            }));
                        }
                    }
                }
                let plan_mode = if all_read { "plan_read" } else { "plan_write" };
                let mut summary = json!({
                    "mode": plan_mode,
                    "total": steps.len(),
                    "succeeded_count": succeeded,
                    "failed_count": failed,
                    "steps": results,
                });
                let (text, truncated, _) = finalize_json_for_llm(
                    Some((
                        self.ctx.attachments.as_ref(),
                        &self.ctx.user_id,
                        &self.ctx.session_id,
                    )),
                    plan_mode,
                    &summary,
                    DEFAULT_TOOL_OUTPUT_MAX_CHARS,
                )
                .await;
                let has_persistent_step = steps.iter().any(|s| {
                    s["command_id"]
                        .as_str()
                        .is_some_and(is_persistent_context_command)
                });
                if has_persistent_step {
                    if truncated {
                        let scope = if all_read { "read" } else { "action" };
                        attach_provider_retention(
                            &mut summary,
                            scope,
                            plan_mode,
                            "steps",
                            PERSISTENT_CONTEXT_RETENTION_TURNS,
                        );
                    }
                } else if truncated || text.chars().count() > AUTO_EXPIRE_RESULT_THRESHOLD_CHARS {
                    let scope = if all_read { "read" } else { "action" };
                    attach_provider_retention(&mut summary, scope, plan_mode, "steps", 4);
                }
                let mut content = vec![TextContentOrImage::Text(TextContent {
                    kind: TextContentType,
                    text,
                    text_signature: None,
                })];
                for img in images {
                    content.push(TextContentOrImage::Image(img));
                }
                return Ok(AgentToolResult {
                    content,
                    details: summary,
                    usage: None,
                    added_tool_names: vec![],
                    terminate: false,
                });
            }
        }

        // 分支 C：同构批量 / 异构组合写计划（仅 Request Review 模式生成待审批卡片）
        if has_steps || has_items {
            let mut draft_req = json!({
                "session_id": self.ctx.session_id,
                "values": values,
            });
            if !cmd_id.is_empty() {
                draft_req["command_id"] = json!(cmd_id);
            }
            if let Some(items) = items_opt {
                let common_map = values.as_object().cloned().unwrap_or_default();
                let mut guarded_items = Vec::with_capacity(items.len());
                for item in items {
                    let mut merged = common_map.clone();
                    if let Some(obj) = item.as_object() {
                        for (k, v) in obj {
                            merged.insert(k.clone(), v.clone());
                        }
                    }
                    let checked = guard_machine_command(
                        &cmd_id,
                        "write",
                        Value::Object(merged),
                        self.ctx.target_machine_code.as_deref(),
                        self.ctx.target_work_dir.as_deref(),
                    )
                    .map_err(AgentError::Tool)?;
                    guarded_items.push(checked);
                }
                draft_req["items"] = Value::Array(guarded_items);
            }
            if let Some(steps) = steps_opt {
                let mut guarded_steps = Vec::with_capacity(steps.len());
                for step in steps {
                    let scid = step["command_id"].as_str().unwrap_or("").trim();
                    let raw_svals = step
                        .get("values")
                        .or_else(|| step.get("payload"))
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    let checked = guard_machine_command(
                        scid,
                        "write",
                        raw_svals,
                        self.ctx.target_machine_code.as_deref(),
                        self.ctx.target_work_dir.as_deref(),
                    )
                    .map_err(AgentError::Tool)?;
                    guarded_steps.push(json!({
                        "command_id": scid,
                        "values": checked,
                    }));
                }
                draft_req["steps"] = Value::Array(guarded_steps);
            }
            if let Some(title) = params.get("title").and_then(Value::as_str) {
                draft_req["title"] = json!(title);
            }
            let view = self
                .ctx
                .core_client
                .create_action_draft(self.ctx.delegated_auth.as_deref(), &draft_req)
                .await
                .map_err(|(_, m)| AgentError::Tool(m))?;
            let audit_id = view["audit"]["id"].as_str().unwrap_or("").to_string();
            let title = view["audit"]["title"]
                .as_str()
                .unwrap_or("审批计划")
                .to_string();

            let total_count = view["spec"]["batch"]["items"]
                .as_array()
                .or_else(|| view["spec"]["plan"]["steps"].as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            let precheck_failed = view["spec"]["batch"]["items"]
                .as_array()
                .or_else(|| view["spec"]["plan"]["steps"].as_array())
                .map(|a| a.iter().filter(|x| !x["precheck_error"].is_null()).count())
                .unwrap_or(0);
            let valid_count = total_count.saturating_sub(precheck_failed);
            let precheck_note = if precheck_failed > 0 {
                format!("，其中 {precheck_failed} 项预检未通过已自动取消勾选")
            } else {
                String::new()
            };

            (self.ctx.emit_event)("action_card", view.clone());
            return Ok(text_result(
                format!(
                    "已生成单张批量/组合待审批卡片（audit_id={audit_id}，标题：{title}，共 {total_count} 项，可执行 {valid_count} 项{precheck_note}）。操作尚未执行，请简洁向用户说明变更范围并等待用户在卡片内审阅确认。"
                ),
                view,
            ));
        }

        // 分支 D：单对象调用
        let desc = self
            .ctx
            .core_client
            .describe_command(self.ctx.delegated_auth.as_deref(), &cmd_id)
            .await
            .map_err(|(_, m)| AgentError::Tool(m))?;
        let mode = desc["command"]["mode"].as_str().unwrap_or("write");
        let values = guard_machine_command(
            &cmd_id,
            mode,
            values,
            self.ctx.target_machine_code.as_deref(),
            self.ctx.target_work_dir.as_deref(),
        )
        .map_err(AgentError::Tool)?;

        if mode == "read" {
            let res = self
                .ctx
                .core_client
                .execute_command(self.ctx.delegated_auth.as_deref(), &cmd_id, &values)
                .await
                .map_err(|(_, m)| AgentError::Tool(m))?;

            if cmd_id == "machine.screenshot" {
                if let Some((meta_summary, caption, img)) =
                    self.handle_screenshot_result(&res).await?
                {
                    return Ok(AgentToolResult {
                        content: vec![
                            TextContentOrImage::Text(TextContent {
                                kind: TextContentType,
                                text: caption,
                                text_signature: None,
                            }),
                            TextContentOrImage::Image(img),
                        ],
                        details: meta_summary,
                        usage: None,
                        added_tool_names: vec![],
                        terminate: false,
                    });
                }
            }

            let mut details = res;
            let (text, truncated, _) = finalize_json_for_llm(
                Some((
                    self.ctx.attachments.as_ref(),
                    &self.ctx.user_id,
                    &self.ctx.session_id,
                )),
                &cmd_id,
                &details,
                DEFAULT_TOOL_OUTPUT_MAX_CHARS,
            )
            .await;
            if is_persistent_context_command(&cmd_id) {
                if truncated {
                    attach_provider_retention(
                        &mut details,
                        "read",
                        &cmd_id,
                        &cmd_id,
                        PERSISTENT_CONTEXT_RETENTION_TURNS,
                    );
                }
            } else if truncated || text.chars().count() > AUTO_EXPIRE_RESULT_THRESHOLD_CHARS {
                attach_provider_retention(&mut details, "read", &cmd_id, &cmd_id, 4);
            }
            return Ok(text_result(text, details));
        }

        // 写命令：只读子 Agent 拦截；Bypass 模式免审批直接作为普通工具执行（不生成审批卡片）；Request Review 模式生成待审批草稿卡片
        if is_readonly_subagent {
            return Err(AgentError::Tool(format!(
                "当前子 Agent 处于只读模式（mode=readonly），禁止执行写操作 `{cmd_id}`。请改用只读诊断能力或将操作建议汇总返回给主 Agent。"
            )));
        }

        if is_bypass {
            let mut res = self
                .ctx
                .core_client
                .submit_command_form_with_session(
                    self.ctx.delegated_auth.as_deref(),
                    Some(self.ctx.session_id.as_str()),
                    &cmd_id,
                    &values,
                )
                .await
                .map_err(|(_, m)| AgentError::Tool(m))?;
            if let Some(obj) = res.as_object_mut() {
                obj.remove("cleaned");
            }
            let (out_text, truncated, _) = finalize_json_for_llm(
                Some((
                    self.ctx.attachments.as_ref(),
                    &self.ctx.user_id,
                    &self.ctx.session_id,
                )),
                &format!("exec_{cmd_id}"),
                &res,
                DEFAULT_TOOL_OUTPUT_MAX_CHARS,
            )
            .await;
            if is_persistent_context_command(&cmd_id) {
                if truncated {
                    attach_provider_retention(
                        &mut res,
                        "action",
                        &cmd_id,
                        &cmd_id,
                        PERSISTENT_CONTEXT_RETENTION_TURNS,
                    );
                }
            } else if truncated || out_text.chars().count() > AUTO_EXPIRE_RESULT_THRESHOLD_CHARS {
                attach_provider_retention(&mut res, "action", &cmd_id, &cmd_id, 4);
            }
            return Ok(text_result(out_text, res));
        }

        let mut draft_req = json!({
            "session_id": self.ctx.session_id,
            "command_id": cmd_id,
            "values": values,
        });
        if let Some(title) = params.get("title").and_then(Value::as_str) {
            draft_req["title"] = json!(title);
        }
        let view = self
            .ctx
            .core_client
            .create_action_draft(self.ctx.delegated_auth.as_deref(), &draft_req)
            .await
            .map_err(|(_, m)| AgentError::Tool(m))?;
        let audit_id = view["audit"]["id"].as_str().unwrap_or("").to_string();
        let title = view["audit"]["title"]
            .as_str()
            .unwrap_or(&cmd_id)
            .to_string();

        (self.ctx.emit_event)("action_card", view.clone());
        let has_diff = view["spec"]["refs"]["diff_preview"].is_string();
        let diff_note = if has_diff {
            "，已附带差异预览（Diff）"
        } else {
            ""
        };
        Ok(text_result(
            format!(
                "已为 `{cmd_id}` 生成待审批操作卡片（audit_id={audit_id}，标题：{title}{diff_note}）。该写操作尚未执行，请向用户简洁说明意图并等待用户点击卡片确认。"
            ),
            view,
        ))
    }
}
