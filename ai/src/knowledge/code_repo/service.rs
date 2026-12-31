//! `KnowledgeService` 代码知识库核心业务方法（同步/索引、AI 引导管理与生成、目录浏览、多维代码检索与版本 Diff）。

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::domain::RequestIdentity;
use crate::knowledge::domain::*;
use crate::knowledge::{KbError, KbResult, KnowledgeService};

use super::git::{
    diff_commit_entries, diff_repo_refs, prepare_branch_snapshot, prune_unused_snapshots,
    snapshot_dir_for, GitCredentialPair, GitDiffResult,
};
use super::guide::{
    builtin_stack_navigation_hint, run_ai_guide_generation, sanitize_guide_slug,
};
use super::indexer::{
    build_or_update_code_index, compile_exclude_globs, kb_sqlite_path, kb_tantivy_dir,
};
use super::query::{
    query_api_links, query_callers, query_entries, query_files, query_hierarchy, query_overview,
    query_symbols, query_translations, query_tree_children, query_widgets, read_source_file,
    search_code_bm25, search_code_grep, CodeFileSummary, CodeSourceReadResult, CodeTreeEntry,
};

#[derive(Debug, Clone, Serialize)]
pub struct CodeGuideSummary {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub scope_path: String,
    pub source: String,
    pub commit_sha: String,
    pub updated_by: String,
    pub updated_at: chrono::DateTime<Utc>,
    pub line_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct CodeOverviewResponse {
    pub kb_id: String,
    pub kb_name: String,
    pub space_id: String,
    pub space_name: String,
    pub description: String,
    pub repo: KbCodeRepoRecord,
    pub overview_guide: Option<KbCodeGuideRecord>,
    pub guides: Vec<CodeGuideSummary>,
    pub builtin_stack_hint: String,
    /// 自上次生成 AI 引导以来在当前同步分支上发生变动的源码文件数（零 Token 确定性提示）。
    pub drift_changed_files: Option<usize>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CodeGuideUpsertInput {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub scope_path: String,
    pub content: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CodeGuideGenerateInput {
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub focus: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CodeSearchRequest {
    /// `bm25` | `grep` | `symbol` | `hierarchy` | `callers` | `api_links` | `widgets` | `entries` | `i18n`
    #[serde(default = "def_bm25_mode")]
    pub mode: String,
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub file_glob: Option<String>,
    #[serde(default)]
    pub is_regex: bool,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub context_lines: usize,
    #[serde(default)]
    pub limit: Option<usize>,
}

fn def_bm25_mode() -> String {
    "bm25".to_string()
}

#[derive(Debug, Clone, Deserialize)]
pub struct CodeDiffRequest {
    pub base_ref: String,
    #[serde(default)]
    pub head_ref: Option<String>,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default = "def_true_val")]
    pub include_patch: bool,
    #[serde(default)]
    pub max_patch_bytes: Option<usize>,
}

fn def_true_val() -> bool {
    true
}

impl KnowledgeService {
    async fn require_code_repo(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
        min_role: KbRole,
    ) -> KbResult<(KbBaseRecord, KbCodeRepoRecord, KbRole)> {
        let (base, role) = self.require_kb_role(id, kb_id, min_role).await?;
        if !base.kb_kind.is_code_repo() {
            return Err(KbError::BadRequest("目标知识库不是代码知识库".to_string()));
        }
        let repo = self
            .store
            .get_code_repo(kb_id)
            .await
            .map_err(KbError::from_store)?;
        Ok((base, repo, role))
    }

    async fn resolve_git_cred_for_repo(
        &self,
        repo_url: &str,
        git_credential_id: &str,
        linked_project_id: &str,
    ) -> Option<GitCredentialPair> {
        let client = self.core_client.as_ref()?;
        if self.internal_token.is_empty() {
            return None;
        }
        let val = client
            .resolve_git_credential(
                &self.internal_token,
                repo_url,
                git_credential_id,
                linked_project_id,
            )
            .await
            .ok()?;
        if val["found"].as_bool() == Some(true) {
            Some(GitCredentialPair {
                username: val["username"].as_str().unwrap_or("").to_string(),
                secret: val["secret"].as_str().unwrap_or("").to_string(),
            })
        } else {
            None
        }
    }

    // ---------------- Git 元信息辅助（分支查询 / 项目导入 / 凭据列表） ----------------

    pub async fn code_query_branches(
        &self,
        repo_url: &str,
        git_credential_id: &str,
        project_id: &str,
    ) -> KbResult<Value> {
        let client = self
            .core_client
            .as_ref()
            .ok_or_else(|| KbError::Internal("未配置 testx-ng 核心回调客户端".to_string()))?;
        client
            .query_git_branches(&self.internal_token, repo_url, git_credential_id, project_id)
            .await
            .map_err(|(_, msg)| KbError::BadRequest(msg))
    }

    pub async fn code_list_projects(&self) -> KbResult<Value> {
        let client = self
            .core_client
            .as_ref()
            .ok_or_else(|| KbError::Internal("未配置 testx-ng 核心回调客户端".to_string()))?;
        client
            .list_git_projects(&self.internal_token)
            .await
            .map_err(|(_, msg)| KbError::Internal(msg))
    }

    pub async fn code_list_git_credentials(&self) -> KbResult<Value> {
        let client = self
            .core_client
            .as_ref()
            .ok_or_else(|| KbError::Internal("未配置 testx-ng 核心回调客户端".to_string()))?;
        client
            .list_git_credentials(&self.internal_token)
            .await
            .map_err(|(_, msg)| KbError::Internal(msg))
    }

    // ---------------- 手动一键同步与增量/全量索引 ----------------

    pub async fn trigger_code_sync(
        self: &Arc<Self>,
        id: &RequestIdentity,
        kb_id: &str,
    ) -> KbResult<KbCodeRepoRecord> {
        let (_, mut repo, _) = self.require_code_repo(id, kb_id, KbRole::Admin).await?;
        if self.active_code_syncs.contains_key(kb_id) {
            return Err(KbError::Conflict("该代码知识库正在同步中，请稍候".to_string()));
        }
        let cancel = CancellationToken::new();
        self.active_code_syncs
            .insert(kb_id.to_string(), cancel.clone());

        repo.sync_status = "syncing".to_string();
        repo.sync_stage = "准备拉取代码".to_string();
        repo.sync_error.clear();
        let saved = self
            .store
            .upsert_code_repo(repo.clone())
            .await
            .map_err(KbError::from_store)?;

        let svc = Arc::clone(self);
        let kb_id_owned = kb_id.to_string();
        tokio::spawn(async move {
            svc.run_code_sync_job(kb_id_owned, cancel).await;
        });

        Ok(saved)
    }

    pub async fn cancel_code_sync(&self, id: &RequestIdentity, kb_id: &str) -> KbResult<()> {
        let (_, mut repo, _) = self.require_code_repo(id, kb_id, KbRole::Admin).await?;
        if let Some((_, tok)) = self.active_code_syncs.remove(kb_id) {
            tok.cancel();
        }
        if repo.sync_status == "syncing" {
            repo.sync_status = if repo.indexed_commit.is_empty() {
                "idle".to_string()
            } else {
                "ready".to_string()
            };
            repo.sync_stage = "已取消同步".to_string();
            let _ = self.store.upsert_code_repo(repo).await;
        }
        Ok(())
    }

    async fn run_code_sync_job(self: Arc<Self>, kb_id: String, cancel: CancellationToken) {
        let result = self.execute_code_sync_inner(&kb_id, &cancel).await;
        self.active_code_syncs.remove(&kb_id);
        match result {
            Ok(mut updated) => {
                updated.sync_status = "ready".to_string();
                updated.sync_stage = "同步与索引已完成".to_string();
                updated.sync_error.clear();
                updated.last_synced_at = Some(Utc::now());
                let _ = self.store.upsert_code_repo(updated.clone()).await;

                // 清理该仓库下不再被任何代码知识库引用的旧 Commit 快照
                if let Ok(all_repos) = self.store.list_code_repos().await {
                    let keep: HashSet<String> = all_repos
                        .into_iter()
                        .filter(|r| r.repo_key == updated.repo_key)
                        .flat_map(|r| [r.current_commit, r.indexed_commit])
                        .filter(|c| !c.is_empty())
                        .collect();
                    let root = self.repo_dir.clone();
                    let rk = updated.repo_key.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        prune_unused_snapshots(&root, &rk, &keep);
                    })
                    .await;
                }
            }
            Err(err_msg) => {
                if let Ok(mut repo) = self.store.get_code_repo(&kb_id).await {
                    if cancel.is_cancelled() {
                        repo.sync_status = if repo.indexed_commit.is_empty() {
                            "idle".to_string()
                        } else {
                            "ready".to_string()
                        };
                        repo.sync_stage = "已取消".to_string();
                    } else {
                        repo.sync_status = "failed".to_string();
                        repo.sync_stage = "同步失败".to_string();
                        repo.sync_error = err_msg;
                    }
                    let _ = self.store.upsert_code_repo(repo).await;
                }
            }
        }
    }

