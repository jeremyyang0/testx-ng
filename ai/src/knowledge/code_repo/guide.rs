//! 代码知识库轻量级 AI 引导（Repo Guide）生成器：
//! - 复用 `testx-ai` 进程内 `rpi-harness`，零 Docker 容器；
//! - 有界只读勘察（读取静态索引概览、构建文件、关键入口与模块结构），产出精简总导览 `overview`（≤ ~150 行）
//!   及超大仓按模块拆分的独立子导览；
//! - 保留管理员手工编辑的子导览与补充说明，支持取消与失败重跑。

use async_trait::async_trait;
use chrono::Utc;
use rpi_agent::events::{AgentEmitter, AgentEvent};
use rpi_agent::types::{AgentToolResult, TextContentOrImage, ToolResultPartial};
use rpi_agent::{AgentError, AgentTool};
use rpi_ai::types::{Content, TextContent, TextContentType, ThinkingLevel, Tool};
use rpi_harness::agent_harness::{AgentHarness, AgentLane, HarnessRunOutcome};
use rpi_harness::session::memory::{InMemorySessionStorage, SystemClock};
use rpi_harness::session::session::{DefaultIdGenerator, Session};
use rpi_harness::session::types::SessionMetadata;
use rpi_harness::types::{AgentHarnessOptions, HarnessTool, ToolReplay};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::domain::{AiModelRecord, AiSessionRecord, RequestIdentity};
use crate::knowledge::domain::{KbCodeGuideRecord, KbCodeIndexStats, KbCodeRepoRecord};
use crate::knowledge::store::KbStore;
use crate::workspace::{build_compaction_settings, build_gateway_provider, build_rpi_model};

use super::indexer::{kb_sqlite_path, kb_tantivy_dir};
use super::query::{
    query_api_links, query_entries, query_files, query_hierarchy, query_overview, query_symbols,
    query_translations, query_widgets, read_source_file, search_code_bm25, search_code_grep,
};

struct NoopEmitter;
impl AgentEmitter for NoopEmitter {
    fn emit(
        &self,
        _event: AgentEvent,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(async {})
    }
    fn try_emit(&self, _event: AgentEvent) {}
}

fn txt_res(text: String) -> AgentToolResult {
    AgentToolResult {
        content: vec![TextContentOrImage::Text(TextContent {
            kind: TextContentType,
            text,
            text_signature: None,
        })],
        details: json!({}),
        usage: None,
        added_tool_names: vec![],
        terminate: false,
    }
}

/// 根据静态索引语言统计自动生成的内置技术栈查码提示（零 LLM 成本，入库立即可用）。
pub fn builtin_stack_navigation_hint(stats: &KbCodeIndexStats) -> String {
    let mut hints = Vec::new();
    let has_cpp_qt = stats.languages.contains_key("cpp")
        || stats.languages.contains_key("qt_ui")
        || stats.languages.contains_key("qt_ts")
        || stats.languages.contains_key("qt_qml");
    let has_web = stats.languages.contains_key("tsx")
        || stats.languages.contains_key("ts")
        || stats.languages.contains_key("vue")
        || stats.languages.contains_key("jsx")
        || stats.languages.contains_key("js");
    let has_backend = stats.api_routes > 0
        || stats.languages.contains_key("python")
        || stats.languages.contains_key("rust")
        || stats.languages.contains_key("java")
        || stats.languages.contains_key("csharp");

    if has_cpp_qt {
        hints.push(
            "- **C++/Qt 桌面查码建议**：涉及中文界面/菜单/按钮时，优先用 `code_ui(mode=\"i18n\")` 查 `.ts` 翻译反定位英文源词与上下文类，再用 `code_ui(mode=\"entries\")` / `code_ui(mode=\"widgets\")` 定位顶层入口、QtitanRibbon/菜单与对话框控件参数边界；用 `code_symbol(mode=\"hierarchy\")` 区分顶层主窗口与 QDialog 内部控件，再沿 `connect` 信号槽与 `callers` 追业务逻辑。",
        );
    }
    if has_web {
        hints.push(
            "- **Web 前端查码建议**：优先用 `code_ui(mode=\"entries\")` / `code_ui(mode=\"widgets\")` 查页面路由、按钮与表单控件，用 `code_symbol(mode=\"api_links\")` 串联前端请求与后端接口定义。",
        );
    }
    if has_backend {
        hints.push(
            "- **后端服务查码建议**：查接口实现优先 `code_symbol(mode=\"api_links\")` 或按路由关键词 `code_search`；查符号定义与调用链优先 `code_symbol(mode=\"definition\"|\"callers\")`，避免盲目全仓 grep。",
        );
    }
    if hints.is_empty() {
        hints.push(
            "- **通用查码建议**：先根据顶层目录与语言分布缩小 `scope`，用 `code_search`（标识符/关键字或正则）与 `code_symbol` 定位目标文件，再用 `code_read` 精读关键行段。",
        );
    }
    hints.join("\n")
}

