pub mod forms;
pub mod ops_assets;
pub mod ops_core;
pub mod ops_knowledge;
pub mod reads;

pub use forms::*;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::Arc;
use utoipa::ToSchema;

use crate::domain;
use crate::hci::ensure_rustls_provider;
use crate::service::{
    AnalyticsService, BridgeService, CredentialService, FrameworkService, HCIService, RBACService,
    SemanticAnalyticsService, ServiceError, TemplateService,
};

pub type JsonMap = Map<String, Value>;

pub const MODE_READ: &str = "read";
pub const MODE_WRITE: &str = "write";
pub const SOURCE_WEB: &str = "web";
pub const SOURCE_API: &str = "api";
pub const SOURCE_AI: &str = "ai";
pub const SOURCE_MCP: &str = "mcp";
pub const SOURCE_CLI: &str = "cli";

/// 禁止暴露给 AI/MCP 命令总线的系统管理与凭据敏感前缀。
pub const FORBIDDEN_PERMISSION_PREFIXES: &[&str] = &[
    "/api/v1/rbac/",
    "/api/v1/auth/",
    "/api/v1/ai/",
    "/api/v1/git-credentials",
    "/api/v1/webhooks",
    "/api/v1/system/hci-clusters",
];

pub fn is_forbidden_permission_path(path: &str) -> bool {
    let p = path.trim();
    FORBIDDEN_PERMISSION_PREFIXES
        .iter()
        .any(|prefix| p.starts_with(prefix))
}

