use chrono::Utc;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::warn;

use crate::domain;
use crate::service::{ServiceError, ServiceResult};
use crate::store::Store;

/// 上传单个二进制包最大体积限制（128 MiB）。
pub const MAX_AGENT_BINARY_BYTES: usize = 128 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct UploadArtifactInput {
    pub version: String,
    pub os: String,
    pub arch: String,
    pub notes: Option<String>,
    pub set_active: bool,
    pub original_filename: Option<String>,
    pub bytes: Vec<u8>,
    pub uploaded_by: String,
}

#[derive(Debug, Clone)]
pub struct ResolvedDownload {
    pub artifact: domain::AgentReleaseArtifact,
    pub file_path: PathBuf,
}

/// PZAgent 发行版本托管与更新检测服务。
pub struct AgentReleaseService {
    repo: Arc<dyn Store>,
    storage_dir: PathBuf,
    public_base_url: String,
}

impl AgentReleaseService {
    pub fn new(repo: Arc<dyn Store>, storage_dir: impl AsRef<Path>, public_base_url: &str) -> Self {
        Self {
            repo,
            storage_dir: storage_dir.as_ref().to_path_buf(),
            public_base_url: public_base_url.trim().trim_end_matches('/').to_string(),
        }
    }

    pub fn public_base_url(&self) -> &str {
        &self.public_base_url
    }

    pub async fn list_releases(&self) -> ServiceResult<Vec<domain::AgentRelease>> {
        Ok(self.repo.list_agent_releases().await?)
    }

    pub async fn get_active_release(&self) -> ServiceResult<Option<domain::AgentRelease>> {
        Ok(self.repo.get_active_agent_release().await?)
    }

    pub async fn get_release(&self, raw_version: &str) -> ServiceResult<domain::AgentRelease> {
        let ver =
            domain::normalize_agent_version(raw_version).map_err(ServiceError::InvalidInput)?;
        Ok(self.repo.get_agent_release(&ver).await?)
    }