/// 规范化引导 slug（仅允许小写字母、数字、连字符和下划线）。
pub fn sanitize_guide_slug(raw: &str) -> String {
    let s: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = s.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "module".to_string()
    } else {
        trimmed.chars().take(80).collect()
    }
}

#[derive(Clone)]
struct GuideToolCtx {
    kb_id: String,
    commit: String,
    snapshot_dir: PathBuf,
    index_path: PathBuf,
    tantivy_dir: PathBuf,
    subpath: String,
    exclude_globs: Vec<String>,
    store: Arc<dyn KbStore>,
    saved_slugs: Arc<Mutex<Vec<String>>>,
}

struct GuideExploreTool {
    ctx: GuideToolCtx,
    schema: Tool,
}

impl GuideExploreTool {
    fn new(ctx: GuideToolCtx) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "repo_inspect".into(),
                description: "只读勘察代码仓库静态索引与源码：支持 action=overview|files|search|grep|symbol|hierarchy|entries|widgets|i18n|api_links|read。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["overview", "files", "search", "grep", "symbol", "hierarchy", "entries", "widgets", "i18n", "api_links", "read"]
                        },
                        "scope": { "type": "string", "description": "可选：子目录范围" },
                        "query": { "type": "string", "description": "搜索词、符号名、类名或关键词" },
                        "path": { "type": "string", "description": "action=read 时的文件相对路径" },
                        "start_line": { "type": "integer", "default": 1 },
                        "end_line": { "type": "integer" },
                        "limit": { "type": "integer", "default": 40 }
                    },
                    "required": ["action"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for GuideExploreTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "勘察代码仓库"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let action = params["action"].as_str().unwrap_or("").trim().to_string();
        let scope = params["scope"].as_str().map(str::to_string);
        let query = params["query"].as_str().unwrap_or("").to_string();
        let path = params["path"].as_str().unwrap_or("").to_string();
        let start_line = params["start_line"].as_u64().unwrap_or(1) as usize;
        let end_line = params["end_line"].as_u64().map(|v| v as usize);
        let limit = params["limit"].as_u64().unwrap_or(40).clamp(1, 100) as usize;
        let ctx = self.ctx.clone();

        let res_str = tokio::task::spawn_blocking(move || -> Result<String, String> {
            match action.as_str() {
                "overview" => {
                    let v = query_overview(&ctx.index_path, scope.as_deref())?;
                    Ok(serde_json::to_string_pretty(&v).unwrap_or_default())
                }
                "files" => {
                    let (items, total) = query_files(
                        &ctx.index_path,
                        if query.trim().is_empty() { None } else { Some(query.as_str()) },
                        None,
                        scope.as_deref(),
                        limit,
                    )?;
                    Ok(serde_json::to_string_pretty(&json!({ "total": total, "items": items })).unwrap_or_default())
                }
                "search" => {
                    let hits = search_code_bm25(&ctx.tantivy_dir, &query, scope.as_deref(), None, limit)?;
                    Ok(serde_json::to_string_pretty(&hits).unwrap_or_default())
                }
                "grep" => {
                    let (hits, truncated) = search_code_grep(
                        &ctx.snapshot_dir,
                        &ctx.index_path,
                        &ctx.subpath,
                        &ctx.exclude_globs,
                        &query,
                        false,
                        false,
                        scope.as_deref(),
                        None,
                        0,
                        limit,
                    )?;
                    Ok(serde_json::to_string_pretty(&json!({ "truncated": truncated, "matches": hits })).unwrap_or_default())
                }
                "symbol" => {
                    let hits = query_symbols(&ctx.index_path, &query, None, scope.as_deref(), limit)?;
                    Ok(serde_json::to_string_pretty(&hits).unwrap_or_default())
                }
                "hierarchy" => {
                    let v = query_hierarchy(&ctx.index_path, &query)?;
                    Ok(serde_json::to_string_pretty(&v).unwrap_or_default())
                }
                "entries" => {
                    let hits = query_entries(
                        &ctx.index_path,
                        scope.as_deref(),
                        None,
                        if query.trim().is_empty() { None } else { Some(query.as_str()) },
                        limit,
                    )?;
                    Ok(serde_json::to_string_pretty(&hits).unwrap_or_default())
                }
                "widgets" => {
                    let hits = query_widgets(
                        &ctx.index_path,
                        None,
                        scope.as_deref(),
                        if query.trim().is_empty() { None } else { Some(query.as_str()) },
                        limit,
                    )?;
                    Ok(serde_json::to_string_pretty(&hits).unwrap_or_default())
                }
                "i18n" => {
                    let hits = query_translations(&ctx.index_path, &query, limit)?;
                    Ok(serde_json::to_string_pretty(&hits).unwrap_or_default())
                }
                "api_links" => {
                    let v = query_api_links(
                        &ctx.index_path,
                        scope.as_deref(),
                        if query.trim().is_empty() { None } else { Some(query.as_str()) },
                        limit,
                    )?;
                    Ok(serde_json::to_string_pretty(&v).unwrap_or_default())
                }
                "read" => {
                    let r = read_source_file(
                        &ctx.snapshot_dir,
                        &ctx.index_path,
                        &path,
                        start_line,
                        end_line,
                        180,
                    )?;
                    Ok(format!(
                        "文件 `{}` ({}..{}/{})\n```\n{}\n```",
                        r.path, r.start_line, r.end_line, r.total_lines, r.content
                    ))
                }
                other => Err(format!("未知勘察动作 `{other}`")),
            }
        })
        .await
        .map_err(|e| AgentError::Tool(format!("勘察任务异常: {e}")))?
        .map_err(AgentError::Tool)?;

        let clipped: String = res_str.chars().take(14_000).collect();
        Ok(txt_res(clipped))
    }
}