pub fn domain_label(domain: &str) -> &'static str {
    match domain {
        "execution" => "测试执行",
        "template" => "任务模板",
        "project" => "项目管理",
        "framework" => "测试框架",
        "machine" => "测试机器",
        "analytics" => "质量度量",
        "knowledge" => "知识库",
        _ => "",
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Permission {
    pub method: String,
    pub path: String,
}

impl Permission {
    pub fn new(method: &str, path: &str) -> Self {
        Self {
            method: method.to_string(),
            path: path.to_string(),
        }
    }

    pub fn key(&self) -> String {
        format!(
            "{} {}",
            self.method.trim().to_ascii_uppercase(),
            self.path.trim()
        )
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Meta {
    pub id: String,
    pub domain: String,
    pub domain_label: String,
    pub label: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    pub mode: String,
    pub danger: bool,
    pub batchable: bool,
    pub permission: Permission,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub form_title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub submit_label: String,
    #[serde(skip)]
    pub read_schema: Option<Value>,
}

impl Meta {
    pub fn normalized(mut self) -> Self {
        if self.domain_label.is_empty() {
            let lbl = domain_label(&self.domain);
            self.domain_label = if lbl.is_empty() {
                self.domain.clone()
            } else {
                lbl.to_string()
            };
        }
        self
    }
}

#[derive(Debug, Clone, Default)]
pub struct CommandContext {
    pub user: Option<domain::User>,
    pub source: String,
    pub session_id: String,
    pub auth_enabled: bool,
    pub guest_read_enabled: bool,
}

impl CommandContext {
    pub fn operator_name(&self) -> String {
        if let Some(ref u) = self.user {
            let dn = u.display_name.trim();
            if !dn.is_empty() {
                return dn.to_string();
            }
            let un = u.username.trim();
            if !un.is_empty() {
                return un.to_string();
            }
        }
        if !self.source.is_empty() {
            self.source.clone()
        } else {
            "system".to_string()
        }
    }

    pub fn effective_user_id(&self) -> &str {
        if let Some(ref u) = self.user {
            let id = u.id.trim();
            if !id.is_empty() {
                return id;
            }
        }
        if self.source == SOURCE_WEB || !self.auth_enabled {
            "default-admin"
        } else {
            ""
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommandError {
    pub message: String,
    pub status_code: u16,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub field_errors: BTreeMap<String, String>,
}

impl CommandError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status_code: if status == 0 { 400 } else { status },
            message: message.into(),
            field_errors: BTreeMap::new(),
        }
    }

    pub fn field_error(
        status: u16,
        message: impl Into<String>,
        field_errors: BTreeMap<String, String>,
    ) -> Self {
        Self {
            status_code: if status == 0 { 422 } else { status },
            message: message.into(),
            field_errors,
        }
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.message.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "command error ({})", self.status_code)
        }
    }
}

impl std::error::Error for CommandError {}

pub type CmdResult<T> = Result<T, CommandError>;

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SummaryItem {
    pub label: String,
    pub value: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct TargetInfo {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<SummaryItem>,
    #[serde(default, skip_serializing_if = "JsonMap::is_empty")]
    #[schema(value_type = Object)]
    pub refs: JsonMap,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct CommandResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    pub message: String,
    #[serde(default, skip_serializing_if = "JsonMap::is_empty")]
    #[schema(value_type = Object)]
    pub summary: JsonMap,
}

#[async_trait]
pub trait Command: Send + Sync {
    fn meta(&self) -> Meta;

    async fn fields(&self, _cctx: &CommandContext, _values: &JsonMap) -> CmdResult<Vec<FormField>> {
        Ok(Vec::new())
    }

    async fn precheck(&self, _cctx: &CommandContext, _values: &JsonMap) -> CmdResult<()> {
        Ok(())
    }

    async fn target_info(
        &self,
        _cctx: &CommandContext,
        _values: &JsonMap,
    ) -> CmdResult<TargetInfo> {
        Ok(TargetInfo::default())
    }

    async fn check(
        &self,
        _cctx: &CommandContext,
        _values: &JsonMap,
    ) -> CmdResult<BTreeMap<String, String>> {
        Ok(BTreeMap::new())
    }

    #[allow(clippy::wrong_self_convention)]
    async fn from_form(&self, _cctx: &CommandContext, values: JsonMap) -> CmdResult<JsonMap> {
        Ok(values)
    }

    async fn validate(&self, _cctx: &CommandContext, _payload: &JsonMap) -> CmdResult<()> {
        Ok(())
    }

    async fn execute(&self, cctx: &CommandContext, payload: &JsonMap) -> CmdResult<CommandResult>;
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogItem {
    #[serde(flatten)]
    pub meta: Meta,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_schema: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct MCPToolAnnotations {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(rename = "readOnlyHint")]
    pub read_only_hint: bool,
    #[serde(rename = "destructiveHint")]
    pub destructive_hint: bool,
    #[serde(rename = "idempotentHint")]
    pub idempotent_hint: bool,
    #[serde(rename = "openWorldHint")]
    pub open_world_hint: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MCPToolDefinition {
    pub name: String,
    pub command_id: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
    pub annotations: MCPToolAnnotations,
}

#[derive(Clone, Default)]
pub struct Deps {
    pub frameworks: Option<Arc<FrameworkService>>,
    pub bridge: Option<Arc<BridgeService>>,
    pub templates: Option<Arc<TemplateService>>,
    pub analytics: Option<Arc<AnalyticsService>>,
    pub semantic_analytics: Option<Arc<SemanticAnalyticsService>>,
    pub rbac: Option<Arc<RBACService>>,
    pub hci: Option<Arc<HCIService>>,
    pub credentials: Option<Arc<CredentialService>>,
    pub http_client: Option<reqwest::Client>,
    pub ai_service_url: String,
    pub ai_internal_token: String,
}

impl Deps {
    pub fn client(&self) -> reqwest::Client {
        if let Some(ref c) = self.http_client {
            return c.clone();
        }
        ensure_rustls_provider();
        reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    }
}

pub struct Bus {
    rbac: Option<Arc<RBACService>>,
    order: Vec<String>,
    by_id: HashMap<String, Arc<dyn Command>>,
}

impl Bus {
    pub fn new_registry(deps: Deps) -> anyhow::Result<Self> {
        let mut cmds: Vec<Arc<dyn Command>> = Vec::new();
        if deps.bridge.is_some() {
            cmds.extend(ops_core::execution_commands(&deps));
            cmds.extend(ops_assets::project_commands(&deps));
            cmds.extend(ops_assets::machine_commands(&deps));
        }
        if deps.templates.is_some() {
            cmds.extend(ops_core::template_commands(&deps));
        }
        if deps.frameworks.is_some() {
            cmds.extend(ops_assets::framework_commands(&deps));
        }
        if !deps.ai_service_url.trim().is_empty() {
            cmds.extend(ops_knowledge::knowledge_commands(&deps));
        }
        cmds.extend(reads::read_commands(&deps));
        Self::new(deps.rbac, cmds)
    }

    pub fn new(
        rbac: Option<Arc<RBACService>>,
        cmds: Vec<Arc<dyn Command>>,
    ) -> anyhow::Result<Self> {
        let mut order = Vec::with_capacity(cmds.len());
        let mut by_id = HashMap::with_capacity(cmds.len());
        for cmd in cmds {
            let m = cmd.meta();
            let id = m.id.trim().to_string();
            if id.is_empty() {
                anyhow::bail!("命令缺少有效 ID");
            }
            if by_id.contains_key(&id) {
                anyhow::bail!("命令 ID 重复: {id}");
            }
            if m.permission.method.trim().is_empty() || m.permission.path.trim().is_empty() {
                anyhow::bail!("命令 {id} 缺少受控权限声明");
            }
            if is_forbidden_permission_path(&m.permission.path) {
                anyhow::bail!(
                    "命令 {id} 试图绑定禁止暴露的系统管理权限路径: {}",
                    m.permission.path
                );
            }
            order.push(id.clone());
            by_id.insert(id, cmd);
        }
        Ok(Self { rbac, order, by_id })
    }

    pub fn get(&self, id: &str) -> Option<Arc<dyn Command>> {
        self.by_id.get(id.trim()).cloned()
    }

    pub fn all(&self) -> Vec<Arc<dyn Command>> {
        self.order
            .iter()
            .filter_map(|id| self.by_id.get(id).cloned())
            .collect()
    }

    async fn check_allowed(
        &self,
        cmd: &dyn Command,
        cctx: &CommandContext,
        cached_active_user: &Option<domain::User>,
    ) -> CmdResult<bool> {
        let Some(ref rbac) = self.rbac else {
            return Ok(true);
        };
        if let Some(ref u) = cached_active_user {
            let p = cmd.meta().permission;
            if p.path.starts_with("/api/v1/knowledge/") {
                // 知识库写操作权限由 testx-ai 按 Space/KB 成员角色实时判定
                return Ok(true);
            }
            let ok = rbac
                .enforce_api(u, &p.method, &p.path)
                .await
                .map_err(|_| CommandError::new(500, "权限策略校验失败"))?;
            if !ok {
                return Err(CommandError::new(
                    403,
                    format!("当前用户没有该操作权限: {}", p.key()),
                ));
            }
            return Ok(true);
        }
        let m = cmd.meta();
        if !cctx.auth_enabled
            || (cctx.guest_read_enabled
                && m.mode == MODE_READ
                && rbac.is_guest_read_allowed(&m.permission.method, &m.permission.path))
        {
            return Ok(true);
        }
        Err(CommandError::new(401, "未登录或登录态已过期，请先登录"))
    }

    async fn resolve_active_user(&self, cctx: &CommandContext) -> CmdResult<Option<domain::User>> {
        let Some(ref rbac) = self.rbac else {
            return Ok(None);
        };
        if let Some(ref u) = cctx.user {
            let active = rbac.get_active_user(&u.id).await.map_err(|e| match e {
                ServiceError::Internal(m) => {
                    CommandError::new(503, format!("认证服务暂时不可用: {m}"))
                }
                _ => CommandError::new(401, "用户不存在、已禁用或登录态已失效"),
            })?;
            return Ok(Some(active));
        }
        Ok(None)
    }

    pub async fn authorized(&self, cctx: &CommandContext) -> CmdResult<Vec<Arc<dyn Command>>> {
        let active_user = self.resolve_active_user(cctx).await?;
        let mut out = Vec::with_capacity(self.order.len());
        for cmd in self.all() {
            match self.check_allowed(cmd.as_ref(), cctx, &active_user).await {
                Ok(true) => out.push(cmd),
                Err(e) if e.status_code == 500 => return Err(e),
                _ => {}
            }
        }
        Ok(out)
    }

    pub async fn require(
        &self,
        command_id: &str,
        cctx: &CommandContext,
    ) -> CmdResult<Arc<dyn Command>> {
        let cmd = self.get(command_id).ok_or_else(|| {
            CommandError::new(404, format!("暂不支持该命令: {}", command_id.trim()))
        })?;
        if cctx.source != SOURCE_WEB {
            let active_user = self.resolve_active_user(cctx).await?;
            let _ = self.check_allowed(cmd.as_ref(), cctx, &active_user).await?;
        }
        Ok(cmd)
    }

    pub async fn run(
        &self,
        command_id: &str,
        payload: &JsonMap,
        cctx: &CommandContext,
    ) -> CmdResult<CommandResult> {
        let cmd = self.require(command_id, cctx).await?;
        let expanded = expand_paths(payload);
        cmd.validate(cctx, &expanded).await?;
        cmd.execute(cctx, &expanded).await
    }

    pub async fn fields(
        &self,
        command_id: &str,
        values: &JsonMap,
        cctx: &CommandContext,
    ) -> CmdResult<(Arc<dyn Command>, Vec<FormField>)> {
        let cmd = self.require(command_id, cctx).await?;
        let expanded = expand_paths(values);
        let fields = cmd.fields(cctx, &expanded).await?;
        Ok((cmd, fields))
    }

    async fn resolve_form(
        &self,
        command_id: &str,
        values: &JsonMap,
        cctx: &CommandContext,
        unknown_prefix: &str,
    ) -> CmdResult<(Arc<dyn Command>, Vec<FormField>, JsonMap)> {
        let expanded = expand_paths(values);
        let (cmd, fields) = self.fields(command_id, &expanded, cctx).await?;
        if !unknown_prefix.is_empty() {
            let unknown = unknown_keys(&fields, &expanded);
            if !unknown.is_empty() {
                let fe: BTreeMap<String, String> = unknown
                    .iter()
                    .map(|k| (k.clone(), "不支持的字段".to_string()))
                    .collect();
                return Err(CommandError::field_error(
                    422,
                    format!("{unknown_prefix}{}", unknown.join("、")),
                    fe,
                ));
            }
        }
        Ok((cmd, fields, expanded))
    }

    pub async fn draft(
        &self,
        command_id: &str,
        values: &JsonMap,
        cctx: &CommandContext,
        precheck: bool,
    ) -> CmdResult<(FormSpec, BTreeMap<String, String>)> {
        let prefix = if precheck {
            "草稿包含不支持的字段："
        } else {
            ""
        };
        let (cmd, fields, expanded) = self.resolve_form(command_id, values, cctx, prefix).await?;
        if precheck {
            cmd.precheck(cctx, &expanded).await?;
        }
        let target = cmd.target_info(cctx, &expanded).await?;
        let m = cmd.meta();
        let spec = build_spec(
            or_str(&m.form_title, &m.label),
            or_str(&m.submit_label, "提交"),
            m.danger,
            fields.clone(),
            &expanded,
            target,
        );
        let mut errs = validate_form(&fields, &spec.values);
        if errs.is_empty() {
            errs = cmd.check(cctx, &spec.values).await?;
        }
        Ok((spec, errs))
    }

    pub async fn submit_form(
        &self,
        command_id: &str,
        values: &JsonMap,
        cctx: &CommandContext,
    ) -> CmdResult<(CommandResult, JsonMap)> {
        let (cmd, fields, expanded) = self
            .resolve_form(command_id, values, cctx, "提交数据包含不支持的字段：")
            .await?;
        cmd.precheck(cctx, &expanded).await?;
        let merged = fill_defaults(&fields, &expanded);
        let errs = validate_form(&fields, &merged);
        if !errs.is_empty() {
            return Err(CommandError::field_error(
                422,
                "表单校验未通过，请修正标红的字段",
                errs,
            ));
        }
        let cleaned = clean_values(&fields, &merged);
        let extra = cmd.check(cctx, &cleaned).await?;
        if !extra.is_empty() {
            return Err(CommandError::field_error(
                422,
                "表单校验未通过，请修正标红的字段",
                extra,
            ));
        }
        let payload = cmd.from_form(cctx, cleaned.clone()).await?;
        let res = self.run(command_id, &payload, cctx).await?;
        Ok((res, cleaned))
    }

    pub async fn catalog(
        &self,
        cctx: &CommandContext,
        domain_filter: &str,
        mode_filter: &str,
        keyword: &str,
        include_schema: bool,
    ) -> CmdResult<Vec<CatalogItem>> {
        let cmds = self.authorized(cctx).await?;
        let df = domain_filter.trim().to_ascii_lowercase();
        let mf = mode_filter.trim().to_ascii_lowercase();
        let kw = keyword.trim().to_ascii_lowercase();
        let mut scored: Vec<(usize, usize, CatalogItem)> = Vec::with_capacity(cmds.len());
        for (order_idx, cmd) in cmds.into_iter().enumerate() {
            let m = cmd.meta().normalized();
            if !df.is_empty() && m.domain.to_ascii_lowercase() != df {
                continue;
            }
            if !mf.is_empty() && m.mode.to_ascii_lowercase() != mf {
                continue;
            }
            let score = if kw.is_empty() {
                1
            } else {
                score_catalog_keyword(&m, &kw)
            };
            if score == 0 {
                continue;
            }
            let input_schema = if include_schema {
                Some(self.schema_for_command(cmd.as_ref(), cctx).await)
            } else {
                None
            };
            scored.push((
                score,
                order_idx,
                CatalogItem {
                    meta: m,
                    input_schema,
                },
            ));
        }
        if !kw.is_empty() {
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        }
        Ok(scored.into_iter().map(|(_, _, item)| item).collect())
    }

    pub async fn mcp_tools(&self, cctx: &CommandContext) -> CmdResult<Vec<MCPToolDefinition>> {
        let cmds = self.authorized(cctx).await?;
        let mut tools = Vec::with_capacity(cmds.len());
        for cmd in cmds {
            let m = cmd.meta();
            let mut desc = m.label.clone();
            if !m.summary.trim().is_empty() {
                desc.push_str(" - ");
                desc.push_str(m.summary.trim());
            }
            if m.danger {
                desc.push_str(" [高危不可逆操作，需人工二次确认]");
            }
            let schema = self.schema_for_command(cmd.as_ref(), cctx).await;
            tools.push(MCPToolDefinition {
                name: mcp_tool_name(&m.id),
                command_id: m.id.clone(),
                description: desc,
                input_schema: schema,
                annotations: MCPToolAnnotations {
                    title: m.label,
                    read_only_hint: m.mode == MODE_READ,
                    destructive_hint: m.danger,
                    idempotent_hint: m.mode == MODE_READ,
                    open_world_hint: false,
                },
            });
        }
        Ok(tools)
    }

    async fn schema_for_command(&self, cmd: &dyn Command, cctx: &CommandContext) -> Value {
        let m = cmd.meta();
        if let Some(schema) = m.read_schema {
            return schema;
        }
        if let Ok(fields) = cmd.fields(cctx, &JsonMap::new()).await {
            if !fields.is_empty() {
                return build_input_json_schema(&fields);
            }
        }
        json!({ "type": "object", "properties": {} })
    }
}

pub fn mcp_tool_name(id: &str) -> String {
    let replaced: String = id
        .trim()
        .chars()
        .map(|c| match c {
            '.' | '-' | '/' => '_',
            other => other,
        })
        .collect();
    format!("testx_{replaced}")
}

/// 面向中文自然语言与英文标识符的轻量关键词相关性打分：
/// 支持完整子串命中、多词分词命中与中文二元组（bigram）匹配。
fn score_catalog_keyword(m: &Meta, kw_lower: &str) -> usize {
    let id_l = m.id.to_ascii_lowercase();
    let label_l = m.label.to_ascii_lowercase();
    let summary_l = m.summary.to_ascii_lowercase();
    let kws_l = m.keywords.join(" ").to_ascii_lowercase();
    let hay = format!("{id_l} {label_l} {kws_l} {summary_l}");

    let mut score = 0usize;
    if id_l == kw_lower {
        score += 100;
    } else if id_l.contains(kw_lower) {
        score += 60;
    }
    if label_l.contains(kw_lower) {
        score += 50;
    }
    if kws_l.contains(kw_lower) {
        score += 40;
    }
    if summary_l.contains(kw_lower) {
        score += 20;
    }
    if score > 0 {
        return score;
    }

    // 拆分为英文词块与中文二元组，支持“查看机器截图”“编辑机器文件”等自然语言检索
    let mut tokens: Vec<String> = Vec::new();
    for part in
        kw_lower.split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | '、' | ';' | '/'))
    {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        tokens.push(p.to_string());
        let cjk: Vec<char> = p.chars().filter(|c| !c.is_ascii()).collect();
        if cjk.len() >= 2 {
            for win in cjk.windows(2) {
                tokens.push(win.iter().collect());
            }
        }
    }
    tokens.sort();
    tokens.dedup();
    for tok in tokens {
        if tok.chars().count() < 2 {
            continue;
        }
        if id_l.contains(&tok) {
            score += 15;
        } else if label_l.contains(&tok) || kws_l.contains(&tok) {
            score += 12;
        } else if hay.contains(&tok) {
            score += 6;
        }
    }
    score
}

// --- 公共错误映射与取值辅助 ---

pub(crate) fn map_service_error(
    err: ServiceError,
    not_found_msg: &str,
    conflict_msg: &str,
) -> CommandError {
    match err {
        ServiceError::NotFound(_) => CommandError::new(404, or_str(not_found_msg, "资源不存在")),
        ServiceError::Conflict(_) => {
            CommandError::new(409, or_str(conflict_msg, "资源已存在或发生冲突"))
        }
        ServiceError::CapabilityDisabled | ServiceError::Forbidden => {
            CommandError::new(403, err.to_string())
        }
        ServiceError::Unauthorized | ServiceError::UserDisabled => {
            CommandError::new(401, err.to_string())
        }
        ServiceError::Internal(m) => CommandError::new(500, m),
        other => CommandError::new(400, other.to_string()),
    }
}

pub(crate) fn or_str<'a>(v: &'a str, fb: &'a str) -> &'a str {
    if !v.is_empty() {
        v
    } else {
        fb
    }
}

pub(crate) fn nil_if_empty(s: &str) -> Option<Value> {
    if s.trim().is_empty() {
        None
    } else {
        Some(Value::String(s.to_string()))
    }
}

pub(crate) fn value_to_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

pub(crate) fn raw_str_val(m: &JsonMap, key: &str) -> String {
    m.get(key)
        .filter(|v| !v.is_null())
        .map(value_to_string)
        .unwrap_or_default()
}

pub(crate) fn str_val(m: &JsonMap, key: &str) -> String {
    raw_str_val(m, key).trim().to_string()
}

pub(crate) fn parse_bool_string(v: &Value) -> Option<bool> {
    let s = v.as_str()?;
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "是" | "开" => Some(true),
        "false" | "0" | "no" | "否" | "关" => Some(false),
        _ => None,
    }
}

pub(crate) fn bool_val(m: &JsonMap, key: &str, fb: bool) -> bool {
    let Some(v) = m.get(key) else {
        return fb;
    };
    if let Some(b) = v.as_bool() {
        return b;
    }
    parse_bool_string(v).unwrap_or(fb)
}

pub(crate) fn int_val(m: &JsonMap, key: &str, fb: i32) -> i32 {
    m.get(key)
        .and_then(parse_number)
        .map(|n| n as i32)
        .unwrap_or(fb)
}

pub(crate) fn str_slice_val(m: &JsonMap, key: &str) -> Vec<String> {
    let Some(Value::Array(arr)) = m.get(key) else {
        return Vec::new();
    };
    arr.iter()
        .filter(|it| !it.is_null())
        .map(value_to_string)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub(crate) fn require_fields(
    payload: &JsonMap,
    msg: &str,
    pairs: &[(&str, &str)],
) -> CmdResult<()> {
    let mut fe = BTreeMap::new();
    for (k, err_msg) in pairs {
        if str_val(payload, k).is_empty() {
            fe.insert((*k).to_string(), (*err_msg).to_string());
        }
    }
    if !fe.is_empty() {
        return Err(CommandError::field_error(422, msg, fe));
    }
    Ok(())
}

pub(crate) fn clip_text(s: &str, max_runes: usize) -> String {
    if max_runes == 0 {
        return s.to_string();
    }
    let mut chars = s.chars();
    let taken: String = chars.by_ref().take(max_runes).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        s.to_string()
    }
}

pub(crate) fn clamp_int(v: i32, min_v: i32, max_v: i32, fb: i32) -> i32 {
    if v < min_v {
        fb
    } else if v > max_v {
        max_v
    } else {
        v
    }
}

#[cfg(test)]
mod error_mapping_tests {
    use super::*;

    #[test]
    fn map_service_error_preserves_internal_500_not_400() {
        let err = map_service_error(ServiceError::Internal("postgres down".into()), "", "");
        assert_eq!(err.status_code, 500);
        let invalid = map_service_error(ServiceError::InvalidInput("bad field".into()), "", "");
        assert_eq!(invalid.status_code, 400);
        let nf = map_service_error(ServiceError::NotFound("missing".into()), "不存在", "");
        assert_eq!(nf.status_code, 404);
    }
}