    /// 上传（或替换）指定版本与 OS/Arch 的 PZAgent 二进制，自动校验 PE/ELF 魔数并计算 SHA-256。
    pub async fn upload_artifact(
        &self,
        input: UploadArtifactInput,
    ) -> ServiceResult<(domain::AgentRelease, domain::AgentReleaseArtifact)> {
        let version =
            domain::normalize_agent_version(&input.version).map_err(ServiceError::InvalidInput)?;
        let os = domain::normalize_release_os(&input.os).map_err(ServiceError::InvalidInput)?;
        let arch =
            domain::normalize_release_arch(&input.arch).map_err(ServiceError::InvalidInput)?;

        if input.bytes.is_empty() {
            return Err(ServiceError::InvalidInput("上传文件不能为空".to_string()));
        }
        if input.bytes.len() > MAX_AGENT_BINARY_BYTES {
            return Err(ServiceError::InvalidInput(format!(
                "二进制包体积超过上限 ({} MB)",
                MAX_AGENT_BINARY_BYTES / (1024 * 1024)
            )));
        }
        domain::verify_binary_magic(os, &input.bytes).map_err(ServiceError::InvalidInput)?;

        let sha256 = hex::encode(Sha256::digest(&input.bytes));
        let filename = domain::canonical_artifact_filename(&version, os, arch);
        let rel_dir = PathBuf::from(&version).join(format!("{os}-{arch}"));
        let rel_path = rel_dir.join(&filename);
        let abs_dir = self.storage_dir.join(&rel_dir);
        let abs_path = self.storage_dir.join(&rel_path);

        tokio::fs::create_dir_all(&abs_dir)
            .await
            .map_err(|e| ServiceError::Internal(format!("创建版本存储目录失败: {e}")))?;

        let tmp_path = abs_path.with_extension("upload.tmp");
        tokio::fs::write(&tmp_path, &input.bytes)
            .await
            .map_err(|e| ServiceError::Internal(format!("写入临时二进制文件失败: {e}")))?;
        if tokio::fs::try_exists(&abs_path).await.unwrap_or(false) {
            let _ = tokio::fs::remove_file(&abs_path).await;
        }
        tokio::fs::rename(&tmp_path, &abs_path)
            .await
            .map_err(|e| ServiceError::Internal(format!("落盘二进制文件失败: {e}")))?;

        let existing_release = self.repo.get_agent_release(&version).await.ok();
        let has_active_already = self.repo.get_active_agent_release().await?.is_some();
        let should_be_active = input.set_active
            || existing_release.as_ref().is_some_and(|r| r.is_active)
            || !has_active_already;

        let next_notes = match input.notes {
            Some(n) if !n.trim().is_empty() => n.trim().to_string(),
            Some(_) => existing_release
                .as_ref()
                .map(|r| r.notes.clone())
                .unwrap_or_default(),
            None => existing_release
                .as_ref()
                .map(|r| r.notes.clone())
                .unwrap_or_default(),
        };

        let actor = if input.uploaded_by.trim().is_empty() {
            "admin".to_string()
        } else {
            input.uploaded_by.trim().to_string()
        };

        let now = Utc::now();
        let _ = self
            .repo
            .upsert_agent_release(domain::AgentRelease {
                version: version.clone(),
                notes: next_notes,
                is_active: should_be_active,
                published_by: existing_release
                    .as_ref()
                    .map(|r| r.published_by.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| actor.clone()),
                created_at: existing_release
                    .as_ref()
                    .map(|r| r.created_at)
                    .unwrap_or(now),
                updated_at: now,
                artifacts: Vec::new(),
            })
            .await?;

        let artifact = self
            .repo
            .upsert_agent_release_artifact(domain::AgentReleaseArtifact {
                id: format!("{version}:{os}:{arch}"),
                version: version.clone(),
                os: os.to_string(),
                arch: arch.to_string(),
                filename,
                storage_rel_path: rel_path.to_string_lossy().replace('\\', "/"),
                size_bytes: input.bytes.len() as i64,
                sha256,
                download_count: 0,
                uploaded_by: actor,
                uploaded_at: now,
            })
            .await?;

        let release = self.repo.get_agent_release(&version).await?;
        Ok((release, artifact))
    }

    pub async fn update_release_notes(
        &self,
        raw_version: &str,
        notes: &str,
    ) -> ServiceResult<domain::AgentRelease> {
        let ver =
            domain::normalize_agent_version(raw_version).map_err(ServiceError::InvalidInput)?;
        let mut existing = self.repo.get_agent_release(&ver).await?;
        existing.notes = notes.trim().to_string();
        Ok(self.repo.upsert_agent_release(existing).await?)
    }

    pub async fn set_active_release(
        &self,
        raw_version: &str,
    ) -> ServiceResult<domain::AgentRelease> {
        let ver =
            domain::normalize_agent_version(raw_version).map_err(ServiceError::InvalidInput)?;
        let existing = self.repo.get_agent_release(&ver).await?;
        if existing.artifacts.is_empty() {
            return Err(ServiceError::InvalidInput(
                "该版本尚未上传任何平台安装包，无法设为当前推荐版本".to_string(),
            ));
        }
        Ok(self.repo.set_active_agent_release(&ver).await?)
    }

    pub async fn delete_release(&self, raw_version: &str) -> ServiceResult<()> {
        let ver =
            domain::normalize_agent_version(raw_version).map_err(ServiceError::InvalidInput)?;
        let existing = self.repo.get_agent_release(&ver).await?;
        if existing.is_active {
            let all = self.repo.list_agent_releases().await?;
            if all.len() > 1 {
                return Err(ServiceError::Conflict(
                    "当前推荐版本不可直接删除，请先将其他版本设为推荐版本后再删除".to_string(),
                ));
            }
        }
        self.repo.delete_agent_release(&ver).await?;
        let ver_dir = self.storage_dir.join(&ver);
        if let Err(err) = tokio::fs::remove_dir_all(&ver_dir).await {
            if err.kind() != std::io::ErrorKind::NotFound {
                warn!(version = %ver, error = %err, "删除版本存储目录失败");
            }
        }
        Ok(())
    }