struct GuideSaveTool {
    ctx: GuideToolCtx,
    schema: Tool,
}

impl GuideSaveTool {
    fn new(ctx: GuideToolCtx) -> Self {
        Self {
            ctx,
            schema: Tool {
                name: "guide_save".into(),
                description: "保存一份代码知识库 AI 引导文档：`slug=\"overview\"` 表示精简总导览（建议 ≤ 150 行），大仓库还可按核心模块保存独立子导览（如 `slug=\"cad-export\"`）。".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "slug": { "type": "string", "description": "文档标识：总导览固定填 \"overview\"；模块子导览填小写英文短标识（如 \"editor-core\"）" },
                        "title": { "type": "string", "description": "中文标题（如「仓库总导览」「导出模块导览」）" },
                        "scope_path": { "type": "string", "description": "对应目录路径（总导览留空，模块子导览填模块目录相对路径）" },
                        "content": { "type": "string", "description": "Markdown 正文（精炼、可操作、给出真实目录与查码配方）" }
                    },
                    "required": ["slug", "title", "content"]
                })
                .into(),
                constrained_sampling: None,
            },
        }
    }
}

#[async_trait]
impl AgentTool for GuideSaveTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "保存仓库引导文档"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let slug = sanitize_guide_slug(params["slug"].as_str().unwrap_or("overview"));
        let title = params["title"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(if slug == "overview" {
                "仓库总导览"
            } else {
                "模块导览"
            })
            .chars()
            .take(160)
            .collect::<String>();
        let scope_path = params["scope_path"]
            .as_str()
            .unwrap_or("")
            .trim()
            .replace('\\', "/")
            .trim_matches('/')
            .to_string();
        let content = params["content"].as_str().unwrap_or("").trim().to_string();
        if content.is_empty() {
            return Err(AgentError::Tool("引导正文不能为空".into()));
        }

        let now = Utc::now();
        let rec = KbCodeGuideRecord {
            id: Uuid::new_v4().to_string(),
            kb_id: self.ctx.kb_id.clone(),
            slug: slug.clone(),
            title: title.clone(),
            scope_path,
            content,
            source: "auto".to_string(),
            commit_sha: self.ctx.commit.clone(),
            updated_by: "ai-guide".to_string(),
            created_at: now,
            updated_at: now,
        };
        self.ctx
            .store
            .upsert_code_guide(rec)
            .await
            .map_err(|e| AgentError::Tool(format!("保存引导失败: {e}")))?;

        self.ctx
            .saved_slugs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(slug.clone());

        Ok(txt_res(format!("已保存引导文档 `{slug}`（{title}）。")))
    }
}