    async fn execute_code_sync_inner(
        &self,
        kb_id: &str,
        cancel: &CancellationToken,
    ) -> Result<KbCodeRepoRecord, String> {
        let mut repo = self
            .store
            .get_code_repo(kb_id)
            .await
            .map_err(|e| format!("读取代码仓库配置失败: {e}"))?;

        let cred = self
            .resolve_git_cred_for_repo(
                &repo.repo_url,
                &repo.git_credential_id,
                &repo.linked_project_id,
            )
            .await;

        let repo_dir = self.repo_dir.clone();
        let repo_url = repo.repo_url.clone();
        let branch = repo.branch.clone();
        let cancel_git = cancel.clone();
        let store_stage = Arc::clone(&self.store);
        let kb_id_stage = kb_id.to_string();
        let rt_handle = tokio::runtime::Handle::current();

        let prepared = tokio::task::spawn_blocking(move || {
            prepare_branch_snapshot(
                &repo_dir,
                &repo_url,
                &branch,
                cred.as_ref(),
                Some(&cancel_git),
                |stage| {
                    let st = Arc::clone(&store_stage);
                    let kid = kb_id_stage.clone();
                    let stage_s = stage.to_string();
                    rt_handle.spawn(async move {
                        if let Ok(mut r) = st.get_code_repo(&kid).await {
                            r.sync_stage = stage_s;
                            let _ = st.upsert_code_repo(r).await;
                        }
                    });
                },
            )
        })
        .await
        .map_err(|e| format!("Git 拉取任务异常退出: {e}"))??;

        let prev_commit = repo.indexed_commit.clone();
        repo.repo_key = prepared.repo_key.clone();
        repo.current_commit = prepared.commit.clone();
        repo.sync_stage = "构建静态结构与全文索引".to_string();
        let _ = self.store.upsert_code_repo(repo.clone()).await;

        // 若此前已有索引提交且本次提交发生变化，尝试获取文件 diff 走增量索引
        let changed_entries = if !prev_commit.is_empty() && prev_commit != prepared.commit {
            let rd = self.repo_dir.clone();
            let ru = repo.repo_url.clone();
            let old_c = prev_commit.clone();
            let new_c = prepared.commit.clone();
            tokio::task::spawn_blocking(move || diff_commit_entries(&rd, &ru, &old_c, &new_c).ok())
                .await
                .ok()
                .flatten()
        } else {
            None
        };

        let rd = self.repo_dir.clone();
        let kid = kb_id.to_string();
        let snap = prepared.snapshot_dir.clone();
        let commit = prepared.commit.clone();
        let subpath = repo.subpath.clone();
        let exclude_globs = repo.exclude_globs.clone();
        let cancel_idx = cancel.clone();
        let store_idx = Arc::clone(&self.store);
        let kid_idx = kb_id.to_string();
        let rt_idx = tokio::runtime::Handle::current();

        let stats = tokio::task::spawn_blocking(move || {
            build_or_update_code_index(
                &rd,
                &kid,
                &snap,
                &commit,
                &subpath,
                &exclude_globs,
                if prev_commit.is_empty() {
                    None
                } else {
                    Some(prev_commit.as_str())
                },
                changed_entries.as_deref(),
                Some(&cancel_idx),
                |stage| {
                    let st = Arc::clone(&store_idx);
                    let id2 = kid_idx.clone();
                    let s2 = stage.to_string();
                    rt_idx.spawn(async move {
                        if let Ok(mut r) = st.get_code_repo(&id2).await {
                            r.sync_stage = s2;
                            let _ = st.upsert_code_repo(r).await;
                        }
                    });
                },
            )
        })
        .await
        .map_err(|e| format!("索引构建任务异常退出: {e}"))??;

        repo.indexed_commit = prepared.commit;
        repo.index_stats = stats;
        Ok(repo)
    }

