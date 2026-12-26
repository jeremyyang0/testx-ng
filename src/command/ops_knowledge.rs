//! 知识库治理写命令（经统一 CommandBus 注册，代理至 `testx-ai` 执行）：
//! 自动复用单卡 / 同构批量 / 异构组合审批卡片，所有权限由 `testx-ai` 按 Space/KB 成员角色实时校验。

use async_trait::async_trait;
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use crate::command::{
    bool_val, f_area, f_choice, f_num, f_switch, f_text, int_val, opt, require_fields,
    str_slice_val, str_val, CmdResult, Command, CommandContext, CommandError, CommandResult, Deps,
    FormField, JsonMap, Meta, OptionItem, Permission, SummaryItem, TargetInfo, MODE_WRITE,
    WIDGET_SELECT,
};

fn check_required(values: &JsonMap, reqs: &[(&str, &str)]) -> BTreeMap<String, String> {
    let mut errs = BTreeMap::new();
    for &(key, label) in reqs {
        if str_val(values, key).is_empty() {
            errs.insert(key.to_string(), format!("请填写{label}"));
        }
    }
    errs
}

#[derive(Clone)]
struct KbProxy {
    base_url: String,
    internal_token: String,
    client: reqwest::Client,
}

impl KbProxy {
    fn from_deps(deps: &Deps) -> Self {
        Self {
            base_url: deps.ai_service_url.trim().trim_end_matches('/').to_string(),
            internal_token: deps.ai_internal_token.clone(),
            client: deps.client(),
        }
    }

    async fn call(
        &self,
        cctx: &CommandContext,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> CmdResult<Value> {
        if self.base_url.is_empty() {
            return Err(CommandError::new(
                503,
                "AI / 知识库服务未启用（未配置 TESTX_AI_URL）",
            ));
        }
        let url = format!("{}{}", self.base_url, path);
        let mut rb = self
            .client
            .request(method, &url)
            .timeout(Duration::from_secs(30));
        if !self.internal_token.is_empty() {
            rb = rb.header("X-TestX-Internal-Token", &self.internal_token);
        }
        let (uid, uname, is_super) = match cctx.user.as_ref() {
            Some(u) => (u.id.as_str(), u.username.as_str(), u.is_superuser),
            None => ("default-admin", "admin", !cctx.auth_enabled),
        };
        rb = rb
            .header("X-TestX-User-Id", uid)
            .header("X-TestX-Username", uname)
            .header(
                "X-TestX-Is-Superuser",
                if is_super { "true" } else { "false" },
            );
        if let Some(b) = body {
            rb = rb.json(&b);
        }
        let resp = rb
            .send()
            .await
            .map_err(|e| CommandError::new(502, format!("连接知识库服务失败: {e}")))?;
        let code = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        let val = serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({ "raw": text }));
        if (200..300).contains(&code) {
            Ok(val)
        } else {
            let detail = val
                .get("detail")
                .or_else(|| val.get("message"))
                .and_then(Value::as_str)
                .unwrap_or(&text);
            let msg = if detail.trim().is_empty() {
                format!("知识库服务返回 HTTP {code}")
            } else {
                detail.trim().to_string()
            };
            Err(CommandError::new(code, msg))
        }
    }

