use chrono::{Duration as ChronoDuration, Utc};
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

use crate::domain;
use crate::service::{ServiceError, ServiceResult};
use crate::store::{Store, StoreError};

/// TokenService 负责签发、哈希校验与即时吊销单次任务角色 run_token。
pub struct TokenService {
    repo: Arc<dyn Store>,
}

impl TokenService {
    pub fn new(repo: Arc<dyn Store>) -> Self {
        Self { repo }
    }

    /// 为指定 (task_id, allocation_id, role) 签发高熵随机 Bearer Token，仅将 SHA-256 哈希落库。
    pub async fn issue(
        &self,
        task_id: &str,
        allocation_id: &str,
        machine_code: &str,
        role: &str,
        ttl: Duration,
    ) -> ServiceResult<(String, domain::RunToken)> {
        let mut buf = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut buf);
        let raw_token = format!("txr_{}", hex::encode(buf));
        let now = Utc::now();
        let ttl_secs = ttl.as_secs().max(2 * 3600) as i64;

        let meta = domain::RunToken {
            id: Uuid::new_v4().to_string(),
            token_hash: hash_token(&raw_token),
            task_id: task_id.to_string(),
            allocation_id: allocation_id.to_string(),
            machine_code: machine_code.to_string(),
            role: role.to_string(),
            expires_at: now + ChronoDuration::seconds(ttl_secs),
            revoked_at: None,
            revoke_reason: String::new(),
            created_at: now,
        };
        self.repo.create_run_token(meta.clone()).await?;
        Ok((raw_token, meta))
    }

    /// 校验 Authorization Bearer 令牌是否匹配目标 task_id 且未过期/未吊销。
    pub async fn verify(
        &self,
        auth_header: &str,
        expected_task_id: &str,
    ) -> ServiceResult<domain::RunToken> {
        let raw = extract_bearer_token(auth_header);
        if raw.is_empty() {
            return Err(ServiceError::TokenInvalid);
        }
        let tok = self
            .repo
            .get_run_token_by_hash(&hash_token(raw))
            .await
            .map_err(|e| match e {
                StoreError::NotFound => ServiceError::TokenInvalid,
                other => ServiceError::from(other),
            })?;
        if tok.task_id != expected_task_id {
            return Err(ServiceError::TokenInvalid);
        }
        if tok.revoked_at.is_some() {
            return Err(ServiceError::TokenRevoked);
        }
        if Utc::now() > tok.expires_at {
            return Err(ServiceError::TokenInvalid);
        }
        Ok(tok)
    }

    pub async fn revoke_task(&self, task_id: &str, reason: &str) -> ServiceResult<()> {
        Ok(self.repo.revoke_run_tokens_by_task(task_id, reason).await?)
    }

    pub async fn revoke_allocation(&self, allocation_id: &str, reason: &str) -> ServiceResult<()> {
        Ok(self
            .repo
            .revoke_run_tokens_by_allocation(allocation_id, reason)
            .await?)
    }
}

pub fn hash_token(raw: &str) -> String {
    let sum = Sha256::digest(raw.as_bytes());
    hex::encode(sum)
}

pub fn extract_bearer_token(header: &str) -> &str {
    let trimmed = header.trim();
    let Some((scheme, token)) = trimmed.split_once(' ') else {
        return "";
    };
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return "";
    }
    token.trim()
}