    // ---------------- 概览、引导文档管理与一键 AI 生成 ----------------

    pub async fn get_code_overview(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
    ) -> KbResult<CodeOverviewResponse> {
        let (base, repo, _) = self.require_code_repo(id, kb_id, KbRole::Viewer).await?;
        let space = self
            .store
            .get_space(&base.space_id)
            .await
            .map_err(KbError::from_store)?;
        let all_guides = self
            .store
            .list_code_guides(kb_id)
            .await
            .map_err(KbError::from_store)?;

        let overview_guide = all_guides.iter().find(|g| g.slug == "overview").cloned();
        let summaries: Vec<CodeGuideSummary> = all_guides
            .iter()
            .map(|g| CodeGuideSummary {
                id: g.id.clone(),
                slug: g.slug.clone(),
                title: g.title.clone(),
                scope_path: g.scope_path.clone(),
                source: g.source.clone(),
                commit_sha: g.commit_sha.clone(),
                updated_by: g.updated_by.clone(),
                updated_at: g.updated_at,
                line_count: g.content.lines().count(),
            })
            .collect();

        // 计算相对上次生成引导 Commit 的改动文件数（确定性零成本提示）
        let drift_changed_files = if !repo.guide_commit.is_empty()
            && !repo.indexed_commit.is_empty()
            && repo.guide_commit != repo.indexed_commit
        {
            let rd = self.repo_dir.clone();
            let ru = repo.repo_url.clone();
            let gc = repo.guide_commit.clone();
            let ic = repo.indexed_commit.clone();
            tokio::task::spawn_blocking(move || {
                diff_commit_entries(&rd, &ru, &gc, &ic).ok().map(|v| v.len())
            })
            .await
            .ok()
            .flatten()
        } else {
            None
        };

        let builtin_stack_hint = builtin_stack_navigation_hint(&repo.index_stats);
        Ok(CodeOverviewResponse {
            kb_id: base.id,
            kb_name: base.name,
            space_id: space.id,
            space_name: space.name,
            description: base.description,
            repo,
            overview_guide,
            guides: summaries,
            builtin_stack_hint,
            drift_changed_files,
        })
    }

