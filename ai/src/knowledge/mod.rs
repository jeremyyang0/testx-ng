//! TestX NG 原生知识库引擎（极简 WeKnora 内核，100% Rust 进程内实现）：
//! - `spaces_bases`：三层权限（Superuser > max(SpaceRole, BaseRole)）、空间/知识库/成员与目录树管理
//! - `documents`：文档上传、分页与目录汇总、流式预览、锚点/引文定位、表格与内嵌图片读取
//! - `ingestion`：异步解析 Worker 池、OCR、分块、Embedding 与重建索引
//! - `retrieval`：混合检索（pgvector + Tantivy BM25 → RRF → Rerank）与分块修订管理

pub mod bm25;
pub mod chunker;
pub mod code_repo;
mod documents;
pub mod domain;
pub mod httpapi;
mod ingestion;
pub mod parser;
mod retrieval;
mod spaces_bases;
pub mod store;

use chrono::Utc;
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::crypto::{decrypt_secret, encrypt_secret};
use crate::gateway::ModelGateway;
use crate::knowledge::bm25::TantivyBm25Index;
use crate::knowledge::domain::*;
use crate::knowledge::parser::{test_external_ocr_connection, OcrParserConfig};
use crate::knowledge::store::KbStore;
use crate::store::{AiStore, StoreError};
use crate::testx_client::TestXCoreClient;

pub const MAX_KB_FILE_BYTES: usize = 100 * 1024 * 1024;
const WORKER_CONCURRENCY: usize = 4;

#[derive(Debug, Clone, Serialize)]
pub struct KbContentSlice {
    pub kind: String,
    pub text: String,
    pub offset: usize,
    pub next_offset: usize,
    pub total: usize,
    pub has_more: bool,
    pub unit: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct KbChunkPage {
    pub items: Vec<KbChunkRecord>,
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
    pub has_more: bool,
}

#[derive(Debug, Clone)]
pub enum KbError {
    BadRequest(String),
    Forbidden(String),
    NotFound(String),
    Conflict(String),
    Internal(String),
}

impl KbError {
    pub fn from_store(e: StoreError) -> Self {
        match e {
            StoreError::NotFound => Self::NotFound("资源不存在".to_string()),
            StoreError::Conflict(m) => Self::Conflict(m),
            StoreError::Other(m) => Self::Internal(m),
        }
    }
}

impl std::fmt::Display for KbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadRequest(m)
            | Self::Forbidden(m)
            | Self::NotFound(m)
            | Self::Conflict(m)
            | Self::Internal(m) => write!(f, "{m}"),
        }
    }
}

pub type KbResult<T> = Result<T, KbError>;

#[derive(Debug, Deserialize)]
pub struct UpdateSettingsInput {
    #[serde(default)]
    pub embedding_model_id: String,
    #[serde(default)]
    pub rerank_model_id: String,
    #[serde(default)]
    pub vlm_model_id: String,
    #[serde(default)]
    pub summary_model_id: String,
    #[serde(default)]
    pub chat_model_id: String,
    #[serde(default)]
    pub default_config: KbDefaultConfig,
    #[serde(default)]
    pub ocr_parser_url: String,
    #[serde(default)]
    pub ocr_parser_token: Option<String>,
    #[serde(default)]
    pub clear_ocr_parser_token: bool,
    #[serde(default)]
    pub vlm_pdf_fallback_enabled: bool,
}

#[derive(Debug, Deserialize)]
pub struct CreateSpaceInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub retrieval_config: KbSpaceRetrievalConfig,
}

#[derive(Debug, Deserialize)]
pub struct UpdateSpaceInput {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub retrieval_config: Option<KbSpaceRetrievalConfig>,
}