    async fn space_options(&self, cctx: &CommandContext) -> Vec<OptionItem> {
        let Ok(v) = self
            .call(cctx, Method::GET, "/api/v1/knowledge/spaces", None)
            .await
        else {
            return Vec::new();
        };
        v["items"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| {
                        let id = s["id"].as_str()?;
                        let name = s["name"].as_str().unwrap_or(id);
                        Some(opt(id.to_string(), name))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    async fn base_options(&self, cctx: &CommandContext) -> Vec<OptionItem> {
        let Ok(v) = self
            .call(cctx, Method::GET, "/api/v1/knowledge/bases", None)
            .await
        else {
            return Vec::new();
        };
        v["items"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|b| {
                        let id = b["id"].as_str()?;
                        let name = b["name"].as_str().unwrap_or(id);
                        let space = b["space_name"].as_str().unwrap_or("");
                        let lbl = if space.is_empty() {
                            name.to_string()
                        } else {
                            format!("{space} / {name}")
                        };
                        Some(opt(id.to_string(), &lbl))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn parse_members_json(raw: &Value) -> CmdResult<Vec<Value>> {
    if let Some(arr) = raw.as_array() {
        return Ok(arr.clone());
    }
    if let Some(s) = raw.as_str() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        return serde_json::from_str::<Vec<Value>>(trimmed)
            .map_err(|e| CommandError::new(422, format!("成员列表 JSON 格式不正确: {e}")));
    }
    Ok(Vec::new())
}

// 1. knowledge.space_create
struct SpaceCreateCmd {
    proxy: KbProxy,
}

#[async_trait]
impl Command for SpaceCreateCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "knowledge.space_create".into(),
            domain: "knowledge".into(),
            domain_label: "知识库".into(),
            label: "创建知识空间".into(),
            summary: "新建知识空间（创建者自动成为空间管理员）".into(),
            keywords: vec!["知识空间".into(), "知识库".into(), "新建空间".into()],
            mode: MODE_WRITE.into(),
            danger: false,
            batchable: true,
            permission: Permission::new("POST", "/api/v1/knowledge/spaces"),
            form_title: "创建知识空间".into(),
            submit_label: "确认创建".into(),
            read_schema: None,
        }
    }

    async fn fields(&self, _cctx: &CommandContext, values: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![
            f_text(
                "name",
                "空间名称",
                "基础信息",
                true,
                values.get("name").cloned(),
                150,
                "",
            ),
            f_area(
                "description",
                "空间描述",
                "基础信息",
                false,
                values.get("description").cloned(),
                1000,
                "",
            ),
        ])
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        values: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(check_required(values, &[("name", "空间名称")]))
    }

    async fn validate(&self, _cctx: &CommandContext, payload: &JsonMap) -> CmdResult<()> {
        require_fields(
            payload,
            "知识空间参数校验未通过",
            &[("name", "请填写空间名称")],
        )
    }

    async fn execute(&self, cctx: &CommandContext, payload: &JsonMap) -> CmdResult<CommandResult> {
        let name = str_val(payload, "name");
        let desc = str_val(payload, "description");
        let res = self
            .proxy
            .call(
                cctx,
                Method::POST,
                "/api/v1/knowledge/spaces",
                Some(json!({ "name": name, "description": desc })),
            )
            .await?;
        Ok(CommandResult {
            data: Some(res["item"].clone()),
            message: format!("知识空间「{name}」已创建"),
            summary: JsonMap::from_iter([
                ("space_id".into(), res["item"]["id"].clone()),
                ("name".into(), json!(name)),
            ]),
        })
    }
}

// 2. knowledge.space_update
struct SpaceUpdateCmd {
    proxy: KbProxy,
}

#[async_trait]
impl Command for SpaceUpdateCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "knowledge.space_update".into(),
            domain: "knowledge".into(),
            domain_label: "知识库".into(),
            label: "更新知识空间".into(),
            summary: "修改知识空间名称或描述".into(),
            keywords: vec!["修改知识空间".into(), "编辑空间".into()],
            mode: MODE_WRITE.into(),
            danger: false,
            batchable: true,
            permission: Permission::new("PUT", "/api/v1/knowledge/spaces/{id}"),
            form_title: "更新知识空间".into(),
            submit_label: "保存修改".into(),
            read_schema: None,
        }
    }

    async fn fields(&self, cctx: &CommandContext, values: &JsonMap) -> CmdResult<Vec<FormField>> {
        let opts = self.proxy.space_options(cctx).await;
        Ok(vec![
            f_choice(
                "space_id",
                "目标空间",
                WIDGET_SELECT,
                "目标",
                true,
                values.get("space_id").cloned(),
                opts,
                "",
            ),
            f_text(
                "name",
                "新名称",
                "基础信息",
                false,
                values.get("name").cloned(),
                150,
                "留空则保留原名称",
            ),
            f_area(
                "description",
                "新描述",
                "基础信息",
                false,
                values.get("description").cloned(),
                1000,
                "",
            ),
        ])
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        values: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(check_required(values, &[("space_id", "目标空间")]))
    }

    async fn validate(&self, _cctx: &CommandContext, payload: &JsonMap) -> CmdResult<()> {
        require_fields(
            payload,
            "缺少目标空间 ID",
            &[("space_id", "请填写目标空间")],
        )
    }

    async fn execute(&self, cctx: &CommandContext, payload: &JsonMap) -> CmdResult<CommandResult> {
        let sid = str_val(payload, "space_id");
        let mut body = serde_json::Map::new();
        let name = str_val(payload, "name");
        if !name.is_empty() {
            body.insert("name".into(), json!(name));
        }
        if payload.contains_key("description") {
            body.insert("description".into(), json!(str_val(payload, "description")));
        }
        let res = self
            .proxy
            .call(
                cctx,
                Method::PUT,
                &format!("/api/v1/knowledge/spaces/{sid}"),
                Some(Value::Object(body)),
            )
            .await?;
        Ok(CommandResult {
            data: Some(res["item"].clone()),
            message: "知识空间已更新".into(),
            summary: JsonMap::from_iter([("space_id".into(), json!(sid))]),
        })
    }
}

// 3. knowledge.space_delete
struct SpaceDeleteCmd {
    proxy: KbProxy,
}

