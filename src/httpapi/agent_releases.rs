use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Response, StatusCode};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio_util::io::ReaderStream;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::domain;
use crate::httpapi::{
    current_user_from_ext, default_true, ApiError, ApiJson, ApiResult, AppState, CurrentUser,
    OptJson, SimpleAck,
};
use crate::service::{UploadArtifactInput, MAX_AGENT_BINARY_BYTES};

#[derive(Debug, Serialize, ToSchema)]
pub struct AgentReleaseListResponse {
    pub items: Vec<domain::AgentRelease>,
    pub active_version: String,
    pub supported_os: Vec<String>,
    pub enabled_archs: Vec<String>,
    pub reserved_archs: Vec<String>,
    pub public_base_url: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateAgentReleaseNotesRequest {
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct UploadArtifactResponse {
    pub release: domain::AgentRelease,
    pub artifact: domain::AgentReleaseArtifact,
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct DownloadArtifactQuery {
    pub os: String,
    #[serde(default = "default_amd64")]
    pub arch: String,
}

fn default_amd64() -> String {
    "amd64".to_string()
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CheckUpdatesResponse {
    pub active_version: String,
    pub total_machines: usize,
    pub updatable_count: usize,
    pub updatable_online_count: usize,
    pub items: Vec<domain::MachineUpdateCheck>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct ManagedUpgradeMachineRequest {
    /// 目标版本号，留空或 `latest` 表示使用当前全站推荐版本
    #[serde(default)]
    pub version: Option<String>,
    /// 进入维护态后等待任务空闲的最大秒数（默认 15s）
    #[serde(default = "default_wait_idle_15")]
    pub wait_idle_seconds: u64,
    /// 替换完成后是否优雅重启 Agent 生效（默认 true）
    #[serde(default = "default_true")]
    pub auto_exit: bool,
    /// 可选外部基地址（仅当平台 TESTX_PUBLIC_BASE_URL 为回环地址时辅助回退）
    #[serde(default)]
    pub download_base_url: Option<String>,
}

fn default_wait_idle_15() -> u64 {
    15
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ManagedUpgradeMachineResponse {
    pub ok: bool,
    pub machine_code: String,
    pub previous_version: String,
    pub target_version: String,
    pub download_url: String,
    pub sha256: String,
    pub restarted: bool,
    pub message: String,
}

#[utoipa::path(
    get,
    path = "/api/v1/agent-releases",
    operation_id = "list-agent-releases",
    summary = "查询平台托管的 PZAgent 发行版本及平台包矩阵",
    tag = "AgentReleases",
    responses((status = 200, body = AgentReleaseListResponse))
)]
async fn list_agent_releases(
    State(state): State<AppState>,
) -> ApiResult<Json<AgentReleaseListResponse>> {
    let svc = state.agent_releases()?;
    let items = svc
        .list_releases()
        .await
        .map_err(|e| ApiError::from_service_error(e, ""))?;
    let active_version = items
        .iter()
        .find(|r| r.is_active)
        .map(|r| r.version.clone())
        .unwrap_or_default();
    Ok(Json(AgentReleaseListResponse {
        items,
        active_version,
        supported_os: domain::SUPPORTED_AGENT_OS
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
        enabled_archs: domain::ENABLED_AGENT_ARCHS
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
        reserved_archs: domain::RESERVED_AGENT_ARCHS
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
        public_base_url: svc.public_base_url().to_string(),
    }))
}

#[utoipa::path(
    put,
    path = "/api/v1/agent-releases/{version}",
    operation_id = "update-agent-release-notes",
    summary = "编辑托管版本的更新说明",
    tag = "AgentReleases",
    params(("version" = String, Path, description = "SemVer 版本号")),
    request_body = UpdateAgentReleaseNotesRequest,
    responses((status = 200, body = domain::AgentRelease))
)]
async fn update_agent_release_notes(
    State(state): State<AppState>,
    Path(version): Path<String>,
    ApiJson(body): ApiJson<UpdateAgentReleaseNotesRequest>,
) -> ApiResult<Json<domain::AgentRelease>> {
    let updated = state
        .agent_releases()?
        .update_release_notes(&version, &body.notes)
        .await
        .map_err(|e| ApiError::from_service_error(e, "版本不存在"))?;
    Ok(Json(updated))
}

#[utoipa::path(
    post,
    path = "/api/v1/agent-releases/{version}/activate",
    operation_id = "activate-agent-release",
    summary = "将指定托管版本设为全站当前推荐版本",
    tag = "AgentReleases",
    params(("version" = String, Path, description = "SemVer 版本号")),
    responses((status = 200, body = domain::AgentRelease))
)]
async fn activate_agent_release(
    State(state): State<AppState>,
    Path(version): Path<String>,
) -> ApiResult<Json<domain::AgentRelease>> {
    let updated = state
        .agent_releases()?
        .set_active_release(&version)
        .await
        .map_err(|e| ApiError::from_service_error(e, "版本不存在"))?;
    Ok(Json(updated))
}

