use chrono::{Duration as ChronoDuration, Utc};
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use utoipa::ToSchema;

use crate::domain;
use crate::service::{RBACService, ServiceError, ServiceResult};

/// AuthClaims 使用标准 HS256 JWT 声明携带用户身份与超级管理员标识。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct AuthClaims {
    #[serde(rename = "uid", default, skip_serializing_if = "String::is_empty")]
    pub user_id: String,
    #[serde(rename = "sub", default)]
    pub username: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub is_superuser: bool,
    #[serde(default)]
    pub exp: i64,
    #[serde(default)]
    pub iat: i64,
}

#[derive(Debug, Serialize, Deserialize)]
struct JwtClaims {
    #[serde(rename = "uid", default, skip_serializing_if = "String::is_empty")]
    user_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    role: String,
    #[serde(default)]
    is_superuser: bool,
    sub: String,
    #[serde(default)]
    iss: String,
    iat: i64,
    exp: i64,
}

/// AuthService 基于 jsonwebtoken 提供 HS256 JWT 签发与校验，并对接 RBACService 实现多用户鉴权。
pub struct AuthService {
    enabled: bool,
    guest_read_enabled: RwLock<bool>,
    admin_username: String,
    admin_password: String,
    secret: Vec<u8>,
    token_ttl: Duration,
    rbac: RwLock<Option<Arc<RBACService>>>,
}

impl AuthService {
    pub fn new(enabled: bool, admin_user: &str, admin_pass: &str, jwt_secret: &str) -> Self {
        let admin_user = if admin_user.trim().is_empty() {
            "admin".to_string()
        } else {
            admin_user.to_string()
        };
        let admin_pass = if admin_pass.trim().is_empty() {
            "admin123".to_string()
        } else {
            admin_pass.to_string()
        };
        Self {
            enabled,
            guest_read_enabled: RwLock::new(false),
            admin_username: admin_user,
            admin_password: admin_pass,
            secret: jwt_secret.as_bytes().to_vec(),
            token_ttl: Duration::from_secs(24 * 3600),
            rbac: RwLock::new(None),
        }
    }

    pub fn set_rbac(&self, rbac: Arc<RBACService>) {
        *self.rbac.write().unwrap() = Some(rbac);
    }

    pub fn rbac(&self) -> Option<Arc<RBACService>> {
        self.rbac.read().unwrap().clone()
    }

    pub fn set_guest_read_enabled(&self, enabled: bool) {
        *self.guest_read_enabled.write().unwrap() = enabled;
    }

    pub fn guest_read_enabled(&self) -> bool {
        *self.guest_read_enabled.read().unwrap()
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn admin_username(&self) -> &str {
        &self.admin_username
    }

    pub fn admin_password(&self) -> &str {
        &self.admin_password
    }

    pub async fn login(
        &self,
        username: &str,
        password: &str,
    ) -> ServiceResult<(String, AuthClaims, Option<domain::User>)> {
        let now = Utc::now();
        let ttl_secs = self.token_ttl.as_secs() as i64;

        if let Some(rbac) = self.rbac() {
            let u = rbac.authenticate(username, password).await?;
            let role_label = if u.is_superuser {
                "admin".to_string()
            } else if let Some(first) = u.roles.first() {
                first.code.clone()
            } else {
                "user".to_string()
            };
            let claims = AuthClaims {
                user_id: u.id.clone(),
                username: u.username.clone(),
                role: role_label,
                is_superuser: u.is_superuser,
                iat: now.timestamp(),
                exp: (now + ChronoDuration::seconds(ttl_secs)).timestamp(),
            };
            let token = self.sign(&claims)?;
            return Ok((token, claims, Some(u)));
        }

        // 未挂载 RBACService 时的最小单管理员回退模式（保持轻量单测兼容）
        let user_ok = constant_time_eq(username.trim().as_bytes(), self.admin_username.as_bytes());
        let pass_ok = constant_time_eq(password.as_bytes(), self.admin_password.as_bytes());
        if !user_ok || !pass_ok {
            return Err(ServiceError::Unauthorized);
        }
        let claims = AuthClaims {
            user_id: String::new(),
            username: self.admin_username.clone(),
            role: "admin".to_string(),
            is_superuser: true,
            iat: now.timestamp(),
            exp: (now + ChronoDuration::seconds(ttl_secs)).timestamp(),
        };
        let token = self.sign(&claims)?;
        Ok((token, claims, None))
    }

    pub fn verify(&self, raw_token: &str) -> ServiceResult<AuthClaims> {
        let raw_token = raw_token.trim();
        if raw_token.is_empty() {
            return Err(ServiceError::Unauthorized);
        }
        let mut validation = Validation::new(Algorithm::HS256);
        validation.leeway = 0;
        validation.validate_exp = true;
        let data = decode::<JwtClaims>(
            raw_token,
            &DecodingKey::from_secret(&self.secret),
            &validation,
        )
        .map_err(|_| ServiceError::Unauthorized)?;
        let c = data.claims;
        if c.sub.is_empty() || c.exp == 0 || c.iat == 0 {
            return Err(ServiceError::Unauthorized);
        }
        Ok(AuthClaims {
            user_id: c.user_id,
            username: c.sub,
            role: c.role,
            is_superuser: c.is_superuser,
            iat: c.iat,
            exp: c.exp,
        })
    }

    pub fn sign_delegated_token(
        &self,
        user: Option<&domain::User>,
        ttl_secs: i64,
    ) -> ServiceResult<String> {
        let now = Utc::now();
        let ttl = ttl_secs.clamp(30, 14_400);
        let claims = if let Some(u) = user {
            let role_label = if u.is_superuser {
                "admin".to_string()
            } else if let Some(first) = u.roles.first() {
                first.code.clone()
            } else {
                "user".to_string()
            };
            AuthClaims {
                user_id: u.id.clone(),
                username: u.username.clone(),
                role: role_label,
                is_superuser: u.is_superuser,
                iat: now.timestamp(),
                exp: (now + ChronoDuration::seconds(ttl)).timestamp(),
            }
        } else {
            AuthClaims {
                user_id: String::new(),
                username: self.admin_username.clone(),
                role: "admin".to_string(),
                is_superuser: true,
                iat: now.timestamp(),
                exp: (now + ChronoDuration::seconds(ttl)).timestamp(),
            }
        };
        self.sign(&claims)
    }

    fn sign(&self, claims: &AuthClaims) -> ServiceResult<String> {
        let jc = JwtClaims {
            user_id: claims.user_id.clone(),
            role: claims.role.clone(),
            is_superuser: claims.is_superuser,
            sub: claims.username.clone(),
            iss: "testx-ng".to_string(),
            iat: claims.iat,
            exp: claims.exp,
        };
        encode(
            &Header::new(Algorithm::HS256),
            &jc,
            &EncodingKey::from_secret(&self.secret),
        )
        .map_err(|e| ServiceError::Internal(format!("签发 JWT 失败: {e}")))
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