#[async_trait]
impl Command for SpaceDeleteCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "knowledge.space_delete".into(),
            domain: "knowledge".into(),
            domain_label: "知识库".into(),
            label: "删除知识空间".into(),
            summary: "永久删除知识空间及其下所有知识库、文档与向量索引（不可恢复）".into(),
            keywords: vec!["删除知识空间".into()],
            mode: MODE_WRITE.into(),
            danger: true,
            batchable: false,
            permission: Permission::new("DELETE", "/api/v1/knowledge/spaces/{id}"),
            form_title: "删除知识空间（高危）".into(),
            submit_label: "确认永久删除".into(),
            read_schema: None,
        }
    }

    async fn fields(&self, cctx: &CommandContext, values: &JsonMap) -> CmdResult<Vec<FormField>> {
        let opts = self.proxy.space_options(cctx).await;
        Ok(vec![f_choice(
            "space_id",
            "目标空间",
            WIDGET_SELECT,
            "目标",
            true,
            values.get("space_id").cloned(),
            opts,
            "将级联删除该空间下全部知识库和文档",
        )])
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        values: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(check_required(values, &[("space_id", "目标空间")]))
    }

    async fn validate(&self, _cctx: &CommandContext, payload: &JsonMap) -> CmdResult<()> {
        require_fields(
            payload,
            "缺少目标空间 ID",
            &[("space_id", "请填写目标空间")],
        )
    }

    async fn execute(&self, cctx: &CommandContext, payload: &JsonMap) -> CmdResult<CommandResult> {
        let sid = str_val(payload, "space_id");
        self.proxy
            .call(
                cctx,
                Method::DELETE,
                &format!("/api/v1/knowledge/spaces/{sid}"),
                None,
            )
            .await?;
        Ok(CommandResult {
            data: Some(json!({ "deleted": sid })),
            message: "知识空间已删除".into(),
            summary: JsonMap::from_iter([("space_id".into(), json!(sid))]),
        })
    }
}

// 4. knowledge.space_members_update
struct SpaceMembersUpdateCmd {
    proxy: KbProxy,
}

#[async_trait]
impl Command for SpaceMembersUpdateCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "knowledge.space_members_update".into(),
            domain: "knowledge".into(),
            domain_label: "知识库".into(),
            label: "更新知识空间成员".into(),
            summary: "覆盖设置知识空间成员及角色（admin / viewer）".into(),
            keywords: vec!["空间成员".into(), "知识库权限".into()],
            mode: MODE_WRITE.into(),
            danger: false,
            batchable: false,
            permission: Permission::new("PUT", "/api/v1/knowledge/spaces/{id}/members"),
            form_title: "更新知识空间成员".into(),
            submit_label: "保存成员".into(),
            read_schema: None,
        }
    }

    async fn fields(&self, cctx: &CommandContext, values: &JsonMap) -> CmdResult<Vec<FormField>> {
        let opts = self.proxy.space_options(cctx).await;
        Ok(vec![
            f_choice(
                "space_id",
                "目标空间",
                WIDGET_SELECT,
                "目标",
                true,
                values.get("space_id").cloned(),
                opts,
                "",
            ),
            f_area(
                "members",
                "成员列表 JSON",
                "权限",
                true,
                values.get("members").cloned(),
                4000,
                "格式：[{\"user_id\":\"...\",\"username\":\"...\",\"role\":\"admin|viewer\"}]",
            ),
        ])
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        values: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(check_required(values, &[("space_id", "目标空间")]))
    }

    async fn validate(&self, _cctx: &CommandContext, payload: &JsonMap) -> CmdResult<()> {
        require_fields(
            payload,
            "缺少目标空间 ID",
            &[("space_id", "请填写目标空间")],
        )
    }

    async fn execute(&self, cctx: &CommandContext, payload: &JsonMap) -> CmdResult<CommandResult> {
        let sid = str_val(payload, "space_id");
        let members = parse_members_json(payload.get("members").unwrap_or(&Value::Null))?;
        let res = self
            .proxy
            .call(
                cctx,
                Method::PUT,
                &format!("/api/v1/knowledge/spaces/{sid}/members"),
                Some(json!({ "members": members })),
            )
            .await?;
        Ok(CommandResult {
            data: Some(res["items"].clone()),
            message: "空间成员权限已更新".into(),
            summary: JsonMap::from_iter([("space_id".into(), json!(sid))]),
        })
    }
}

// 5. knowledge.base_create
struct BaseCreateCmd {
    proxy: KbProxy,
}

#[async_trait]
impl Command for BaseCreateCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "knowledge.base_create".into(),
            domain: "knowledge".into(),
            domain_label: "知识库".into(),
            label: "创建知识库".into(),
            summary: "在指定知识空间下创建新知识库".into(),
            keywords: vec!["创建知识库".into(), "新建知识库".into()],
            mode: MODE_WRITE.into(),
            danger: false,
            batchable: true,
            permission: Permission::new("POST", "/api/v1/knowledge/bases"),
            form_title: "创建知识库".into(),
            submit_label: "确认创建".into(),
            read_schema: None,
        }
    }

    async fn fields(&self, cctx: &CommandContext, values: &JsonMap) -> CmdResult<Vec<FormField>> {
        let opts = self.proxy.space_options(cctx).await;
        Ok(vec![
            f_choice(
                "space_id",
                "所属空间",
                WIDGET_SELECT,
                "基础信息",
                true,
                values.get("space_id").cloned(),
                opts,
                "",
            ),
            f_text(
                "name",
                "知识库名称",
                "基础信息",
                true,
                values.get("name").cloned(),
                150,
                "",
            ),
            f_area(
                "description",
                "知识库描述",
                "基础信息",
                false,
                values.get("description").cloned(),
                1000,
                "",
            ),
            f_text(
                "embedding_model_id",
                "嵌入模型 ID",
                "模型绑定",
                false,
                values.get("embedding_model_id").cloned(),
                64,
                "留空则自动沿用平台默认嵌入模型",
            ),
        ])
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        values: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(check_required(
            values,
            &[("space_id", "所属空间"), ("name", "知识库名称")],
        ))
    }

    async fn validate(&self, _cctx: &CommandContext, payload: &JsonMap) -> CmdResult<()> {
        require_fields(
            payload,
            "知识库参数校验未通过",
            &[("space_id", "请填写所属空间"), ("name", "请填写知识库名称")],
        )
    }

    async fn execute(&self, cctx: &CommandContext, payload: &JsonMap) -> CmdResult<CommandResult> {
        let mut body = json!({
            "space_id": str_val(payload, "space_id"),
            "name": str_val(payload, "name"),
            "description": str_val(payload, "description"),
        });
        if payload.contains_key("embedding_model_id") {
            body["embedding_model_id"] = json!(str_val(payload, "embedding_model_id"));
        }
        let res = self
            .proxy
            .call(cctx, Method::POST, "/api/v1/knowledge/bases", Some(body))
            .await?;
        Ok(CommandResult {
            data: Some(res["item"].clone()),
            message: format!("知识库「{}」已创建", str_val(payload, "name")),
            summary: JsonMap::from_iter([("kb_id".into(), res["item"]["id"].clone())]),
        })
    }
}