#[derive(Debug, Deserialize)]
pub struct CreateBaseInput {
    pub space_id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub kb_kind: Option<KbKind>,
    #[serde(default)]
    pub code_repo: Option<KbCodeRepoConfigInput>,
    #[serde(default)]
    pub embedding_model_id: Option<String>,
    #[serde(default)]
    pub vlm_model_id: Option<String>,
    #[serde(default)]
    pub summary_model_id: Option<String>,
    #[serde(default)]
    pub config: Option<KbBaseConfig>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateBaseInput {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub code_repo: Option<KbCodeRepoConfigInput>,
    #[serde(default)]
    pub embedding_model_id: Option<String>,
    #[serde(default)]
    pub vlm_model_id: Option<String>,
    #[serde(default)]
    pub summary_model_id: Option<String>,
    #[serde(default)]
    pub config: Option<KbBaseConfig>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateChunkInput {
    pub content: String,
    #[serde(default)]
    pub change_note: String,
}

pub struct KnowledgeService {
    pub(in crate::knowledge) store: Arc<dyn KbStore>,
    pub(in crate::knowledge) gateway: Arc<ModelGateway>,
    pub(in crate::knowledge) bm25: Arc<TantivyBm25Index>,
    pub(in crate::knowledge) file_dir: PathBuf,
    pub(in crate::knowledge) repo_dir: PathBuf,
    pub(in crate::knowledge) secret_key: String,
    pub(in crate::knowledge) core_client: Option<TestXCoreClient>,
    pub(in crate::knowledge) internal_token: String,
    pub(in crate::knowledge) ai_store: Option<Arc<dyn AiStore>>,
    pub(in crate::knowledge) gateway_base_url: String,
    pub(in crate::knowledge) worker_sem: Arc<Semaphore>,
    pub(in crate::knowledge) active_jobs: DashMap<String, CancellationToken>,
    pub(in crate::knowledge) active_code_syncs: DashMap<String, CancellationToken>,
    pub(in crate::knowledge) active_guide_jobs: DashMap<String, CancellationToken>,
}

impl KnowledgeService {
    pub fn new(
        store: Arc<dyn KbStore>,
        gateway: Arc<ModelGateway>,
        bm25: Arc<TantivyBm25Index>,
        file_dir: impl Into<PathBuf>,
        secret_key: impl Into<String>,
    ) -> Self {
        let dir = file_dir.into();
        let repo_dir = dir.join("code_repos");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::create_dir_all(&repo_dir);
        Self {
            store,
            gateway,
            bm25,
            file_dir: dir,
            repo_dir,
            secret_key: secret_key.into(),
            core_client: None,
            internal_token: String::new(),
            ai_store: None,
            gateway_base_url: String::new(),
            worker_sem: Arc::new(Semaphore::new(WORKER_CONCURRENCY)),
            active_jobs: DashMap::new(),
            active_code_syncs: DashMap::new(),
            active_guide_jobs: DashMap::new(),
        }
    }

    /// 配置代码知识库运行时依赖（仓库缓存目录、回调 `testx-ng` Git 凭据/分支接口、以及 AI 引导生成所需模型存储）。
    pub fn with_code_repo_runtime(
        mut self,
        repo_dir: impl Into<PathBuf>,
        core_client: TestXCoreClient,
        internal_token: impl Into<String>,
        ai_store: Arc<dyn AiStore>,
        gateway_base_url: impl Into<String>,
    ) -> Self {
        let rdir = repo_dir.into();
        let _ = std::fs::create_dir_all(&rdir);
        self.repo_dir = rdir;
        self.core_client = Some(core_client);
        self.internal_token = internal_token.into();
        self.ai_store = Some(ai_store);
        self.gateway_base_url = gateway_base_url.into().trim_end_matches('/').to_string();
        self
    }

    pub fn repo_dir(&self) -> &PathBuf {
        &self.repo_dir
    }

    /// 启动自愈：若 Tantivy 目录为空且 PostgreSQL 中存在已启用的分块，自动后台全量重建 BM25 索引。
    pub async fn ensure_bm25_hydrated(self: &Arc<Self>) {
        if self.bm25.num_docs() > 0 {
            return;
        }
        match self.store.list_all_searchable_chunks().await {
            Ok(chunks) if !chunks.is_empty() => match self.bm25.rebuild_all(&chunks) {
                Ok(n) => tracing::info!(
                    indexed = n,
                    "已从 PostgreSQL 自愈重建知识库 Tantivy BM25 索引"
                ),
                Err(e) => tracing::warn!(error = %e, "自愈重建 Tantivy BM25 索引失败"),
            },
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "查询可索引分块以自愈 Tantivy 失败"),
        }
    }

    pub fn store(&self) -> &Arc<dyn KbStore> {
        &self.store
    }

    // ---------------- Platform Settings (Admin) ----------------

    pub async fn get_settings(&self) -> KbResult<KbPlatformSettings> {
        self.store.get_settings().await.map_err(KbError::from_store)
    }

    pub async fn save_settings(&self, input: UpdateSettingsInput) -> KbResult<KbPlatformSettings> {
        let existing = self
            .store
            .get_settings()
            .await
            .map_err(KbError::from_store)?;
        let (ct, nonce) = if input.clear_ocr_parser_token {
            (String::new(), String::new())
        } else if let Some(tok) = input
            .ocr_parser_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            encrypt_secret(&self.secret_key, tok)
                .map_err(|e| KbError::Internal(format!("加密 OCR Token 失败: {e}")))?
        } else {
            (
                existing.ocr_parser_token_ciphertext,
                existing.ocr_parser_token_nonce,
            )
        };

        let mut def_cfg = input.default_config;
        def_cfg.sanitize();
        let next = KbPlatformSettings {
            embedding_model_id: input.embedding_model_id.trim().to_string(),
            rerank_model_id: input.rerank_model_id.trim().to_string(),
            vlm_model_id: input.vlm_model_id.trim().to_string(),
            summary_model_id: input.summary_model_id.trim().to_string(),
            chat_model_id: input.chat_model_id.trim().to_string(),
            default_config: def_cfg,
            ocr_parser_url: input
                .ocr_parser_url
                .trim()
                .trim_end_matches('/')
                .to_string(),
            has_ocr_parser_token: !ct.is_empty(),
            ocr_parser_token_ciphertext: ct,
            ocr_parser_token_nonce: nonce,
            vlm_pdf_fallback_enabled: input.vlm_pdf_fallback_enabled,
            updated_at: Utc::now(),
        };
        self.store
            .save_settings(next)
            .await
            .map_err(KbError::from_store)
    }

