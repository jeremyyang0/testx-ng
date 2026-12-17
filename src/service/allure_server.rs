use chrono::Utc;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::service::is_safe_http_url;
use crate::store::Store;

const ALLURE_SHARD_KIND: &str = "allure_results";
const ENV_PROPS_PREFIX: &str = "client-env";
const MAX_MERGED_EXTRACTED_BYTES: u64 = 512 * 1024 * 1024; // 512MB 安全上限（防 zip bomb）

/// 平台侧直接将分片聚合推送至 Allure 报告服务器的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllureServerOutcome {
    /// 未找到任何可聚合的 `allure_results` 分片文件。
    NoShards,
    /// 已成功聚合分片并由外部 Allure 报告服务器生成在线报告地址。
    Published {
        url: String,
        shard_count: usize,
        file_count: usize,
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
/// 1. 读取任务所有 `allure_results` 分片 ZIP 并安全解压合并至临时目录；
/// 2. 合并各机上报的 `client-env-*.properties` 与 `environment.properties` 为标准 `environment.properties`；
/// 3. 重新打包为单份 `<task_id>_results.zip`；
/// 4. 调用 `POST <server>/api/result` 获取 `uuid`，再调用 `POST <server>/api/report` 生成并返回报告 `url`。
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
    if shards.is_empty() {
        return Ok(AllureServerOutcome::NoShards);
    }

    let mut shard_payloads: Vec<(String, Vec<u8>)> = Vec::with_capacity(shards.len());
    for meta in &shards {
        let (_, bytes) = repo
            .get_shard(task_id, &meta.shard_id)
            .await
            .map_err(|e| format!("读取分片 {} 失败: {e}", meta.shard_id))?;
        shard_payloads.push((meta.shard_name.clone(), bytes));
    }

    let shard_count = shard_payloads.len();
    let tid = task_id.to_string();
    let (zip_bytes, file_count) =
        tokio::task::spawn_blocking(move || merge_shard_zips(&tid, shard_payloads))
            .await
            .map_err(|e| format!("聚合分片后台任务异常: {e}"))??;

    if file_count == 0 || zip_bytes.is_empty() {
        return Ok(AllureServerOutcome::NoShards);
    }

    let url = upload_and_generate_report(&base, server_version, task_id, zip_bytes).await?;
    Ok(AllureServerOutcome::Published {
        url,
        shard_count,
        file_count,
    })
}

fn merge_shard_zips(
    task_id: &str,
    shard_payloads: Vec<(String, Vec<u8>)>,
) -> Result<(Vec<u8>, usize), String> {
    let safe_tid: String = task_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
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

    for (shard_name, bytes) in shard_payloads {
        let mut archive = ZipArchive::new(Cursor::new(bytes))
            .map_err(|e| format!("解压分片 {shard_name} 失败: {e}"))?;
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

            let remaining = MAX_MERGED_EXTRACTED_BYTES.saturating_sub(total_extracted_bytes) + 1;
            let mut limited = (&mut entry).take(remaining);
            let mut out =
                fs::File::create(&target).map_err(|e| format!("写入聚合文件失败: {e}"))?;
            let written = std::io::copy(&mut limited, &mut out)
                .map_err(|e| format!("拷贝聚合文件内容失败: {e}"))?;
            total_extracted_bytes += written;
            if total_extracted_bytes > MAX_MERGED_EXTRACTED_BYTES {
                return Err("Allure 分片解压总大小超过 512MB 安全上限".to_string());
            }
            extracted_files += 1;

            // 累加各机 environment.properties 与 client-env-*.properties，避免多机覆盖丢失
            if is_top_level
                && (file_name_str.eq_ignore_ascii_case("environment.properties")
                    || (file_name_str.starts_with(ENV_PROPS_PREFIX)
                        && file_name_str.ends_with(".properties")))
            {
                if let Ok(content) = fs::read_to_string(&target) {
                    parse_properties_into(&content, &mut env_props);
                }
            }
        }
    }

    if extracted_files == 0 {
        return Ok((Vec::new(), 0));
    }

    if !env_props.is_empty() {
        let mut buf = String::new();
        for (k, v) in &env_props {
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

    let out_zip_path = work_root.join(format!("{safe_tid}_results.zip"));
    let zipped_files = zip_directory_to_file(&merged_dir, &out_zip_path)?;
    let zip_bytes =
        fs::read(&out_zip_path).map_err(|e| format!("读取聚合压缩包失败: {e}"))?;
    Ok((zip_bytes, zipped_files.max(extracted_files)))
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
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut count = 0usize;

    for file_path in files {
        let rel = file_path
            .strip_prefix(src_dir)
            .map_err(|e| format!("计算压缩相对路径失败: {e}"))?;
        let arcname = path_to_slash(rel);
        if arcname.is_empty() {
            continue;
        }
        zw.start_file(&arcname, opts)
            .map_err(|e| format!("写入压缩条目 {arcname} 失败: {e}"))?;
        let mut src = fs::File::open(&file_path)
            .map_err(|e| format!("打开聚合文件 {arcname} 失败: {e}"))?;
        std::io::copy(&mut src, &mut zw)
            .map_err(|e| format!("压缩文件 {arcname} 失败: {e}"))?;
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
    zip_bytes: Vec<u8>,
) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))?;

    let is_v2 = server_version.trim() == "2";
    let field_name = if is_v2 {
        "allureResults"
    } else {
        "allure_results"
    };
    let filename = format!("{task_id}_results.zip");
    let part = reqwest::multipart::Part::bytes(zip_bytes)
        .file_name(filename)
        .mime_str("application/x-zip-compressed")
        .map_err(|e| format!("构造上传表单失败: {e}"))?;
    let form = reqwest::multipart::Form::new().part(field_name, part);

    let upload_url = format!("{base_url}/api/result");
    let upload_resp = client
        .post(&upload_url)
        .header("Accept", "*/*")
        .multipart(form)
        .send()
        .await
        .map_err(|e| format!("上传 Allure 结果至 {upload_url} 失败: {e}"))?;

    let up_status = upload_resp.status();
    let up_text = upload_resp.text().await.unwrap_or_default();
    if !up_status.is_success() {
        let preview: String = up_text.trim().chars().take(240).collect();
        return Err(format!(
            "Allure 报告服务器上传接口返回 HTTP {}: {}",
            up_status.as_u16(),
            preview
        ));
    }
    let up_json: Value = serde_json::from_str(&up_text)
        .map_err(|e| format!("解析上传响应 JSON 失败: {e}"))?;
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

    let report_api_url = format!("{base_url}/api/report");
    let gen_resp = client
        .post(&report_api_url)
        .json(&gen_payload)
        .send()
        .await
        .map_err(|e| format!("请求生成 Allure 报告 ({report_api_url}) 失败: {e}"))?;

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
    let gen_json: Value = serde_json::from_str(&gen_text)
        .map_err(|e| format!("解析生成报告响应 JSON 失败: {e}"))?;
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
        return Err(format!("Allure 报告服务器返回的 URL 协议不合法: {final_url}"));
    }
    Ok(final_url)
}