// 6. knowledge.base_update
struct BaseUpdateCmd {
    proxy: KbProxy,
}

#[async_trait]
impl Command for BaseUpdateCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "knowledge.base_update".into(),
            domain: "knowledge".into(),
            domain_label: "知识库".into(),
            label: "更新知识库配置".into(),
            summary: "修改知识库名称、描述或切分/VLM/摘要配置".into(),
            keywords: vec!["修改知识库".into(), "知识库配置".into()],
            mode: MODE_WRITE.into(),
            danger: false,
            batchable: true,
            permission: Permission::new("PUT", "/api/v1/knowledge/bases/{id}"),
            form_title: "更新知识库配置".into(),
            submit_label: "保存配置".into(),
            read_schema: None,
        }
    }

    async fn fields(&self, cctx: &CommandContext, values: &JsonMap) -> CmdResult<Vec<FormField>> {
        let opts = self.proxy.base_options(cctx).await;
        Ok(vec![
            f_choice(
                "kb_id",
                "目标知识库",
                WIDGET_SELECT,
                "目标",
                true,
                values.get("kb_id").cloned(),
                opts,
                "",
            ),
            f_text(
                "name",
                "新名称",
                "基础信息",
                false,
                values.get("name").cloned(),
                150,
                "留空则不修改",
            ),
            f_area(
                "description",
                "新描述",
                "基础信息",
                false,
                values.get("description").cloned(),
                1000,
                "",
            ),
            f_num(
                "chunk_size",
                "子分块大小（字符）",
                "切分参数",
                false,
                values.get("chunk_size").cloned(),
                true,
                Some(120.0),
                Some(4000.0),
                "",
            ),
            f_switch(
                "vlm_enabled",
                "启用 VLM 图片理解",
                "增强能力",
                values
                    .get("vlm_enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                "",
            ),
            f_switch(
                "summary_enabled",
                "启用文档自动摘要",
                "增强能力",
                values
                    .get("summary_enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                "",
            ),
        ])
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        values: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(check_required(values, &[("kb_id", "目标知识库")]))
    }

    async fn validate(&self, _cctx: &CommandContext, payload: &JsonMap) -> CmdResult<()> {
        require_fields(
            payload,
            "缺少目标知识库 ID",
            &[("kb_id", "请填写目标知识库")],
        )
    }

    async fn execute(&self, cctx: &CommandContext, payload: &JsonMap) -> CmdResult<CommandResult> {
        let kid = str_val(payload, "kb_id");
        let mut body = serde_json::Map::new();
        let name = str_val(payload, "name");
        if !name.is_empty() {
            body.insert("name".into(), json!(name));
        }
        if payload.contains_key("description") {
            body.insert("description".into(), json!(str_val(payload, "description")));
        }
        if payload.contains_key("chunk_size")
            || payload.contains_key("vlm_enabled")
            || payload.contains_key("summary_enabled")
        {
            let cur = self
                .proxy
                .call(
                    cctx,
                    Method::GET,
                    &format!("/api/v1/knowledge/bases/{kid}"),
                    None,
                )
                .await?;
            let mut cfg = cur["item"]["config"].clone();
            if let Some(obj) = cfg.as_object_mut() {
                if payload.contains_key("chunk_size") {
                    obj.insert(
                        "chunk_size".into(),
                        json!(int_val(payload, "chunk_size", 800)),
                    );
                }
                if payload.contains_key("vlm_enabled") {
                    obj.insert(
                        "vlm_enabled".into(),
                        json!(bool_val(payload, "vlm_enabled", false)),
                    );
                }
                if payload.contains_key("summary_enabled") {
                    obj.insert(
                        "summary_enabled".into(),
                        json!(bool_val(payload, "summary_enabled", false)),
                    );
                }
            }
            body.insert("config".into(), cfg);
        }
        let res = self
            .proxy
            .call(
                cctx,
                Method::PUT,
                &format!("/api/v1/knowledge/bases/{kid}"),
                Some(Value::Object(body)),
            )
            .await?;
        Ok(CommandResult {
            data: Some(res["item"].clone()),
            message: "知识库配置已更新".into(),
            summary: JsonMap::from_iter([("kb_id".into(), json!(kid))]),
        })
    }
}

// 7. knowledge.base_rebuild
struct BaseRebuildCmd {
    proxy: KbProxy,
}

#[async_trait]
impl Command for BaseRebuildCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "knowledge.base_rebuild".into(),
            domain: "knowledge".into(),
            domain_label: "知识库".into(),
            label: "重建知识库索引".into(),
            summary: "重新解析并重算知识库下所有文档的向量与 BM25 索引（可同时切换嵌入模型）"
                .into(),
            keywords: vec!["重建索引".into(), "知识库重建".into()],
            mode: MODE_WRITE.into(),
            danger: false,
            batchable: true,
            permission: Permission::new("POST", "/api/v1/knowledge/bases/{id}/rebuild"),
            form_title: "重建知识库索引".into(),
            submit_label: "开始重建".into(),
            read_schema: None,
        }
    }

    async fn fields(&self, cctx: &CommandContext, values: &JsonMap) -> CmdResult<Vec<FormField>> {
        let opts = self.proxy.base_options(cctx).await;
        Ok(vec![
            f_choice(
                "kb_id",
                "目标知识库",
                WIDGET_SELECT,
                "目标",
                true,
                values.get("kb_id").cloned(),
                opts,
                "",
            ),
            f_text(
                "embedding_model_id",
                "新嵌入模型 ID（可选）",
                "模型绑定",
                false,
                values.get("embedding_model_id").cloned(),
                64,
                "留空则沿用当前绑定模型",
            ),
        ])
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        values: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(check_required(values, &[("kb_id", "目标知识库")]))
    }

    async fn validate(&self, _cctx: &CommandContext, payload: &JsonMap) -> CmdResult<()> {
        require_fields(
            payload,
            "缺少目标知识库 ID",
            &[("kb_id", "请填写目标知识库")],
        )
    }

    async fn execute(&self, cctx: &CommandContext, payload: &JsonMap) -> CmdResult<CommandResult> {
        let kid = str_val(payload, "kb_id");
        let emb = str_val(payload, "embedding_model_id");
        let body = if emb.is_empty() {
            json!({})
        } else {
            json!({ "embedding_model_id": emb })
        };
        let res = self
            .proxy
            .call(
                cctx,
                Method::POST,
                &format!("/api/v1/knowledge/bases/{kid}/rebuild"),
                Some(body),
            )
            .await?;
        Ok(CommandResult {
            data: Some(res.clone()),
            message: res["message"]
                .as_str()
                .unwrap_or("已触发知识库索引重建")
                .to_string(),
            summary: JsonMap::from_iter([
                ("kb_id".into(), json!(kid)),
                (
                    "scheduled_documents".into(),
                    res["scheduled_documents"].clone(),
                ),
            ]),
        })
    }
}

