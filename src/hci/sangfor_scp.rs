use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures_util::future::join_all;
use hmac::{Hmac, Mac};
use reqwest::Method;
use rsa::traits::PublicKeyParts;
use rsa::{BigUint, Pkcs1v15Encrypt, RsaPublicKey};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::Mutex as AsyncMutex;
use url::Url;
use uuid::Uuid;

use crate::domain;
use crate::hci::{
    build_http_client, first_non_empty, is_deleted_vm_status, is_hci_busy_retryable_message,
    is_vm_not_found_error, is_vm_not_found_message, normalize_power_state, option_bool,
    option_string, truncate_text, CloneVMRequest, CloneVMResult, ClusterConfig, ClusterHealth,
    ConsoleSession, DeleteVMResult, ErrorKind, PowerActionResult, Provider, ProviderError,
    ProviderResult, ProviderTaskStatus, ResizeVMRequest, ResizeVMResult, ServerGroup, VMInfo,
    VMSnapshotInfo,
};

type HmacSha256 = Hmac<Sha256>;

/// 深信服 SCP EC2 AWS4-HMAC-SHA256 签名参数组合（兼容 6.3~6.11 官方文档 p.11/p.6 差异）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EC2SignProfile {
    pub name: String,
    pub region: String,
    pub service: String,
    pub signed_headers: String,
    pub include_query_string: bool,
    pub use_cookie: bool,
}

#[derive(Debug, Clone)]
struct CachedSCPToken {
    token_id: String,
    expires_at: Instant,
    legacy_cookie: String,
}

fn scp_ec2_profiles_cache() -> &'static RwLock<HashMap<String, EC2SignProfile>> {
    static CACHE: OnceLock<RwLock<HashMap<String, EC2SignProfile>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn scp_tokens_cache() -> &'static RwLock<HashMap<String, CachedSCPToken>> {
    static CACHE: OnceLock<RwLock<HashMap<String, CachedSCPToken>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn scp_token_locks() -> &'static RwLock<HashMap<String, Arc<AsyncMutex<()>>>> {
    static LOCKS: OnceLock<RwLock<HashMap<String, Arc<AsyncMutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(|| RwLock::new(HashMap::new()))
}

fn get_token_lock(key: &str) -> Arc<AsyncMutex<()>> {
    if let Some(lock) = scp_token_locks().read().unwrap().get(key).cloned() {
        return lock;
    }
    let mut map = scp_token_locks().write().unwrap();
    map.entry(key.to_string())
        .or_insert_with(|| Arc::new(AsyncMutex::new(())))
        .clone()
}

type CachedGroupScope = (Instant, (Option<String>, Option<HashSet<String>>, String));

