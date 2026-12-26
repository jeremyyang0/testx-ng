use chrono::Utc;
use md5::{Digest as Md5Digest, Md5};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::io::ReaderStream;
use tracing::{info, warn};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::domain;
use crate::service::is_safe_http_url;
use crate::store::Store;

const ALLURE_SHARD_KIND: &str = "allure_results";
const ENV_PROPS_PREFIX: &str = "client-env";
/// 默认聚合解压体积上限：8 GiB（可通过 `TESTX_ALLURE_MAX_EXTRACTED_MB` 调整，设为 `0` 表示不限制）。
const DEFAULT_MAX_MERGED_EXTRACTED_MB: u64 = 8192;
/// 默认推送外部 Allure 报告服务器超时：1800 秒（30 分钟，可通过 `TESTX_ALLURE_TIMEOUT_SECS` 调整，设为 `0` 表示不限时）。
const DEFAULT_ALLURE_SERVER_TIMEOUT_SECS: u64 = 1800;
const ZIP_STREAM_BUF_BYTES: usize = 256 * 1024;
const SINGLE_FILE_ZIP64_THRESHOLD: u64 = 0xFFFF_0000;

fn resolve_max_extracted_bytes() -> Option<u64> {
    let mb = match std::env::var("TESTX_ALLURE_MAX_EXTRACTED_MB") {
        Ok(raw) => match raw.trim().parse::<u64>() {
            Ok(0) => return None,
            Ok(v) => v.clamp(64, 1_048_576),
            Err(_) => DEFAULT_MAX_MERGED_EXTRACTED_MB,
        },
        Err(_) => DEFAULT_MAX_MERGED_EXTRACTED_MB,
    };
    Some(mb.saturating_mul(1024 * 1024))
}

fn resolve_allure_timeout() -> Option<Duration> {
    match std::env::var("TESTX_ALLURE_TIMEOUT_SECS") {
        Ok(raw) => match raw.trim().parse::<u64>() {
            Ok(0) => None,
            Ok(v) => Some(Duration::from_secs(v.clamp(30, 7200))),
            Err(_) => Some(Duration::from_secs(DEFAULT_ALLURE_SERVER_TIMEOUT_SECS)),
        },
        Err(_) => Some(Duration::from_secs(DEFAULT_ALLURE_SERVER_TIMEOUT_SECS)),
    }
}

fn is_precompressed_media(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp4"
            | "webm"
            | "mkv"
            | "avi"
            | "mov"
            | "m4v"
            | "flv"
            | "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "gif"
            | "zip"
            | "gz"
            | "bz2"
            | "xz"
            | "7z"
            | "zst"
            | "pdf"
            | "woff"
            | "woff2"
    )
}

/// 平台侧直接将分片聚合推送至 Allure 报告服务器的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllureServerOutcome {
    /// 未找到任何可聚合的 `allure_results` 分片文件，且无终态用例可补写。
    NoShards,
    /// 已成功聚合分片并由外部 Allure 报告服务器生成在线报告地址。
    Published {
        url: String,
        shard_count: usize,
        file_count: usize,
        synthetic_count: usize,
    },
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// 由 TestX NG 内核直接聚合任务下全部 `allure_results` 分片并上传至外部 Allure 报告服务器生成报告 URL。
///
/// 流程对齐 markrunner master / pytest-testx-aggregate-allure：
/// 1. 逐个流式读取任务下全部 `allure_results` 分片 ZIP 并安全解压合并至临时目录（避免全部分片常驻内存）；
/// 2. 合并各机上报的 `client-env-*.properties` 与 `environment.properties` 为标准 `environment.properties`；
/// 3. 对照任务终态 `task_cases`，为缺失原生 `*-result.json` 的用例自动补写合成 Allure 结果（如 `/settle` 定责的 `error` 用例）；
/// 4. 重新打包为单份 `<task_id>_results.zip`（对 MP4/WebM/PNG 等已压缩媒体使用 `Stored` 免二次压缩）；
/// 5. 流式上传 `POST <server>/api/result` 获取 `uuid`，再调用 `POST <server>/api/report` 生成并返回报告 `url`。
pub async fn aggregate_shards_to_allure_server(
    repo: &Arc<dyn Store>,
    task_id: &str,
    server_url: &str,
    server_version: &str,
) -> Result<AllureServerOutcome, String> {
    let base = server_url.trim().trim_end_matches('/').to_string();
    if base.is_empty() || !is_safe_http_url(&base) {
        return Err("Allure 报告服务器地址无效（需以 http:// 或 https:// 开头）".to_string());
    }

    let shards = repo
        .list_shards(task_id, ALLURE_SHARD_KIND)
        .await
        .map_err(|e| format!("查询分片列表失败: {e}"))?;
    let terminal_cases: Vec<domain::CaseResult> = repo
        .list_cases_by_task(task_id)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|c| is_backfillable_case_status(&c.status) && !c.case_key.trim().is_empty())
        .collect();

    if shards.is_empty() && terminal_cases.is_empty() {
        return Ok(AllureServerOutcome::NoShards);
    }

    let max_extracted_bytes = resolve_max_extracted_bytes();
    let timeout = resolve_allure_timeout();
    let safe_tid = sanitize_task_id(task_id);
    let work_root = std::env::temp_dir().join(format!(
        "testx-allure-agg-{}-{}",
        safe_tid,
        Uuid::new_v4().simple()
    ));
    let _guard = TempDirGuard(work_root.clone());
    let merged_dir = work_root.join("merged");
    tokio::fs::create_dir_all(&merged_dir)
        .await
        .map_err(|e| format!("创建临时聚合目录失败: {e}"))?;

    let shard_count = shards.len();
    let mut total_extracted_bytes: u64 = 0;
    let mut extracted_files: usize = 0;
    let mut env_props: BTreeMap<String, String> = BTreeMap::new();

    // 逐个分片读取并解压，解压完立刻释放单个分片缓冲，避免录屏大任务撑爆内存
    for meta in &shards {
        let (_, bytes) = repo
            .get_shard(task_id, &meta.shard_id)
            .await
            .map_err(|e| format!("读取分片 {} 失败: {e}", meta.shard_id))?;
        let shard_name = meta.shard_name.clone();
        let merged_clone = merged_dir.clone();
        let (shard_files, shard_bytes, shard_env) = tokio::task::spawn_blocking(move || {
            let mut local_bytes = total_extracted_bytes;
            let mut local_env = BTreeMap::new();
            let count = extract_shard_zip_into(
                &shard_name,
                bytes,
                &merged_clone,
                &mut local_bytes,
                max_extracted_bytes,
                &mut local_env,
            )?;
            Ok::<(usize, u64, BTreeMap<String, String>), String>((count, local_bytes, local_env))
        })
        .await
        .map_err(|e| format!("解压分片后台任务异常: {e}"))??;
        extracted_files += shard_files;
        total_extracted_bytes = shard_bytes;
        env_props.extend(shard_env);
    }

    let out_zip_path = work_root.join(format!("{safe_tid}_results.zip"));
    let merged_clone = merged_dir.clone();
    let zip_clone = out_zip_path.clone();
    let (file_count, synthetic_count, zip_size_bytes) = tokio::task::spawn_blocking(move || {
        finalize_merged_dir_to_zip(
            &merged_clone,
            &zip_clone,
            &terminal_cases,
            &env_props,
            extracted_files,
        )
    })
    .await
    .map_err(|e| format!("打包聚合分片后台任务异常: {e}"))??;

    if file_count == 0 || zip_size_bytes == 0 {
        return Ok(AllureServerOutcome::NoShards);
    }

    info!(
        task_id = %task_id,
        server_url = %base,
        shard_count,
        file_count,
        synthetic_count,
        extracted_mb = total_extracted_bytes / (1024 * 1024),
        zip_mb = zip_size_bytes / (1024 * 1024),
        "Allure 分片聚合打包完成，开始流式推送至报告服务器"
    );

    let url =
        upload_and_generate_report(&base, server_version, task_id, &out_zip_path, timeout).await?;
    Ok(AllureServerOutcome::Published {
        url,
        shard_count,
        file_count,
        synthetic_count,
    })
}