// 8. knowledge.base_move
struct BaseMoveCmd {
    proxy: KbProxy,
}

#[async_trait]
impl Command for BaseMoveCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "knowledge.base_move".into(),
            domain: "knowledge".into(),
            domain_label: "知识库".into(),
            label: "跨空间移动知识库".into(),
            summary: "将知识库迁移至另一个目标知识空间".into(),
            keywords: vec!["移动知识库".into()],
            mode: MODE_WRITE.into(),
            danger: false,
            batchable: false,
            permission: Permission::new("POST", "/api/v1/knowledge/bases/{id}/move"),
            form_title: "跨空间移动知识库".into(),
            submit_label: "确认移动".into(),
            read_schema: None,
        }
    }

    async fn fields(&self, cctx: &CommandContext, values: &JsonMap) -> CmdResult<Vec<FormField>> {
        let kb_opts = self.proxy.base_options(cctx).await;
        let sp_opts = self.proxy.space_options(cctx).await;
        Ok(vec![
            f_choice(
                "kb_id",
                "源知识库",
                WIDGET_SELECT,
                "目标",
                true,
                values.get("kb_id").cloned(),
                kb_opts,
                "",
            ),
            f_choice(
                "target_space_id",
                "目标知识空间",
                WIDGET_SELECT,
                "目标",
                true,
                values.get("target_space_id").cloned(),
                sp_opts,
                "",
            ),
        ])
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        values: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(check_required(
            values,
            &[("kb_id", "源知识库"), ("target_space_id", "目标知识空间")],
        ))
    }

    async fn validate(&self, _cctx: &CommandContext, payload: &JsonMap) -> CmdResult<()> {
        require_fields(
            payload,
            "移动知识库参数校验未通过",
            &[
                ("kb_id", "请填写源知识库"),
                ("target_space_id", "请填写目标知识空间"),
            ],
        )
    }

    async fn execute(&self, cctx: &CommandContext, payload: &JsonMap) -> CmdResult<CommandResult> {
        let kid = str_val(payload, "kb_id");
        let target_space_id = str_val(payload, "target_space_id");
        let res = self
            .proxy
            .call(
                cctx,
                Method::POST,
                &format!("/api/v1/knowledge/bases/{kid}/move"),
                Some(json!({ "target_space_id": target_space_id })),
            )
            .await?;
        Ok(CommandResult {
            data: Some(res["item"].clone()),
            message: "知识库已迁移至目标空间".into(),
            summary: JsonMap::from_iter([("kb_id".into(), json!(kid))]),
        })
    }
}