/// 在后台执行单次轻量有界 AI 勘察，生成精简总导览 `overview` 与（针对大仓的）核心模块子导览。
#[allow(clippy::too_many_arguments)]
pub async fn run_ai_guide_generation(
    kb_name: &str,
    repo: &KbCodeRepoRecord,
    repo_root: &PathBuf,
    snapshot_dir: PathBuf,
    model: &AiModelRecord,
    gateway_base_url: &str,
    internal_token: &str,
    ident: &RequestIdentity,
    kb_store: Arc<dyn KbStore>,
    focus: &str,
    cancel: CancellationToken,
) -> Result<Vec<String>, String> {
    let index_path = kb_sqlite_path(repo_root, &repo.kb_id);
    let tantivy_dir = kb_tantivy_dir(repo_root, &repo.kb_id);
    let overview_json = query_overview(&index_path, None)?;
    let existing_guides = kb_store.list_code_guides(&repo.kb_id).await.unwrap_or_default();
    let existing_manual_overview = existing_guides
        .iter()
        .find(|g| g.slug == "overview" && g.source == "manual")
        .map(|g| g.content.clone());
    let manual_subguides: Vec<String> = existing_guides
        .iter()
        .filter(|g| g.slug != "overview" && g.source == "manual")
        .map(|g| format!("- `{}` ({}): {}", g.slug, g.title, g.scope_path))
        .collect();

    // 清理旧的 auto 子导览，保留所有 manual 导览
    let _ = kb_store.delete_auto_code_guides(&repo.kb_id).await;

    let saved_slugs = Arc::new(Mutex::new(Vec::<String>::new()));
    let tool_ctx = GuideToolCtx {
        kb_id: repo.kb_id.clone(),
        commit: repo.indexed_commit.clone(),
        snapshot_dir,
        index_path,
        tantivy_dir,
        subpath: repo.subpath.clone(),
        exclude_globs: repo.exclude_globs.clone(),
        store: Arc::clone(&kb_store),
        saved_slugs: Arc::clone(&saved_slugs),
    };

    let system_prompt = format!(
        "你是代码知识库导览架构师。你的任务是对代码仓库「{}」做一次**轻量、精准、高信噪比**的只读勘察，为后续 AI「即用即查」编写导览手册。\n\
         核心原则：\n\
         1. **严禁做全量功能清单**：不要试图穷举所有函数或功能，只提炼「架构定位、核心目录/模块路由表、入口/自研宏/XML 配置的查找配方、中英文翻译/界面词反查线索、常见干扰项与避坑提示」；\n\
         2. **渐进式两层结构**：\n\
            - 必须调用 `guide_save(slug=\"overview\", ...)` 保存总导览，**严格控制在 150 行以内**，清晰紧凑；\n\
            - 若仓库规模较大（如文件数 > 300 或存在多个独立业务子模块），额外为 2~6 个核心业务模块分别调用 `guide_save(slug=\"<module-slug>\", scope_path=\"<目录>\", ...)` 生成精简模块子导览（每份 ≤ 100 行），并在总导览的模块路由表中标明对应 `slug`，供后续 AI 按需加载；中小型仓库只需保存 `overview` 即可；\n\
         3. **实证主义**：凡提到的目录路径、宏名、配置文件名、类基类或路由规则，必须先用 `repo_inspect` 抽样核实，严禁臆测；\n\
         4. **控制勘察步数**：最多进行 6~10 次精准抽样（读 README/构建文件、查顶层目录与入口样本、查 1~2 处框架登记代码）后即落盘保存并结束。",
        kb_name
    );

    let mut user_prompt = format!(
        "请为代码知识库「{}」（分支 `{}`，提交 `{}`）生成渐进式 AI 引导。\n\n## 静态索引概览\n```json\n{}\n```\n\n## 内置技术栈提示\n{}\n",
        kb_name,
        repo.branch,
        &repo.indexed_commit[..repo.indexed_commit.len().min(12)],
        serde_json::to_string_pretty(&overview_json).unwrap_or_default(),
        builtin_stack_navigation_hint(&repo.index_stats),
    );
    if !focus.trim().is_empty() {
        user_prompt.push_str(&format!("\n## 管理员指定的关注重点\n{}\n", focus.trim()));
    }
    if let Some(prev) = existing_manual_overview {
        let clipped: String = prev.chars().take(4000).collect();
        user_prompt.push_str(&format!(
            "\n## 管理员此前手工维护的总导览（请保留其中有价值的人工补充经验与业务提示）\n{}\n",
            clipped
        ));
    }
    if !manual_subguides.is_empty() {
        user_prompt.push_str(&format!(
            "\n## 已有人工维护的子导览（请勿覆盖这些 slug，可在总导览路由表中引用）\n{}\n",
            manual_subguides.join("\n")
        ));
    }
    user_prompt.push_str(
        "\n请先做少量关键抽样勘察，然后调用 `guide_save` 保存 `overview`（以及大仓可选的核心模块子导览），保存完成后简短总结即可。",
    );

    let rpi_model = build_rpi_model(model, gateway_base_url);
    let synthetic_session = AiSessionRecord {
        id: format!("kb-guide-{}", &repo.kb_id[..repo.kb_id.len().min(8)]),
        user_id: ident.user_id.clone(),
        username: ident.username.clone(),
        project_id: Some(repo.kb_id.clone()),
        parent_session_id: None,
        title: format!("生成代码导览: {kb_name}"),
        model_id: Some(model.id.clone()),
        thinking_level: "low".to_string(),
        permission_mode: "request_review".to_string(),
        target_machine_code: None,
        target_work_dir: None,
        is_archived: false,
        message_count: 0,
        last_seq: 0,
        share_token: None,
        shared_at: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let provider = build_gateway_provider(
        model,
        rpi_model.clone(),
        internal_token,
        ident,
        &synthetic_session,
        "low",
    )?;

    let harness_tools = vec![
        HarnessTool::new(Arc::new(GuideExploreTool::new(tool_ctx.clone())))
            .with_replay(ToolReplay::Safe),
        HarnessTool::new(Arc::new(GuideSaveTool::new(tool_ctx))).with_replay(ToolReplay::Never),
    ];
    let active_tool_names: Vec<String> = harness_tools
        .iter()
        .map(|t| t.tool.schema().name.clone())
        .collect();
    let rpi_session = Session::new(
        Arc::new(InMemorySessionStorage::new(
            SessionMetadata {
                id: synthetic_session.id.clone(),
                created_at: Utc::now().timestamp_millis(),
                parent_session_id: None,
            },
            Arc::new(SystemClock),
            Arc::new(DefaultIdGenerator::new()),
        )),
        None,
    );

    let opts = AgentHarnessOptions {
        compaction: build_compaction_settings(rpi_model.context_window),
        model: rpi_model,
        thinking_level: if model.supports_reasoning {
            ThinkingLevel::Low
        } else {
            ThinkingLevel::Off
        },
        system_prompt: Some(system_prompt),
        session: rpi_session,
        allow_existing_session: false,
        models: vec![provider],
        tools: harness_tools,
        active_tool_names,
        max_turns: Some(16),
        agent_emitter: Some(Arc::new(NoopEmitter)),
        ..Default::default()
    };

    let harness = AgentHarness::create(opts)
        .await
        .map_err(|e| format!("初始化 AI 引导生成引擎失败: {e}"))?;

    let run_fut = harness.prompt_text(&user_prompt, vec![]);
    let outcome = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            let _ = harness.abort().await;
            let _ = harness.close().await;
            return Err("AI 引导生成已取消".to_string());
        }
        res = tokio::time::timeout(Duration::from_secs(600), run_fut) => {
            match res {
                Ok(Ok(done)) => done.outcome,
                Ok(Err(e)) => {
                    let _ = harness.close().await;
                    return Err(format!("AI 引导生成异常: {e}"));
                }
                Err(_) => {
                    let _ = harness.abort().await;
                    let _ = harness.close().await;
                    return Err("AI 引导生成超时（超过 10 分钟）".to_string());
                }
            }
        }
    };
    let _ = harness.close().await;

    let mut slugs = saved_slugs
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    // 兜底：若模型未调用 guide_save("overview") 但返回了有效 Markdown 文本，自动保存为 overview
    if !slugs.iter().any(|s| s == "overview") {
        let fallback_text = match outcome {
            HarnessRunOutcome::Completed { final_message, .. }
            | HarnessRunOutcome::Aborted { final_message, .. } => final_message
                .content
                .iter()
                .filter_map(|c| match c {
                    Content::Text(t) => Some(t.text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
            HarnessRunOutcome::Failed { error, .. } => {
                return Err(format!("AI 引导生成失败: {}", error.message));
            }
            HarnessRunOutcome::Suspended { .. } => String::new(),
        };
        let trimmed = fallback_text.trim();
        if trimmed.is_empty() {
            return Err("AI 模型未产出有效的导览内容".to_string());
        }
        let now = Utc::now();
        let rec = KbCodeGuideRecord {
            id: Uuid::new_v4().to_string(),
            kb_id: repo.kb_id.clone(),
            slug: "overview".to_string(),
            title: "仓库总导览".to_string(),
            scope_path: String::new(),
            content: trimmed.to_string(),
            source: "auto".to_string(),
            commit_sha: repo.indexed_commit.clone(),
            updated_by: "ai-guide".to_string(),
            created_at: now,
            updated_at: now,
        };
        kb_store
            .upsert_code_guide(rec)
            .await
            .map_err(|e| format!("保存兜底总导览失败: {e}"))?;
        slugs.push("overview".to_string());
    }

    Ok(slugs)
}