#[utoipa::path(
    delete,
    path = "/api/v1/agent-releases/{version}",
    operation_id = "delete-agent-release",
    summary = "删除指定托管版本及所有安装包",
    tag = "AgentReleases",
    params(("version" = String, Path, description = "SemVer 版本号")),
    responses((status = 200, body = SimpleAck))
)]
async fn delete_agent_release(
    State(state): State<AppState>,
    Path(version): Path<String>,
) -> ApiResult<Json<SimpleAck>> {
    state
        .agent_releases()?
        .delete_release(&version)
        .await
        .map_err(|e| ApiError::from_service_error(e, "版本不存在"))?;
    Ok(Json(SimpleAck {
        ok: true,
        message: format!("已删除版本 v{version}"),
    }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/agent-releases/{version}/artifacts/{os}/{arch}",
    operation_id = "delete-agent-release-artifact",
    summary = "删除指定版本下的单个系统/架构安装包",
    tag = "AgentReleases",
    params(
        ("version" = String, Path, description = "SemVer 版本号"),
        ("os" = String, Path, description = "操作系统 windows/linux"),
        ("arch" = String, Path, description = "CPU 架构 amd64")
    ),
    responses((status = 200, body = SimpleAck))
)]
async fn delete_agent_release_artifact(
    State(state): State<AppState>,
    Path((version, os, arch)): Path<(String, String, String)>,
) -> ApiResult<Json<SimpleAck>> {
    state
        .agent_releases()?
        .delete_artifact(&version, &os, &arch)
        .await
        .map_err(|e| ApiError::from_service_error(e, "安装包不存在"))?;
    Ok(Json(SimpleAck {
        ok: true,
        message: format!("已移除 v{version} ({os}/{arch}) 安装包"),
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/agent-releases/check-updates",
    operation_id = "check-agent-updates",
    summary = "检测所有测试机 PZAgent 相对于当前推荐版本的更新状态",
    tag = "AgentReleases",
    responses((status = 200, body = CheckUpdatesResponse))
)]
async fn check_agent_updates(
    State(state): State<AppState>,
) -> ApiResult<Json<CheckUpdatesResponse>> {
    let bridge = state.bridge()?;
    let releases = state.agent_releases()?;
    let machines = bridge
        .list_machines()
        .await
        .map_err(|e| ApiError::internal(format!("查询测试机列表失败: {e}")))?;
    let (active_version, items) = releases
        .check_machines_updates(&machines)
        .await
        .map_err(|e| ApiError::from_service_error(e, ""))?;

    let total_machines = items.len();
    let updatable_count = items
        .iter()
        .filter(|i| i.update_state == domain::UPDATE_STATE_AVAILABLE)
        .count();
    let updatable_online_count = items
        .iter()
        .filter(|i| i.online && i.update_state == domain::UPDATE_STATE_AVAILABLE)
        .count();

    Ok(Json(CheckUpdatesResponse {
        active_version,
        total_machines,
        updatable_count,
        updatable_online_count,
        items,
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/machines/{machine_code}/upgrade",
    operation_id = "upgrade-machine-agent",
    summary = "从平台托管版本一键原子升级指定测试机的 PZAgent",
    tag = "Machines",
    params(("machine_code" = String, Path, description = "机器码")),
    request_body = ManagedUpgradeMachineRequest,
    responses((status = 200, body = ManagedUpgradeMachineResponse))
)]
async fn upgrade_machine_from_hosted(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(machine_code): Path<String>,
    OptJson(body): OptJson<ManagedUpgradeMachineRequest>,
) -> ApiResult<Json<ManagedUpgradeMachineResponse>> {
    let bridge = state.bridge()?;
    let releases = state.agent_releases()?;
    let machine = bridge
        .get_machine(&machine_code)
        .await
        .map_err(|e| ApiError::from_service_error(e, "机器不存在"))?;

    if machine.agent_status != "online" {
        return Err(ApiError::conflict(
            "该测试机当前处于离线状态，无法下发在线升级",
        ));
    }
    if machine.advertise_host.trim().is_empty() || machine.api_port <= 0 {
        return Err(ApiError::bad_request("该机器未上报可访问的控制面地址"));
    }

    let (target_version, artifact) = releases
        .resolve_artifact_for_machine(&machine, body.version.as_deref())
        .await
        .map_err(|e| ApiError::from_service_error(e, "托管版本包不存在"))?;

    let base_url = resolve_download_base_url(
        releases.public_base_url(),
        body.download_base_url.as_deref(),
        &headers,
    );
    let download_url = format!(
        "{base_url}/api/v1/agent-releases/{target_version}/download?os={}&arch={}",
        artifact.os, artifact.arch
    );

    let agent_url = format!(
        "http://{}:{}/api/v1/agent/self-update",
        machine.advertise_host.trim(),
        machine.api_port
    );
    let payload = json!({
        "download_url": download_url,
        "sha256": artifact.sha256,
        "target_version": target_version,
        "wait_idle_seconds": body.wait_idle_seconds.min(600),
        "auto_exit": body.auto_exit,
    });

    let resp = state
        .stream_client
        .post(&agent_url)
        .json(&payload)
        .timeout(std::time::Duration::from_secs(
            body.wait_idle_seconds.min(600) + 90,
        ))
        .send()
        .await
        .map_err(|e| ApiError::bad_gateway(format!("连接 PZAgent 执行升级失败: {e}")))?;

    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let raw_bytes = resp.bytes().await.unwrap_or_default();
    let parsed: Value = serde_json::from_slice(&raw_bytes).unwrap_or_else(|_| json!({}));

    if !status.is_success() {
        let msg = parsed
            .get("message")
            .or_else(|| parsed.get("detail"))
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                let text = String::from_utf8_lossy(&raw_bytes).trim().to_string();
                if text.is_empty() {
                    format!("PZAgent 返回错误状态 ({status})")
                } else {
                    text
                }
            });
        return Err(ApiError::new(status, msg));
    }

    let restarted = parsed
        .get("restarted")
        .and_then(|v| v.as_bool())
        .unwrap_or(body.auto_exit);
    let message = parsed
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("原子升级已下发，等待 Agent 重启上线")
        .to_string();

    Ok(Json(ManagedUpgradeMachineResponse {
        ok: true,
        machine_code,
        previous_version: machine.agent_version,
        target_version,
        download_url,
        sha256: artifact.sha256,
        restarted,
        message,
    }))
}

fn is_loopback_base_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("://127.0.0.1") || lower.contains("://localhost") || lower.contains("://[::1]")
}

fn resolve_download_base_url(
    configured: &str,
    client_override: Option<&str>,
    headers: &HeaderMap,
) -> String {
    let cfg = configured.trim().trim_end_matches('/');
    if !cfg.is_empty() && !is_loopback_base_url(cfg) {
        return cfg.to_string();
    }
    if let Some(ov) = client_override.map(str::trim).filter(|s| {
        (s.starts_with("http://") || s.starts_with("https://")) && !is_loopback_base_url(s)
    }) {
        return ov.trim_end_matches('/').to_string();
    }
    if let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) {
        let host = host.trim();
        if !host.is_empty() {
            let proto = headers
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|p| *p == "http" || *p == "https")
                .unwrap_or("http");
            let candidate = format!("{proto}://{host}");
            if !is_loopback_base_url(&candidate) {
                return candidate;
            }
        }
    }
    if !cfg.is_empty() {
        cfg.to_string()
    } else {
        "http://127.0.0.1:8080".to_string()
    }
}