// 9. knowledge.base_delete
struct BaseDeleteCmd {
    proxy: KbProxy,
}

#[async_trait]
impl Command for BaseDeleteCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "knowledge.base_delete".into(),
            domain: "knowledge".into(),
            domain_label: "知识库".into(),
            label: "删除知识库".into(),
            summary: "永久删除知识库及其所有文档、图片资产与向量索引（不可恢复）".into(),
            keywords: vec!["删除知识库".into()],
            mode: MODE_WRITE.into(),
            danger: true,
            batchable: false,
            permission: Permission::new("DELETE", "/api/v1/knowledge/bases/{id}"),
            form_title: "删除知识库（高危）".into(),
            submit_label: "确认永久删除".into(),
            read_schema: None,
        }
    }

    async fn fields(&self, cctx: &CommandContext, values: &JsonMap) -> CmdResult<Vec<FormField>> {
        let kb_opts = self.proxy.base_options(cctx).await;
        Ok(vec![f_choice(
            "kb_id",
            "目标知识库",
            WIDGET_SELECT,
            "目标",
            true,
            values.get("kb_id").cloned(),
            kb_opts,
            "",
        )])
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        values: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(check_required(values, &[("kb_id", "目标知识库")]))
    }

    async fn validate(&self, _cctx: &CommandContext, payload: &JsonMap) -> CmdResult<()> {
        require_fields(
            payload,
            "缺少目标知识库 ID",
            &[("kb_id", "请填写目标知识库")],
        )
    }

    async fn execute(&self, cctx: &CommandContext, payload: &JsonMap) -> CmdResult<CommandResult> {
        let kid = str_val(payload, "kb_id");
        self.proxy
            .call(
                cctx,
                Method::DELETE,
                &format!("/api/v1/knowledge/bases/{kid}"),
                None,
            )
            .await?;
        Ok(CommandResult {
            data: Some(json!({ "deleted": kid })),
            message: "知识库已删除".into(),
            summary: JsonMap::from_iter([("kb_id".into(), json!(kid))]),
        })
    }
}

// 10. knowledge.base_members_update
struct BaseMembersUpdateCmd {
    proxy: KbProxy,
}

#[async_trait]
impl Command for BaseMembersUpdateCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "knowledge.base_members_update".into(),
            domain: "knowledge".into(),
            domain_label: "知识库".into(),
            label: "更新知识库成员".into(),
            summary: "覆盖设置知识库级成员及角色（admin / viewer）".into(),
            keywords: vec!["知识库成员".into(), "知识库授权".into()],
            mode: MODE_WRITE.into(),
            danger: false,
            batchable: false,
            permission: Permission::new("PUT", "/api/v1/knowledge/bases/{id}/members"),
            form_title: "更新知识库成员".into(),
            submit_label: "保存成员".into(),
            read_schema: None,
        }
    }

    async fn fields(&self, cctx: &CommandContext, values: &JsonMap) -> CmdResult<Vec<FormField>> {
        let kb_opts = self.proxy.base_options(cctx).await;
        Ok(vec![
            f_choice(
                "kb_id",
                "目标知识库",
                WIDGET_SELECT,
                "目标",
                true,
                values.get("kb_id").cloned(),
                kb_opts,
                "",
            ),
            f_area(
                "members",
                "成员列表 JSON",
                "权限",
                true,
                values.get("members").cloned(),
                4000,
                "",
            ),
        ])
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        values: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(check_required(values, &[("kb_id", "目标知识库")]))
    }

    async fn validate(&self, _cctx: &CommandContext, payload: &JsonMap) -> CmdResult<()> {
        require_fields(
            payload,
            "缺少目标知识库 ID",
            &[("kb_id", "请填写目标知识库")],
        )
    }

    async fn execute(&self, cctx: &CommandContext, payload: &JsonMap) -> CmdResult<CommandResult> {
        let kid = str_val(payload, "kb_id");
        let members = parse_members_json(payload.get("members").unwrap_or(&Value::Null))?;
        let res = self
            .proxy
            .call(
                cctx,
                Method::PUT,
                &format!("/api/v1/knowledge/bases/{kid}/members"),
                Some(json!({ "members": members })),
            )
            .await?;
        Ok(CommandResult {
            data: Some(res["items"].clone()),
            message: "知识库成员已更新".into(),
            summary: JsonMap::from_iter([("kb_id".into(), json!(kid))]),
        })
    }
}

// 11. knowledge.document_delete
struct DocumentDeleteCmd {
    proxy: KbProxy,
}