    pub async fn test_ocr_connection(
        &self,
        url_override: Option<&str>,
        token_override: Option<&str>,
    ) -> KbResult<(u16, String)> {
        let settings = self
            .store
            .get_settings()
            .await
            .map_err(KbError::from_store)?;
        let url = url_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(settings.ocr_parser_url.as_str());
        let token = if let Some(t) = token_override.map(str::trim).filter(|s| !s.is_empty()) {
            t.to_string()
        } else if !settings.ocr_parser_token_ciphertext.is_empty() {
            decrypt_secret(
                &self.secret_key,
                &settings.ocr_parser_token_ciphertext,
                &settings.ocr_parser_token_nonce,
            )
            .unwrap_or_default()
        } else {
            String::new()
        };
        test_external_ocr_connection(url, &token)
            .await
            .map_err(KbError::BadRequest)
    }

    pub(in crate::knowledge) async fn load_ocr_config(&self) -> OcrParserConfig {
        let Ok(s) = self.store.get_settings().await else {
            return OcrParserConfig::default();
        };
        let token = if !s.ocr_parser_token_ciphertext.is_empty() {
            decrypt_secret(
                &self.secret_key,
                &s.ocr_parser_token_ciphertext,
                &s.ocr_parser_token_nonce,
            )
            .unwrap_or_default()
        } else {
            String::new()
        };
        OcrParserConfig {
            url: s.ocr_parser_url,
            token,
            vlm_pdf_fallback_enabled: s.vlm_pdf_fallback_enabled,
        }
    }

    // ---------------- Permissions Engine ----------------
}