    pub async fn delete_artifact(
        &self,
        raw_version: &str,
        raw_os: &str,
        raw_arch: &str,
    ) -> ServiceResult<()> {
        let ver =
            domain::normalize_agent_version(raw_version).map_err(ServiceError::InvalidInput)?;
        let os = domain::normalize_release_os(raw_os).map_err(ServiceError::InvalidInput)?;
        let arch = match raw_arch.trim().to_ascii_lowercase().as_str() {
            "amd64" | "x86_64" | "x64" => "amd64",
            "arm64" | "aarch64" => "arm64",
            other => {
                return Err(ServiceError::InvalidInput(format!(
                    "不支持的 CPU 架构: {other}"
                )))
            }
        };
        let art = self.repo.get_agent_release_artifact(&ver, os, arch).await?;
        self.repo
            .delete_agent_release_artifact(&ver, os, arch)
            .await?;
        let full = self.resolve_safe_storage_path(&art.storage_rel_path);
        if let Ok(path) = full {
            let _ = tokio::fs::remove_file(&path).await;
            if let Some(parent) = path.parent() {
                let _ = tokio::fs::remove_dir(parent).await;
            }
        }
        Ok(())
    }

    /// 按版本号（支持 `latest` 指向当前推荐版本）与 OS/Arch 解析可下载文件并增加下载计数。
    pub async fn resolve_download(
        &self,
        version_or_latest: &str,
        raw_os: &str,
        raw_arch: &str,
    ) -> ServiceResult<ResolvedDownload> {
        let os = domain::normalize_release_os(raw_os).map_err(ServiceError::InvalidInput)?;
        let arch = domain::normalize_release_arch(raw_arch).map_err(ServiceError::InvalidInput)?;

        let version = if version_or_latest.trim().eq_ignore_ascii_case("latest") {
            let active = self.repo.get_active_agent_release().await?.ok_or_else(|| {
                ServiceError::NotFound("平台尚未配置任何推荐 Agent 版本".to_string())
            })?;
            active.version
        } else {
            domain::normalize_agent_version(version_or_latest)
                .map_err(ServiceError::InvalidInput)?
        };

        let artifact = self
            .repo
            .get_agent_release_artifact(&version, os, arch)
            .await
            .map_err(|e| match e {
                crate::store::StoreError::NotFound => ServiceError::NotFound(format!(
                    "版本 v{version} 尚未上传 {os}/{arch} 平台的安装包"
                )),
                other => ServiceError::from(other),
            })?;

        let file_path = self.resolve_safe_storage_path(&artifact.storage_rel_path)?;
        if !tokio::fs::try_exists(&file_path).await.unwrap_or(false) {
            return Err(ServiceError::NotFound(format!(
                "托管二进制文件缺失 ({})，请管理员重新上传",
                artifact.filename
            )));
        }

        let _ = self
            .repo
            .increment_agent_release_download(&artifact.id)
            .await;
        Ok(ResolvedDownload {
            artifact,
            file_path,
        })
    }