fn sanitize_task_id(task_id: &str) -> String {
    task_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn is_backfillable_case_status(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "passed" | "failed" | "error" | "skipped"
    )
}

fn extract_shard_zip_into(
    shard_name: &str,
    bytes: Vec<u8>,
    merged_dir: &Path,
    total_extracted_bytes: &mut u64,
    max_extracted_bytes: Option<u64>,
    env_props: &mut BTreeMap<String, String>,
) -> Result<usize, String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| format!("解压分片 {shard_name} 失败: {e}"))?;
    let mut extracted_files = 0usize;

    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|e| format!("读取分片 {shard_name} 条目失败: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let Some(enclosed) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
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

        let file_name_str = enclosed
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let is_top_level = enclosed.components().count() == 1;

        let target = merged_dir.join(&enclosed);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建聚合子目录失败: {e}"))?;
        }

        let mut out = fs::File::create(&target).map_err(|e| format!("写入聚合文件失败: {e}"))?;
        let written = if let Some(limit) = max_extracted_bytes {
            let remaining = limit.saturating_sub(*total_extracted_bytes) + 1;
            let mut limited = (&mut entry).take(remaining);
            let w = std::io::copy(&mut limited, &mut out)
                .map_err(|e| format!("拷贝聚合文件内容失败: {e}"))?;
            *total_extracted_bytes = total_extracted_bytes.saturating_add(w);
            if *total_extracted_bytes > limit {
                let limit_mb = limit / (1024 * 1024);
                return Err(format!(
                    "Allure 分片解压总大小超过 {limit_mb}MB 上限（可通过环境变量 TESTX_ALLURE_MAX_EXTRACTED_MB 调大或设为 0 不限）"
                ));
            }
            w
        } else {
            let w = std::io::copy(&mut entry, &mut out)
                .map_err(|e| format!("拷贝聚合文件内容失败: {e}"))?;
            *total_extracted_bytes = total_extracted_bytes.saturating_add(w);
            w
        };
        let _ = written;
        extracted_files += 1;

        // 累加各机 environment.properties 与 client-env-*.properties，避免多机覆盖丢失
        if is_top_level
            && (file_name_str.eq_ignore_ascii_case("environment.properties")
                || (file_name_str.starts_with(ENV_PROPS_PREFIX)
                    && file_name_str.ends_with(".properties")))
        {
            if let Ok(content) = fs::read_to_string(&target) {
                parse_properties_into(&content, env_props);
            }
        }
    }

    Ok(extracted_files)
}