    pub async fn get_code_guide(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
        slug: &str,
    ) -> KbResult<KbCodeGuideRecord> {
        self.require_code_repo(id, kb_id, KbRole::Viewer).await?;
        let clean = sanitize_guide_slug(slug);
        self.store
            .get_code_guide(kb_id, &clean)
            .await
            .map_err(KbError::from_store)
    }

    pub async fn upsert_code_guide(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
        slug: &str,
        input: CodeGuideUpsertInput,
    ) -> KbResult<KbCodeGuideRecord> {
        let (_, mut repo, _) = self.require_code_repo(id, kb_id, KbRole::Admin).await?;
        let clean_slug = sanitize_guide_slug(slug);
        let content = input.content.trim().to_string();
        if content.is_empty() {
            return Err(KbError::BadRequest("引导文档正文不能为空".to_string()));
        }
        let title = if input.title.trim().is_empty() {
            if clean_slug == "overview" {
                "仓库总导览".to_string()
            } else {
                clean_slug.clone()
            }
        } else {
            input.title.trim().chars().take(160).collect()
        };
        let now = Utc::now();
        let rec = KbCodeGuideRecord {
            id: Uuid::new_v4().to_string(),
            kb_id: kb_id.to_string(),
            slug: clean_slug.clone(),
            title,
            scope_path: normalize_subpath(&input.scope_path),
            content,
            source: "manual".to_string(),
            commit_sha: repo.indexed_commit.clone(),
            updated_by: id.username.clone(),
            created_at: now,
            updated_at: now,
        };
        let saved = self
            .store
            .upsert_code_guide(rec)
            .await
            .map_err(KbError::from_store)?;

        if clean_slug == "overview" {
            repo.guide_status = "ready".to_string();
            repo.guide_error.clear();
            repo.guide_commit = repo.indexed_commit.clone();
            repo.guide_updated_at = Some(now);
            let _ = self.store.upsert_code_repo(repo).await;
        }
        Ok(saved)
    }

