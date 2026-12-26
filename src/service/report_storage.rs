use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};
use tokio_util::sync::CancellationToken;
use tracing::info;
use utoipa::ToSchema;
use zip::ZipArchive;

use crate::service::{ServiceError, ServiceResult};

fn report_type_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z0-9][a-z0-9_-]{0,31}$").unwrap())
}

/// 描述托管报告的扩展类型与入口页（默认 allure，预留 playwright/html/junit 等其他报告托管）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ReportUploadOptions {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub report_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub entry_file: String,
}

/// 记录托管报告元数据（落盘至 reports/{task_id}/.testx-report.json）。
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReportArchiveMeta {
    pub report_type: String,
    pub entry_file: String,
    pub entry_url: String,
    pub file_count: i32,
    pub uploaded_at: DateTime<Utc>,
}

/// 抽象可插拔测试报告托管存储（默认本地卷，支持多类型静态报告托管）。
pub trait ReportStorage: Send + Sync {
    fn save_report_archive(&self, task_id: &str, zip_bytes: &[u8]) -> ServiceResult<(String, i32)>;
    fn save_report_archive_with_options(
        &self,
        task_id: &str,
        zip_bytes: &[u8],
        opts: ReportUploadOptions,
    ) -> ServiceResult<ReportArchiveMeta>;
    fn report_dir(&self) -> &str;
    fn cleanup_expired(&self, ttl: Duration) -> ServiceResult<i32>;
}

/// 将聚合后的 Allure / Playwright HTML 报告解压托管至本地卷，通过 `/reports/{task_id}/` 直接在线访问。
pub struct LocalReportStorage {
    root_dir: String,
    shard_dir: String,
    public_base_url: String,
}

impl LocalReportStorage {
    pub fn new(root_dir: &str, shard_dir: &str, public_base_url: &str) -> Self {
        let root = if root_dir.trim().is_empty() {
            PathBuf::from(".")
                .join("data")
                .join("reports")
                .to_string_lossy()
                .into_owned()
        } else {
            root_dir.to_string()
        };
        let _ = fs::create_dir_all(&root);
        Self {
            root_dir: root,
            shard_dir: shard_dir.to_string(),
            public_base_url: public_base_url.trim_end_matches('/').to_string(),
        }
    }

    /// 启动后台每小时清理循环，自动释放过期报告与分片磁盘占用。
    pub async fn run_ttl_cleaner(self: Arc<Self>, cancel: CancellationToken, ttl_days: i32) {
        if ttl_days <= 0 {
            return;
        }
        let ttl = Duration::from_secs(ttl_days as u64 * 24 * 3600);
        let mut ticker = tokio::time::interval(Duration::from_secs(3600));
        ticker.tick().await;
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = ticker.tick() => {
                    if let Ok(removed) = self.cleanup_expired(ttl) {
                        if removed > 0 {
                            info!(removed, ttl_days, "已按 TTL 清理过期报告与分片目录");
                        }
                    }
                }
            }
        }
    }
}

impl ReportStorage for LocalReportStorage {
    fn save_report_archive(&self, task_id: &str, zip_bytes: &[u8]) -> ServiceResult<(String, i32)> {
        let meta = self.save_report_archive_with_options(
            task_id,
            zip_bytes,
            ReportUploadOptions {
                report_type: "allure".to_string(),
                entry_file: String::new(),
            },
        )?;
        Ok((meta.entry_url, meta.file_count))
    }