fn finalize_merged_dir_to_zip(
    merged_dir: &Path,
    out_zip_path: &Path,
    terminal_cases: &[domain::CaseResult],
    env_props: &BTreeMap<String, String>,
    mut extracted_files: usize,
) -> Result<(usize, usize, u64), String> {
    let synthetic_count = backfill_missing_allure_results(merged_dir, terminal_cases)?;
    extracted_files += synthetic_count;

    if extracted_files == 0 {
        return Ok((0, 0, 0));
    }

    if !env_props.is_empty() {
        let mut buf = String::new();
        for (k, v) in env_props {
            buf.push_str(k);
            buf.push('=');
            buf.push_str(v);
            buf.push('\n');
        }
        let env_path = merged_dir.join("environment.properties");
        let existed = env_path.is_file();
        fs::write(&env_path, buf).map_err(|e| format!("写入 environment.properties 失败: {e}"))?;
        if !existed {
            extracted_files += 1;
        }
    }

    let zipped_files = zip_directory_to_file(merged_dir, out_zip_path)?;
    let zip_len = fs::metadata(out_zip_path)
        .map_err(|e| format!("读取聚合压缩包元信息失败: {e}"))?
        .len();
    Ok((zipped_files.max(extracted_files), synthetic_count, zip_len))
}

#[cfg(test)]
fn merge_shard_zips_and_backfill(
    task_id: &str,
    shard_payloads: Vec<(String, Vec<u8>)>,
    terminal_cases: &[domain::CaseResult],
) -> Result<(Vec<u8>, usize, usize), String> {
    let safe_tid = sanitize_task_id(task_id);
    let work_root = std::env::temp_dir().join(format!(
        "testx-allure-agg-{}-{}",
        safe_tid,
        Uuid::new_v4().simple()
    ));
    let _guard = TempDirGuard(work_root.clone());
    let merged_dir = work_root.join("merged");
    fs::create_dir_all(&merged_dir).map_err(|e| format!("创建临时聚合目录失败: {e}"))?;

    let mut total_extracted_bytes: u64 = 0;
    let mut extracted_files: usize = 0;
    let mut env_props: BTreeMap<String, String> = BTreeMap::new();
    let max_bytes = Some(DEFAULT_MAX_MERGED_EXTRACTED_MB * 1024 * 1024);

    for (shard_name, bytes) in shard_payloads {
        extracted_files += extract_shard_zip_into(
            &shard_name,
            bytes,
            &merged_dir,
            &mut total_extracted_bytes,
            max_bytes,
            &mut env_props,
        )?;
    }

    let out_zip_path = work_root.join(format!("{safe_tid}_results.zip"));
    let (file_count, synthetic_count, zip_len) = finalize_merged_dir_to_zip(
        &merged_dir,
        &out_zip_path,
        terminal_cases,
        &env_props,
        extracted_files,
    )?;
    if file_count == 0 || zip_len == 0 {
        return Ok((Vec::new(), 0, 0));
    }
    let zip_bytes = fs::read(&out_zip_path).map_err(|e| format!("读取聚合压缩包失败: {e}"))?;
    Ok((zip_bytes, file_count, synthetic_count))
}

#[derive(Clone)]
struct NativeParamEntry {
    stop_ms: i64,
    name: String,
    decoded_name: String,
    status: String,
}

#[derive(Default)]
struct AllureCoverageIndex {
    exact_ids: HashSet<String>,
    fullnames: HashSet<String>,
    fullname_names: HashSet<(String, String)>,
    /// fullName -> (unique_case_key -> 最新一次原生 Allure 记录，按 historyId/testCaseId 去重重试)
    fullname_entries: HashMap<String, HashMap<String, NativeParamEntry>>,
}

impl AllureCoverageIndex {
    fn from_dir(merged_dir: &Path) -> Result<Self, String> {
        let mut files = Vec::new();
        collect_files_recursive(merged_dir, &mut files)?;
        let mut index = Self::default();
        for path in files {
            let fname = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            if !fname.ends_with("-result.json") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(val) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let full_name = val
                .get("fullName")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            let name = val
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            let test_case_id = val
                .get("testCaseId")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            let history_id = val
                .get("historyId")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            let result_uuid = val
                .get("uuid")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            let status = val
                .get("status")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            let stop_ms = val.get("stop").and_then(Value::as_i64).unwrap_or(0);

            if !test_case_id.is_empty() {
                index.exact_ids.insert(test_case_id.to_string());
            }
            if !history_id.is_empty() {
                index.exact_ids.insert(history_id.to_string());
            }
            if !full_name.is_empty() {
                index.exact_ids.insert(full_name.to_string());
                index.fullnames.insert(full_name.to_string());
                let decoded_name = decode_unicode_escapes(name);
                if !name.is_empty() {
                    index
                        .fullname_names
                        .insert((full_name.to_string(), name.to_string()));
                    if decoded_name != name {
                        index
                            .fullname_names
                            .insert((full_name.to_string(), decoded_name.clone()));
                    }
                }
                let unique_key = if !history_id.is_empty() {
                    history_id.to_string()
                } else if !test_case_id.is_empty() {
                    test_case_id.to_string()
                } else if !name.is_empty() {
                    decoded_name.clone()
                } else {
                    result_uuid.to_string()
                };
                if !unique_key.is_empty() {
                    let entry = index
                        .fullname_entries
                        .entry(full_name.to_string())
                        .or_default();
                    let replace = entry
                        .get(&unique_key)
                        .map(|prev| stop_ms >= prev.stop_ms)
                        .unwrap_or(true);
                    if replace {
                        entry.insert(
                            unique_key,
                            NativeParamEntry {
                                stop_ms,
                                name: name.to_string(),
                                decoded_name,
                                status,
                            },
                        );
                    }
                }
            }
        }
        Ok(index)
    }