#[async_trait]
impl Command for DocumentDeleteCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "knowledge.document_delete".into(),
            domain: "knowledge".into(),
            domain_label: "知识库".into(),
            label: "删除知识库文档".into(),
            summary: "删除指定文档及其分块、图片资产和向量/BM25 索引".into(),
            keywords: vec!["删除文档".into(), "知识库文档".into()],
            mode: MODE_WRITE.into(),
            danger: true,
            batchable: true,
            permission: Permission::new("DELETE", "/api/v1/knowledge/documents/{id}"),
            form_title: "删除知识库文档".into(),
            submit_label: "确认删除".into(),
            read_schema: None,
        }
    }

    async fn fields(&self, _cctx: &CommandContext, values: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![f_text(
            "doc_id",
            "文档 ID",
            "目标",
            true,
            values.get("doc_id").cloned(),
            64,
            "",
        )])
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        values: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(check_required(values, &[("doc_id", "文档 ID")]))
    }

    async fn validate(&self, _cctx: &CommandContext, payload: &JsonMap) -> CmdResult<()> {
        require_fields(payload, "缺少文档 ID", &[("doc_id", "请填写文档 ID")])
    }

    async fn target_info(&self, cctx: &CommandContext, values: &JsonMap) -> CmdResult<TargetInfo> {
        let doc_id = str_val(values, "doc_id");
        if let Ok(v) = self
            .proxy
            .call(
                cctx,
                Method::GET,
                &format!("/api/v1/knowledge/documents/{doc_id}"),
                None,
            )
            .await
        {
            return Ok(TargetInfo {
                items: vec![
                    SummaryItem {
                        label: "文档".into(),
                        value: v["item"]["relative_path"].clone(),
                    },
                    SummaryItem {
                        label: "所属知识库".into(),
                        value: v["kb_name"].clone(),
                    },
                ],
                refs: JsonMap::new(),
                notices: Vec::new(),
            });
        }
        Ok(TargetInfo::default())
    }

    async fn execute(&self, cctx: &CommandContext, payload: &JsonMap) -> CmdResult<CommandResult> {
        let doc_id = str_val(payload, "doc_id");
        self.proxy
            .call(
                cctx,
                Method::DELETE,
                &format!("/api/v1/knowledge/documents/{doc_id}"),
                None,
            )
            .await?;
        Ok(CommandResult {
            data: Some(json!({ "deleted": doc_id })),
            message: "文档已删除".into(),
            summary: JsonMap::from_iter([("doc_id".into(), json!(doc_id))]),
        })
    }
}

// 12. knowledge.document_reparse
struct DocumentReparseCmd {
    proxy: KbProxy,
}

#[async_trait]
impl Command for DocumentReparseCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "knowledge.document_reparse".into(),
            domain: "knowledge".into(),
            domain_label: "知识库".into(),
            label: "重新解析知识库文档".into(),
            summary: "使用原文件重新执行文档解析、切分与向量/BM25 入库".into(),
            keywords: vec!["重解析".into(), "重新解析".into()],
            mode: MODE_WRITE.into(),
            danger: false,
            batchable: true,
            permission: Permission::new("POST", "/api/v1/knowledge/documents/{id}/reparse"),
            form_title: "重新解析文档".into(),
            submit_label: "开始重解析".into(),
            read_schema: None,
        }
    }

    async fn fields(&self, _cctx: &CommandContext, values: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![f_text(
            "doc_id",
            "文档 ID",
            "目标",
            true,
            values.get("doc_id").cloned(),
            64,
            "",
        )])
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        values: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(check_required(values, &[("doc_id", "文档 ID")]))
    }

    async fn validate(&self, _cctx: &CommandContext, payload: &JsonMap) -> CmdResult<()> {
        require_fields(payload, "缺少文档 ID", &[("doc_id", "请填写文档 ID")])
    }

    async fn execute(&self, cctx: &CommandContext, payload: &JsonMap) -> CmdResult<CommandResult> {
        let doc_id = str_val(payload, "doc_id");
        let res = self
            .proxy
            .call(
                cctx,
                Method::POST,
                &format!("/api/v1/knowledge/documents/{doc_id}/reparse"),
                None,
            )
            .await?;
        Ok(CommandResult {
            data: Some(res["item"].clone()),
            message: "已触发文档重新解析".into(),
            summary: JsonMap::from_iter([("doc_id".into(), json!(doc_id))]),
        })
    }
}

// 13. knowledge.document_stop
struct DocumentStopCmd {
    proxy: KbProxy,
}

#[async_trait]
impl Command for DocumentStopCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "knowledge.document_stop".into(),
            domain: "knowledge".into(),
            domain_label: "知识库".into(),
            label: "停止文档解析".into(),
            summary: "立即中止正在排队或解析中的知识库文档任务".into(),
            keywords: vec!["停止解析".into()],
            mode: MODE_WRITE.into(),
            danger: false,
            batchable: false,
            permission: Permission::new("POST", "/api/v1/knowledge/documents/stop"),
            form_title: "停止文档解析".into(),
            submit_label: "确认停止".into(),
            read_schema: None,
        }
    }

    async fn fields(&self, _cctx: &CommandContext, values: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(vec![f_text(
            "doc_ids",
            "文档 ID 列表",
            "目标",
            true,
            values.get("doc_ids").cloned(),
            2000,
            "逗号分隔或数组",
        )])
    }

    async fn validate(&self, _cctx: &CommandContext, payload: &JsonMap) -> CmdResult<()> {
        if str_slice_val(payload, "doc_ids").is_empty() {
            return Err(CommandError::field_error(
                422,
                "停止文档解析参数校验未通过",
                BTreeMap::from([("doc_ids".to_string(), "请提供至少一个 doc_id".to_string())]),
            ));
        }
        Ok(())
    }

    async fn execute(&self, cctx: &CommandContext, payload: &JsonMap) -> CmdResult<CommandResult> {
        let ids = str_slice_val(payload, "doc_ids");
        if ids.is_empty() {
            return Err(CommandError::new(422, "请提供至少一个 doc_id"));
        }
        let res = self
            .proxy
            .call(
                cctx,
                Method::POST,
                "/api/v1/knowledge/documents/stop",
                Some(json!({ "doc_ids": ids })),
            )
            .await?;
        Ok(CommandResult {
            data: Some(res.clone()),
            message: format!("已停止 {} 个解析任务", res["stopped"].as_u64().unwrap_or(0)),
            summary: JsonMap::from_iter([("stopped".into(), res["stopped"].clone())]),
        })
    }
}