/// Multipart 上传托管二进制包（支持最大 128 MiB，自动校验 PE/ELF 头与 SHA-256）。
async fn upload_agent_release_artifact(
    State(state): State<AppState>,
    cur: Option<Extension<CurrentUser>>,
    mut multipart: Multipart,
) -> ApiResult<Json<UploadArtifactResponse>> {
    let svc = state.agent_releases()?;
    let mut version = String::new();
    let mut os = String::new();
    let mut arch = "amd64".to_string();
    let mut notes: Option<String> = None;
    let mut set_active = false;
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut original_filename: Option<String> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("解析上传表单失败: {e}")))?
    {
        let name = field.name().unwrap_or_default().to_string();
        match name.as_str() {
            "version" => {
                version = field
                    .text()
                    .await
                    .map_err(|e| ApiError::bad_request(format!("读取版本号失败: {e}")))?;
            }
            "os" => {
                os = field
                    .text()
                    .await
                    .map_err(|e| ApiError::bad_request(format!("读取系统字段失败: {e}")))?;
            }
            "arch" => {
                let raw = field
                    .text()
                    .await
                    .map_err(|e| ApiError::bad_request(format!("读取架构字段失败: {e}")))?;
                if !raw.trim().is_empty() {
                    arch = raw;
                }
            }
            "notes" => {
                notes = Some(
                    field
                        .text()
                        .await
                        .map_err(|e| ApiError::bad_request(format!("读取更新说明失败: {e}")))?,
                );
            }
            "set_active" => {
                let raw = field
                    .text()
                    .await
                    .map_err(|e| ApiError::bad_request(format!("读取推荐标记失败: {e}")))?;
                set_active = matches!(
                    raw.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                );
            }
            "file" => {
                original_filename = field.file_name().map(ToOwned::to_owned);
                let data = field
                    .bytes()
                    .await
                    .map_err(|e| ApiError::bad_request(format!("读取二进制文件失败: {e}")))?;
                file_bytes = Some(data.to_vec());
            }
            _ => {}
        }
    }

    let bytes = file_bytes.ok_or_else(|| ApiError::bad_request("缺少上传文件字段 file"))?;
    let uploaded_by = current_user_from_ext(cur)
        .map(|u| u.username)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "admin".to_string());

    let (release, artifact) = svc
        .upload_artifact(UploadArtifactInput {
            version,
            os,
            arch,
            notes,
            set_active,
            original_filename,
            bytes,
            uploaded_by,
        })
        .await
        .map_err(|e| ApiError::from_service_error(e, ""))?;

    Ok(Json(UploadArtifactResponse { release, artifact }))
}