    /// 第一阶段精确匹配：命中 exact_id、非参数化 fullName、或参数化 (fullName, name)。
    /// 若命中参数化条目，同时从 `unmatched_entries` 中核销对应原生槽位，避免重复抵扣。
    fn match_exact_and_consume(
        &self,
        nodeid: &str,
        unmatched_entries: &mut HashMap<String, Vec<NativeParamEntry>>,
    ) -> bool {
        let trimmed = nodeid.trim();
        if trimmed.is_empty() {
            return true;
        }
        let target_md5 = md5_hex(trimmed);
        if self.exact_ids.contains(trimmed) || self.exact_ids.contains(&target_md5) {
            return true;
        }
        let decoded = decode_unicode_escapes(trimmed);
        if decoded != trimmed {
            let decoded_md5 = md5_hex(&decoded);
            if self.exact_ids.contains(&decoded) || self.exact_ids.contains(&decoded_md5) {
                return true;
            }
        }

        let candidates = allure_full_name_candidates(trimmed);
        let node_test_name = nodeid_test_name(trimmed);
        let decoded_test_name = decode_unicode_escapes(node_test_name);
        let is_parametrized = node_test_name.contains('[');

        for cand in &candidates {
            if !self.fullnames.contains(cand) {
                continue;
            }
            if !is_parametrized {
                return true;
            }
            if self
                .fullname_names
                .contains(&(cand.clone(), node_test_name.to_string()))
                || self
                    .fullname_names
                    .contains(&(cand.clone(), decoded_test_name.clone()))
            {
                if let Some(entries) = unmatched_entries.get_mut(cand) {
                    if let Some(pos) = entries.iter().position(|e| {
                        e.name == node_test_name
                            || e.name == decoded_test_name
                            || e.decoded_name == node_test_name
                            || e.decoded_name == decoded_test_name
                    }) {
                        entries.swap_remove(pos);
                    }
                }
                return true;
            }
        }
        false
    }

    fn mark_synthesized(&mut self, nodeid: &str, case_hash: &str) {
        self.exact_ids.insert(nodeid.to_string());
        self.exact_ids.insert(case_hash.to_string());
    }
}

fn map_case_status_to_allure(status: &str) -> &'static str {
    match status.trim().to_ascii_lowercase().as_str() {
        "passed" => "passed",
        "failed" => "failed",
        "skipped" => "skipped",
        _ => "broken",
    }
}

