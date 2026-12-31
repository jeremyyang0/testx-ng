use std::sync::Arc;
use url::Url;
use uuid::Uuid;

use crate::crypto::Cipher;
use crate::domain;
use crate::service::{ServiceError, ServiceResult};
use crate::store::Store;

/// CredentialService 管理加密落盘的 Git 凭据（AES-256-GCM），仅在派发阶段按需解密注入。
pub struct CredentialService {
    repo: Arc<dyn Store>,
    cipher: Cipher,
}

impl CredentialService {
    pub fn new(repo: Arc<dyn Store>, secret_key: &str) -> Self {
        Self {
            repo,
            cipher: Cipher::new(secret_key),
        }
    }

    pub async fn create(
        &self,
        name: &str,
        host_pattern: &str,
        auth_type: &str,
        username: &str,
        plain_secret: &str,
    ) -> ServiceResult<domain::GitCredential> {
        let name = name.trim();
        if name.is_empty() {
            return Err(ServiceError::InvalidInput("凭据名称不能为空".to_string()));
        }
        if plain_secret.trim().is_empty() {
            return Err(ServiceError::InvalidInput(
                "凭据密钥/Token 不能为空".to_string(),
            ));
        }
        let mut auth_type = auth_type.trim().to_ascii_lowercase();
        if auth_type.is_empty() {
            auth_type = "token".to_string();
        }
        if auth_type != "token" && auth_type != "basic" {
            return Err(ServiceError::InvalidInput(
                "auth_type 仅支持 token 或 basic".to_string(),
            ));
        }
        let (ciphertext, nonce) = self
            .cipher
            .encrypt(plain_secret)
            .map_err(|e| ServiceError::Internal(format!("加密 Git 凭据失败: {e}")))?;

        let cred = domain::GitCredential {
            id: Uuid::new_v4().to_string(),
            name: name.to_string(),
            host_pattern: host_pattern.trim().to_string(),
            auth_type,
            username: username.trim().to_string(),
            secret_ciphertext: ciphertext,
            secret_nonce: nonce,
            has_secret: true,
            ..Default::default()
        };
        Ok(self.repo.create_git_credential(cred).await?)
    }

    pub async fn list(&self) -> ServiceResult<Vec<domain::GitCredential>> {
        Ok(self.repo.list_git_credentials().await?)
    }

    pub async fn delete(&self, id: &str) -> ServiceResult<()> {
        Ok(self.repo.delete_git_credential(id).await?)
    }

    /// 按项目绑定 ID 或仓库域名匹配解析解密后的 Git 凭据（仅用于派发，不落日志）。
    pub async fn resolve_for_project(&self, proj: &domain::Project) -> Option<(String, String)> {
        self.resolve_for_repository(&proj.repository, &proj.git_credential_id)
            .await
            .map(|(user, secret, _)| (user, secret))
    }

    /// 按显式凭据 ID 或仓库域名匹配解析解密后的 Git 凭据，返回 `(username, secret, credential_name)`。
    pub async fn resolve_for_repository(
        &self,
        repository: &str,
        git_credential_id: &str,
    ) -> Option<(String, String, String)> {
        let cred_id = git_credential_id.trim();
        if !cred_id.is_empty() {
            if let Ok(cred) = self.repo.get_git_credential(cred_id).await {
                if let Ok(plain) = self
                    .cipher
                    .decrypt(&cred.secret_ciphertext, &cred.secret_nonce)
                {
                    return Some((cred.username, plain, cred.name));
                }
            }
        }
        let repo_trimmed = repository.trim();
        if repo_trimmed.is_empty() {
            return None;
        }
        let parsed = Url::parse(repo_trimmed).ok()?;
        let host = parsed.host_str()?;
        let repo_host = match parsed.port() {
            Some(p) => format!("{}:{}", host.to_ascii_lowercase(), p),
            None => host.to_ascii_lowercase(),
        };
        let creds = self.repo.list_git_credentials().await.ok()?;
        for cred in creds {
            let pattern = cred.host_pattern.trim().to_ascii_lowercase();
            if !pattern.is_empty()
                && (repo_host == pattern || repo_host.ends_with(&format!(".{pattern}")))
            {
                if let Ok(plain) = self
                    .cipher
                    .decrypt(&cred.secret_ciphertext, &cred.secret_nonce)
                {
                    return Some((cred.username, plain, cred.name));
                }
            }
        }
        None
    }
}

/// 仅在 HTTP/HTTPS 仓库未带认证头时生成带认证的拉取地址（调用方严禁打印该值）。
pub fn inject_credentials_into_repo_url(raw_repo: &str, username: &str, secret: &str) -> String {
    let Ok(mut u) = Url::parse(raw_repo.trim()) else {
        return raw_repo.to_string();
    };
    if (u.scheme() != "http" && u.scheme() != "https")
        || !u.username().is_empty()
        || u.password().is_some()
    {
        return raw_repo.to_string();
    }
    let user = if username.trim().is_empty() {
        "oauth2"
    } else {
        username.trim()
    };
    if u.set_username(user).is_err() || u.set_password(Some(secret)).is_err() {
        return raw_repo.to_string();
    }
    u.to_string()
}