// 14. knowledge.document_move
struct DocumentMoveCmd {
    proxy: KbProxy,
}

#[async_trait]
impl Command for DocumentMoveCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: "knowledge.document_move".into(),
            domain: "knowledge".into(),
            domain_label: "知识库".into(),
            label: "跨库移动文档".into(),
            summary: "将文档迁移至另一个目标知识库（若目标库嵌入模型不同将自动重建向量）".into(),
            keywords: vec!["移动文档".into()],
            mode: MODE_WRITE.into(),
            danger: false,
            batchable: false,
            permission: Permission::new("POST", "/api/v1/knowledge/documents/move"),
            form_title: "跨库移动文档".into(),
            submit_label: "确认移动".into(),
            read_schema: None,
        }
    }

    async fn fields(&self, cctx: &CommandContext, values: &JsonMap) -> CmdResult<Vec<FormField>> {
        let kb_opts = self.proxy.base_options(cctx).await;
        Ok(vec![
            f_text(
                "doc_ids",
                "文档 ID 列表",
                "目标",
                true,
                values.get("doc_ids").cloned(),
                2000,
                "逗号分隔或数组",
            ),
            f_choice(
                "target_kb_id",
                "目标知识库",
                WIDGET_SELECT,
                "目标",
                true,
                values.get("target_kb_id").cloned(),
                kb_opts,
                "",
            ),
        ])
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        values: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(check_required(values, &[("target_kb_id", "目标知识库")]))
    }

    async fn validate(&self, _cctx: &CommandContext, payload: &JsonMap) -> CmdResult<()> {
        require_fields(
            payload,
            "移动文档参数校验未通过",
            &[("target_kb_id", "请填写目标知识库")],
        )?;
        if str_slice_val(payload, "doc_ids").is_empty() {
            return Err(CommandError::field_error(
                422,
                "移动文档参数校验未通过",
                BTreeMap::from([("doc_ids".to_string(), "请提供至少一个 doc_id".to_string())]),
            ));
        }
        Ok(())
    }

    async fn execute(&self, cctx: &CommandContext, payload: &JsonMap) -> CmdResult<CommandResult> {
        let ids = str_slice_val(payload, "doc_ids");
        if ids.is_empty() {
            return Err(CommandError::new(422, "请提供至少一个 doc_id"));
        }
        let target_kb_id = str_val(payload, "target_kb_id");
        let res = self
            .proxy
            .call(
                cctx,
                Method::POST,
                "/api/v1/knowledge/documents/move",
                Some(json!({ "doc_ids": ids, "target_kb_id": target_kb_id })),
            )
            .await?;
        Ok(CommandResult {
            data: Some(res.clone()),
            message: format!("已移动 {} 篇文档", res["moved"].as_u64().unwrap_or(0)),
            summary: JsonMap::from_iter([
                ("moved".into(), res["moved"].clone()),
                ("target_kb_id".into(), json!(target_kb_id)),
            ]),
        })
    }
}

pub fn knowledge_commands(deps: &Deps) -> Vec<Arc<dyn Command>> {
    let proxy = KbProxy::from_deps(deps);
    vec![
        Arc::new(SpaceCreateCmd {
            proxy: proxy.clone(),
        }),
        Arc::new(SpaceUpdateCmd {
            proxy: proxy.clone(),
        }),
        Arc::new(SpaceDeleteCmd {
            proxy: proxy.clone(),
        }),
        Arc::new(SpaceMembersUpdateCmd {
            proxy: proxy.clone(),
        }),
        Arc::new(BaseCreateCmd {
            proxy: proxy.clone(),
        }),
        Arc::new(BaseUpdateCmd {
            proxy: proxy.clone(),
        }),
        Arc::new(BaseRebuildCmd {
            proxy: proxy.clone(),
        }),
        Arc::new(BaseMoveCmd {
            proxy: proxy.clone(),
        }),
        Arc::new(BaseDeleteCmd {
            proxy: proxy.clone(),
        }),
        Arc::new(BaseMembersUpdateCmd {
            proxy: proxy.clone(),
        }),
        Arc::new(DocumentDeleteCmd {
            proxy: proxy.clone(),
        }),
        Arc::new(DocumentReparseCmd {
            proxy: proxy.clone(),
        }),
        Arc::new(DocumentStopCmd {
            proxy: proxy.clone(),
        }),
        Arc::new(DocumentMoveCmd { proxy }),
    ]
}