    fn save_report_archive_with_options(
        &self,
        task_id: &str,
        zip_bytes: &[u8],
        opts: ReportUploadOptions,
    ) -> ServiceResult<ReportArchiveMeta> {
        let safe_id = task_id.trim();
        if safe_id.is_empty()
            || safe_id.contains('/')
            || safe_id.contains('\\')
            || safe_id.contains("..")
        {
            return Err(ServiceError::InvalidInput("非法的 task_id".to_string()));
        }

        let mut report_type = opts.report_type.trim().to_ascii_lowercase();
        if report_type.is_empty() {
            report_type = "allure".to_string();
        }
        if !report_type_re().is_match(&report_type) {
            return Err(ServiceError::InvalidInput(format!(
                "非法的 report_type: {:?}",
                opts.report_type
            )));
        }

        let custom_entry = sanitize_relative_slash_path(&opts.entry_file);

        let mut archive = ZipArchive::new(Cursor::new(zip_bytes))
            .map_err(|e| ServiceError::InvalidInput(format!("无效的报告 ZIP 归档: {e}")))?;

        let dest_dir = PathBuf::from(&self.root_dir).join(safe_id);
        let _ = fs::remove_dir_all(&dest_dir);
        fs::create_dir_all(&dest_dir)
            .map_err(|e| ServiceError::Internal(format!("创建报告目录失败: {e}")))?;

        let mut file_count: i32 = 0;
        let mut total_bytes: u64 = 0;
        const MAX_EXTRACTED_BYTES: u64 = 512 * 1024 * 1024; // 512MB 防 zip bomb
        let mut has_root_index = false;
        let mut has_custom_entry = false;
        let mut first_html = String::new();

        for idx in 0..archive.len() {
            let mut file = archive
                .by_index(idx)
                .map_err(|e| ServiceError::InvalidInput(format!("读取 ZIP 条目失败: {e}")))?;
            if file.is_dir() {
                continue;
            }
            let Some(enclosed) = file.enclosed_name().map(|p| p.to_path_buf()) else {
                continue;
            };
            if enclosed.is_absolute()
                || enclosed.components().any(|c| {
                    matches!(
                        c,
                        Component::ParentDir | Component::RootDir | Component::Prefix(_)
                    )
                })
            {
                continue;
            }

            let target_path = dest_dir.join(&enclosed);
            if let Some(parent) = target_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| ServiceError::Internal(format!("创建报告子目录失败: {e}")))?;
            }
            let mut out = fs::File::create(&target_path)
                .map_err(|e| ServiceError::Internal(format!("写入报告文件失败: {e}")))?;

            let remaining = MAX_EXTRACTED_BYTES.saturating_sub(total_bytes) + 1;
            let mut limited = (&mut file).take(remaining);
            let written = std::io::copy(&mut limited, &mut out)
                .map_err(|e| ServiceError::Internal(format!("解压报告文件失败: {e}")))?;
            total_bytes += written;
            if total_bytes > MAX_EXTRACTED_BYTES {
                let _ = fs::remove_dir_all(&dest_dir);
                return Err(ServiceError::InvalidInput(
                    "报告解压体积超过 512MB 安全上限".to_string(),
                ));
            }
            file_count += 1;

            let slash_rel = path_to_slash(&enclosed);
            if !custom_entry.is_empty() && slash_rel.eq_ignore_ascii_case(&custom_entry) {
                has_custom_entry = true;
            }
            if slash_rel.eq_ignore_ascii_case("index.html") {
                has_root_index = true;
            } else if first_html.is_empty() && slash_rel.to_ascii_lowercase().ends_with(".html") {
                first_html = slash_rel;
            }
        }

        if file_count == 0 {
            let _ = fs::remove_dir_all(&dest_dir);
            return Err(ServiceError::InvalidInput(
                "报告压缩包内无有效文件".to_string(),
            ));
        }

        let entry_file = if has_custom_entry {
            custom_entry
        } else if !has_root_index && !first_html.is_empty() {
            first_html
        } else {
            "index.html".to_string()
        };
        let entry_path = format!("/reports/{safe_id}/{entry_file}");
        let entry_url = if self.public_base_url.is_empty() {
            entry_path
        } else {
            format!("{}{}", self.public_base_url, entry_path)
        };
        let meta = ReportArchiveMeta {
            report_type,
            entry_file,
            entry_url,
            file_count,
            uploaded_at: Utc::now(),
        };
        if let Ok(raw_meta) = serde_json::to_vec_pretty(&meta) {
            let _ = fs::write(dest_dir.join(".testx-report.json"), raw_meta);
        }
        Ok(meta)
    }

    fn report_dir(&self) -> &str {
        &self.root_dir
    }

    fn cleanup_expired(&self, ttl: Duration) -> ServiceResult<i32> {
        if ttl.is_zero() {
            return Ok(0);
        }
        let cutoff = SystemTime::now()
            .checked_sub(ttl)
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let mut removed = 0;
        for base in [&self.root_dir, &self.shard_dir] {
            if base.trim().is_empty() {
                continue;
            }
            let Ok(entries) = fs::read_dir(base) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                let Ok(modified) = meta.modified() else {
                    continue;
                };
                if modified < cutoff {
                    let path = entry.path();
                    let ok = if path.is_dir() {
                        fs::remove_dir_all(&path).is_ok()
                    } else {
                        fs::remove_file(&path).is_ok()
                    };
                    if ok {
                        removed += 1;
                    }
                }
            }
        }
        Ok(removed)
    }
}

fn sanitize_relative_slash_path(raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    let mut parts = Vec::new();
    for seg in trimmed.split('/') {
        let s = seg.trim();
        if s.is_empty() || s == "." {
            continue;
        }
        if s == ".." {
            return String::new();
        }
        parts.push(s);
    }
    parts.join("/")
}

fn path_to_slash(p: &Path) -> String {
    p.components()
        .filter_map(|c| match c {
            Component::Normal(os) => Some(os.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}