/// 对照任务终态 `task_cases`，为缺失原生 `*-result.json` 的用例自动补写合成 Allure 结果。
///
/// 参考 `markrunner/xrun/common/utils.py::write_synthetic_allure_result`：
/// - 已有原生 Allure JSON 的用例自动跳过，绝不重复写入；
/// - 参数化 + `@allure.title` 用例通过两阶段核销（先精确名匹配，再按同 `fullName` 剩余原生槽位优先同状态匹配）避免误补重复项；
/// - `error` 状态映射为 Allure 标准的 `broken`，并保留原始报错与堆栈信息。
fn backfill_missing_allure_results(
    merged_dir: &Path,
    terminal_cases: &[domain::CaseResult],
) -> Result<usize, String> {
    if terminal_cases.is_empty() {
        return Ok(0);
    }

    let mut coverage = AllureCoverageIndex::from_dir(merged_dir)?;
    let mut unmatched_entries: HashMap<String, Vec<NativeParamEntry>> = coverage
        .fullname_entries
        .iter()
        .map(|(k, v)| (k.clone(), v.values().cloned().collect()))
        .collect();

    // Pass 1：精确匹配（exact_id / 非参数化 fullName / 参数化 name）并核销已命中的原生槽位
    let mut covered = vec![false; terminal_cases.len()];
    for (idx, case) in terminal_cases.iter().enumerate() {
        let nodeid = case.case_key.trim();
        if nodeid.is_empty() || coverage.match_exact_and_consume(nodeid, &mut unmatched_entries) {
            covered[idx] = true;
        }
    }

    // Pass 2a：未精确命中的参数化用例（典型如自定义 @allure.title），优先匹配同 fullName + 同 Allure 状态的剩余原生槽位
    for (idx, case) in terminal_cases.iter().enumerate() {
        if covered[idx] {
            continue;
        }
        let nodeid = case.case_key.trim();
        if !nodeid_test_name(nodeid).contains('[') {
            continue;
        }
        let target_status = map_case_status_to_allure(&case.status);
        for cand in allure_full_name_candidates(nodeid) {
            if let Some(entries) = unmatched_entries.get_mut(&cand) {
                if let Some(pos) = entries.iter().position(|e| e.status == target_status) {
                    entries.swap_remove(pos);
                    covered[idx] = true;
                    break;
                }
            }
        }
    }

    // Pass 2b：若同 fullName 仍有剩余原生槽位（例如重跑导致状态口径略有差异），按非错误优先核销剩余槽位，防止总量超出预期
    let mut pass2b_indices: Vec<usize> = (0..terminal_cases.len())
        .filter(|&i| {
            !covered[i] && nodeid_test_name(terminal_cases[i].case_key.trim()).contains('[')
        })
        .collect();
    pass2b_indices.sort_by_key(
        |&i| match map_case_status_to_allure(&terminal_cases[i].status) {
            "passed" => 0,
            "skipped" => 1,
            "failed" => 2,
            _ => 3,
        },
    );
    for idx in pass2b_indices {
        let nodeid = terminal_cases[idx].case_key.trim();
        for cand in allure_full_name_candidates(nodeid) {
            if let Some(entries) = unmatched_entries.get_mut(&cand) {
                if !entries.is_empty() {
                    entries.pop();
                    covered[idx] = true;
                    break;
                }
            }
        }
    }

    let mut written = 0usize;
    let now_ms = Utc::now().timestamp_millis();

    for (idx, case) in terminal_cases.iter().enumerate() {
        if covered[idx] {
            continue;
        }
        let nodeid = case.case_key.trim();
        if nodeid.is_empty() || coverage.exact_ids.contains(nodeid) {
            continue;
        }

        let payload = build_synthetic_allure_result(case, now_ms);
        let result_uuid = payload
            .get("uuid")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let case_hash = payload
            .get("testCaseId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let out_path = merged_dir.join(format!("{result_uuid}-result.json"));
        let raw = serde_json::to_vec(&payload)
            .map_err(|e| format!("序列化 synthetic Allure 结果失败: {e}"))?;
        fs::write(&out_path, raw).map_err(|e| format!("写入 synthetic Allure 结果失败: {e}"))?;
        coverage.mark_synthesized(nodeid, case_hash);
        written += 1;
    }

    Ok(written)
}

fn build_synthetic_allure_result(case: &domain::CaseResult, fallback_now_ms: i64) -> Value {
    let nodeid = case.case_key.trim();
    let parts: Vec<&str> = nodeid.split("::").collect();
    let test_name = parts
        .last()
        .copied()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let dn = case.display_name.trim();
            if dn.is_empty() {
                None
            } else {
                Some(dn)
            }
        })
        .unwrap_or(nodeid);
    let module_path = parts.first().copied().unwrap_or(nodeid);
    let cls_name = if parts.len() > 2 {
        Some(parts[1..parts.len() - 1].join("."))
    } else {
        None
    };

    let normalized = module_path.replace('\\', "/");
    let segments: Vec<&str> = normalized
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let parent_suite = if segments.len() > 1 {
        Some(segments[..segments.len() - 1].join("."))
    } else {
        None
    };
    let suite = segments
        .last()
        .copied()
        .map(|s| s.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(s))
        .unwrap_or(module_path);

    let status_lower = case.status.trim().to_ascii_lowercase();
    let allure_status = map_case_status_to_allure(&status_lower);

    let default_message = match status_lower.as_str() {
        "passed" => "用例已通过，原始分片未上传（由 TestX 平台依据执行明细自动补齐）",
        "failed" => "用例执行失败，原始分片未上传（由 TestX 平台依据执行明细自动补齐）",
        "skipped" => "用例已跳过，原始分片未上传（由 TestX 平台依据执行明细自动补齐）",
        _ => "用例执行中断或未产出原生 Allure 结果（由 TestX 平台自动补齐）",
    };
    let full_err = case.error_message.trim();
    let short_err = full_err
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(full_err);
    let message = if !short_err.is_empty() {
        short_err
    } else {
        default_message
    };
    let trace = if !case.stack_trace.trim().is_empty() {
        case.stack_trace.trim()
    } else if !case.output.trim().is_empty() {
        case.output.trim()
    } else if !full_err.is_empty() {
        full_err
    } else {
        default_message
    };

    let stop_ms = case
        .completed_at
        .map(|t| t.timestamp_millis())
        .or_else(|| case.started_at.map(|t| t.timestamp_millis()))
        .unwrap_or(fallback_now_ms);
    let start_ms = case
        .started_at
        .map(|t| t.timestamp_millis())
        .unwrap_or_else(|| {
            let dur_ms = case
                .execution_time
                .filter(|d| d.is_finite() && *d >= 0.0)
                .map(|d| (d * 1000.0).round() as i64)
                .unwrap_or(0);
            stop_ms.saturating_sub(dur_ms)
        });
    let stop_ms = stop_ms.max(start_ms);

    let case_hash = md5_hex(nodeid);
    let mut labels = vec![
        json!({ "name": "framework", "value": "pytest" }),
        json!({ "name": "language", "value": "cpython" }),
        json!({ "name": "suite", "value": suite }),
        json!({ "name": "tag", "value": "testx-synthetic" }),
    ];
    if let Some(ps) = parent_suite.filter(|s| !s.is_empty()) {
        labels.push(json!({ "name": "parentSuite", "value": ps }));
    }
    if let Some(cls) = cls_name.filter(|s| !s.is_empty()) {
        labels.push(json!({ "name": "subSuite", "value": cls }));
    }
    if !case.machine_code.trim().is_empty() {
        labels.push(json!({ "name": "host", "value": case.machine_code.trim() }));
    }

    json!({
        "name": test_name,
        "uuid": Uuid::new_v4().to_string(),
        "historyId": case_hash,
        "testCaseId": case_hash,
        "fullName": nodeid,
        "status": allure_status,
        "statusDetails": {
            "message": message,
            "trace": trace,
        },
        "start": start_ms,
        "stop": stop_ms,
        "labels": labels,
    })
}

fn md5_hex(input: &str) -> String {
    let digest = Md5::digest(input.as_bytes());
    hex::encode(digest)
}

fn nodeid_test_name(nodeid: &str) -> &str {
    nodeid.rsplit("::").next().unwrap_or(nodeid)
}

fn allure_full_name_candidates(nodeid: &str) -> Vec<String> {
    let trimmed = nodeid.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let parts: Vec<&str> = trimmed.split("::").collect();
    if parts.len() < 2 {
        return vec![trimmed.to_string()];
    }

    let mut module_part = parts[0].replace('\\', "/");
    if let Some(stripped) = module_part.strip_suffix(".py") {
        module_part = stripped.to_string();
    }
    let module_part = module_part
        .trim_matches(|c| c == '.' || c == '/')
        .replace('/', ".");

    let test_part = parts
        .last()
        .copied()
        .unwrap_or_default()
        .split('[')
        .next()
        .unwrap_or_default();
    let class_parts: Vec<&str> = parts[1..parts.len() - 1]
        .iter()
        .copied()
        .filter(|p| !p.is_empty())
        .collect();
    let class_part = if class_parts.is_empty() {
        String::new()
    } else {
        format!(".{}", class_parts.join("."))
    };

    vec![
        format!("{module_part}{class_part}#{test_part}"),
        trimmed.to_string(),
    ]
}