/// 匿名流式下载托管的 PZAgent 二进制（支持 `version=latest`，便于裸机 curl/PowerShell 与 Agent 自升级直连）。
async fn download_agent_release_artifact(
    State(state): State<AppState>,
    Path(version): Path<String>,
    Query(query): Query<DownloadArtifactQuery>,
) -> ApiResult<Response<Body>> {
    let svc = state.agent_releases()?;
    let resolved = svc
        .resolve_download(&version, &query.os, &query.arch)
        .await
        .map_err(|e| ApiError::from_service_error(e, "托管安装包不存在"))?;

    let file = tokio::fs::File::open(&resolved.file_path)
        .await
        .map_err(|e| ApiError::internal(format!("打开托管二进制文件失败: {e}")))?;
    let stream = ReaderStream::new(file);

    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(
            header::CONTENT_LENGTH,
            resolved.artifact.size_bytes.to_string(),
        )
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", resolved.artifact.filename),
        )
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(stream))
        .map_err(|e| ApiError::internal(format!("构造下载响应失败: {e}")))?;

    if let Ok(hv) = HeaderValue::from_str(&resolved.artifact.sha256) {
        resp.headers_mut().insert("x-content-sha256", hv);
    }
    if let Ok(hv) = HeaderValue::from_str(&resolved.artifact.version) {
        resp.headers_mut().insert("x-agent-version", hv);
    }
    Ok(resp)
}

pub fn openapi_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_agent_releases))
        .routes(routes!(check_agent_updates))
        .routes(routes!(update_agent_release_notes, delete_agent_release))
        .routes(routes!(activate_agent_release))
        .routes(routes!(delete_agent_release_artifact))
        .routes(routes!(upgrade_machine_from_hosted))
}

pub fn raw_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/agent-releases/upload",
            post(upload_agent_release_artifact).layer(DefaultBodyLimit::max(
                MAX_AGENT_BINARY_BYTES + 2 * 1024 * 1024,
            )),
        )
        .route(
            "/api/v1/agent-releases/{version}/download",
            get(download_agent_release_artifact),
        )
}