    pub async fn delete_code_guide(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
        slug: &str,
    ) -> KbResult<()> {
        self.require_code_repo(id, kb_id, KbRole::Admin).await?;
        let clean = sanitize_guide_slug(slug);
        self.store
            .delete_code_guide(kb_id, &clean)
            .await
            .map_err(KbError::from_store)
    }

    pub async fn trigger_code_guide_generate(
        self: &Arc<Self>,
        id: &RequestIdentity,
        kb_id: &str,
        input: CodeGuideGenerateInput,
    ) -> KbResult<KbCodeRepoRecord> {
        let (base, mut repo, _) = self.require_code_repo(id, kb_id, KbRole::Admin).await?;
        if repo.indexed_commit.is_empty() {
            return Err(KbError::BadRequest("请先同步并索引代码仓库，再生成 AI 引导".to_string()));
        }
        if self.active_guide_jobs.contains_key(kb_id) {
            return Err(KbError::Conflict("该代码库正在生成 AI 引导，请稍候".to_string()));
        }
        let ai_store = self
            .ai_store
            .as_ref()
            .ok_or_else(|| KbError::Internal("未配置模型存储，无法运行 AI 引导生成".to_string()))?;

        // 选取模型：请求显式指定 > 知识库默认对话模型 > 工作台默认模型 > 首个启用的 chat 模型
        let kb_settings = self.store.get_settings().await.unwrap_or_default();
        let agent_cfg = ai_store.get_agent_config().await.unwrap_or_default();
        let requested_id = input
            .model_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                let s = kb_settings.chat_model_id.trim();
                (!s.is_empty()).then(|| s.to_string())
            })
            .or_else(|| {
                agent_cfg
                    .default_model_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            });

        let all_models = ai_store.list_models().await.unwrap_or_default();
        let model = requested_id
            .and_then(|mid| {
                all_models
                    .iter()
                    .find(|m| m.id == mid && m.is_enabled && m.model_type == "chat")
                    .cloned()
            })
            .or_else(|| {
                all_models
                    .into_iter()
                    .find(|m| m.is_enabled && m.model_type == "chat")
            })
            .ok_or_else(|| {
                KbError::BadRequest("未找到可用的对话模型，请先在「AI 配置 → 模型管理」中启用对话模型".to_string())
            })?;

        let snap_dir = snapshot_dir_for(&self.repo_dir, &repo.repo_key, &repo.indexed_commit);
        if !snap_dir.is_dir() {
            return Err(KbError::BadRequest("当前源码快照不可用，请先重新同步仓库".to_string()));
        }

        let focus = input.focus.unwrap_or_default().trim().to_string();
        let cancel = CancellationToken::new();
        self.active_guide_jobs
            .insert(kb_id.to_string(), cancel.clone());

        repo.guide_status = "generating".to_string();
        repo.guide_error.clear();
        repo.guide_model_id = model.id.clone();
        repo.guide_focus = focus.clone();
        let saved = self
            .store
            .upsert_code_repo(repo.clone())
            .await
            .map_err(KbError::from_store)?;

        let svc = Arc::clone(self);
        let kb_name = base.name;
        let ident = id.clone();
        tokio::spawn(async move {
            let res = run_ai_guide_generation(
                &kb_name,
                &repo,
                &svc.repo_dir,
                snap_dir,
                &model,
                &svc.gateway_base_url,
                &svc.internal_token,
                &ident,
                Arc::clone(&svc.store),
                &focus,
                cancel.clone(),
            )
            .await;
            svc.active_guide_jobs.remove(&repo.kb_id);
            if let Ok(mut latest) = svc.store.get_code_repo(&repo.kb_id).await {
                match res {
                    Ok(_) => {
                        latest.guide_status = "ready".to_string();
                        latest.guide_error.clear();
                        latest.guide_commit = latest.indexed_commit.clone();
                        latest.guide_updated_at = Some(Utc::now());
                    }
                    Err(err) => {
                        if cancel.is_cancelled() {
                            latest.guide_status = if latest.guide_commit.is_empty() {
                                "idle".to_string()
                            } else {
                                "ready".to_string()
                            };
                            latest.guide_error.clear();
                        } else {
                            latest.guide_status = "failed".to_string();
                            latest.guide_error = err;
                        }
                    }
                }
                let _ = svc.store.upsert_code_repo(latest).await;
            }
        });

        Ok(saved)
    }

    pub async fn cancel_code_guide_generate(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
    ) -> KbResult<()> {
        let (_, mut repo, _) = self.require_code_repo(id, kb_id, KbRole::Admin).await?;
        if let Some((_, tok)) = self.active_guide_jobs.remove(kb_id) {
            tok.cancel();
        }
        if repo.guide_status == "generating" {
            repo.guide_status = if repo.guide_commit.is_empty() {
                "idle".to_string()
            } else {
                "ready".to_string()
            };
            let _ = self.store.upsert_code_repo(repo).await;
        }
        Ok(())
    }

    // ---------------- 代码目录树、文件精读、多维检索与版本 Diff ----------------

    pub async fn code_list_tree(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
        dir_prefix: Option<&str>,
    ) -> KbResult<Vec<CodeTreeEntry>> {
        let (_, repo, _) = self.require_code_repo(id, kb_id, KbRole::Viewer).await?;
        if repo.indexed_commit.is_empty() {
            return Ok(Vec::new());
        }
        let idx_path = kb_sqlite_path(&self.repo_dir, kb_id);
        let prefix = dir_prefix.map(str::to_string);
        tokio::task::spawn_blocking(move || query_tree_children(&idx_path, prefix.as_deref()))
            .await
            .map_err(|e| KbError::Internal(e.to_string()))?
            .map_err(KbError::BadRequest)
    }

    pub async fn code_list_files(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
        keyword: Option<&str>,
        lang: Option<&str>,
        scope: Option<&str>,
        limit: usize,
    ) -> KbResult<(Vec<CodeFileSummary>, usize)> {
        let (_, repo, _) = self.require_code_repo(id, kb_id, KbRole::Viewer).await?;
        if repo.indexed_commit.is_empty() {
            return Ok((Vec::new(), 0));
        }
        let idx_path = kb_sqlite_path(&self.repo_dir, kb_id);
        let kw = keyword.map(str::to_string);
        let lg = lang.map(str::to_string);
        let sc = scope.map(str::to_string);
        tokio::task::spawn_blocking(move || {
            query_files(&idx_path, kw.as_deref(), lg.as_deref(), sc.as_deref(), limit)
        })
        .await
        .map_err(|e| KbError::Internal(e.to_string()))?
        .map_err(KbError::BadRequest)
    }

    pub async fn code_read_file(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
        rel_path: &str,
        start_line: usize,
        end_line: Option<usize>,
        max_lines: usize,
    ) -> KbResult<CodeSourceReadResult> {
        let (_, repo, _) = self.require_code_repo(id, kb_id, KbRole::Viewer).await?;
        if repo.indexed_commit.is_empty() {
            return Err(KbError::BadRequest("代码仓库尚未同步，暂无源码可读".to_string()));
        }
        let clean_rel = normalize_subpath(rel_path);
        if clean_rel.is_empty() {
            return Err(KbError::BadRequest("源码文件路径不能为空".to_string()));
        }
        let clean_sub = normalize_subpath(&repo.subpath);
        if !clean_sub.is_empty()
            && clean_rel != clean_sub
            && !clean_rel.starts_with(&format!("{clean_sub}/"))
        {
            return Err(KbError::BadRequest(format!(
                "源码路径 `{clean_rel}` 超出当前代码知识库限定的子目录 `{clean_sub}`"
            )));
        }
        let excludes = compile_exclude_globs(&repo.exclude_globs);
        if excludes.is_match(&clean_rel) {
            return Err(KbError::BadRequest(format!(
                "源码路径 `{clean_rel}` 命中当前代码知识库的排除规则"
            )));
        }
        let snap = snapshot_dir_for(&self.repo_dir, &repo.repo_key, &repo.indexed_commit);
        let idx = kb_sqlite_path(&self.repo_dir, kb_id);
        let rp = clean_rel;
        tokio::task::spawn_blocking(move || {
            read_source_file(&snap, &idx, &rp, start_line, end_line, max_lines)
        })
        .await
        .map_err(|e| KbError::Internal(e.to_string()))?
        .map_err(KbError::BadRequest)
    }

    /// 批量按 `(kb_id, path, line_start, line_end)` 校验权限并补全源码证据对象，
    /// 供 `get_session_detail` 在上下文压缩或子 Agent 总结后仍保持 `#evidence:code:...` 可点击。
    pub async fn resolve_code_evidence_refs(
        &self,
        id: &RequestIdentity,
        refs: &[(String, String, usize, usize)],
    ) -> std::collections::HashMap<String, Value> {
        let mut out = std::collections::HashMap::new();
        let mut space_cache: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        for (kb_id, raw_path, ls, le) in refs.iter().take(64) {
            let Ok((base, repo, _)) = self.require_code_repo(id, kb_id, KbRole::Viewer).await else {
                continue;
            };
            if repo.indexed_commit.is_empty() {
                continue;
            }
            let clean_path = normalize_subpath(raw_path);
            if clean_path.is_empty() {
                continue;
            }
            let clean_sub = normalize_subpath(&repo.subpath);
            if !clean_sub.is_empty()
                && clean_path != clean_sub
                && !clean_path.starts_with(&format!("{clean_sub}/"))
            {
                continue;
            }
            if compile_exclude_globs(&repo.exclude_globs).is_match(&clean_path) {
                continue;
            }
            let snap = snapshot_dir_for(&self.repo_dir, &repo.repo_key, &repo.indexed_commit);
            if !snap.join(&clean_path).is_file() {
                continue;
            }
            let space_name = if let Some(cached) = space_cache.get(&base.space_id) {
                cached.clone()
            } else {
                let sname = self
                    .store
                    .get_space(&base.space_id)
                    .await
                    .map(|s| s.name)
                    .unwrap_or_default();
                space_cache.insert(base.space_id.clone(), sname.clone());
                sname
            };
            let start = (*ls).max(1);
            let end = (*le).max(start);
            let ref_id = make_code_evidence_ref(kb_id, &clean_path, start, end);
            let file_name = clean_path
                .rsplit('/')
                .next()
                .unwrap_or(&clean_path)
                .to_string();
            out.insert(
                ref_id.clone(),
                json!({
                    "ref": ref_id,
                    "doc_id": format!("code:{kb_id}:{clean_path}"),
                    "kb_id": kb_id,
                    "space_id": base.space_id,
                    "space_name": space_name,
                    "kb_name": base.name,
                    "file_name": file_name,
                    "relative_path": clean_path,
                    "chunk_id": format!("L{start}-L{end}"),
                    "chunk_index": start as i32,
                    "heading_path": format!("L{start}-L{end}"),
                    "page_no": end as i32,
                    "char_start": start as i32,
                    "char_end": end as i32,
                    "score": 1.0,
                    "snippet": "",
                    "asset_ids": [],
                }),
            );
        }
        out
    }

    pub async fn code_search(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
        req: CodeSearchRequest,
    ) -> KbResult<Value> {
        let (_, repo, _) = self.require_code_repo(id, kb_id, KbRole::Viewer).await?;
        if repo.indexed_commit.is_empty() {
            return Err(KbError::BadRequest("代码仓库尚未同步，请先点击同步代码".to_string()));
        }
        let idx_path = kb_sqlite_path(&self.repo_dir, kb_id);
        let tantivy_dir = kb_tantivy_dir(&self.repo_dir, kb_id);
        let snap_dir = snapshot_dir_for(&self.repo_dir, &repo.repo_key, &repo.indexed_commit);
        let subpath = repo.subpath.clone();
        let exclude_globs = repo.exclude_globs.clone();
        let limit = req.limit.unwrap_or(30).clamp(1, 200);
        let mode = req.mode.trim().to_ascii_lowercase();

        tokio::task::spawn_blocking(move || -> Result<Value, String> {
            match mode.as_str() {
                "bm25" => {
                    let hits = search_code_bm25(
                        &tantivy_dir,
                        &req.query,
                        req.scope.as_deref(),
                        req.lang.as_deref(),
                        limit,
                    )?;
                    Ok(json!({ "mode": "bm25", "hits": hits }))
                }
                "grep" | "regex" => {
                    let (matches, truncated) = search_code_grep(
                        &snap_dir,
                        &idx_path,
                        &subpath,
                        &exclude_globs,
                        &req.query,
                        req.is_regex || mode == "regex",
                        req.case_sensitive,
                        req.scope.as_deref(),
                        req.file_glob.as_deref(),
                        req.context_lines,
                        limit,
                    )?;
                    Ok(json!({ "mode": "grep", "truncated": truncated, "matches": matches }))
                }
                "symbol" | "definition" => {
                    let hits = query_symbols(
                        &idx_path,
                        &req.query,
                        req.kind.as_deref(),
                        req.scope.as_deref(),
                        limit,
                    )?;
                    Ok(json!({ "mode": "symbol", "hits": hits }))
                }
                "hierarchy" => {
                    let res = query_hierarchy(&idx_path, &req.query)?;
                    Ok(json!({ "mode": "hierarchy", "hierarchy": res }))
                }
                "callers" => {
                    let hits = query_callers(&idx_path, &req.query, req.scope.as_deref(), limit)?;
                    Ok(json!({ "mode": "callers", "hits": hits }))
                }
                "api_links" => {
                    let res = query_api_links(
                        &idx_path,
                        req.scope.as_deref(),
                        if req.query.trim().is_empty() {
                            None
                        } else {
                            Some(req.query.as_str())
                        },
                        limit,
                    )?;
                    Ok(json!({ "mode": "api_links", "result": res }))
                }
                "widgets" => {
                    let hits = query_widgets(
                        &idx_path,
                        req.owner.as_deref(),
                        req.scope.as_deref(),
                        if req.query.trim().is_empty() {
                            None
                        } else {
                            Some(req.query.as_str())
                        },
                        limit,
                    )?;
                    Ok(json!({ "mode": "widgets", "hits": hits }))
                }
                "entries" => {
                    let hits = query_entries(
                        &idx_path,
                        req.scope.as_deref(),
                        req.category.as_deref(),
                        if req.query.trim().is_empty() {
                            None
                        } else {
                            Some(req.query.as_str())
                        },
                        limit,
                    )?;
                    Ok(json!({ "mode": "entries", "hits": hits }))
                }
                "i18n" | "translations" => {
                    let hits = query_translations(&idx_path, &req.query, limit)?;
                    Ok(json!({ "mode": "i18n", "hits": hits }))
                }
                "overview" => {
                    let res = query_overview(&idx_path, req.scope.as_deref())?;
                    Ok(json!({ "mode": "overview", "overview": res }))
                }
                other => Err(format!("不支持的代码查询模式 `{other}`")),
            }
        })
        .await
        .map_err(|e| KbError::Internal(e.to_string()))?
        .map_err(KbError::BadRequest)
    }

    pub async fn code_diff(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
        req: CodeDiffRequest,
    ) -> KbResult<GitDiffResult> {
        let (_, repo, _) = self.require_code_repo(id, kb_id, KbRole::Viewer).await?;
        let head_ref = req
            .head_ref
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if !repo.indexed_commit.is_empty() {
                    repo.indexed_commit.clone()
                } else {
                    repo.branch.clone()
                }
            });
        let cred = self
            .resolve_git_cred_for_repo(
                &repo.repo_url,
                &repo.git_credential_id,
                &repo.linked_project_id,
            )
            .await;

        let rd = self.repo_dir.clone();
        let ru = repo.repo_url.clone();
        let base_ref = req.base_ref;
        let clean_sub = normalize_subpath(&repo.subpath);
        let paths: Vec<String> = if clean_sub.is_empty() {
            req.paths
        } else if req.paths.is_empty() {
            vec![clean_sub]
        } else {
            let mut scoped = Vec::new();
            for raw_p in req.paths {
                let p = normalize_subpath(&raw_p);
                if p.is_empty() {
                    continue;
                }
                if p == clean_sub || p.starts_with(&format!("{clean_sub}/")) {
                    scoped.push(p);
                } else {
                    return Err(KbError::BadRequest(format!(
                        "对比路径 `{p}` 超出当前代码知识库限定的子目录 `{clean_sub}`"
                    )));
                }
            }
            if scoped.is_empty() {
                vec![clean_sub]
            } else {
                scoped
            }
        };
        let include_patch = req.include_patch;
        let max_bytes = req.max_patch_bytes.unwrap_or(64_000);

        tokio::task::spawn_blocking(move || {
            diff_repo_refs(
                &rd,
                &ru,
                &base_ref,
                &head_ref,
                cred.as_ref(),
                &paths,
                include_patch,
                max_bytes,
            )
        })
        .await
        .map_err(|e| KbError::Internal(e.to_string()))?
        .map_err(KbError::BadRequest)
    }
}