fn decode_unicode_escapes(input: &str) -> String {
    if !input.contains("\\u") {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 5 < bytes.len() && bytes[i + 1] == b'u' {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 2..i + 6]) {
                if let Ok(code) = u32::from_str_radix(hex_str, 16) {
                    if let Some(ch) = char::from_u32(code) {
                        out.push(ch);
                        i += 6;
                        continue;
                    }
                }
            }
        }
        if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn parse_properties_into(content: &str, out: &mut BTreeMap<String, String>) {
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            if !key.is_empty() {
                out.insert(key.to_string(), v.trim().to_string());
            }
        }
    }
}

fn zip_directory_to_file(src_dir: &Path, zip_path: &Path) -> Result<usize, String> {
    let mut files = Vec::new();
    collect_files_recursive(src_dir, &mut files)?;
    files.sort();

    let out = fs::File::create(zip_path).map_err(|e| format!("创建聚合压缩包失败: {e}"))?;
    let mut zw = ZipWriter::new(out);
    let mut count = 0usize;

    for file_path in files {
        let rel = file_path
            .strip_prefix(src_dir)
            .map_err(|e| format!("计算压缩相对路径失败: {e}"))?;
        let arcname = path_to_slash(rel);
        if arcname.is_empty() {
            continue;
        }
        let file_len = fs::metadata(&file_path).map(|m| m.len()).unwrap_or(0);
        // 对录屏视频/图片等已压缩媒体使用 Stored，避免无效二次 Deflate 压缩拖慢数倍并飙升 CPU
        let method = if is_precompressed_media(&file_path) {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        };
        let opts = SimpleFileOptions::default()
            .compression_method(method)
            .large_file(file_len >= SINGLE_FILE_ZIP64_THRESHOLD);
        zw.start_file(&arcname, opts)
            .map_err(|e| format!("写入压缩条目 {arcname} 失败: {e}"))?;
        let mut src =
            fs::File::open(&file_path).map_err(|e| format!("打开聚合文件 {arcname} 失败: {e}"))?;
        std::io::copy(&mut src, &mut zw).map_err(|e| format!("压缩文件 {arcname} 失败: {e}"))?;
        count += 1;
    }

    let mut inner = zw
        .finish()
        .map_err(|e| format!("完成聚合压缩包写入失败: {e}"))?;
    inner
        .flush()
        .map_err(|e| format!("刷新聚合压缩包失败: {e}"))?;
    Ok(count)
}

fn collect_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("遍历聚合目录失败: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取聚合目录项失败: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect_files_recursive(&path, out)?;
        } else if path.is_file() {
            out.push(path);
        }
    }
    Ok(())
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