    /// 解析用于触发单机升级的托管二进制（不增加下载计数；实际计数在 Agent 下载时累加）。
    pub async fn resolve_artifact_for_machine(
        &self,
        machine: &domain::Machine,
        requested_version: Option<&str>,
    ) -> ServiceResult<(String, domain::AgentReleaseArtifact)> {
        let os =
            domain::normalize_machine_os(&machine.os_type, &machine.os_raw).ok_or_else(|| {
                ServiceError::InvalidInput(format!(
                    "无法识别测试机操作系统（os_type={}, os_raw={}），当前仅支持 windows 与 linux",
                    machine.os_type, machine.os_raw
                ))
            })?;
        let raw_arch = domain::normalize_machine_arch(&machine.arch).ok_or_else(|| {
            ServiceError::InvalidInput(format!(
                "无法识别测试机 CPU 架构（arch={}），当前仅支持 amd64",
                machine.arch
            ))
        })?;
        let arch = domain::normalize_release_arch(raw_arch).map_err(ServiceError::InvalidInput)?;

        let version = match requested_version.map(str::trim).filter(|s| !s.is_empty()) {
            Some(v) if v.eq_ignore_ascii_case("latest") => {
                let active = self.repo.get_active_agent_release().await?.ok_or_else(|| {
                    ServiceError::NotFound("平台尚未设置当前推荐 Agent 版本".to_string())
                })?;
                active.version
            }
            Some(v) => domain::normalize_agent_version(v).map_err(ServiceError::InvalidInput)?,
            None => {
                let active = self.repo.get_active_agent_release().await?.ok_or_else(|| {
                    ServiceError::NotFound("平台尚未设置当前推荐 Agent 版本".to_string())
                })?;
                active.version
            }
        };

        let artifact = self
            .repo
            .get_agent_release_artifact(&version, os, arch)
            .await
            .map_err(|e| match e {
                crate::store::StoreError::NotFound => ServiceError::NotFound(format!(
                    "托管版本 v{version} 缺少 {os}/{arch} 安装包，请先在「Agent 版本」上传"
                )),
                other => ServiceError::from(other),
            })?;

        let file_path = self.resolve_safe_storage_path(&artifact.storage_rel_path)?;
        if !tokio::fs::try_exists(&file_path).await.unwrap_or(false) {
            return Err(ServiceError::NotFound(format!(
                "磁盘文件缺失 ({})，请管理员重新上传",
                artifact.filename
            )));
        }
        Ok((version, artifact))
    }

    /// 检测全部机器相对于当前推荐版本的更新状态。
    pub async fn check_machines_updates(
        &self,
        machines: &[domain::Machine],
    ) -> ServiceResult<(String, Vec<domain::MachineUpdateCheck>)> {
        let active = self.repo.get_active_agent_release().await?;
        let active_ver = active
            .as_ref()
            .map(|r| r.version.clone())
            .unwrap_or_default();
        let items = machines
            .iter()
            .map(|m| evaluate_machine_update(m, active.as_ref()))
            .collect();
        Ok((active_ver, items))
    }

    fn resolve_safe_storage_path(&self, rel: &str) -> ServiceResult<PathBuf> {
        let cleaned = rel.trim().replace('\\', "/");
        if cleaned.is_empty()
            || cleaned.starts_with('/')
            || cleaned.split('/').any(|seg| seg == ".." || seg.is_empty())
        {
            return Err(ServiceError::InvalidInput("非法的存储相对路径".to_string()));
        }
        Ok(self.storage_dir.join(cleaned))
    }
}