fn scp_group_scope_cache() -> &'static RwLock<HashMap<String, CachedGroupScope>> {
    static CACHE: OnceLock<RwLock<HashMap<String, CachedGroupScope>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn scp_az_cache() -> &'static RwLock<HashMap<String, (Instant, String)>> {
    static CACHE: OnceLock<RwLock<HashMap<String, (Instant, String)>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn scp_endpoint_cache() -> &'static RwLock<HashMap<String, &'static str>> {
    static CACHE: OnceLock<RwLock<HashMap<String, &'static str>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn get_cached_endpoint(base_url: &str, kind: &str) -> Option<&'static str> {
    let key = format!("{base_url}|{kind}");
    scp_endpoint_cache().read().unwrap().get(&key).copied()
}

fn set_cached_endpoint(base_url: &str, kind: &str, ep: &'static str) {
    let key = format!("{base_url}|{kind}");
    scp_endpoint_cache().write().unwrap().insert(key, ep);
}

pub fn reset_sangfor_scp_caches() {
    scp_ec2_profiles_cache().write().unwrap().clear();
    scp_tokens_cache().write().unwrap().clear();
    scp_token_locks().write().unwrap().clear();
    scp_group_scope_cache().write().unwrap().clear();
    scp_az_cache().write().unwrap().clear();
    scp_endpoint_cache().write().unwrap().clear();
}

/// 使用开源 `rsa` crate 执行标准 RFC 8017 PKCS#1 v1.5 加密（按 SCP 返回的十六进制模数输出十六进制密文）。
pub fn rsa_pkcs1v15_encrypt_hex(plaintext: &str, modulus_hex: &str) -> ProviderResult<String> {
    let cleaned_ws: String = modulus_hex
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n'))
        .collect();
    let clean = cleaned_ws
        .strip_prefix("0x")
        .or_else(|| cleaned_ws.strip_prefix("0X"))
        .unwrap_or(&cleaned_ws);
    if clean.is_empty() {
        return Err(ProviderError::new(
            ErrorKind::Permanent,
            "深信服 SCP 返回的 RSA 公钥模数为空",
        ));
    }
    let n = BigUint::parse_bytes(clean.as_bytes(), 16).ok_or_else(|| {
        ProviderError::new(ErrorKind::Permanent, "深信服 SCP 返回的 RSA 公钥模数非法")
    })?;
    let e = BigUint::from(0x10001u32);
    let pub_key = RsaPublicKey::new(n, e).map_err(|err| {
        ProviderError::new(
            ErrorKind::Permanent,
            format!("深信服 SCP RSA 公钥非法: {err}"),
        )
    })?;
    let k = pub_key.size();
    let msg = plaintext.as_bytes();
    if msg.len() + 11 > k {
        return Err(ProviderError::new(
            ErrorKind::Permanent,
            "密码长度超过 RSA 公钥最大加密限制",
        ));
    }
    let mut rng = rand::thread_rng();
    let mut out = pub_key
        .encrypt(&mut rng, Pkcs1v15Encrypt, msg)
        .map_err(|err| ProviderError::new(ErrorKind::Permanent, format!("RSA 加密失败: {err}")))?;
    if out.len() < k {
        let mut padded = vec![0u8; k - out.len()];
        padded.extend_from_slice(&out);
        out = padded;
    }
    Ok(hex::encode(out))
}

fn hmac_sha256(key: &[u8], msg: &str) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("hmac key");
    mac.update(msg.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

fn aws_percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn canonical_query_string(raw_query: Option<&str>) -> String {
    let Some(q) = raw_query else {
        return String::new();
    };
    if q.is_empty() {
        return String::new();
    }
    let mut pairs: Vec<(String, String)> = url::form_urlencoded::parse(q.as_bytes())
        .map(|(k, v)| (aws_percent_encode(&k), aws_percent_encode(&v)))
        .collect();
    pairs.sort();
    pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// 构造深信服 SCP EC2 AWS4-HMAC-SHA256 认证请求头（严禁将 host 纳入签名头）。
#[allow(clippy::too_many_arguments)]
pub fn build_ec2_auth_headers(
    method: &str,
    raw_url: &str,
    body: &[u8],
    access_key: &str,
    secret_key: &str,
    profile: &EC2SignProfile,
    cookie_value: &str,
    now_utc: DateTime<Utc>,
) -> BTreeMap<String, String> {
    let amz_date = now_utc.format("%Y%m%dT%H%M%SZ").to_string();
    let date_stamp = now_utc.format("%Y%m%d").to_string();

    let parsed = Url::parse(raw_url).ok();
    let canonical_uri = parsed
        .as_ref()
        .map(|u| {
            let p = u.path();
            if p.is_empty() {
                "/"
            } else {
                p
            }
        })
        .unwrap_or("/");
    let canonical_qs = if profile.include_query_string {
        canonical_query_string(parsed.as_ref().and_then(|u| u.query()))
    } else {
        String::new()
    };

    let payload = if method.eq_ignore_ascii_case("GET") {
        &[][..]
    } else {
        body
    };
    let hashed_payload = hex::encode(Sha256::digest(payload));

    let mut out = BTreeMap::new();
    let mut hdr_map = BTreeMap::new();
    out.insert("X-Amz-Date".to_string(), amz_date.clone());
    hdr_map.insert("x-amz-date".to_string(), amz_date.clone());

    if profile.use_cookie
        || profile
            .signed_headers
            .to_ascii_lowercase()
            .split(';')
            .any(|h| h.trim() == "cookie")
    {
        let ck = if cookie_value.is_empty() {
            format!("aCMPAuthToken={}", Uuid::new_v4().simple())
        } else {
            cookie_value.to_string()
        };
        out.insert("Cookie".to_string(), ck.clone());
        hdr_map.insert("cookie".to_string(), ck);
    }

    let mut sorted_names: Vec<String> = profile
        .signed_headers
        .split(';')
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .collect();
    sorted_names.sort();

    let mut canon_hdrs = String::new();
    for hn in &sorted_names {
        if let Some(v) = hdr_map.get(hn) {
            canon_hdrs.push_str(hn);
            canon_hdrs.push(':');
            canon_hdrs.push_str(v);
            canon_hdrs.push('\n');
        }
    }

    let canon_req = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        method.to_ascii_uppercase(),
        canonical_uri,
        canonical_qs,
        canon_hdrs,
        profile.signed_headers,
        hashed_payload
    );
    let req_hash = hex::encode(Sha256::digest(canon_req.as_bytes()));

    let cred_scope = format!(
        "{}/{}/{}/aws4_request",
        date_stamp, profile.region, profile.service
    );
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{}\n{}\n{}",
        amz_date, cred_scope, req_hash
    );

    let k_date = hmac_sha256(format!("AWS4{secret_key}").as_bytes(), &date_stamp);
    let k_region = hmac_sha256(&k_date, &profile.region);
    let k_service = hmac_sha256(&k_region, &profile.service);
    let k_signing = hmac_sha256(&k_service, "aws4_request");
    let signature = hex::encode(hmac_sha256(&k_signing, &string_to_sign));

    out.insert(
        "Authorization".to_string(),
        format!(
            "AWS4-HMAC-SHA256 Credential={access_key}/{cred_scope}, SignedHeaders={}, Signature={signature}",
            profile.signed_headers
        ),
    );
    out
}

/// 深信服 SCP 6.3~6.11 原生直连驱动。
pub struct SangforSCPProvider {
    cfg: ClusterConfig,
    base_url: String,
    auth_type: String,
    access_key: String,
    secret_key: String,
    ec2_region: String,
    ec2_service: String,
    explicit_signed_hdrs: String,
    explicit_include_qs: bool,
    explicit_use_cookie: bool,
    group_id: String,
    group_name: String,
    include_child_groups: bool,
    az_id: String,
    project_id: String,
    client: reqwest::Client,
}

impl SangforSCPProvider {
    pub fn new(cfg: ClusterConfig) -> ProviderResult<Self> {
        let base = cfg
            .cluster
            .base_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        if base.is_empty() {
            return Err(ProviderError::new(
                ErrorKind::Permanent,
                "深信服 SCP 集群地址（base_url）不能为空",
            ));
        }
        let mut auth_type = cfg.cluster.auth_type.trim().to_ascii_lowercase();
        if auth_type.is_empty() {
            auth_type = "sangfor_ec2".into();
        }
        if auth_type != "sangfor_ec2" && auth_type != "sangfor_token" {
            return Err(ProviderError::new(
                ErrorKind::Permanent,
                "深信服 SCP 鉴权方式仅支持 sangfor_ec2 或 sangfor_token",
            ));
        }
        let access_key = cfg.cluster.auth_username.trim().to_string();
        let secret_key = cfg.plain_auth_secret.clone();
        if access_key.is_empty() || secret_key.is_empty() {
            let cred_name = if auth_type == "sangfor_ec2" {
                "AK / SK"
            } else {
                "用户名 / 密码"
            };
            return Err(ProviderError::new(
                ErrorKind::Permanent,
                format!("深信服 SCP 驱动缺少完整的 {cred_name} 凭据"),
            ));
        }

        let opts = &cfg.cluster.provider_options;
        let mut region = option_string(opts, "region");
        if region.is_empty() {
            region = "cn-south-1".into();
        }
        let mut service = option_string(opts, "service");
        if service.is_empty() {
            service = "open-api".into();
        }
        let timeout = if cfg.cluster.timeout_seconds > 0 {
            Duration::from_secs(cfg.cluster.timeout_seconds.max(3) as u64)
        } else {
            Duration::from_secs(30)
        };
        let client = build_http_client(cfg.cluster.verify_ssl, timeout, true);
        let explicit_signed_hdrs = option_string(opts, "signed_headers");
        let explicit_include_qs = option_bool(opts, "include_query_string", false);
        let explicit_use_cookie = option_bool(opts, "use_cookie", false);
        let group_id = option_string(opts, "group_id");
        let group_name = option_string(opts, "group_name");
        let include_child_groups = option_bool(opts, "include_child_groups", true);
        let az_id = option_string(opts, "az_id");
        let project_id = option_string(opts, "project_id");

        Ok(Self {
            cfg,
            base_url: base,
            auth_type,
            access_key,
            secret_key,
            ec2_region: region,
            ec2_service: service,
            explicit_signed_hdrs,
            explicit_include_qs,
            explicit_use_cookie,
            group_id,
            group_name,
            include_child_groups,
            az_id,
            project_id,
            client,
        })
    }

    fn ec2_cache_key(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.base_url, self.access_key, self.ec2_region, self.ec2_service
        )
    }

    fn ec2_profiles(&self) -> Vec<EC2SignProfile> {
        if !self.explicit_signed_hdrs.is_empty() {
            return vec![EC2SignProfile {
                name: "explicit".into(),
                region: self.ec2_region.clone(),
                service: self.ec2_service.clone(),
                signed_headers: self.explicit_signed_hdrs.clone(),
                include_query_string: self.explicit_include_qs,
                use_cookie: self.explicit_use_cookie,
            }];
        }
        let alt_svc = if self.ec2_service == "open-api" {
            "sdk-api".to_string()
        } else {
            self.ec2_service.clone()
        };
        let candidates = vec![
            EC2SignProfile {
                name: "p11_path_xamzdate_no_qs".into(),
                region: self.ec2_region.clone(),
                service: self.ec2_service.clone(),
                signed_headers: "path;x-amz-date".into(),
                include_query_string: false,
                use_cookie: false,
            },
            EC2SignProfile {
                name: "xamzdate_only_no_qs".into(),
                region: self.ec2_region.clone(),
                service: self.ec2_service.clone(),
                signed_headers: "x-amz-date".into(),
                include_query_string: false,
                use_cookie: false,
            },
            EC2SignProfile {
                name: "p6_cookie_xamzdate_no_qs".into(),
                region: self.ec2_region.clone(),
                service: alt_svc,
                signed_headers: "cookie;x-amz-date".into(),
                include_query_string: false,
                use_cookie: true,
            },
            EC2SignProfile {
                name: "p11_path_xamzdate_with_cookie".into(),
                region: self.ec2_region.clone(),
                service: self.ec2_service.clone(),
                signed_headers: "path;x-amz-date".into(),
                include_query_string: false,
                use_cookie: true,
            },
            EC2SignProfile {
                name: "xamzdate_only_with_qs".into(),
                region: self.ec2_region.clone(),
                service: self.ec2_service.clone(),
                signed_headers: "x-amz-date".into(),
                include_query_string: true,
                use_cookie: false,
            },
            EC2SignProfile {
                name: "p11_path_xamzdate_with_qs".into(),
                region: self.ec2_region.clone(),
                service: self.ec2_service.clone(),
                signed_headers: "path;x-amz-date".into(),
                include_query_string: true,
                use_cookie: false,
            },
        ];

        let cached = scp_ec2_profiles_cache()
            .read()
            .unwrap()
            .get(&self.ec2_cache_key())
            .cloned();
        let Some(cached) = cached else {
            return candidates;
        };
        let mut out = Vec::with_capacity(candidates.len());
        out.push(cached.clone());
        for c in candidates {
            if c != cached {
                out.push(c);
            }
        }
        out
    }

    fn build_url(&self, path: &str, params: &BTreeMap<String, String>) -> String {
        let base = format!("{}/{}", self.base_url, path.trim_start_matches('/'));
        if params.is_empty() {
            return base;
        }
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in params {
            if !v.trim().is_empty() {
                serializer.append_pair(k, v);
            }
        }
        let qs = serializer.finish();
        if qs.is_empty() {
            base
        } else {
            format!("{base}?{qs}")
        }
    }

    async fn raw_http(
        &self,
        method: Method,
        full_url: &str,
        headers: &BTreeMap<String, String>,
        body: Option<&[u8]>,
    ) -> ProviderResult<(u16, Vec<u8>)> {
        let mut merged: HashMap<String, (String, String)> = HashMap::new();
        merged.insert(
            "user-agent".to_string(),
            ("User-Agent".to_string(), "TestX-HCI/1.0".to_string()),
        );
        for (k, v) in &self.cfg.extra_headers {
            let kt = k.trim();
            if !kt.is_empty() {
                merged.insert(kt.to_ascii_lowercase(), (kt.to_string(), v.clone()));
            }
        }
        for (k, v) in headers {
            let kt = k.trim();
            if !kt.is_empty() {
                merged.insert(kt.to_ascii_lowercase(), (kt.to_string(), v.clone()));
            }
        }

        let mut req = self.client.request(method.clone(), full_url);
        for (_, (k, v)) in merged {
            req = req.header(k.as_str(), v.as_str());
        }
        if let Some(b) = body {
            if !b.is_empty() {
                req = req.body(b.to_vec());
            }
        }
        let resp = req.send().await.map_err(|e| {
            ProviderError::new(
                ErrorKind::Transient,
                format!("连接深信服 SCP 失败 ({method}): {e}"),
            )
        })?;
        let status = resp.status().as_u16();
        let raw = resp.bytes().await.unwrap_or_default().to_vec();
        Ok((status, raw))
    }

    async fn acquire_token(&self, force_refresh: bool) -> ProviderResult<CachedSCPToken> {
        let key = format!("{}|{}", self.base_url, self.access_key);
        if !force_refresh {
            if let Some(cached) = scp_tokens_cache().read().unwrap().get(&key).cloned() {
                if cached.expires_at > Instant::now() + Duration::from_secs(300) {
                    return Ok(cached);
                }
            }
        }

        let lock = get_token_lock(&key);
        let _guard = lock.lock().await;
        if !force_refresh {
            if let Some(cached) = scp_tokens_cache().read().unwrap().get(&key).cloned() {
                if cached.expires_at > Instant::now() + Duration::from_secs(300) {
                    return Ok(cached);
                }
            }
        }

        let bootstrap_cookie = format!("aCMPAuthToken={}", Uuid::new_v4().simple());
        let attempts = [
            ("/janus/v2/public-key", false),
            ("/janus/public-key", true),
            ("/janus/v2/public-key", true),
            ("/janus/public-key", false),
        ];

        let mut modulus_hex = String::new();
        let mut legacy_cookie = String::new();
        let mut last_err = String::new();

        for (path, with_cookie) in attempts {
            let mut hdrs = BTreeMap::new();
            hdrs.insert("Accept".into(), "application/json".into());
            if with_cookie {
                hdrs.insert("Cookie".into(), bootstrap_cookie.clone());
            }
            let url = self.build_url(path, &BTreeMap::new());
            match self.raw_http(Method::GET, &url, &hdrs, None).await {
                Ok((st, raw)) if (200..300).contains(&st) => match parse_scp_response(st, &raw) {
                    Ok(data) => {
                        let pk = val_str(data.get("public_key"));
                        if !pk.is_empty() {
                            modulus_hex = pk;
                            if with_cookie {
                                legacy_cookie = bootstrap_cookie.clone();
                            }
                            break;
                        }
                    }
                    Err(e) => last_err = e.to_string(),
                },
                Ok((st, raw)) => {
                    last_err = format!(
                        "HTTP {st}: {}",
                        truncate_text(&String::from_utf8_lossy(&raw), 200)
                    );
                }
                Err(e) => last_err = e.to_string(),
            }
        }
        if modulus_hex.is_empty() {
            return Err(ProviderError::with_status(
                ErrorKind::Auth,
                401,
                format!("获取深信服 SCP RSA 公钥模数失败: {last_err}"),
            ));
        }

        let enc_pwd = rsa_pkcs1v15_encrypt_hex(&self.secret_key, &modulus_hex)?;
        let auth_body = serde_json::to_vec(&json!({
            "auth": {
                "passwordCredentials": {
                    "username": self.access_key,
                    "password": enc_pwd,
                }
            }
        }))
        .unwrap_or_default();

        let mut auth_hdrs = BTreeMap::new();
        auth_hdrs.insert("Accept".into(), "application/json".into());
        auth_hdrs.insert("Content-Type".into(), "application/json".into());
        let auth_url = self.build_url("/janus/authenticate", &BTreeMap::new());
        let (mut st, mut raw) = self
            .raw_http(Method::POST, &auth_url, &auth_hdrs, Some(&auth_body))
            .await?;

        if matches!(st, 400 | 401 | 403) {
            let ck = if legacy_cookie.is_empty() {
                bootstrap_cookie.clone()
            } else {
                legacy_cookie.clone()
            };
            auth_hdrs.insert("Cookie".into(), ck.clone());
            let retry = self
                .raw_http(Method::POST, &auth_url, &auth_hdrs, Some(&auth_body))
                .await?;
            st = retry.0;
            raw = retry.1;
            if (200..300).contains(&st) {
                legacy_cookie = ck;
            }
        } else {
            legacy_cookie.clear();
        }

        let data = parse_scp_response(st, &raw)?;
        let access = data.get("access").unwrap_or(&data);
        let mut token_id = access
            .get("token")
            .and_then(|t| t.get("id"))
            .map(|v| val_str(Some(v)))
            .unwrap_or_default();
        if token_id.is_empty() {
            token_id = val_str(access.get("token_id"));
        }
        if token_id.is_empty() {
            return Err(ProviderError::with_status(
                ErrorKind::Auth,
                401,
                "深信服 SCP 认证响应缺少 access.token.id",
            ));
        }
        let tok = CachedSCPToken {
            token_id,
            expires_at: Instant::now() + Duration::from_secs(23 * 3600),
            legacy_cookie,
        };
        scp_tokens_cache().write().unwrap().insert(key, tok.clone());
        Ok(tok)
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        params: &BTreeMap<String, String>,
        body_obj: Option<Value>,
        request_id: &str,
    ) -> ProviderResult<Value> {
        let full_url = self.build_url(path, params);
        let body_bytes = body_obj
            .as_ref()
            .map(|b| serde_json::to_vec(b).unwrap_or_default())
            .unwrap_or_default();
        let body_arg = if body_obj.is_some() {
            Some(body_bytes.as_slice())
        } else {
            None
        };

        let mut base_headers = BTreeMap::new();
        base_headers.insert("Accept".into(), "application/json".into());
        if body_obj.is_some() {
            base_headers.insert("Content-Type".into(), "application/json".into());
        }
        if !request_id.is_empty() && matches!(method, Method::POST | Method::PUT) {
            base_headers.insert("X-Client-Token".into(), request_id.into());
        }

        if self.auth_type == "sangfor_token" {
            for attempt in 0..2 {
                let tok = self.acquire_token(attempt == 1).await?;
                let mut headers = base_headers.clone();
                headers.insert("Authorization".into(), format!("Token {}", tok.token_id));
                if !tok.legacy_cookie.is_empty() {
                    headers.insert("Cookie".into(), tok.legacy_cookie.clone());
                }
                let (st, raw) = self
                    .raw_http(method.clone(), &full_url, &headers, body_arg)
                    .await?;
                if st == 401 && attempt == 0 {
                    continue;
                }
                return parse_scp_response(st, &raw);
            }
            return Err(ProviderError::with_status(
                ErrorKind::Auth,
                401,
                "深信服 SCP Token 认证失败",
            ));
        }

        let cache_key = self.ec2_cache_key();
        let mut last_auth_err: Option<ProviderError> = None;
        for prof in self.ec2_profiles() {
            let mut headers = base_headers.clone();
            let signed = build_ec2_auth_headers(
                method.as_str(),
                &full_url,
                &body_bytes,
                &self.access_key,
                &self.secret_key,
                &prof,
                "",
                Utc::now(),
            );
            headers.extend(signed);

            let (st, raw) = self
                .raw_http(method.clone(), &full_url, &headers, body_arg)
                .await?;
            // 仅 HTTP 401 属于签名变体不匹配，清除缓存并尝试下一个官方变体；
            // HTTP 403 表示签名已通过但无当前接口权限，立即交由 parse_scp_response 返回 403 给调用方（如 health 回退）。
            if st == 401 {
                scp_ec2_profiles_cache().write().unwrap().remove(&cache_key);
                let detail = extract_error_detail(&String::from_utf8_lossy(&raw));
                last_auth_err = Some(ProviderError::with_status(
                    ErrorKind::Auth,
                    401,
                    format!(
                        "深信服 SCP EC2 签名认证失败 (HTTP 401, profile={}): {detail}",
                        prof.name
                    ),
                ));
                continue;
            }
            let parsed = parse_scp_response(st, &raw)?;
            scp_ec2_profiles_cache()
                .write()
                .unwrap()
                .insert(cache_key, prof);
            return Ok(parsed);
        }
        Err(last_auth_err.unwrap_or_else(|| {
            ProviderError::with_status(ErrorKind::Auth, 401, "深信服 SCP EC2 AK/SK 签名认证失败")
        }))
    }

    async fn fetch_all_pages(
        &self,
        path: &str,
        base_params: &BTreeMap<String, String>,
    ) -> ProviderResult<Vec<Map<String, Value>>> {
        let mut out = Vec::new();
        let page_size: usize = 100;
        for page in 0..50 {
            let mut params = base_params.clone();
            params.insert("page_num".into(), page.to_string());
            params.insert("page_size".into(), page_size.to_string());
            let data = self.request(Method::GET, path, &params, None, "").await?;
            if let Value::Array(arr) = data {
                let len = arr.len();
                out.extend(arr.into_iter().filter_map(|v| v.as_object().cloned()));
                if len < page_size {
                    break;
                }
                continue;
            }
            if let Value::Object(ref map) = data {
                if let Some(Value::Array(arr)) = map.get("data") {
                    let page_items: Vec<Map<String, Value>> =
                        arr.iter().filter_map(|v| v.as_object().cloned()).collect();
                    let row_len = page_items.len();
                    out.extend(page_items);
                    if map.contains_key("next_page_num") {
                        let next_page = val_str(map.get("next_page_num"));
                        if next_page.is_empty() || row_len == 0 {
                            break;
                        }
                        continue;
                    }
                    let total = first_positive(&[
                        val_i32(map.get("total_size")),
                        val_i32(map.get("total")),
                    ]);
                    if row_len < page_size || (total > 0 && out.len() >= total as usize) {
                        break;
                    }
                    continue;
                }
                let rows = extract_map_slice(&data);
                if !rows.is_empty() {
                    let row_len = rows.len();
                    out.extend(rows);
                    let total = first_positive(&[
                        val_i32(map.get("total_size")),
                        val_i32(map.get("total")),
                    ]);
                    if row_len < page_size || (total > 0 && out.len() >= total as usize) {
                        break;
                    }
                    continue;
                }
                if !map.is_empty() {
                    out.push(map.clone());
                }
            }
            break;
        }
        Ok(out)
    }

    fn group_scope_cache_key(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}",
            self.base_url,
            self.access_key,
            self.group_id,
            self.group_name,
            self.include_child_groups,
            self.az_id,
            self.project_id
        )
    }

    async fn resolve_group_scope(
        &self,
    ) -> ProviderResult<(Option<String>, Option<HashSet<String>>, String)> {
        if self.group_id.is_empty() && self.group_name.is_empty() {
            return Ok((None, None, self.az_id.clone()));
        }
        let cache_key = self.group_scope_cache_key();
        if let Some((ts, cached)) = scp_group_scope_cache()
            .read()
            .unwrap()
            .get(&cache_key)
            .cloned()
        {
            if ts.elapsed() < Duration::from_secs(60) {
                return Ok(cached);
            }
        }
        let groups = match self.list_groups().await {
            Ok(g) => g,
            Err(err) => {
                if !self.group_id.is_empty() {
                    tracing::warn!(
                        group_id = %self.group_id,
                        error = %err,
                        "拉取深信服 SCP 分组列表失败，退化为直接使用已配置 group_id"
                    );
                    let mut set = HashSet::new();
                    set.insert(self.group_id.clone());
                    return Ok((Some(self.group_id.clone()), Some(set), self.az_id.clone()));
                }
                return Err(ProviderError::new(
                    ErrorKind::Permanent,
                    format!("无法按分组名称解析目标分组 ({}): {err}", self.group_name),
                ));
            }
        };

        let matched: Option<&ServerGroup> = if !self.group_id.is_empty() {
            match groups.iter().find(|g| g.id == self.group_id) {
                Some(g) => Some(g),
                None => {
                    // 兼容直接指定了分组 ID 但当前账号无 /server-groups 完整视图的情况
                    let mut set = HashSet::new();
                    set.insert(self.group_id.clone());
                    let res = (Some(self.group_id.clone()), Some(set), self.az_id.clone());
                    scp_group_scope_cache()
                        .write()
                        .unwrap()
                        .insert(cache_key, (Instant::now(), res.clone()));
                    return Ok(res);
                }
            }
        } else {
            let needle = self.group_name.to_ascii_lowercase();
            let exact = groups.iter().find(|g| {
                g.name.to_ascii_lowercase() == needle || g.path.to_ascii_lowercase() == needle
            });
            let partial = exact.or_else(|| {
                groups
                    .iter()
                    .find(|g| g.name.to_ascii_lowercase().contains(&needle))
            });
            if partial.is_none() {
                return Err(ProviderError::new(
                    ErrorKind::Permanent,
                    format!(
                        "未在深信服 SCP 中找到目标测试虚拟机分组「{}」，为防止误触生产机已中止访问",
                        self.group_name
                    ),
                ));
            }
            partial
        };

        let root = matched.unwrap();
        let mut allowed = HashSet::new();
        allowed.insert(root.id.clone());
        if self.include_child_groups {
            let mut changed = true;
            while changed {
                changed = false;
                for g in &groups {
                    if !allowed.contains(&g.id) && allowed.contains(&g.parent_id) {
                        allowed.insert(g.id.clone());
                        changed = true;
                    }
                }
            }
        }
        let az = if self.az_id.is_empty() {
            root.az_id.clone()
        } else {
            self.az_id.clone()
        };
        let res = (Some(root.id.clone()), Some(allowed), az);
        scp_group_scope_cache()
            .write()
            .unwrap()
            .insert(cache_key, (Instant::now(), res.clone()));
        Ok(res)
    }

    async fn resolve_az_id(&self, hinted: &str) -> String {
        if !self.az_id.is_empty() {
            return self.az_id.clone();
        }
        if !hinted.is_empty() {
            return hinted.to_string();
        }
        let cache_key = format!("{}|{}|{}", self.base_url, self.access_key, self.project_id);
        if let Some((ts, cached)) = scp_az_cache().read().unwrap().get(&cache_key).cloned() {
            if ts.elapsed() < Duration::from_secs(300) {
                return cached;
            }
        }
        let mut params = BTreeMap::new();
        params.insert("type".into(), "hci".into());
        if let Ok(rows) = self.fetch_all_pages("/janus/20180725/azs", &params).await {
            if let Some(first) = rows.first() {
                let id =
                    first_non_empty(&[&val_str(first.get("id")), &val_str(first.get("az_id"))]);
                if !id.is_empty() {
                    scp_az_cache()
                        .write()
                        .unwrap()
                        .insert(cache_key, (Instant::now(), id.clone()));
                }
                return id;
            }
        }
        String::new()
    }

    async fn list_servers_page(
        &self,
        params: &BTreeMap<String, String>,
    ) -> ProviderResult<Vec<Map<String, Value>>> {
        let mut candidates: Vec<&'static str> =
            vec!["/janus/20240725/servers", "/janus/20180725/servers"];
        if let Some(cached) = get_cached_endpoint(&self.base_url, "servers") {
            candidates.retain(|ep| *ep != cached);
            candidates.insert(0, cached);
        }
        let mut last_err: Option<ProviderError> = None;
        for (idx, ep) in candidates.iter().enumerate() {
            match self.fetch_all_pages(ep, params).await {
                Ok(rows) => {
                    set_cached_endpoint(&self.base_url, "servers", ep);
                    return Ok(rows);
                }
                Err(err)
                    if idx + 1 < candidates.len()
                        && (matches!(err.status_code, 400 | 404 | 405)
                            || err.kind == ErrorKind::NotFound) =>
                {
                    last_err = Some(err);
                    continue;
                }
                Err(err) => return Err(err),
            }
        }
        Err(last_err.unwrap_or_else(|| {
            ProviderError::new(ErrorKind::NotFound, "无法查询深信服 SCP 云主机列表")
        }))
    }

    async fn fetch_hosts(&self, az_id: &str) -> ProviderResult<(Vec<Map<String, Value>>, String)> {
        let mut endpoints: Vec<&'static str> = vec![
            "/janus/20240725/hosts",
            "/janus/20190725/hosts",
            "/janus/20180725/hosts",
        ];
        if let Some(cached) = get_cached_endpoint(&self.base_url, "hosts") {
            endpoints.retain(|ep| *ep != cached);
            endpoints.insert(0, cached);
        }
        for ep in endpoints {
            let mut params = BTreeMap::new();
            if !az_id.is_empty() {
                params.insert("az_id".into(), az_id.to_string());
            }
            match self.fetch_all_pages(ep, &params).await {
                Ok(mut hosts) => {
                    if hosts.is_empty() && !az_id.is_empty() {
                        if let Ok(all_hosts) = self.fetch_all_pages(ep, &BTreeMap::new()).await {
                            if !all_hosts.is_empty() {
                                let matched: Vec<_> = all_hosts
                                    .iter()
                                    .filter(|h| val_str(h.get("az_id")) == az_id)
                                    .cloned()
                                    .collect();
                                if !matched.is_empty() {
                                    hosts = matched;
                                } else {
                                    let hci_only: Vec<_> = all_hosts
                                        .iter()
                                        .filter(|h| {
                                            let t = val_str(h.get("type")).to_ascii_lowercase();
                                            matches!(t.as_str(), "" | "h" | "hci")
                                        })
                                        .cloned()
                                        .collect();
                                    hosts = if !hci_only.is_empty() {
                                        hci_only
                                    } else {
                                        all_hosts
                                    };
                                }
                            }
                        }
                    }
                    if !hosts.is_empty() {
                        set_cached_endpoint(&self.base_url, "hosts", ep);
                        return Ok((hosts, ep.to_string()));
                    }
                }
                Err(err) if err.kind == ErrorKind::Auth && err.status_code == 401 => {
                    return Err(err);
                }
                Err(_) => continue,
            }
        }
        Ok((Vec::new(), String::new()))
    }

    async fn fetch_az_detail(&self, az_id: &str) -> ProviderResult<Option<Value>> {
        if az_id.is_empty() {
            return Ok(None);
        }
        let enc = path_escape(az_id);
        let mut prefixes: Vec<&'static str> = vec!["/janus/20200725/azs", "/janus/20180725/azs"];
        if let Some(cached) = get_cached_endpoint(&self.base_url, "az_detail") {
            prefixes.retain(|p| *p != cached);
            prefixes.insert(0, cached);
        }
        for prefix in prefixes {
            let ep = format!("{prefix}/{enc}");
            match self
                .request(Method::GET, &ep, &BTreeMap::new(), None, "")
                .await
            {
                Ok(data) if data.is_object() => {
                    set_cached_endpoint(&self.base_url, "az_detail", prefix);
                    return Ok(Some(data));
                }
                Err(err) if err.kind == ErrorKind::Auth && err.status_code == 401 => {
                    return Err(err);
                }
                _ => continue,
            }
        }
        Ok(None)
    }

    async fn fetch_running_cluster_servers(
        &self,
        az_id: &str,
        cpu_usage_pct: Option<f64>,
    ) -> ProviderResult<(Vec<Map<String, Value>>, bool)> {
        let mut base_params = BTreeMap::new();
        if !az_id.is_empty() {
            base_params.insert("az_id".into(), az_id.to_string());
        }
        if !self.project_id.is_empty() {
            base_params.insert("project_id".into(), self.project_id.clone());
        }

        let mut raw_servers: Option<Vec<Map<String, Value>>> = None;
        for (idx, with_power_filter) in [true, false].into_iter().enumerate() {
            let mut q = base_params.clone();
            if with_power_filter {
                q.insert("power_state".into(), "on".into());
            }
            match self.list_servers_page(&q).await {
                Ok(fetched) => {
                    let should_retry_all = idx == 0
                        && fetched.is_empty()
                        && cpu_usage_pct.map(|p| p >= 5.0).unwrap_or(false);
                    raw_servers = Some(fetched);
                    if should_retry_all {
                        continue;
                    }
                    break;
                }
                Err(err) if err.kind == ErrorKind::Auth && err.status_code == 401 => {
                    return Err(err);
                }
                Err(err) if with_power_filter && err.status_code == 400 => continue,
                Err(_) => return Ok((Vec::new(), false)),
            }
        }

        let Some(rows) = raw_servers else {
            return Ok((Vec::new(), false));
        };

        let mut seen_ids = HashSet::new();
        let mut running = Vec::new();
        for item in rows {
            let vid = first_non_empty(&[&val_str(item.get("id")), &val_str(item.get("vm_id"))]);
            if !vid.is_empty() && !seen_ids.insert(vid) {
                continue;
            }
            if !az_id.is_empty() {
                let item_az = val_str(item.get("az_id"));
                if !item_az.is_empty() && item_az != az_id {
                    continue;
                }
            }
            if is_scp_server_running(&item) {
                running.push(item);
            }
        }
        Ok((running, true))
    }

    async fn get_raw_server_detail(&self, vm_id: &str) -> ProviderResult<Map<String, Value>> {
        let enc = path_escape(vm_id.trim());
        let mut last_err: Option<ProviderError> = None;
        for ep in [
            format!("/janus/20240725/servers/{enc}"),
            format!("/janus/20180725/servers/{enc}"),
        ] {
            match self
                .request(Method::GET, &ep, &BTreeMap::new(), None, "")
                .await
            {
                Ok(data) => {
                    if let Some(obj) = data.as_object() {
                        if let Some(srv) = obj.get("server").and_then(|v| v.as_object()) {
                            return Ok(srv.clone());
                        }
                        return Ok(obj.clone());
                    }
                }
                Err(err) => {
                    let retryable = matches!(err.status_code, 400 | 404 | 405)
                        || err.kind == ErrorKind::NotFound;
                    if err.kind == ErrorKind::Auth && err.status_code == 401 {
                        return Err(err);
                    }
                    last_err = Some(err);
                    if !retryable {
                        break;
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| {
            ProviderError::with_status(
                ErrorKind::NotFound,
                404,
                format!("深信服 SCP /servers/{vm_id} 响应格式不正确"),
            )
        }))
    }

    async fn resolve_target_clone_group_id(
        &self,
        explicit_group_id: Option<&str>,
        source_group_id: Option<&str>,
    ) -> Option<String> {
        if let Some(cleaned) = explicit_group_id.and_then(normalize_scp_group_id) {
            if let Ok(groups) = self.list_groups().await {
                if let Some(g) = groups.iter().find(|g| g.id == cleaned) {
                    return Some(g.id.clone());
                }
                let needle = cleaned.to_ascii_lowercase();
                if let Some(g) = groups
                    .iter()
                    .find(|g| g.name.to_ascii_lowercase() == needle)
                {
                    return Some(g.id.clone());
                }
            }
            return Some(cleaned);
        }

        if !self.group_id.is_empty() || !self.group_name.is_empty() {
            if let Ok((root_gid, _, _)) = self.resolve_group_scope().await {
                if let Some(normalized) = root_gid.as_deref().and_then(normalize_scp_group_id) {
                    return Some(normalized);
                }
            }
        }

        source_group_id.and_then(normalize_scp_group_id)
    }

    async fn stop_vm(
        &self,
        vm_id: &str,
        force: i32,
        request_id: &str,
    ) -> ProviderResult<PowerActionResult> {
        let encoded = path_escape(vm_id.trim());
        let res = self
            .request(
                Method::POST,
                &format!("/janus/20180725/servers/{encoded}/stop"),
                &BTreeMap::new(),
                Some(json!({ "force": if force != 0 { 1 } else { 0 } })),
                request_id,
            )
            .await;
        match res {
            Ok(data) => Ok(PowerActionResult {
                accepted: true,
                already_in_state: false,
                power_state: if force != 0 {
                    domain::HCI_POWER_STOPPED.into()
                } else {
                    domain::HCI_POWER_STOPPING.into()
                },
                provider_task_id: extract_scp_task_id(&data),
                message: String::new(),
            }),
            Err(err) => {
                if is_already_in_target_state_error(&err.message, domain::HCI_POWER_STOPPED) {
                    return Ok(PowerActionResult {
                        accepted: true,
                        already_in_state: true,
                        power_state: domain::HCI_POWER_STOPPED.into(),
                        message: err.message,
                        ..Default::default()
                    });
                }
                if err.kind == ErrorKind::Transient && err.status_code == 429 {
                    if let Ok(vm) = self.get_vm(vm_id).await {
                        if matches!(
                            vm.power_state.as_str(),
                            domain::HCI_POWER_STOPPED | domain::HCI_POWER_STOPPING
                        ) {
                            return Ok(PowerActionResult {
                                accepted: true,
                                already_in_state: vm.power_state == domain::HCI_POWER_STOPPED,
                                power_state: vm.power_state,
                                message: "幂等命中：虚拟机已在关机或已停机".into(),
                                ..Default::default()
                            });
                        }
                    }
                }
                Err(err)
            }
        }
    }
}

#[async_trait]
impl Provider for SangforSCPProvider {
    async fn health(&self) -> ProviderResult<ClusterHealth> {
        let mut provider_version = String::new();
        let mut raw_info = BTreeMap::new();
        raw_info.insert("auth_type".into(), json!(self.auth_type));

        match self
            .request(
                Method::GET,
                "/janus/20180725/system/version",
                &BTreeMap::new(),
                None,
                "",
            )
            .await
        {
            Ok(ver_data) => {
                provider_version = first_non_empty(&[
                    &val_str(ver_data.get("build_version")),
                    &val_str(ver_data.get("version")),
                    &val_str(ver_data.get("scp_version")),
                ]);
                raw_info.insert("version".into(), ver_data);
            }
            Err(err)
                if (err.kind == ErrorKind::Auth && err.status_code == 403)
                    || matches!(err.status_code, 404 | 405) =>
            {
                // 401 为凭据/签名错误必须直接抛出；仅 403（租户角色无版本接口权限）或 404/405 回退到云主机列表验证
                let mut fallback_params = BTreeMap::new();
                fallback_params.insert("page_size".into(), "1".into());
                let _ = self.list_servers_page(&fallback_params).await?;
            }
            Err(err) => return Err(err),
        }

        let (root_group_id, allowed_groups, hinted_az) = self.resolve_group_scope().await?;
        let resolved_az = self.resolve_az_id(&hinted_az).await;
        let cluster_name = if !resolved_az.is_empty() {
            raw_info.insert("az_id".into(), json!(resolved_az));
            let short = &resolved_az[..resolved_az.len().min(8)];
            format!("scp-az-{short}")
        } else {
            self.cfg.cluster.name.clone()
        };

        let mut msg_parts = vec!["深信服 SCP 开放 API 连接正常".to_string()];
        if let Some(ref root_gid) = root_group_id {
            let scoped_cnt = allowed_groups.as_ref().map(|s| s.len()).unwrap_or(1);
            raw_info.insert("group_id".into(), json!(root_gid));
            raw_info.insert("scoped_group_count".into(), json!(scoped_cnt));
            let label = if !self.group_name.is_empty() {
                self.group_name.as_str()
            } else {
                root_gid.as_str()
            };
            msg_parts.push(format!("已锁定测试分组 {label}（含 {scoped_cnt} 个分组）"));
        }

        if let Some(cached_ec2) = scp_ec2_profiles_cache()
            .read()
            .unwrap()
            .get(&self.ec2_cache_key())
            .cloned()
        {
            raw_info.insert("ec2_profile".into(), json!(cached_ec2.name));
        }

        Ok(ClusterHealth {
            status: "ok".into(),
            cluster_name,
            provider_version,
            message: msg_parts.join("；"),
            raw: raw_info,
        })
    }

    async fn list_groups(&self) -> ProviderResult<Vec<ServerGroup>> {
        let mut params = BTreeMap::new();
        if !self.az_id.is_empty() {
            params.insert("az_id".into(), self.az_id.clone());
        }
        if !self.project_id.is_empty() {
            params.insert("project_id".into(), self.project_id.clone());
        }
        let rows = self
            .fetch_all_pages("/janus/20180725/server-groups", &params)
            .await?;
        let mut by_id = HashMap::new();
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let g = ServerGroup {
                id: first_non_empty(&[&val_str(r.get("id")), &val_str(r.get("group_id"))]),
                name: first_non_empty(&[&val_str(r.get("name")), &val_str(r.get("group_name"))]),
                parent_id: first_non_empty(&[
                    &val_str(r.get("parent_id")),
                    &val_str(r.get("parent_group_id")),
                ]),
                az_id: val_str(r.get("az_id")),
                vm_count: val_i32(r.get("server_count")),
                path: String::new(),
            };
            if !g.id.is_empty() {
                by_id.insert(g.id.clone(), g.clone());
                out.push(g);
            }
        }
        for g in &mut out {
            let mut parts = vec![g.name.clone()];
            let mut cur = g.parent_id.clone();
            for _ in 0..8 {
                if cur.is_empty() {
                    break;
                }
                let Some(parent) = by_id.get(&cur) else {
                    break;
                };
                parts.insert(0, parent.name.clone());
                cur = parent.parent_id.clone();
            }
            g.path = format!("/{}", parts.join("/"));
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    async fn get_capacity(&self) -> ProviderResult<domain::HCICapacitySnapshot> {
        let hinted_az = self
            .resolve_group_scope()
            .await
            .map(|(_, _, az)| az)
            .unwrap_or_default();
        let az_id = self.resolve_az_id(&hinted_az).await;

        let mut physical_cpu_cores: i32 = 0;
        let mut logical_cpu_cores: i32 = 0;
        let mut host_overcommit_vcpu: f64 = 0.0;
        let mut host_has_explicit_overcommit = false;
        let mut host_allocation_max_total: f64 = 0.0;
        let mut host_alloc_max_count: usize = 0;
        let mut host_alloc_max_with_fallback: f64 = 0.0;
        let mut host_count: usize = 0;
        let mut host_mem_allocation_max_total: f64 = 0.0;
        let mut host_mem_alloc_max_count: usize = 0;
        let mut host_logical_list: Vec<i32> = Vec::new();
        let mut host_usable_mem_list: Vec<i32> = Vec::new();

        let mut az_cpu_limit: i32 = -1;
        let mut az_cpu_total: i32 = 0;
        let mut az_cpu_occupied: i32 = -1;
        let mut az_cpu_allocated: i32 = -1;
        let mut az_mem_total_mb: i32 = 0;

        let mut overview_cpu_limit: i32 = -1;
        let mut overview_cpu_total: i32 = 0;
        let mut overview_mem_total_mb: i32 = 0;
        let mut overview_phys_mem_used_mb: i32 = 0;
        let mut overview_endpoint = String::new();

        let mut total_mem_mb: i32 = 0;
        let mut used_mem_mb: i32 = 0;
        let mut cpu_usage_pct: Option<f64> = None;
        let mut mem_usage_pct: Option<f64> = None;

        // 1. 并发拉取物理主机列表、资源池详情与开机云主机列表（将多段串行 RTT 折叠为 1 轮）
        let (hosts_res, az_detail_res, running_res) = tokio::join!(
            self.fetch_hosts(&az_id),
            self.fetch_az_detail(&az_id),
            self.fetch_running_cluster_servers(&az_id, None)
        );
        let (hosts, _hosts_ep) = hosts_res?;
        let az_detail = az_detail_res?;
        let (mut running_servers, mut servers_ok) = running_res?;
        if !hosts.is_empty() {
            let active_hosts: Vec<&Map<String, Value>> = hosts
                .iter()
                .filter(|h| !val_str(h.get("status")).eq_ignore_ascii_case("offline"))
                .collect();
            let effective_hosts: Vec<&Map<String, Value>> = if !active_hosts.is_empty() {
                active_hosts
            } else {
                hosts.iter().collect()
            };
            host_count = effective_hosts.len();
            let mut mhz_total = 0.0f64;
            let mut mhz_used = 0.0f64;
            let mut mem_total = 0.0f64;
            let mut mem_used = 0.0f64;
            let mut flat_cpu_sum = 0.0f64;
            let mut flat_cpu_n = 0usize;
            let mut flat_mem_sum = 0.0f64;
            let mut flat_mem_n = 0usize;

            for h in effective_hosts {
                let cpu = h.get("cpu").and_then(|v| v.as_object());
                let mem = h.get("memory").and_then(|v| v.as_object());
                let reserves = h.get("reserves").and_then(|v| v.as_object());

                let sockets = cpu
                    .map(|c| val_i32(c.get("socket_count")).max(0))
                    .unwrap_or(0);
                let cores_per_socket = cpu
                    .map(|c| val_i32(c.get("cores_per_socket")).max(0))
                    .unwrap_or(0);
                let threads_per_socket = cpu
                    .map(|c| val_i32(c.get("thread_per_socket")).max(0))
                    .unwrap_or(0);

                let mut phys_cores = cpu
                    .map(|c| val_i32(c.get("core_count")).max(0))
                    .unwrap_or(0);
                if phys_cores == 0 && sockets > 0 && cores_per_socket > 0 {
                    phys_cores = sockets * cores_per_socket;
                }
                if phys_cores == 0 {
                    // 兼容扁平字段
                    phys_cores = first_positive(&[
                        val_i32(h.get("cpu_cores")),
                        val_i32(h.get("cores")),
                        val_i32(h.get("cpu_total")),
                    ]);
                }

                let logical_cores = if sockets > 0 && threads_per_socket > 0 {
                    phys_cores.max(sockets * threads_per_socket)
                } else {
                    phys_cores
                };

                let alloc_ratio =
                    normalize_overcommit_ratio(cpu.and_then(|c| c.get("allocation_ratio")));
                let alloc_max = cpu
                    .map(|c| val_f64(c.get("allocation_max")).max(0.0))
                    .filter(|v| *v > 0.0)
                    .unwrap_or_else(|| {
                        first_positive(&[
                            val_i32(h.get("cpu_allocation_max")),
                            val_i32(h.get("vcpu_total")),
                        ]) as f64
                    });

                physical_cpu_cores += phys_cores;
                logical_cpu_cores += logical_cores;
                if alloc_ratio > 1.0 {
                    host_has_explicit_overcommit = true;
                    host_overcommit_vcpu += phys_cores as f64 * alloc_ratio;
                } else if alloc_ratio > 0.0 {
                    host_overcommit_vcpu += phys_cores as f64 * alloc_ratio;
                } else {
                    host_overcommit_vcpu += phys_cores as f64;
                }

                if alloc_max > 0.0 {
                    host_allocation_max_total += alloc_max;
                    host_alloc_max_count += 1;
                    host_alloc_max_with_fallback += alloc_max;
                } else {
                    host_alloc_max_with_fallback += (if logical_cores > 0 {
                        logical_cores
                    } else {
                        phys_cores
                    }) as f64;
                }

                if let Some(c) = cpu {
                    mhz_total += val_f64(c.get("total_mhz")).max(0.0);
                    mhz_used += val_f64(c.get("used_mhz")).max(0.0);
                }

                let mut h_mem_total = mem
                    .map(|m| val_f64(m.get("total_mb")).max(0.0))
                    .unwrap_or(0.0);
                if h_mem_total == 0.0 {
                    let flat_mb = val_f64(h.get("memory_mb"));
                    if flat_mb > 0.0 {
                        h_mem_total = flat_mb;
                    } else {
                        let raw_mem = val_f64(h.get("memory_total"));
                        if raw_mem > 0.0 {
                            h_mem_total = if raw_mem < 4096.0 {
                                raw_mem * 1024.0
                            } else {
                                raw_mem
                            };
                        }
                    }
                }
                let h_mem_used = mem
                    .map(|m| val_f64(m.get("used_mb")).max(0.0))
                    .unwrap_or(0.0);
                let h_mem_alloc_max = mem
                    .map(|m| val_f64(m.get("allocation_max")).max(0.0))
                    .filter(|v| *v > 0.0)
                    .unwrap_or_else(|| val_f64(h.get("memory_allocation_max")).max(0.0));
                let h_mem_reserve = reserves
                    .map(|r| val_f64(r.get("memory_mb")).max(0.0))
                    .unwrap_or(0.0);

                mem_total += h_mem_total;
                mem_used += h_mem_used;
                if h_mem_alloc_max > 0.0 {
                    host_mem_allocation_max_total += h_mem_alloc_max;
                    host_mem_alloc_max_count += 1;
                }
                if logical_cores > 0 {
                    host_logical_list.push(logical_cores);
                }
                if h_mem_total > 0.0 {
                    let usable_mem = if h_mem_alloc_max > 0.0 {
                        (h_mem_alloc_max.round() as i32).max(512)
                    } else {
                        ((h_mem_total - h_mem_reserve).max(0.0).round() as i32).max(512)
                    };
                    host_usable_mem_list.push(usable_mem);
                }

                // 扁平使用率回退
                let mut r = val_f64(h.get("cpu_usage_ratio"));
                if r > 0.0 {
                    if r <= 1.0 {
                        r *= 100.0;
                    }
                    flat_cpu_sum += r;
                    flat_cpu_n += 1;
                }
                let mut m_ratio = val_f64(h.get("memory_usage_ratio"));
                if m_ratio > 0.0 {
                    if m_ratio <= 1.0 {
                        m_ratio *= 100.0;
                    }
                    flat_mem_sum += m_ratio;
                    flat_mem_n += 1;
                }
            }

            total_mem_mb = total_mem_mb.max(mem_total.round() as i32);
            used_mem_mb = used_mem_mb.max(mem_used.round() as i32);
            if mhz_total > 0.0 {
                cpu_usage_pct = Some(((mhz_used / mhz_total * 100.0) * 100.0).round() / 100.0);
            } else if flat_cpu_n > 0 {
                cpu_usage_pct = Some(((flat_cpu_sum / flat_cpu_n as f64) * 100.0).round() / 100.0);
            }
            if mem_total > 0.0 && mem_used > 0.0 {
                mem_usage_pct = Some(((mem_used / mem_total * 100.0) * 100.0).round() / 100.0);
            } else if flat_mem_n > 0 {
                mem_usage_pct = Some(((flat_mem_sum / flat_mem_n as f64) * 100.0).round() / 100.0);
            }
        }

        // 2. 资源池详情（已在步骤 1 并发拉取）与平台概况/资源概览（/overview）协同采集
        if let Some(ref detail) = az_detail {
            // 先读 physical_resources（数组或对象），确保物理内存实时口径不被静态配额覆盖
            for item in collect_resource_items(detail.get("physical_resources")) {
                let pname = val_str(item.get("name")).to_ascii_lowercase();
                let ptot = val_f64(item.get("total"));
                let pused = val_f64(item.get("used"));
                if pname == "cpu" && cpu_usage_pct.is_none() && ptot > 0.0 {
                    cpu_usage_pct = Some(((pused / ptot * 100.0) * 100.0).round() / 100.0);
                } else if pname == "memory" {
                    if total_mem_mb == 0 && ptot > 0.0 {
                        total_mem_mb = ptot.round() as i32;
                        used_mem_mb = pused.max(0.0).round() as i32;
                    }
                    if mem_usage_pct.is_none() && ptot > 0.0 {
                        mem_usage_pct = Some(((pused / ptot * 100.0) * 100.0).round() / 100.0);
                    }
                }
            }

            // 读取 virtual_resources（同时兼容 SCP 原生 JSON 数组与字典格式）
            for item in collect_resource_items(detail.get("virtual_resources")) {
                let rname = val_str(item.get("name")).to_ascii_lowercase();
                let rkey = val_str(item.get("resource")).to_ascii_lowercase();
                if matches!(rname.as_str(), "cpu" | "pool_cpu") || rkey == "pool_cpu" {
                    if item.get("occupied").map(|v| !v.is_null()).unwrap_or(false) {
                        az_cpu_occupied = val_i32(item.get("occupied")).max(0);
                    }
                    if item.get("allocated").map(|v| !v.is_null()).unwrap_or(false) {
                        az_cpu_allocated = val_i32(item.get("allocated")).max(0);
                    }
                    if item.get("limit").map(|v| !v.is_null()).unwrap_or(false) {
                        az_cpu_limit = val_i32_default(item.get("limit"), -1);
                    }
                    if item.get("total").map(|v| !v.is_null()).unwrap_or(false) {
                        let t_val = val_i32(item.get("total"));
                        if t_val > 0 {
                            az_cpu_total = t_val;
                        }
                    }
                } else if matches!(rname.as_str(), "memory" | "内存" | "pool_memory")
                    || rkey == "pool_memory"
                {
                    let t_mem =
                        first_positive(&[val_i32(item.get("limit")), val_i32(item.get("total"))]);
                    let raw_tot = val_i32(item.get("total"));
                    let eff_mem = if raw_tot > 0 { raw_tot } else { t_mem };
                    if eff_mem > 0 {
                        az_mem_total_mb = eff_mem;
                    }
                    if total_mem_mb == 0 && eff_mem > 0 {
                        total_mem_mb = eff_mem;
                        let occ_m = val_i32_default(item.get("occupied"), -1);
                        used_mem_mb = if occ_m >= 0 {
                            occ_m
                        } else {
                            val_i32(item.get("allocated")).max(0)
                        };
                    }
                }
            }
        }

        // 2b-2. 当未设 az_id，或关闭计算配额限制导致 az_cpu_limit <= 0 时，主动拉取 /janus/20180725/overview
        let need_overview = az_detail.is_none()
            || az_cpu_limit <= 0
            || cpu_usage_pct.is_none()
            || total_mem_mb == 0;
        if need_overview {
            let mut attempts: Vec<Option<BTreeMap<String, String>>> = Vec::new();
            if !az_id.is_empty() {
                let mut p = BTreeMap::new();
                p.insert("az_id".into(), az_id.clone());
                attempts.push(Some(p));
            }
            attempts.push(None);

            let mut overview_data: Option<Value> = None;
            for (idx, ov_params) in attempts.iter().enumerate() {
                let params_ref = ov_params.clone().unwrap_or_default();
                match self
                    .request(
                        Method::GET,
                        "/janus/20180725/overview",
                        &params_ref,
                        None,
                        "",
                    )
                    .await
                {
                    Ok(data)
                        if data.is_object()
                            && (data.get("virtual_resources").is_some()
                                || data.get("physical_resources").is_some()) =>
                    {
                        if ov_params.is_none() && overview_data.is_some() {
                            // 仅在单资源池环境下才用全局 /overview 补充 ?az_id= 返回 total=0 的 CPU 配额
                            let az_total_cnt = data
                                .get("az")
                                .and_then(|v| v.as_object())
                                .map(|m| val_i32(m.get("total")))
                                .unwrap_or(0);
                            if az_total_cnt > 1 {
                                break;
                            }
                            let (g_lim, g_tot) = extract_overview_cpu(&data);
                            if g_lim <= 0 && g_tot <= 0 {
                                break;
                            }
                        }
                        overview_endpoint = if ov_params.is_some() {
                            format!("/janus/20180725/overview?az_id={az_id}")
                        } else {
                            "/janus/20180725/overview".into()
                        };
                        let (cur_lim, cur_tot) = extract_overview_cpu(&data);
                        overview_data = Some(data);
                        if cur_lim > 0 || cur_tot > 0 || idx + 1 == attempts.len() {
                            break;
                        }
                    }
                    Err(err) if err.kind == ErrorKind::Auth && err.status_code == 401 => {
                        return Err(err);
                    }
                    Err(err) if err.kind == ErrorKind::Auth => break,
                    _ => continue,
                }
            }

            if let Some(ref ov) = overview_data {
                let az_detail_is_overview = az_detail.is_none();
                for item in collect_resource_items(ov.get("physical_resources")) {
                    let pname = val_str(item.get("name")).to_ascii_lowercase();
                    let ptot = val_f64(item.get("total"));
                    let pused = val_f64(item.get("used"));
                    if pname == "cpu" && ptot > 0.0 && cpu_usage_pct.is_none() {
                        cpu_usage_pct = Some(((pused / ptot * 100.0) * 100.0).round() / 100.0);
                    } else if pname == "memory" && ptot > 0.0 {
                        let ov_phys_tot = ptot.round() as i32;
                        overview_phys_mem_used_mb = pused.max(0.0).round() as i32;
                        if total_mem_mb == 0 {
                            total_mem_mb = ov_phys_tot;
                            used_mem_mb = overview_phys_mem_used_mb;
                        }
                        if mem_usage_pct.is_none() {
                            mem_usage_pct = Some(((pused / ptot * 100.0) * 100.0).round() / 100.0);
                        }
                    }
                }

                for item in collect_resource_items(ov.get("virtual_resources")) {
                    let rname = val_str(item.get("name")).to_ascii_lowercase();
                    let rkey = val_str(item.get("resource")).to_ascii_lowercase();
                    if matches!(rname.as_str(), "cpu" | "pool_cpu") || rkey == "pool_cpu" {
                        if item.get("limit").map(|v| !v.is_null()).unwrap_or(false) {
                            let v = val_i32_default(item.get("limit"), -1);
                            if v > 0 {
                                overview_cpu_limit = v;
                            }
                        }
                        if item.get("total").map(|v| !v.is_null()).unwrap_or(false) {
                            let v = val_i32(item.get("total"));
                            if v > 0 {
                                overview_cpu_total = v;
                            }
                        }
                        if az_detail_is_overview {
                            if item.get("occupied").map(|v| !v.is_null()).unwrap_or(false) {
                                az_cpu_occupied = val_i32(item.get("occupied")).max(0);
                            }
                            if item.get("allocated").map(|v| !v.is_null()).unwrap_or(false) {
                                az_cpu_allocated = val_i32(item.get("allocated")).max(0);
                            }
                        }
                    } else if matches!(rname.as_str(), "memory" | "内存" | "pool_memory")
                        || rkey == "pool_memory"
                    {
                        let ov_mem_tot = val_i32(item.get("total"));
                        if ov_mem_tot > 0 {
                            overview_mem_total_mb = ov_mem_tot;
                        }
                        if total_mem_mb == 0 && ov_mem_tot > 0 {
                            total_mem_mb = ov_mem_tot;
                            if overview_phys_mem_used_mb > 0 {
                                used_mem_mb = overview_phys_mem_used_mb;
                            }
                        }
                    }
                }
            }
        }

        // 2c. 集群概览兜底物理负载与内存
        if !az_id.is_empty() && (cpu_usage_pct.is_none() || total_mem_mb == 0) {
            let mut c_params = BTreeMap::new();
            c_params.insert("az_id".into(), az_id.clone());
            for ep in ["/janus/20210725/clusters", "/janus/20200725/clusters"] {
                if let Ok(clusters) = self.fetch_all_pages(ep, &c_params).await {
                    if let Some(c0) = clusters.first() {
                        let c_cpu = c0.get("cpu").and_then(|v| v.as_object());
                        let c_mem = c0.get("memory").and_then(|v| v.as_object());
                        if cpu_usage_pct.is_none() {
                            if let Some(ratio_val) = c_cpu.and_then(|c| c.get("ratio")) {
                                if !ratio_val.is_null() {
                                    let r = val_f64(Some(ratio_val));
                                    let pct = if r <= 1.0 { r * 100.0 } else { r };
                                    cpu_usage_pct = Some((pct * 100.0).round() / 100.0);
                                }
                            }
                        }
                        if total_mem_mb == 0 {
                            if let Some(t) =
                                c_mem.map(|m| val_i32(m.get("total_mb"))).filter(|v| *v > 0)
                            {
                                total_mem_mb = t;
                            }
                        }
                        if used_mem_mb == 0 {
                            if let Some(u) =
                                c_mem.map(|m| val_i32(m.get("used_mb"))).filter(|v| *v > 0)
                            {
                                used_mem_mb = u;
                            }
                        }
                        if mem_usage_pct.is_none() {
                            if let Some(ratio_val) = c_mem.and_then(|m| m.get("ratio")) {
                                if !ratio_val.is_null() {
                                    let r = val_f64(Some(ratio_val));
                                    let pct = if r <= 1.0 { r * 100.0 } else { r };
                                    mem_usage_pct = Some((pct * 100.0).round() / 100.0);
                                }
                            }
                        }
                        break;
                    }
                }
            }
        }

        let platform_cpu_total = az_cpu_total.max(overview_cpu_total);
        if physical_cpu_cores == 0 && platform_cpu_total > 0 {
            physical_cpu_cores = platform_cpu_total;
        }
        if logical_cpu_cores == 0 && physical_cpu_cores > 0 {
            logical_cpu_cores = physical_cpu_cores;
        }

        // 2d. 确定当前平台实际开机运行中云主机占用的总 vCPU（已在步骤 1 并发拉取，仅当负载高但 power_state=on 为空时补查全量）
        if servers_ok
            && running_servers.is_empty()
            && cpu_usage_pct.map(|p| p >= 5.0).unwrap_or(false)
        {
            let retry = self
                .fetch_running_cluster_servers(&az_id, cpu_usage_pct)
                .await?;
            running_servers = retry.0;
            servers_ok = retry.1;
        }
        let mut running_vm_count: i32 = 0;
        let allocated_vcpu: i32;
        let vcpu_usage_source: String;
        if servers_ok {
            running_vm_count = running_servers.len() as i32;
            allocated_vcpu = running_servers.iter().map(extract_scp_vm_vcpu).sum();
            vcpu_usage_source = "live_running_servers".into();
            if used_mem_mb == 0 {
                used_mem_mb = running_servers
                    .iter()
                    .map(|vm| val_i32(vm.get("memory_mb")).max(0))
                    .sum();
            }
        } else if az_cpu_occupied >= 0 {
            allocated_vcpu = az_cpu_occupied;
            vcpu_usage_source = "az_quota_occupied_fallback".into();
        } else if az_cpu_allocated > 0 {
            allocated_vcpu = az_cpu_allocated;
            vcpu_usage_source = "az_quota_allocated_fallback".into();
        } else {
            allocated_vcpu = 0;
            vcpu_usage_source = "unknown".into();
        }

        // 2e. 确定可分配总 vCPU（完整遵循平台限额 -> 总览/池核数 -> 主机 allocation_max -> 显式超配 -> 逻辑核 -> 物理核）
        let mut total_vcpu: i32 = 0;
        let mut capacity_source = "unknown".to_string();
        let effective_host_alloc_max: i32 = if host_count > 0
            && host_alloc_max_count == host_count
            && host_allocation_max_total > 0.0
        {
            host_allocation_max_total.round() as i32
        } else if host_alloc_max_count > 0 {
            host_alloc_max_with_fallback.round() as i32
        } else {
            0
        };

        if az_cpu_limit > 0 {
            total_vcpu = az_cpu_limit;
            capacity_source = "az_limit".into();
        } else if overview_cpu_limit > 0 {
            total_vcpu = overview_cpu_limit;
            capacity_source = "overview_limit".into();
        } else if platform_cpu_total > physical_cpu_cores.max(effective_host_alloc_max) {
            total_vcpu = platform_cpu_total;
            capacity_source = if overview_cpu_total >= az_cpu_total {
                "overview_cpu_total".into()
            } else {
                "az_cpu_total".into()
            };
        } else if effective_host_alloc_max > 0 && effective_host_alloc_max >= logical_cpu_cores {
            total_vcpu = effective_host_alloc_max.max(1);
            capacity_source = "host_allocation_max".into();
        } else if host_has_explicit_overcommit && host_overcommit_vcpu > 0.0 {
            total_vcpu = (host_overcommit_vcpu.round() as i32)
                .max(1)
                .max(platform_cpu_total)
                .max(logical_cpu_cores);
            capacity_source = "host_allocation_ratio".into();
        } else if platform_cpu_total > 0 && platform_cpu_total >= logical_cpu_cores {
            total_vcpu = platform_cpu_total;
            capacity_source = if overview_cpu_total >= az_cpu_total {
                "overview_cpu_total".into()
            } else {
                "az_cpu_total".into()
            };
        } else if logical_cpu_cores > 0 {
            total_vcpu = logical_cpu_cores;
            capacity_source = "host_logical_cores".into();
        } else if physical_cpu_cores > 0 {
            total_vcpu = physical_cpu_cores;
            capacity_source = "host_cores".into();
        }

        // 2f. 租户角色无 /hosts 与 /azs 详情权限时，用 /quotas 兜底
        if total_vcpu == 0 {
            let mut q_params = BTreeMap::new();
            if !az_id.is_empty() {
                q_params.insert("az_id".into(), az_id.clone());
            }
            if let Ok(quotas) = self
                .fetch_all_pages("/janus/20180725/quotas", &q_params)
                .await
            {
                for q in quotas {
                    let res_name = val_str(q.get("resource")).to_ascii_lowercase();
                    let mut limit_val = 0;
                    if let Some(arr) = q.get("az_quotas").and_then(|v| v.as_array()) {
                        for aq in arr {
                            let Some(aqm) = aq.as_object() else { continue };
                            if !az_id.is_empty() && val_str(aqm.get("az_id")) != az_id {
                                continue;
                            }
                            let hl = val_i32_default(aqm.get("hard_limit"), -1);
                            if hl > 0 {
                                limit_val = hl;
                                break;
                            }
                        }
                    }
                    if matches!(res_name.as_str(), "cores" | "cpu" | "vcpu") && limit_val > 0 {
                        total_vcpu = limit_val;
                        capacity_source = "tenant_quota".into();
                    } else if matches!(res_name.as_str(), "ram" | "memory")
                        && limit_val > 0
                        && total_mem_mb == 0
                    {
                        total_mem_mb = limit_val;
                    }
                }
            }
        }

        if total_vcpu == 0 && total_mem_mb == 0 && allocated_vcpu == 0 && cpu_usage_pct.is_none() {
            return Err(ProviderError::new(
                ErrorKind::Permanent,
                "无法从深信服 SCP 获取任何集群容量或配额信息，请检查账号权限或 az_id 配置",
            ));
        }

        let allocatable_mem_mb = if host_count > 0
            && host_mem_alloc_max_count == host_count
            && host_mem_allocation_max_total > 0.0
        {
            host_mem_allocation_max_total.round() as i32
        } else {
            let m = az_mem_total_mb.max(overview_mem_total_mb);
            if m > 0 {
                m
            } else {
                total_mem_mb
            }
        };

        let available_vcpu = if total_vcpu > 0 {
            (total_vcpu - allocated_vcpu).max(0)
        } else {
            0
        };
        let realtime_available_vcpu = if total_vcpu > 0 {
            cpu_usage_pct
                .map(|pct| ((total_vcpu as f64) * (1.0 - pct / 100.0).max(0.0)).round() as i32)
        } else {
            None
        };
        let mut available_mem_mb = if total_mem_mb > 0 {
            (total_mem_mb - used_mem_mb).max(0)
        } else {
            0
        };
        if allocatable_mem_mb > 0 && available_mem_mb > allocatable_mem_mb {
            available_mem_mb = allocatable_mem_mb;
        }
        if mem_usage_pct.is_none() && total_mem_mb > 0 {
            mem_usage_pct =
                Some(((used_mem_mb as f64 / total_mem_mb as f64 * 100.0) * 100.0).round() / 100.0);
        }

        Ok(domain::HCICapacitySnapshot {
            total_vcpu,
            allocated_vcpu,
            available_vcpu,
            total_memory_mb: total_mem_mb,
            allocated_memory_mb: used_mem_mb,
            available_memory_mb: available_mem_mb,
            cpu_usage_percent: cpu_usage_pct,
            memory_usage_percent: mem_usage_pct,
            running_vm_count,
            max_host_vcpu: host_logical_list.iter().copied().max().unwrap_or(0),
            max_host_memory_mb: host_usable_mem_list.iter().copied().max().unwrap_or(0),
            min_host_vcpu: host_logical_list.iter().copied().min().unwrap_or(0),
            min_host_memory_mb: host_usable_mem_list.iter().copied().min().unwrap_or(0),
            physical_cpu_cores,
            logical_cpu_cores,
            vcpu_allocated_all: if az_cpu_allocated >= 0 {
                Some(az_cpu_allocated)
            } else {
                None
            },
            az_quota_occupied: if az_cpu_occupied >= 0 {
                Some(az_cpu_occupied)
            } else {
                None
            },
            vcpu_capacity_source: capacity_source,
            vcpu_usage_source,
            host_count: host_count as i32,
            host_allocation_max_total: if host_allocation_max_total > 0.0 {
                host_allocation_max_total.round() as i32
            } else {
                0
            },
            host_mem_allocation_max_total: if host_mem_allocation_max_total > 0.0 {
                host_mem_allocation_max_total.round() as i32
            } else {
                0
            },
            az_cpu_limit: if az_cpu_limit > 0 {
                Some(az_cpu_limit)
            } else {
                None
            },
            az_cpu_total: if az_cpu_total > 0 {
                Some(az_cpu_total)
            } else {
                None
            },
            overview_cpu_limit: if overview_cpu_limit > 0 {
                Some(overview_cpu_limit)
            } else {
                None
            },
            overview_cpu_total: if overview_cpu_total > 0 {
                Some(overview_cpu_total)
            } else {
                None
            },
            overview_endpoint,
            allocatable_memory_mb: allocatable_mem_mb,
            realtime_available_vcpu,
            sampled_at: Some(Utc::now()),
        })
    }

    async fn list_vms(&self) -> ProviderResult<Vec<VMInfo>> {
        let (root_group_id, allowed_groups, _) = self.resolve_group_scope().await?;
        let mut base_params = BTreeMap::new();
        if !self.az_id.is_empty() {
            base_params.insert("az_id".into(), self.az_id.clone());
        }
        if !self.project_id.is_empty() {
            base_params.insert("project_id".into(), self.project_id.clone());
        }

        let mut raw_rows: Vec<Map<String, Value>> = Vec::new();
        if let Some(ref allowed) = allowed_groups {
            let mut sorted_gids: Vec<String> = allowed.iter().cloned().collect();
            sorted_gids.sort();
            let futs = sorted_gids.into_iter().map(|gid| {
                let mut q = base_params.clone();
                q.insert("group_id".into(), gid);
                async move { self.list_servers_page(&q).await }
            });
            let results = join_all(futs).await;
            let mut seen_ids = HashSet::new();
            for res in results {
                for item in res? {
                    let vid =
                        first_non_empty(&[&val_str(item.get("id")), &val_str(item.get("vm_id"))]);
                    if !vid.is_empty() && seen_ids.insert(vid) {
                        raw_rows.push(item);
                    }
                }
            }
            // 安全二次过滤：仅保留归属在允许分组树内的 VM（兼容 group_id_path）
            raw_rows.retain(|item| {
                let item_gid = first_non_empty(&[
                    &val_str(item.get("group_id")),
                    &val_str(item.get("server_group_id")),
                ]);
                let path_parts: HashSet<String> = val_str(item.get("group_id_path"))
                    .split('/')
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty())
                    .collect();
                item_gid.is_empty()
                    || allowed.contains(&item_gid)
                    || root_group_id
                        .as_ref()
                        .map(|rg| path_parts.contains(rg))
                        .unwrap_or(false)
            });
        } else {
            raw_rows = self.list_servers_page(&base_params).await?;
        }

        let mut out: Vec<VMInfo> = raw_rows
            .iter()
            .map(parse_scp_vm)
            .filter(|vm| !vm.vm_id.is_empty())
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    async fn get_vm(&self, vm_id: &str) -> ProviderResult<VMInfo> {
        let enc = path_escape(vm_id.trim());
        let data = self
            .request(
                Method::GET,
                &format!("/janus/20180725/servers/{enc}"),
                &BTreeMap::new(),
                None,
                "",
            )
            .await?;
        let mut obj = data
            .as_object()
            .ok_or_else(|| {
                ProviderError::with_status(
                    ErrorKind::NotFound,
                    404,
                    format!("虚拟机不存在: {vm_id}"),
                )
            })?
            .clone();
        if let Some(srv) = obj.get("server").and_then(|v| v.as_object()) {
            obj = srv.clone();
        }
        let mut vm = parse_scp_vm(&obj);
        if vm.vm_id.is_empty() {
            vm.vm_id = vm_id.to_string();
        }
        Ok(vm)
    }

    async fn batch_get_vms(&self, vm_ids: &[String]) -> ProviderResult<HashMap<String, VMInfo>> {
        let wanted: Vec<String> = vm_ids
            .iter()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .collect();
        if wanted.is_empty() {
            return Ok(HashMap::new());
        }
        let mut result = HashMap::new();
        let mut ok_all = true;
        for chunk in wanted.chunks(50) {
            let mut params = BTreeMap::new();
            params.insert("ids".into(), chunk.join(","));
            match self
                .fetch_all_pages("/janus/20240725/servers", &params)
                .await
            {
                Ok(rows) => {
                    for row in &rows {
                        let vm = parse_scp_vm(row);
                        if !vm.vm_id.is_empty() {
                            result.insert(vm.vm_id.clone(), vm);
                        }
                    }
                }
                Err(_) => {
                    ok_all = false;
                    break;
                }
            }
        }
        if ok_all {
            return Ok(result);
        }
        let wanted_set: HashSet<String> = wanted.into_iter().collect();
        let vms = self.list_vms().await?;
        Ok(vms
            .into_iter()
            .filter(|vm| wanted_set.contains(&vm.vm_id))
            .map(|vm| (vm.vm_id.clone(), vm))
            .collect())
    }

    async fn check_vm_deleted(&self, vm_id: &str) -> Option<bool> {
        let enc = path_escape(vm_id.trim());
        let data = match self
            .request(
                Method::GET,
                &format!("/janus/20180725/servers/{enc}"),
                &BTreeMap::new(),
                None,
                "",
            )
            .await
        {
            Ok(d) => d,
            Err(err) if err.kind == ErrorKind::Auth => return None,
            Err(err) if is_vm_not_found_error(&err) => return Some(true),
            Err(_) => return None,
        };
        let obj = data
            .as_object()
            .and_then(|m| m.get("server").and_then(|v| v.as_object()).or(Some(m)))?;
        let raw_status = val_str(obj.get("status"));
        Some(
            is_deleted_vm_status(&raw_status)
                || is_truthy_val(obj.get("is_deleted"))
                || is_truthy_val(obj.get("deleted"))
                || is_truthy_val(obj.get("in_recycle"))
                || is_truthy_val(obj.get("recycle")),
        )
    }

    async fn power_on(&self, vm_id: &str, request_id: &str) -> ProviderResult<PowerActionResult> {
        let enc = path_escape(vm_id.trim());
        // 与深信服 SCP 开放 API 一致：/start 接口使用空请求体
        let res = self
            .request(
                Method::POST,
                &format!("/janus/20180725/servers/{enc}/start"),
                &BTreeMap::new(),
                None,
                request_id,
            )
            .await;
        match res {
            Ok(data) => Ok(PowerActionResult {
                accepted: true,
                already_in_state: false,
                power_state: domain::HCI_POWER_STARTING.into(),
                provider_task_id: extract_scp_task_id(&data),
                message: String::new(),
            }),
            Err(err) => {
                if is_already_in_target_state_error(&err.message, domain::HCI_POWER_RUNNING) {
                    return Ok(PowerActionResult {
                        accepted: true,
                        already_in_state: true,
                        power_state: domain::HCI_POWER_RUNNING.into(),
                        message: err.message,
                        ..Default::default()
                    });
                }
                if err.kind == ErrorKind::Transient && err.status_code == 429 {
                    if let Ok(vm) = self.get_vm(vm_id).await {
                        if matches!(
                            vm.power_state.as_str(),
                            domain::HCI_POWER_RUNNING | domain::HCI_POWER_STARTING
                        ) {
                            return Ok(PowerActionResult {
                                accepted: true,
                                already_in_state: vm.power_state == domain::HCI_POWER_RUNNING,
                                power_state: vm.power_state,
                                message: "幂等命中：虚拟机已在开机或运行中".into(),
                                ..Default::default()
                            });
                        }
                    }
                }
                Err(err)
            }
        }
    }

    async fn shutdown(
        &self,
        vm_id: &str,
        request_id: &str,
        _reason: &str,
    ) -> ProviderResult<PowerActionResult> {
        self.stop_vm(vm_id, 0, request_id).await
    }

    async fn power_off(
        &self,
        vm_id: &str,
        request_id: &str,
        _reason: &str,
    ) -> ProviderResult<PowerActionResult> {
        self.stop_vm(vm_id, 1, request_id).await
    }

    async fn reboot(
        &self,
        vm_id: &str,
        request_id: &str,
        force: bool,
    ) -> ProviderResult<PowerActionResult> {
        let enc = path_escape(vm_id.trim());
        let data = self
            .request(
                Method::POST,
                &format!("/janus/20180725/servers/{enc}/reboot"),
                &BTreeMap::new(),
                Some(json!({ "force": if force { 1 } else { 0 } })),
                request_id,
            )
            .await?;
        Ok(PowerActionResult {
            accepted: true,
            already_in_state: false,
            power_state: domain::HCI_POWER_STARTING.into(),
            provider_task_id: extract_scp_task_id(&data),
            message: String::new(),
        })
    }

    async fn get_task(&self, provider_task_id: &str) -> ProviderResult<Option<ProviderTaskStatus>> {
        let enc = path_escape(provider_task_id.trim());
        let data = match self
            .request(
                Method::GET,
                &format!("/janus/20180725/tasks/{enc}"),
                &BTreeMap::new(),
                None,
                "",
            )
            .await
        {
            Ok(d) => d,
            Err(e) if e.is_not_found() => return Ok(None),
            Err(e) => return Err(e),
        };
        let Some(dm) = data.as_object() else {
            return Ok(None);
        };
        let raw_status =
            first_non_empty(&[&val_str(dm.get("status")), &val_str(dm.get("task_status"))])
                .to_ascii_lowercase();
        let norm = match raw_status.as_str() {
            "finish" | "finished" | "success" | "succeeded" | "done" | "ok" => "succeeded",
            "failure" | "canceled" | "cancelled" | "fail" | "failed" | "error" | "timeout" => {
                "failed"
            }
            "pending" | "waiting" | "queued" => "pending",
            "doing" | "canceling" | "running" => "running",
            _ => "running",
        };
        let progress = dm
            .get("progress")
            .filter(|v| !v.is_null())
            .map(|v| val_i32(Some(v)));
        let object_id = first_non_empty(&[
            &dm.get("entities")
                .and_then(|v| v.as_object())
                .map(|e| val_str(e.get("object_id")))
                .unwrap_or_default(),
            &val_str(dm.get("object_id")),
        ]);
        let message =
            first_non_empty(&[&val_str(dm.get("description")), &val_str(dm.get("message"))]);
        Ok(Some(ProviderTaskStatus {
            task_id: provider_task_id.into(),
            status: norm.into(),
            progress,
            message,
            object_id,
        }))
    }

    async fn list_snapshots(&self, vm_id: &str) -> ProviderResult<Vec<VMSnapshotInfo>> {
        let enc = path_escape(vm_id.trim());
        let mut raw_snaps: Vec<Map<String, Value>> = Vec::new();
        for ep in [
            format!("/janus/20210725/servers/{enc}/snapshots"),
            format!("/janus/20200725/servers/{enc}/snapshots"),
            format!("/janus/20180725/servers/{enc}/snapshots"),
        ] {
            match self
                .request(Method::GET, &ep, &BTreeMap::new(), None, "")
                .await
            {
                Ok(data) => {
                    if let Value::Array(arr) = data {
                        raw_snaps = arr
                            .into_iter()
                            .filter_map(|v| v.as_object().cloned())
                            .collect();
                        break;
                    }
                    if let Some(arr) = data.get("data").and_then(|v| v.as_array()) {
                        raw_snaps = arr.iter().filter_map(|v| v.as_object().cloned()).collect();
                        break;
                    }
                }
                Err(err)
                    if matches!(err.status_code, 400 | 404 | 405)
                        || err.kind == ErrorKind::NotFound =>
                {
                    continue;
                }
                Err(err) => return Err(err),
            }
        }
        let mut result = Vec::with_capacity(raw_snaps.len());
        for item in raw_snaps {
            let sid = val_str(item.get("id"));
            if sid.is_empty() {
                continue;
            }
            let name = first_non_empty(&[&val_str(item.get("name")), &sid]);
            result.push(VMSnapshotInfo {
                snapshot_id: sid,
                name,
                description: val_str(item.get("description")),
                created_at: val_str(item.get("created_at")),
                snapshot_type: val_str(item.get("type")),
                status: val_str(item.get("status")),
                is_latest: is_truthy_val(item.get("is_latest")),
                is_protected: is_truthy_val(item.get("is_protected")),
            });
        }
        Ok(result)
    }

    async fn clone_vm(&self, req: CloneVMRequest) -> ProviderResult<CloneVMResult> {
        let enc = path_escape(req.source_vm_id.trim());
        let resolved_count = req.count.clamp(1, 20);
        let source_detail = match self.get_raw_server_detail(&req.source_vm_id).await {
            Ok(d) => d,
            Err(err) => {
                tracing::warn!(
                    source_vm_id = %req.source_vm_id,
                    error = %err,
                    "克隆前读取源虚拟机详情失败，将使用最小克隆参数继续"
                );
                Map::new()
            }
        };

        let src_gid = val_str(source_detail.get("group_id"));
        let resolved_group_id = self
            .resolve_target_clone_group_id(
                req.group_id.as_deref(),
                if src_gid.is_empty() {
                    None
                } else {
                    Some(src_gid.as_str())
                },
            )
            .await;

        let mut clean_clone_type = req.clone_type.trim().to_ascii_lowercase();
        if !matches!(clean_clone_type.as_str(), "link" | "fast" | "full") {
            clean_clone_type = "link".into();
        }

        let mut advance_param = Map::new();
        advance_param.insert("return_uuids".into(), json!(1));
        if let Some(ref sid) = req.snapshot_id {
            let sid_t = sid.trim();
            if !sid_t.is_empty() {
                advance_param.insert("snapshot_id".into(), json!(sid_t));
            }
        }

        let vm_name = if req.name.trim().is_empty() {
            "auto-vm".to_string()
        } else {
            truncate_chars(req.name.trim(), 70)
        };
        let desc = truncate_chars(req.description.trim(), 100);

        let mut base_body = Map::new();
        base_body.insert("name".into(), json!(vm_name));
        base_body.insert("power_on".into(), json!(if req.power_on { 1 } else { 0 }));
        base_body.insert("count".into(), json!(resolved_count));
        base_body.insert("description".into(), json!(desc));
        base_body.insert("clone_type".into(), json!(clean_clone_type));
        base_body.insert("advance_param".into(), Value::Object(advance_param));
        if let Some(gid) = resolved_group_id {
            base_body.insert("group_id".into(), json!(gid));
        }
        let storage_tag_id = val_str(source_detail.get("storage_tag_id"));
        if !storage_tag_id.is_empty() {
            base_body.insert("storage_tag_id".into(), json!(storage_tag_id));
        }

        let mut body_2019 = base_body.clone();
        if req.connect_network {
            let dhcp_nets = build_dhcp_connect_networks(source_detail.get("networks"), false);
            if !dhcp_nets.is_empty() {
                body_2019.insert("networks".into(), Value::Array(dhcp_nets));
            }
        }

        let mut data: Option<Value> = None;
        let mut last_err: Option<ProviderError> = None;
        for (ep, payload) in [
            (
                format!("/janus/20190725/servers/{enc}/clone"),
                Value::Object(body_2019),
            ),
            (
                format!("/janus/20180725/servers/{enc}/clone"),
                Value::Object(base_body),
            ),
        ] {
            match self
                .request(
                    Method::POST,
                    &ep,
                    &BTreeMap::new(),
                    Some(payload),
                    &req.request_id,
                )
                .await
            {
                Ok(d) => {
                    data = Some(d);
                    break;
                }
                Err(err)
                    if matches!(err.status_code, 400 | 404 | 405)
                        || err.kind == ErrorKind::NotFound =>
                {
                    last_err = Some(err);
                    continue;
                }
                Err(err) => return Err(err),
            }
        }

        let data = match data {
            Some(d) => d,
            None => {
                return Err(last_err.unwrap_or_else(|| {
                    ProviderError::new(ErrorKind::Permanent, "深信服 SCP 克隆云主机未返回有效响应")
                }));
            }
        };

        let mut vm_ids = Vec::new();
        let mut task_id = String::new();
        if let Some(dm) = data.as_object() {
            let raw_uuids = dm.get("uuids").or_else(|| dm.get("server_ids"));
            match raw_uuids {
                Some(Value::Array(arr)) => {
                    for u in arr {
                        let s = val_str(Some(u));
                        if !s.is_empty() {
                            vm_ids.push(s);
                        }
                    }
                }
                Some(Value::String(s)) if !s.trim().is_empty() => {
                    vm_ids.push(s.trim().to_string());
                }
                _ => {}
            }
            task_id = extract_scp_task_id(&data);
        }

        Ok(CloneVMResult {
            accepted: true,
            vm_ids,
            provider_task_id: task_id,
            message: String::new(),
        })
    }

    async fn resize_vm(&self, vm_id: &str, req: ResizeVMRequest) -> ProviderResult<ResizeVMResult> {
        let enc = path_escape(vm_id.trim());
        let mut body = Map::new();
        if let Some(ref name) = req.name {
            let nt = name.trim();
            if !nt.is_empty() {
                body.insert("name".into(), json!(truncate_chars(nt, 99)));
            }
        }

        let target_group_id = if req
            .group_id
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
        {
            self.resolve_target_clone_group_id(req.group_id.as_deref(), None)
                .await
        } else if req.ensure_network_connected
            && (!self.group_id.is_empty() || !self.group_name.is_empty())
        {
            self.resolve_target_clone_group_id(None, None).await
        } else {
            None
        };

        if let Some(vcpu) = req.vcpu {
            let target_cores = vcpu.max(1);
            let target_sockets = match req.sockets {
                Some(s) => {
                    let candidate = s.clamp(1, target_cores);
                    if target_cores % candidate == 0 {
                        candidate
                    } else {
                        1
                    }
                }
                None => 1,
            };
            body.insert("cores".into(), json!(target_cores));
            body.insert("sockets".into(), json!(target_sockets));
        }
        if let Some(mem) = req.memory_mb {
            body.insert("memory_mb".into(), json!(mem.max(512)));
        }

        let mut detail: Option<Map<String, Value>> = None;
        if req.ensure_network_connected || target_group_id.is_some() {
            match self.get_raw_server_detail(vm_id).await {
                Ok(d) => detail = Some(d),
                Err(err) => {
                    tracing::warn!(
                        vm_id = %vm_id,
                        error = %err,
                        "编辑虚拟机前读取当前详情失败，将跳过网卡/分组差量比对"
                    );
                }
            }
        }

        if let Some(ref tg) = target_group_id {
            let cur_gid = detail
                .as_ref()
                .and_then(|d| normalize_scp_group_id(&val_str(d.get("group_id"))));
            if cur_gid.as_deref() != Some(tg.as_str()) {
                body.insert("group_id".into(), json!(tg));
            }
        }

        if req.ensure_network_connected {
            if let Some(ref d) = detail {
                if let Some(Value::Array(raw_nets)) = d.get("networks") {
                    let any_disconnected = raw_nets.iter().any(|n| {
                        n.as_object()
                            .map(|nm| val_i32(nm.get("connect")) != 1)
                            .unwrap_or(false)
                    });
                    if any_disconnected {
                        let connected = build_dhcp_connect_networks(d.get("networks"), true);
                        if !connected.is_empty() {
                            body.insert("networks".into(), Value::Array(connected));
                        }
                    }
                }
            }
        }

        if body.is_empty() {
            return Ok(ResizeVMResult {
                accepted: true,
                vcpu: req.vcpu,
                memory_mb: req.memory_mb,
                provider_task_id: String::new(),
                message: "无变更字段".into(),
            });
        }

        let out_vcpu = body.get("cores").and_then(|v| v.as_i64()).map(|v| v as i32);
        let out_mem = body
            .get("memory_mb")
            .and_then(|v| v.as_i64())
            .map(|v| v as i32);

        let mut data: Option<Value> = None;
        let mut last_err: Option<ProviderError> = None;
        for ep in [
            format!("/janus/20210725/servers/{enc}"),
            format!("/janus/20180725/servers/{enc}"),
        ] {
            match self
                .request(
                    Method::PUT,
                    &ep,
                    &BTreeMap::new(),
                    Some(Value::Object(body.clone())),
                    &req.request_id,
                )
                .await
            {
                Ok(d) => {
                    data = Some(d);
                    break;
                }
                Err(err)
                    if matches!(err.status_code, 400 | 404 | 405)
                        || err.kind == ErrorKind::NotFound =>
                {
                    last_err = Some(err);
                    continue;
                }
                Err(err) => return Err(err),
            }
        }

        if data.is_none() {
            if let Some(err) = last_err {
                return Err(err);
            }
        }

        let task_id = data.as_ref().map(extract_scp_task_id).unwrap_or_default();
        Ok(ResizeVMResult {
            accepted: true,
            vcpu: out_vcpu,
            memory_mb: out_mem,
            provider_task_id: task_id,
            message: String::new(),
        })
    }

    async fn delete_vm(
        &self,
        vm_id: &str,
        force: bool,
        request_id: &str,
    ) -> ProviderResult<DeleteVMResult> {
        let enc = path_escape(vm_id.trim());
        match self
            .request(
                Method::DELETE,
                &format!("/janus/20180725/servers/{enc}"),
                &BTreeMap::new(),
                Some(json!({ "force": if force { 1 } else { 0 } })),
                request_id,
            )
            .await
        {
            Ok(data) => Ok(DeleteVMResult {
                accepted: true,
                already_deleted: false,
                provider_task_id: extract_scp_task_id(&data),
                message: String::new(),
            }),
            Err(err) if err.is_not_found() => Ok(DeleteVMResult {
                accepted: true,
                already_deleted: true,
                provider_task_id: String::new(),
                message: "虚拟机已不存在".into(),
            }),
            Err(err) => Err(err),
        }
    }

    /// 调用深信服 SCP 官方批量操作接口 `POST /janus/20180725/servers/action`（SCP 6.8.0+）。
    /// 若版本不支持或混合状态导致单批失败，则由调用方回退为高并发单机执行。
    async fn batch_power_off(
        &self,
        vm_ids: &[String],
        request_id: &str,
        reason: &str,
    ) -> ProviderResult<()> {
        let clean: Vec<String> = vm_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if clean.is_empty() {
            return Ok(());
        }
        for (chunk_idx, chunk) in clean.chunks(50).enumerate() {
            let req_id = format!("{request_id}:boff:{chunk_idx}");
            let body = json!({
                "server_ids": chunk,
                "server_action": { "poweroff_servers_action": "" }
            });
            match self
                .request(
                    Method::POST,
                    "/janus/20180725/servers/action",
                    &BTreeMap::new(),
                    Some(body),
                    &req_id,
                )
                .await
            {
                Ok(_) => {}
                Err(err) if err.kind == ErrorKind::Auth => return Err(err),
                Err(err) => {
                    tracing::warn!(
                        count = chunk.len(),
                        error = %err,
                        "深信服 SCP 批量断电接口不可用或部分异常，回退并发单机断电"
                    );
                    let mut fallback_err: Option<ProviderError> = None;
                    for (sub_idx, sub) in chunk.chunks(8).enumerate() {
                        let sub_futs = sub.iter().enumerate().map(|(i, vm_id)| {
                            let sub_req = format!("{req_id}:f:{sub_idx}:{i}");
                            async move {
                                match self.power_off(vm_id, &sub_req, reason).await {
                                    Ok(_) => Ok(()),
                                    Err(e) if e.is_not_found() => Ok(()),
                                    Err(e) => Err(e),
                                }
                            }
                        });
                        for r in join_all(sub_futs).await {
                            if let Err(e) = r {
                                if fallback_err.is_none() {
                                    fallback_err = Some(e);
                                }
                            }
                        }
                    }
                    if let Some(e) = fallback_err {
                        return Err(e);
                    }
                }
            }
        }
        Ok(())
    }

    async fn batch_soft_delete_vms(
        &self,
        vm_ids: &[String],
        request_id: &str,
    ) -> ProviderResult<()> {
        let clean: Vec<String> = vm_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if clean.is_empty() {
            return Ok(());
        }
        for (chunk_idx, chunk) in clean.chunks(50).enumerate() {
            let req_id = format!("{request_id}:bsoftdel:{chunk_idx}");
            let body = json!({
                "server_ids": chunk,
                "server_action": { "soft_del_servers_action": "" }
            });
            match self
                .request(
                    Method::POST,
                    "/janus/20180725/servers/action",
                    &BTreeMap::new(),
                    Some(body),
                    &req_id,
                )
                .await
            {
                Ok(_) => {}
                Err(err) if err.kind == ErrorKind::Auth => return Err(err),
                Err(err) => {
                    tracing::warn!(
                        count = chunk.len(),
                        error = %err,
                        "深信服 SCP 批量软删接口不可用或部分异常，回退并发单机删除"
                    );
                    let mut fallback_err: Option<ProviderError> = None;
                    for sub in chunk.chunks(8) {
                        let sub_futs = sub.iter().enumerate().map(|(i, vm_id)| {
                            let sub_req = format!("{req_id}:f:{i}");
                            async move {
                                match self.delete_vm(vm_id, false, &sub_req).await {
                                    Ok(_) => Ok(()),
                                    Err(e) if e.is_not_found() => Ok(()),
                                    Err(e) => Err(e),
                                }
                            }
                        });
                        for r in join_all(sub_futs).await {
                            if let Err(e) = r {
                                if fallback_err.is_none() {
                                    fallback_err = Some(e);
                                }
                            }
                        }
                    }
                    if let Some(e) = fallback_err {
                        return Err(e);
                    }
                }
            }
        }
        Ok(())
    }

    async fn ensure_vm_group(&self, vm_id: &str, group_id: Option<&str>, request_id: &str) -> bool {
        let Some(target_gid) = self.resolve_target_clone_group_id(group_id, None).await else {
            return false;
        };
        if let Ok(detail) = self.get_raw_server_detail(vm_id).await {
            if normalize_scp_group_id(&val_str(detail.get("group_id"))).as_deref()
                == Some(target_gid.as_str())
            {
                return true;
            }
        }
        let enc_gid = path_escape(&target_gid);
        match self
            .request(
                Method::PUT,
                &format!("/janus/20180725/servers/groups/{enc_gid}"),
                &BTreeMap::new(),
                Some(json!({ "server_ids": [vm_id.trim()] })),
                request_id,
            )
            .await
        {
            Ok(_) => true,
            Err(err) => {
                tracing::warn!(
                    vm_id = %vm_id,
                    group_id = %target_gid,
                    error = %err,
                    "调用 SCP 移动云主机至分组失败（不影响继续开机）"
                );
                false
            }
        }
    }

    async fn get_console(&self, vm_id: &str) -> ProviderResult<ConsoleSession> {
        let enc = path_escape(vm_id.trim());
        let mut last_err: Option<ProviderError> = None;
        match self
            .request(
                Method::POST,
                &format!("/janus/20180725/servers/{enc}/remote-consoles"),
                &BTreeMap::new(),
                Some(json!({ "remote_console": { "protocol": "vnc", "type": "novnc" } })),
                "",
            )
            .await
        {
            Ok(data) => {
                let rc = data.get("remote_console").unwrap_or(&data);
                let u = val_str(rc.get("url"));
                if !u.is_empty() {
                    return Ok(ConsoleSession {
                        url: u,
                        protocol: first_non_empty(&[&val_str(rc.get("protocol")), "vnc"]),
                        console_type: first_non_empty(&[&val_str(rc.get("type")), "novnc"]),
                        expires_in: 3600,
                        headers: BTreeMap::new(),
                    });
                }
            }
            Err(e) => last_err = Some(e),
        }

        if self.auth_type == "sangfor_token" {
            if let Ok(tok) = self.acquire_token(false).await {
                let body = serde_json::to_vec(&json!({ "os-getVNCConsole": { "type": "novnc" } }))
                    .unwrap_or_default();
                let mut hdrs = BTreeMap::new();
                hdrs.insert("Accept".into(), "application/json".into());
                hdrs.insert("Content-Type".into(), "application/json".into());
                hdrs.insert("X-Auth-Token".into(), tok.token_id);
                let url = self.build_url(
                    &format!("/openstack/compute/v2/servers/{enc}/action"),
                    &BTreeMap::new(),
                );
                if let Ok((st, raw)) = self.raw_http(Method::POST, &url, &hdrs, Some(&body)).await {
                    match parse_scp_response(st, &raw) {
                        Ok(os_data) => {
                            let co = os_data.get("console").unwrap_or(&os_data);
                            let u = val_str(co.get("url"));
                            if !u.is_empty() {
                                return Ok(ConsoleSession {
                                    url: u,
                                    protocol: "vnc".into(),
                                    console_type: first_non_empty(&[
                                        &val_str(co.get("type")),
                                        "novnc",
                                    ]),
                                    expires_in: 3600,
                                    headers: BTreeMap::new(),
                                });
                            }
                        }
                        Err(e) => last_err = Some(e),
                    }
                }
            }
        }

        if let Some(e) = last_err {
            return Err(ProviderError::with_status(
                ErrorKind::Permanent,
                e.status_code,
                format!(
                    "获取深信服 SCP 远程控制台失败（请确认虚拟机处于开机状态且角色已开放控制台权限）: {e}"
                ),
            ));
        }
        Err(ProviderError::new(
            ErrorKind::Permanent,
            "深信服 SCP 控制台接口未返回有效 URL",
        ))
    }
}

fn extract_error_detail(text: &str) -> String {
    let raw = text.trim();
    if raw.is_empty() {
        return String::new();
    }
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) {
        let msg_val = map
            .get("message")
            .or_else(|| map.get("msg"))
            .or_else(|| map.get("detail"))
            .or_else(|| map.get("error"));
        let code_val = if map.contains_key("errcode") {
            map.get("errcode")
        } else {
            map.get("code")
        };
        let msg = match msg_val {
            Some(Value::String(s)) => s.trim().to_string(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        };
        let code = val_str(code_val);
        if !msg.is_empty() && !code.is_empty() {
            return truncate_text(&format!("code={code}: {msg}"), 300);
        }
        if !msg.is_empty() {
            return truncate_text(&msg, 300);
        }
    }
    truncate_text(raw, 300)
}

fn parse_scp_response(status: u16, raw: &[u8]) -> ProviderResult<Value> {
    let text = String::from_utf8_lossy(raw);
    let trimmed = text.trim();
    if status == 401 || status == 403 {
        let detail = extract_error_detail(trimmed);
        return Err(ProviderError::with_status(
            ErrorKind::Auth,
            status,
            format!("深信服 SCP 认证/鉴权失败 (HTTP {status}): {detail}"),
        ));
    }
    if status == 404 {
        let detail = extract_error_detail(trimmed);
        return Err(ProviderError::with_status(
            ErrorKind::NotFound,
            status,
            format!("深信服 SCP 资源不存在 (HTTP 404): {detail}"),
        ));
    }
    if status == 408 || status == 429 || status >= 500 {
        let detail = extract_error_detail(trimmed);
        return Err(ProviderError::with_status(
            ErrorKind::Transient,
            status,
            format!("深信服 SCP 暂不可用或触发流控 (HTTP {status}): {detail}"),
        ));
    }
    if status >= 400 {
        let detail = extract_error_detail(trimmed);
        let kind = if status == 423 || is_hci_busy_retryable_message(&detail) {
            ErrorKind::Transient
        } else if is_vm_not_found_message(&detail) {
            ErrorKind::NotFound
        } else {
            ErrorKind::Permanent
        };
        let label = if kind == ErrorKind::Transient {
            "深信服 SCP 源资源繁忙"
        } else {
            "深信服 SCP 拒绝请求"
        };
        return Err(ProviderError::with_status(
            kind,
            status,
            format!("{label} (HTTP {status}): {detail}"),
        ));
    }
    if status == 204 || trimmed.is_empty() {
        return Ok(json!({}));
    }
    let parsed: Value = serde_json::from_slice(raw).map_err(|_| {
        ProviderError::new(
            ErrorKind::Permanent,
            format!(
                "深信服 SCP 返回非 JSON 内容: {}",
                truncate_text(trimmed, 200)
            ),
        )
    })?;
    unwrap_scp_envelope(parsed)
}

fn unwrap_scp_envelope(parsed: Value) -> ProviderResult<Value> {
    let Some(m) = parsed.as_object() else {
        return Ok(parsed);
    };
    if let Some(ec) = m.get("errcode") {
        let ec_str = val_str(Some(ec));
        if !ec.is_null() && !ec_str.is_empty() && ec_str != "0" {
            let msg = val_str(m.get("message"));
            let kind = if is_hci_busy_retryable_message(&msg) {
                ErrorKind::Transient
            } else if is_vm_not_found_message(&msg) {
                ErrorKind::NotFound
            } else {
                ErrorKind::Permanent
            };
            let prefix = if kind == ErrorKind::Transient {
                "深信服 SCP 源资源繁忙"
            } else {
                "深信服 SCP 业务错误"
            };
            return Err(ProviderError::with_code(
                kind,
                ec_str.clone(),
                format!("{prefix} (errcode={ec_str}): {msg}"),
            ));
        }
        if let Some(data) = m.get("data") {
            return Ok(data.clone());
        }
        return Ok(parsed);
    }
    if let (Some(code), Some(data)) = (m.get("code"), m.get("data")) {
        let code_str = val_str(Some(code));
        if !code.is_null() && code_str != "0" && code_str != "200" && !code_str.is_empty() {
            let msg = val_str(m.get("message"));
            let kind = if is_hci_busy_retryable_message(&msg) {
                ErrorKind::Transient
            } else if is_vm_not_found_message(&msg) {
                ErrorKind::NotFound
            } else {
                ErrorKind::Permanent
            };
            let prefix = if kind == ErrorKind::Transient {
                "深信服 SCP 源资源繁忙"
            } else {
                "深信服 SCP 业务错误"
            };
            return Err(ProviderError::with_code(
                kind,
                code_str.clone(),
                format!("{prefix} (code={code_str}): {msg}"),
            ));
        }
        return Ok(data.clone());
    }
    Ok(parsed)
}

fn normalize_overcommit_ratio(raw: Option<&Value>) -> f64 {
    let val = val_f64(raw);
    if val <= 0.0 {
        return 0.0;
    }
    if val > 20.0 {
        ((val / 100.0) * 10000.0).round() / 10000.0
    } else {
        (val * 10000.0).round() / 10000.0
    }
}

fn collect_resource_items(val: Option<&Value>) -> Vec<Map<String, Value>> {
    match val {
        Some(Value::Array(arr)) => arr.iter().filter_map(|v| v.as_object().cloned()).collect(),
        Some(Value::Object(map)) => {
            let mut out = Vec::new();
            for (k, v) in map {
                if let Some(obj) = v.as_object() {
                    let mut m = obj.clone();
                    if !m.contains_key("name") && !m.contains_key("resource") {
                        m.insert("resource".into(), json!(k));
                        m.insert("name".into(), json!(k));
                    }
                    out.push(m);
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

fn extract_overview_cpu(payload: &Value) -> (i32, i32) {
    let mut ov_lim = -1;
    let mut ov_tot = 0;
    for item in collect_resource_items(payload.get("virtual_resources")) {
        let rname = val_str(item.get("name")).to_ascii_lowercase();
        let rkey = val_str(item.get("resource")).to_ascii_lowercase();
        if matches!(rname.as_str(), "cpu" | "pool_cpu") || rkey == "pool_cpu" {
            if item.get("limit").map(|v| !v.is_null()).unwrap_or(false) {
                let v = val_i32_default(item.get("limit"), -1);
                if v > 0 {
                    ov_lim = v;
                }
            }
            if item.get("total").map(|v| !v.is_null()).unwrap_or(false) {
                let v = val_i32(item.get("total"));
                if v > 0 {
                    ov_tot = v;
                }
            }
        }
    }
    (ov_lim, ov_tot)
}

fn extract_scp_vm_vcpu(raw: &Map<String, Value>) -> i32 {
    let cores = first_positive(&[
        val_i32(raw.get("cores")),
        val_i32(raw.get("vcpu")),
        val_i32(raw.get("cpu")),
    ]);
    if cores > 0 {
        return cores;
    }
    let sockets = val_i32(raw.get("sockets")).max(0);
    let cps = val_i32(raw.get("cores_per_socket")).max(0);
    if sockets > 0 && cps > 0 {
        return sockets * cps;
    }
    0
}

fn is_scp_server_running(raw: &Map<String, Value>) -> bool {
    if val_str(raw.get("vmtype")).eq_ignore_ascii_case("placeholder") {
        return false;
    }
    if is_truthy_val(raw.get("is_stopped")) {
        return false;
    }
    let status_state = normalize_power_state(&val_str(raw.get("status")));
    let power_state = normalize_power_state(&val_str(raw.get("power_state")));
    if matches!(
        status_state.as_str(),
        domain::HCI_POWER_STOPPED | domain::HCI_POWER_SUSPENDED
    ) || matches!(
        power_state.as_str(),
        domain::HCI_POWER_STOPPED | domain::HCI_POWER_SUSPENDED
    ) {
        return false;
    }
    matches!(
        status_state.as_str(),
        domain::HCI_POWER_RUNNING | domain::HCI_POWER_STARTING
    ) || matches!(
        power_state.as_str(),
        domain::HCI_POWER_RUNNING | domain::HCI_POWER_STARTING
    )
}

fn normalize_scp_group_id(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if matches!(
        t.to_ascii_lowercase().as_str(),
        "00000000-0000-0000-0000-000000000000" | "default" | "none" | "null"
    ) {
        return None;
    }
    Some(t.to_string())
}

fn build_dhcp_connect_networks(raw_networks: Option<&Value>, preserve_mac: bool) -> Vec<Value> {
    let Some(Value::Array(arr)) = raw_networks else {
        return Vec::new();
    };
    let mut cleaned = Vec::new();
    for (idx, nic_val) in arr.iter().enumerate() {
        let Some(nic) = nic_val.as_object() else {
            continue;
        };
        let mut item = Map::new();
        item.insert("connect".into(), json!(1));
        let vif_id = first_non_empty(&[&val_str(nic.get("vif_id")), &format!("net{idx}")]);
        item.insert("vif_id".into(), json!(vif_id));
        for key in [
            "device_id",
            "model",
            "port_id",
            "name",
            "vpc_id",
            "subnet_id",
            "host_tso",
            "custom_gateway_ip",
        ] {
            if let Some(v) = nic.get(key) {
                let keep = match v {
                    Value::Null => false,
                    Value::String(s) => !s.is_empty(),
                    _ => true,
                };
                if keep {
                    item.insert(key.into(), v.clone());
                }
            }
        }
        if preserve_mac {
            let mac = val_str(nic.get("mac_address"));
            if !mac.is_empty() {
                item.insert("mac_address".into(), json!(mac));
            }
        }
        cleaned.push(Value::Object(item));
    }
    cleaned
}

fn is_already_in_target_state_error(message: &str, target_state: &str) -> bool {
    let low = message.to_ascii_lowercase();
    if target_state == domain::HCI_POWER_RUNNING {
        return [
            "already running",
            "is running",
            "already",
            "已开机",
            "已经开机",
            "正在运行",
            "运行中",
        ]
        .iter()
        .any(|k| low.contains(k));
    }
    if target_state == domain::HCI_POWER_STOPPED {
        return [
            "already stopped",
            "is stopped",
            "already",
            "已关机",
            "已经关机",
            "处于关机",
        ]
        .iter()
        .any(|k| low.contains(k));
    }
    false
}

fn extract_map_slice(data: &Value) -> Vec<Map<String, Value>> {
    match data {
        Value::Array(arr) => arr.iter().filter_map(|v| v.as_object().cloned()).collect(),
        Value::Object(map) => {
            for key in [
                "data",
                "items",
                "servers",
                "hosts",
                "groups",
                "server_groups",
                "azs",
                "clusters",
                "quotas",
            ] {
                if let Some(sub) = map.get(key) {
                    let list = extract_map_slice(sub);
                    if !list.is_empty() {
                        return list;
                    }
                }
            }
            Vec::new()
        }
        _ => Vec::new(),
    }
}

fn parse_scp_vm(raw: &Map<String, Value>) -> VMInfo {
    let (ips, macs) = extract_scp_ips_and_macs(raw);
    let raw_status = val_str(raw.get("status"));
    let mut power_state = normalize_power_state(&raw_status);
    if power_state == domain::HCI_POWER_UNKNOWN {
        let p = val_str(raw.get("power_state"));
        if !p.is_empty() {
            power_state = normalize_power_state(&p);
        }
    }

    let vcpu = {
        let c = extract_scp_vm_vcpu(raw);
        if c > 0 {
            c
        } else {
            4
        }
    };
    let mut memory_mb =
        first_positive(&[val_i32(raw.get("memory_mb")), val_i32(raw.get("mem_mb"))]);
    if memory_mb == 0 {
        let m = val_f64(raw.get("memory"));
        if m > 0.0 {
            memory_mb = if m < 512.0 {
                (m * 1024.0) as i32
            } else {
                m as i32
            };
        }
    }
    if memory_mb == 0 {
        memory_mb = 8192;
    }

    let vm_id = first_non_empty(&[
        &val_str(raw.get("id")),
        &val_str(raw.get("vm_id")),
        &val_str(raw.get("server_id")),
    ]);
    let name = first_non_empty(&[
        &val_str(raw.get("name")),
        &val_str(raw.get("vm_name")),
        &vm_id,
    ]);

    let mut group_id = first_non_empty(&[
        &val_str(raw.get("group_id")),
        &val_str(raw.get("server_group_id")),
    ]);
    let mut group_name = first_non_empty(&[
        &val_str(raw.get("group_name")),
        &val_str(raw.get("server_group_name")),
    ]);
    if let Some(grp) = raw.get("group").and_then(|v| v.as_object()) {
        group_id = first_non_empty(&[&group_id, &val_str(grp.get("id"))]);
        group_name = first_non_empty(&[&group_name, &val_str(grp.get("name"))]);
    }

    let mut tags = BTreeMap::new();
    if !raw_status.is_empty() {
        tags.insert("raw_status".into(), raw_status);
    }
    for key in [
        "group_id",
        "group_name",
        "group_id_path",
        "group_name_path",
        "az_id",
        "az_name",
        "vtool_installed",
        "is_deleted",
        "in_recycle",
    ] {
        let v = val_str(raw.get(key));
        if !v.is_empty() {
            tags.insert(key.into(), v);
        }
    }
    if let Some(raw_tags) = raw.get("tags").and_then(|v| v.as_object()) {
        for (k, v) in raw_tags {
            let s = val_str(Some(v));
            if !s.is_empty() {
                tags.insert(k.clone(), s);
            }
        }
    }

    VMInfo {
        vm_id,
        name: name.clone(),
        power_state,
        vcpu: vcpu.max(1),
        memory_mb: memory_mb.max(512),
        ip_addresses: ips,
        mac_addresses: macs,
        hostname: first_non_empty(&[
            &val_str(raw.get("hostname")),
            &val_str(raw.get("name")),
            &name,
        ]),
        os_family: first_non_empty(&[
            &val_str(raw.get("os_name")),
            &val_str(raw.get("os_type")),
            &val_str(raw.get("os_family")),
        ]),
        host_name: first_non_empty(&[
            &val_str(raw.get("host_name")),
            &val_str(raw.get("phy_host_name")),
        ]),
        group_id,
        group_name,
        tags,
    }
}

fn extract_scp_ips_and_macs(raw: &Map<String, Value>) -> (Vec<String>, Vec<String>) {
    let mut ip_seen = HashSet::new();
    let mut mac_seen = HashSet::new();
    let mut ips = Vec::new();
    let mut macs = Vec::new();

    fn walk(
        v: &Value,
        ip_seen: &mut HashSet<String>,
        mac_seen: &mut HashSet<String>,
        ips: &mut Vec<String>,
        macs: &mut Vec<String>,
    ) {
        match v {
            Value::String(s) => {
                let norm = domain::normalize_mac_address(s);
                if !norm.is_empty() {
                    if mac_seen.insert(norm.clone()) {
                        macs.push(norm);
                    }
                } else if s.contains('.') {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() && ip_seen.insert(trimmed.to_string()) {
                        ips.push(trimmed.to_string());
                    }
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    walk(item, ip_seen, mac_seen, ips, macs);
                }
            }
            Value::Object(map) => {
                for k in ["ip_address", "real_ip", "ip", "address", "ipv4"] {
                    if let Some(Value::String(s)) = map.get(k) {
                        let trimmed = s.trim();
                        if !trimmed.is_empty() && ip_seen.insert(trimmed.to_string()) {
                            ips.push(trimmed.to_string());
                        }
                    }
                }
                for k in ["mac_address", "mac", "mac_addr", "hwaddr"] {
                    if let Some(Value::String(s)) = map.get(k) {
                        let norm = domain::normalize_mac_address(s);
                        if !norm.is_empty() && mac_seen.insert(norm.clone()) {
                            macs.push(norm);
                        }
                    }
                }
                for k in [
                    "ips",
                    "real_ips",
                    "ip_info",
                    "networks",
                    "nics",
                    "vif",
                    "interfaces",
                ] {
                    if let Some(sub) = map.get(k) {
                        walk(sub, ip_seen, mac_seen, ips, macs);
                    }
                }
            }
            _ => {}
        }
    }

    for k in [
        "ips",
        "real_ips",
        "networks",
        "nics",
        "interfaces",
        "mac_address",
        "mac_addresses",
        "mac",
    ] {
        if let Some(sub) = raw.get(k) {
            walk(sub, &mut ip_seen, &mut mac_seen, &mut ips, &mut macs);
        }
    }
    (ips, macs)
}

fn extract_scp_task_id(data: &Value) -> String {
    data.as_object()
        .map(|dm| {
            first_non_empty(&[
                &val_str(dm.get("task_id")),
                &val_str(dm.get("provider_task_id")),
                &val_str(dm.get("id")),
            ])
        })
        .unwrap_or_default()
}

fn is_truthy_val(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().map(|x| x != 0).unwrap_or(false),
        Some(Value::String(s)) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true"),
        _ => false,
    }
}

fn val_str(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(_) => String::new(),
    }
}

fn val_f64(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn val_i32(v: Option<&Value>) -> i32 {
    val_f64(v).round() as i32
}

fn val_i32_default(v: Option<&Value>, default: i32) -> i32 {
    match v {
        Some(Value::Number(n)) => n.as_f64().map(|f| f.round() as i32).unwrap_or(default),
        Some(Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .map(|f| f.round() as i32)
            .unwrap_or(default),
        _ => default,
    }
}

fn first_positive(vals: &[i32]) -> i32 {
    vals.iter().copied().find(|v| *v > 0).unwrap_or(0)
}

fn path_escape(seg: &str) -> String {
    url::form_urlencoded::byte_serialize(seg.as_bytes()).collect()
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}