async fn upload_and_generate_report(
    base_url: &str,
    server_version: &str,
    task_id: &str,
    zip_path: &Path,
    timeout: Option<Duration>,
) -> Result<String, String> {
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(30));
    if let Some(t) = timeout {
        builder = builder.timeout(t);
    }
    let client = builder
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))?;

    let file = tokio::fs::File::open(zip_path)
        .await
        .map_err(|e| format!("打开待上传聚合压缩包失败: {e}"))?;
    let file_len = file
        .metadata()
        .await
        .map_err(|e| format!("读取待上传聚合压缩包大小失败: {e}"))?
        .len();
    let stream = ReaderStream::with_capacity(file, ZIP_STREAM_BUF_BYTES);
    let body = reqwest::Body::wrap_stream(stream);

    let is_v2 = server_version.trim() == "2";
    let field_name = if is_v2 {
        "allureResults"
    } else {
        "allure_results"
    };
    let filename = format!("{task_id}_results.zip");
    let part = reqwest::multipart::Part::stream_with_length(body, file_len)
        .file_name(filename)
        .mime_str("application/x-zip-compressed")
        .map_err(|e| format!("构造上传表单失败: {e}"))?;
    let form = reqwest::multipart::Form::new().part(field_name, part);

    let upload_started = Instant::now();
    let upload_url = format!("{base_url}/api/result");
    let upload_resp = client
        .post(&upload_url)
        .header("Accept", "*/*")
        .multipart(form)
        .send()
        .await
        .map_err(|e| {
            let elapsed = upload_started.elapsed().as_secs();
            warn!(
                task_id = %task_id,
                upload_url = %upload_url,
                zip_mb = file_len / (1024 * 1024),
                elapsed_secs = elapsed,
                error = %e,
                "流式上传 Allure 结果失败"
            );
            format!(
                "上传 Allure 结果至 {upload_url} 失败（压缩包 {}MB，耗时 {}s）: {e}",
                file_len / (1024 * 1024),
                elapsed
            )
        })?;

    let up_status = upload_resp.status();
    let up_text = upload_resp.text().await.unwrap_or_default();
    if !up_status.is_success() {
        let preview: String = up_text.trim().chars().take(240).collect();
        return Err(format!(
            "Allure 报告服务器上传接口返回 HTTP {}（压缩包 {}MB）: {}",
            up_status.as_u16(),
            file_len / (1024 * 1024),
            preview
        ));
    }
    let up_json: Value =
        serde_json::from_str(&up_text).map_err(|e| format!("解析上传响应 JSON 失败: {e}"))?;
    let result_uuid = up_json
        .get("uuid")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or_default();
    if result_uuid.is_empty() {
        return Err(format!("Allure 报告服务器未返回 uuid: {up_text}"));
    }

    let gen_payload = if is_v2 {
        let ts = Utc::now().format("%Y%m%d%H%M%S").to_string();
        json!({
            "reportSpec": {
                "path": ["testx", task_id],
                "executorInfo": { "buildName": format!("#{ts}") }
            },
            "results": [result_uuid],
            "deleteResults": false
        })
    } else {
        json!({ "uuid": result_uuid })
    };

    let gen_started = Instant::now();
    let report_api_url = format!("{base_url}/api/report");
    let gen_resp = client
        .post(&report_api_url)
        .json(&gen_payload)
        .send()
        .await
        .map_err(|e| {
            let elapsed = gen_started.elapsed().as_secs();
            warn!(
                task_id = %task_id,
                report_api_url = %report_api_url,
                elapsed_secs = elapsed,
                error = %e,
                "请求生成 Allure 报告失败"
            );
            format!("请求生成 Allure 报告 ({report_api_url}，耗时 {elapsed}s) 失败: {e}")
        })?;

    let gen_status = gen_resp.status();
    let gen_text = gen_resp.text().await.unwrap_or_default();
    if !gen_status.is_success() {
        let preview: String = gen_text.trim().chars().take(240).collect();
        return Err(format!(
            "Allure 报告服务器生成接口返回 HTTP {}: {}",
            gen_status.as_u16(),
            preview
        ));
    }
    let gen_json: Value =
        serde_json::from_str(&gen_text).map_err(|e| format!("解析生成报告响应 JSON 失败: {e}"))?;
    let raw_url = gen_json
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or_default();
    if raw_url.is_empty() {
        return Err(format!("Allure 报告服务器未返回 url: {gen_text}"));
    }

    let final_url = if raw_url.starts_with('/') {
        format!("{base_url}{raw_url}")
    } else {
        raw_url.to_string()
    };
    if !is_safe_http_url(&final_url) {
        return Err(format!(
            "Allure 报告服务器返回的 URL 协议不合法: {final_url}"
        ));
    }
    Ok(final_url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            for (name, data) in entries {
                zw.start_file(*name, opts).unwrap();
                zw.write_all(data).unwrap();
            }
            zw.finish().unwrap();
        }
        buf.into_inner()
    }

    fn read_result_jsons(zip_bytes: &[u8]) -> Vec<Value> {
        let mut archive = ZipArchive::new(Cursor::new(zip_bytes)).unwrap();
        let mut out = Vec::new();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).unwrap();
            if entry.name().ends_with("-result.json") {
                let mut text = String::new();
                entry.read_to_string(&mut text).unwrap();
                out.push(serde_json::from_str::<Value>(&text).unwrap());
            }
        }
        out
    }

    #[test]
    fn backfills_missing_terminal_cases_without_duplicating_native_and_parametrized_results() {
        let native_shard = make_zip(&[
            (
                "r1-result.json",
                br#"{"uuid":"r1","name":"test_pass","fullName":"tests.test_a#test_pass","status":"passed"}"#,
            ),
            (
                "r2-result.json",
                br#"{"uuid":"r2","name":"test_method","fullName":"tests.test_a.TestCls#test_method","status":"passed"}"#,
            ),
            // Unicode 转义的参数化名称，应与解码后的中文 case_key 匹配不重复补写
            (
                "r3-result.json",
                br#"{"uuid":"r3","name":"test_param[\\u4e00]","fullName":"tests.test_p#test_param","historyId":"h-p1","status":"passed"}"#,
            ),
            // 带自定义 @allure.title 的参数化用例：按 fullName 唯一个数对账不重复补写
            (
                "r4-result.json",
                r#"{"uuid":"r4","name":"自定义标题 B","fullName":"tests.test_p#test_param","historyId":"h-p2","status":"passed"}"#
                    .as_bytes(),
            ),
        ]);

        let now = Utc::now();
        let terminal_cases = vec![
            domain::CaseResult {
                case_key: "tests/test_a.py::test_pass".to_string(),
                status: "passed".to_string(),
                ..Default::default()
            },
            domain::CaseResult {
                case_key: "tests/test_a.py::TestCls::test_method".to_string(),
                status: "passed".to_string(),
                ..Default::default()
            },
            domain::CaseResult {
                case_key: "tests/test_p.py::test_param[一]".to_string(),
                status: "passed".to_string(),
                ..Default::default()
            },
            domain::CaseResult {
                case_key: "tests/test_p.py::test_param[b]".to_string(),
                status: "passed".to_string(),
                ..Default::default()
            },
            // 第 3 条参数化用例实际缺失，必须补写！
            domain::CaseResult {
                case_key: "tests/test_p.py::test_param[c]".to_string(),
                status: "failed".to_string(),
                error_message: "AssertionError: param c failed".to_string(),
                ..Default::default()
            },
            // 崩溃/超时 error -> 映射为 Allure broken
            domain::CaseResult {
                case_key: "tests/sub/test_crash.py::test_timeout".to_string(),
                status: "error".to_string(),
                error_message: "TimeoutError: exceeded 300s\nTraceback line 1\nTraceback line 2"
                    .to_string(),
                execution_time: Some(300.5),
                machine_code: "win7-node-01".to_string(),
                started_at: Some(now - chrono::Duration::seconds(300)),
                completed_at: Some(now),
                ..Default::default()
            },
            // 分片丢失的 passed 用例（带类名）
            domain::CaseResult {
                case_key: "tests/test_lost.py::TestLost::test_ok".to_string(),
                status: "passed".to_string(),
                execution_time: Some(1.25),
                ..Default::default()
            },
        ];

        let (merged_zip, _files, synthetic_count) = merge_shard_zips_and_backfill(
            "task-unit-1",
            vec![("shard-1.zip".to_string(), native_shard)],
            &terminal_cases,
        )
        .unwrap();

        assert_eq!(
            synthetic_count, 3,
            "should synthesize exactly 3 missing cases (param[c], test_timeout, test_ok)"
        );
        let results = read_result_jsons(&merged_zip);
        assert_eq!(results.len(), 7, "4 native + 3 synthetic = 7 results");

        let crashed = results
            .iter()
            .find(|v| v["fullName"] == "tests/sub/test_crash.py::test_timeout")
            .expect("synthetic crashed result present");
        assert_eq!(crashed["status"], "broken");
        assert_eq!(
            crashed["statusDetails"]["message"],
            "TimeoutError: exceeded 300s"
        );
        assert!(crashed["statusDetails"]["trace"]
            .as_str()
            .unwrap()
            .contains("Traceback line 2"));
        let labels = crashed["labels"].as_array().unwrap();
        assert!(labels
            .iter()
            .any(|l| l["name"] == "parentSuite" && l["value"] == "tests.sub"));
        assert!(labels
            .iter()
            .any(|l| l["name"] == "suite" && l["value"] == "test_crash"));
        assert!(labels
            .iter()
            .any(|l| l["name"] == "host" && l["value"] == "win7-node-01"));

        let lost_ok = results
            .iter()
            .find(|v| v["fullName"] == "tests/test_lost.py::TestLost::test_ok")
            .expect("synthetic lost passed result present");
        assert_eq!(lost_ok["status"], "passed");
        assert!(lost_ok["labels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["name"] == "subSuite" && l["value"] == "TestLost"));

        let missing_param = results
            .iter()
            .find(|v| v["name"] == "test_param[c]")
            .expect("missing parametrized case synthesized");
        assert_eq!(missing_param["status"], "failed");
    }

    #[test]
    fn backfills_when_zero_shards_uploaded() {
        let terminal_cases = vec![
            domain::CaseResult {
                case_key: "tests/test_zero.py::test_err".to_string(),
                status: "error".to_string(),
                error_message: "worker killed by watchdog".to_string(),
                ..Default::default()
            },
            domain::CaseResult {
                case_key: "tests/test_zero.py::test_skip".to_string(),
                status: "skipped".to_string(),
                ..Default::default()
            },
        ];

        let (merged_zip, files, synthetic_count) =
            merge_shard_zips_and_backfill("task-zero", vec![], &terminal_cases).unwrap();
        assert_eq!(synthetic_count, 2);
        assert_eq!(files, 2);
        let results = read_result_jsons(&merged_zip);
        assert_eq!(results.len(), 2);
        assert!(results.iter().any(|v| v["status"] == "broken"));
        assert!(results.iter().any(|v| v["status"] == "skipped"));
    }

    #[test]
    fn stores_precompressed_media_without_deflate_and_deflates_json() {
        let dir = std::env::temp_dir().join(format!("testx-allure-zip-media-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let _guard = TempDirGuard(dir.clone());
        let src = dir.join("merged");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("video-attachment.mp4"), vec![0xABu8; 4096]).unwrap();
        fs::write(
            src.join("case-result.json"),
            br#"{"uuid":"1","status":"failed"}"#,
        )
        .unwrap();

        let out_zip = dir.join("out.zip");
        let n = zip_directory_to_file(&src, &out_zip).unwrap();
        assert_eq!(n, 2);

        let f = fs::File::open(&out_zip).unwrap();
        let mut archive = ZipArchive::new(f).unwrap();
        let mut methods = HashMap::new();
        for i in 0..archive.len() {
            let entry = archive.by_index(i).unwrap();
            methods.insert(entry.name().to_string(), entry.compression());
        }
        assert_eq!(
            methods.get("video-attachment.mp4"),
            Some(&CompressionMethod::Stored)
        );
        assert_eq!(
            methods.get("case-result.json"),
            Some(&CompressionMethod::Deflated)
        );
    }

    #[tokio::test]
    async fn streaming_upload_and_generate_report_roundtrips_with_mock_server() {
        use axum::extract::Multipart;
        use axum::routing::post;
        use axum::{Json, Router};
        use tokio::net::TcpListener;

        let router = Router::new()
            .route(
                "/api/result",
                post(|mut mp: Multipart| async move {
                    let mut got_field = String::new();
                    let mut got_len = 0usize;
                    while let Ok(Some(field)) = mp.next_field().await {
                        got_field = field.name().unwrap_or_default().to_string();
                        got_len = field.bytes().await.unwrap().len();
                    }
                    assert_eq!(got_field, "allure_results");
                    assert!(got_len > 20);
                    Json(json!({ "uuid": "res-stream-123" }))
                }),
            )
            .route(
                "/api/report",
                post(|Json(body): Json<Value>| async move {
                    assert_eq!(body["uuid"], json!("res-stream-123"));
                    Json(json!({ "url": "/reports/res-stream-123/index.html" }))
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let dir = std::env::temp_dir().join(format!("testx-allure-stream-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let _guard = TempDirGuard(dir.clone());
        let zip_path = dir.join("results.zip");
        let zip_bytes = make_zip(&[("r1-result.json", br#"{"uuid":"r1","status":"passed"}"#)]);
        fs::write(&zip_path, zip_bytes).unwrap();

        let url = upload_and_generate_report(
            &base,
            "3",
            "task-stream-1",
            &zip_path,
            Some(Duration::from_secs(30)),
        )
        .await
        .unwrap();
        assert_eq!(url, format!("{base}/reports/res-stream-123/index.html"));
    }
}