/// 纯函数：按当前推荐版本评估单台测试机的 Agent 更新状态（复用于列表聚合与检测更新接口）。
pub fn evaluate_machine_update(
    machine: &domain::Machine,
    active_release: Option<&domain::AgentRelease>,
) -> domain::MachineUpdateCheck {
    let norm_os = domain::normalize_machine_os(&machine.os_type, &machine.os_raw);
    let norm_arch = domain::normalize_machine_arch(&machine.arch);

    let mut check = domain::MachineUpdateCheck {
        machine_code: machine.machine_code.clone(),
        machine_name: machine.display_name().to_string(),
        online: machine.agent_status == "online",
        current_version: machine.agent_version.clone(),
        normalized_os: norm_os.unwrap_or_default().to_string(),
        normalized_arch: norm_arch.unwrap_or_default().to_string(),
        target_version: active_release
            .map(|r| r.version.clone())
            .unwrap_or_default(),
        update_state: domain::UPDATE_STATE_NO_PACKAGE.to_string(),
        artifact: None,
    };

    let (Some(os), Some(arch)) = (norm_os, norm_arch) else {
        check.update_state = domain::UPDATE_STATE_UNSUPPORTED.to_string();
        return check;
    };

    if !domain::ENABLED_AGENT_ARCHS.contains(&arch) {
        check.update_state = domain::UPDATE_STATE_UNSUPPORTED.to_string();
        return check;
    }

    let Some(rel) = active_release else {
        check.update_state = domain::UPDATE_STATE_NO_PACKAGE.to_string();
        return check;
    };

    let Some(art) = rel
        .artifacts
        .iter()
        .find(|a| a.os == os && a.arch == arch)
        .cloned()
    else {
        check.update_state = domain::UPDATE_STATE_NO_PACKAGE.to_string();
        return check;
    };

    check.artifact = Some(art);
    if machine.agent_version.trim().is_empty()
        || domain::compare_semver(&machine.agent_version, &rel.version) == Ordering::Less
    {
        check.update_state = domain::UPDATE_STATE_AVAILABLE.to_string();
    } else {
        check.update_state = domain::UPDATE_STATE_UP_TO_DATE.to_string();
    }
    check
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::memory::MemoryStore;

    #[tokio::test]
    async fn upload_activate_download_and_update_check_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(MemoryStore::new());
        let svc = AgentReleaseService::new(store, dir.path(), "http://192.168.1.10:18090");

        // 非法魔数拒绝
        let bad = svc
            .upload_artifact(UploadArtifactInput {
                version: "1.0.0".into(),
                os: "windows".into(),
                arch: "amd64".into(),
                notes: None,
                set_active: true,
                original_filename: None,
                bytes: b"not-pe".to_vec(),
                uploaded_by: "admin".into(),
            })
            .await;
        assert!(bad.is_err());

        // arm64 预留拒绝
        let reserved = svc
            .upload_artifact(UploadArtifactInput {
                version: "1.0.0".into(),
                os: "linux".into(),
                arch: "arm64".into(),
                notes: None,
                set_active: false,
                original_filename: None,
                bytes: b"\x7fELFdummy".to_vec(),
                uploaded_by: "admin".into(),
            })
            .await;
        assert!(reserved.is_err());

        // 正常上传 Windows + Linux 1.0.1 并设为推荐
        let (rel_win, art_win) = svc
            .upload_artifact(UploadArtifactInput {
                version: "v1.0.1".into(),
                os: "windows".into(),
                arch: "amd64".into(),
                notes: Some("首版托管".into()),
                set_active: true,
                original_filename: Some("pzagent.exe".into()),
                bytes: b"MZ\x90\x00test-win-bin".to_vec(),
                uploaded_by: "admin".into(),
            })
            .await
            .unwrap();
        assert_eq!(rel_win.version, "1.0.1");
        assert!(rel_win.is_active);
        assert_eq!(art_win.filename, "pzagent-1.0.1-windows-amd64.exe");
        assert_eq!(art_win.sha256.len(), 64);

        let dl = svc
            .resolve_download("latest", "windows", "amd64")
            .await
            .unwrap();
        assert_eq!(dl.artifact.sha256, art_win.sha256);
        assert!(dl.file_path.is_file());

        // 检测机器更新状态
        let machines = vec![
            domain::Machine {
                machine_code: "m1".into(),
                os_type: "Win10".into(),
                arch: "x86_64".into(),
                agent_version: "1.0.0".into(),
                agent_status: "online".into(),
                ..Default::default()
            },
            domain::Machine {
                machine_code: "m2".into(),
                os_type: "Win11".into(),
                arch: "amd64".into(),
                agent_version: "1.0.1".into(),
                agent_status: "online".into(),
                ..Default::default()
            },
            domain::Machine {
                machine_code: "m3".into(),
                os_type: "Ubuntu 22.04".into(),
                arch: "x86_64".into(),
                agent_version: "1.0.0".into(),
                agent_status: "online".into(),
                ..Default::default()
            },
        ];
        let (active_ver, checks) = svc.check_machines_updates(&machines).await.unwrap();
        assert_eq!(active_ver, "1.0.1");
        assert_eq!(checks[0].update_state, domain::UPDATE_STATE_AVAILABLE);
        assert_eq!(checks[1].update_state, domain::UPDATE_STATE_UP_TO_DATE);
        assert_eq!(checks[2].update_state, domain::UPDATE_STATE_NO_PACKAGE);
    }
}
