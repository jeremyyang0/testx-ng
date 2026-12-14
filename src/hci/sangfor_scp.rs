use async_trait::async_trait;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use reqwest::Method;
use rsa::traits::PublicKeyParts;
use rsa::{BigUint, Pkcs1v15Encrypt, RsaPublicKey};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};
use url::Url;
use uuid::Uuid;

use crate::domain;
use crate::hci::{
    build_http_client, first_non_empty, normalize_power_state, option_bool, option_string,
    truncate_text, ClusterConfig, ClusterHealth, ConsoleSession, ErrorKind, PowerActionResult,
    Provider, ProviderError, ProviderResult, ProviderTaskStatus, ServerGroup, VMInfo,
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

pub fn reset_sangfor_scp_caches() {
    scp_ec2_profiles_cache().write().unwrap().clear();
    scp_tokens_cache().write().unwrap().clear();
}

/// 使用开源 `rsa` crate 执行标准 RFC 8017 PKCS#1 v1.5 加密（按 SCP 返回的十六进制模数输出十六进制密文）。
pub fn rsa_pkcs1v15_encrypt_hex(plaintext: &str, modulus_hex: &str) -> ProviderResult<String> {
    let clean: String = modulus_hex
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n'))
        .collect();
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
            if p.is_empty() { "/" } else { p }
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
            .contains("cookie")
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

    let cred_scope = format!("{}/{}/{}/aws4_request", date_stamp, profile.region, profile.service);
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
        let base = cfg.cluster.base_url.trim().trim_end_matches('/').to_string();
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
            Duration::from_secs(cfg.cluster.timeout_seconds as u64)
        } else {
            Duration::from_secs(30)
        };
        let client = build_http_client(cfg.cluster.verify_ssl, timeout, true);
        let access_key = cfg.cluster.auth_username.trim().to_string();
        let secret_key = cfg.plain_auth_secret.clone();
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
        let mut req = self.client.request(method.clone(), full_url);
        for (k, v) in &self.cfg.extra_headers {
            if !k.trim().is_empty() {
                req = req.header(k.as_str(), v.as_str());
            }
        }
        for (k, v) in headers {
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
                        truncate_text(&String::from_utf8_lossy(&raw), 160)
                    );
                }
                Err(e) => last_err = e.to_string(),
            }
        }
        if modulus_hex.is_empty() {
            return Err(ProviderError::with_status(
                ErrorKind::Auth,
                401,
                format!("获取深信服 SCP RSA 公钥失败: {last_err}"),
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
                "深信服 SCP 认证响应未包含有效 Token",
            ));
        }
        let tok = CachedSCPToken {
            token_id,
            expires_at: Instant::now() + Duration::from_secs(23 * 3600),
            legacy_cookie,
        };
        scp_tokens_cache()
            .write()
            .unwrap()
            .insert(key, tok.clone());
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

        if self.auth_type == "sangfor_token" {
            let mut tok = self.acquire_token(false).await?;
            let mut headers = BTreeMap::new();
            headers.insert("Accept".into(), "application/json".into());
            headers.insert("Authorization".into(), format!("Token {}", tok.token_id));
            if !tok.legacy_cookie.is_empty() {
                headers.insert("Cookie".into(), tok.legacy_cookie.clone());
            }
            if body_obj.is_some() {
                headers.insert("Content-Type".into(), "application/json".into());
            }
            if !request_id.is_empty() {
                headers.insert("X-Client-Token".into(), request_id.into());
            }
            let (mut st, mut raw) = self
                .raw_http(method.clone(), &full_url, &headers, Some(&body_bytes))
                .await?;
            if st == 401 {
                tok = self.acquire_token(true).await?;
                headers.insert("Authorization".into(), format!("Token {}", tok.token_id));
                let retry = self
                    .raw_http(method, &full_url, &headers, Some(&body_bytes))
                    .await?;
                st = retry.0;
                raw = retry.1;
            }
            return parse_scp_response(st, &raw);
        }

        let mut last_auth_err: Option<ProviderError> = None;
        for prof in self.ec2_profiles() {
            let mut headers = BTreeMap::new();
            headers.insert("Accept".into(), "application/json".into());
            if body_obj.is_some() {
                headers.insert("Content-Type".into(), "application/json".into());
            }
            if !request_id.is_empty() {
                headers.insert("X-Client-Token".into(), request_id.into());
            }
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
                .raw_http(method.clone(), &full_url, &headers, Some(&body_bytes))
                .await?;
            if st == 401 || st == 403 {
                if let Err(e) = parse_scp_response(st, &raw) {
                    last_auth_err = Some(e);
                }
                continue;
            }
            let parsed = parse_scp_response(st, &raw);
            if parsed.is_ok() {
                scp_ec2_profiles_cache()
                    .write()
                    .unwrap()
                    .insert(self.ec2_cache_key(), prof);
            }
            return parsed;
        }
        Err(last_auth_err.unwrap_or_else(|| {
            ProviderError::with_status(
                ErrorKind::Auth,
                401,
                "深信服 SCP EC2 AK/SK 签名鉴权失败",
            )
        }))
    }

    async fn fetch_all_pages(
        &self,
        path: &str,
        base_params: &BTreeMap<String, String>,
    ) -> ProviderResult<Vec<Map<String, Value>>> {
        let mut out = Vec::new();
        for page in 0..50 {
            let mut params = base_params.clone();
            params.insert("page_num".into(), page.to_string());
            params.insert("page_size".into(), "100".into());
            let data = self.request(Method::GET, path, &params, None, "").await?;
            let rows = extract_map_slice(&data);
            let row_len = rows.len();
            out.extend(rows);
            let total = data
                .as_object()
                .map(|m| {
                    let t = val_i32(m.get("total_size"));
                    if t > 0 { t } else { val_i32(m.get("total")) }
                })
                .unwrap_or(0);
            if row_len < 100 || (total > 0 && out.len() >= total as usize) {
                break;
            }
        }
        Ok(out)
    }

    async fn resolve_group_scope(&self) -> ProviderResult<(Option<HashSet<String>>, String)> {
        if self.group_id.is_empty() && self.group_name.is_empty() {
            return Ok((None, self.az_id.clone()));
        }
        let groups = self.list_groups().await?;
        let root = groups.iter().find(|g| {
            (!self.group_id.is_empty() && g.id == self.group_id)
                || (!self.group_name.is_empty()
                    && (g.name.eq_ignore_ascii_case(&self.group_name)
                        || g.path.eq_ignore_ascii_case(&self.group_name)))
        });
        let Some(root) = root else {
            return Err(ProviderError::new(
                ErrorKind::Permanent,
                format!(
                    "未在深信服 SCP 中找到目标测试分组（group_id={:?}, group_name={:?}），为防止误触生产机已中止访问",
                    self.group_id, self.group_name
                ),
            ));
        };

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
        Ok((Some(allowed), az))
    }

    async fn resolve_az_id(&self, hinted: &str) -> String {
        if !hinted.is_empty() {
            return hinted.to_string();
        }
        if !self.az_id.is_empty() {
            return self.az_id.clone();
        }
        let mut params = BTreeMap::new();
        params.insert("type".into(), "hci".into());
        if let Ok(rows) = self.fetch_all_pages("/janus/20180725/azs", &params).await {
            if let Some(first) = rows.first() {
                return first_non_empty(&[&val_str(first.get("id")), &val_str(first.get("az_id"))]);
            }
        }
        String::new()
    }

    async fn list_raw_servers(
        &self,
        params: &BTreeMap<String, String>,
    ) -> ProviderResult<Vec<Map<String, Value>>> {
        if let Ok(rows) = self.fetch_all_pages("/janus/20240725/servers", params).await {
            return Ok(rows);
        }
        self.fetch_all_pages("/janus/20180725/servers", params).await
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
                Some(json!({ "force": force })),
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
                let low = err.message.to_ascii_lowercase();
                if low.contains("already") || err.message.contains("已关机") {
                    Ok(PowerActionResult {
                        accepted: true,
                        already_in_state: true,
                        power_state: domain::HCI_POWER_STOPPED.into(),
                        ..Default::default()
                    })
                } else {
                    Err(err)
                }
            }
        }
    }
}

#[async_trait]
impl Provider for SangforSCPProvider {
    async fn health(&self) -> ProviderResult<ClusterHealth> {
        let data = self
            .request(
                Method::GET,
                "/janus/20180725/system/version",
                &BTreeMap::new(),
                None,
                "",
            )
            .await?;
        let ver = first_non_empty(&[
            &val_str(data.get("version")),
            &val_str(data.get("scp_version")),
        ]);
        if !self.group_id.is_empty() || !self.group_name.is_empty() {
            self.resolve_group_scope().await?;
        }
        Ok(ClusterHealth {
            status: "ok".into(),
            cluster_name: self.cfg.cluster.name.clone(),
            provider_version: ver,
            message: "深信服 SCP 开放 API 连通正常".into(),
        })
    }

    async fn list_groups(&self) -> ProviderResult<Vec<ServerGroup>> {
        let mut params = BTreeMap::new();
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
            .map(|(_, az)| az)
            .unwrap_or_default();
        let az_id = self.resolve_az_id(&hinted_az).await;

        let mut total_vcpu = 0;
        let mut total_mem_mb = 0;
        let mut max_host_vcpu = 0;
        let mut max_host_mem_mb = 0;

        let mut host_params = BTreeMap::new();
        if !az_id.is_empty() {
            host_params.insert("az_id".into(), az_id.clone());
        }
        let mut hosts = Vec::new();
        for ep in [
            "/janus/20240725/hosts",
            "/janus/20190725/hosts",
            "/janus/20180725/hosts",
        ] {
            if let Ok(rows) = self.fetch_all_pages(ep, &host_params).await {
                if !rows.is_empty() {
                    hosts = rows;
                    break;
                }
            }
        }

        let mut host_alloc_max_cpu = 0;
        let mut host_alloc_max_mem = 0;
        let mut cpu_sum = 0.0;
        let mut mem_sum = 0.0;
        let mut cpu_n = 0;
        let mut mem_n = 0;
        for h in &hosts {
            let h_cpu = first_positive(&[
                val_i32(h.get("cpu_cores")),
                val_i32(h.get("cores")),
                val_i32(h.get("cpu_total")),
            ]);
            let mut h_mem = val_i32(h.get("memory_mb"));
            if h_mem == 0 {
                let raw_mem = val_f64(h.get("memory_total"));
                if raw_mem > 0.0 {
                    h_mem = if raw_mem < 4096.0 {
                        (raw_mem * 1024.0) as i32
                    } else {
                        raw_mem as i32
                    };
                }
            }
            max_host_vcpu = max_host_vcpu.max(h_cpu);
            max_host_mem_mb = max_host_mem_mb.max(h_mem);
            host_alloc_max_cpu += first_positive(&[
                val_i32(h.get("cpu_allocation_max")),
                val_i32(h.get("vcpu_total")),
                h_cpu,
            ]);
            host_alloc_max_mem +=
                first_positive(&[val_i32(h.get("memory_allocation_max")), h_mem]);
            let mut r = val_f64(h.get("cpu_usage_ratio"));
            if r > 0.0 {
                if r <= 1.0 {
                    r *= 100.0;
                }
                cpu_sum += r;
                cpu_n += 1;
            }
            let mut m = val_f64(h.get("memory_usage_ratio"));
            if m > 0.0 {
                if m <= 1.0 {
                    m *= 100.0;
                }
                mem_sum += m;
                mem_n += 1;
            }
        }
        let cpu_usage = if cpu_n > 0 {
            Some((cpu_sum / cpu_n as f64 * 10.0).round() / 10.0)
        } else {
            None
        };
        let mem_usage = if mem_n > 0 {
            Some((mem_sum / mem_n as f64 * 10.0).round() / 10.0)
        } else {
            None
        };

        if !az_id.is_empty() {
            let enc = path_escape(&az_id);
            for ep in [
                format!("/janus/20200725/azs/{enc}"),
                format!("/janus/20180725/azs/{enc}"),
            ] {
                if let Ok(data) = self
                    .request(Method::GET, &ep, &BTreeMap::new(), None, "")
                    .await
                {
                    if let Some(vr) = data.get("virtual_resources") {
                        if let Some(pc) = vr.get("pool_cpu") {
                            total_vcpu = first_positive(&[
                                val_i32(pc.get("limit")),
                                val_i32(pc.get("total")),
                                total_vcpu,
                            ]);
                        }
                        if let Some(pm) = vr.get("pool_memory") {
                            total_mem_mb = first_positive(&[
                                val_i32(pm.get("limit")),
                                val_i32(pm.get("total")),
                                total_mem_mb,
                            ]);
                        }
                    }
                    if total_vcpu > 0 {
                        break;
                    }
                }
            }
        }
        if total_vcpu == 0 {
            total_vcpu = host_alloc_max_cpu;
        }
        if total_mem_mb == 0 {
            total_mem_mb = host_alloc_max_mem;
        }

        let mut run_params = BTreeMap::new();
        run_params.insert("power_state".into(), "on".into());
        if !az_id.is_empty() {
            run_params.insert("az_id".into(), az_id);
        }
        match self.list_raw_servers(&run_params).await {
            Ok(running_rows) => {
                let mut alloc_vcpu = 0;
                let mut alloc_mem = 0;
                let mut running_count = 0;
                for r in &running_rows {
                    let vm = parse_scp_vm(r);
                    if vm.power_state == domain::HCI_POWER_RUNNING
                        || vm.power_state == domain::HCI_POWER_STARTING
                    {
                        alloc_vcpu += vm.vcpu;
                        alloc_mem += vm.memory_mb;
                        running_count += 1;
                    }
                }
                Ok(domain::HCICapacitySnapshot {
                    total_vcpu,
                    allocated_vcpu: alloc_vcpu,
                    available_vcpu: (total_vcpu - alloc_vcpu).max(0),
                    total_memory_mb: total_mem_mb,
                    allocated_memory_mb: alloc_mem,
                    available_memory_mb: (total_mem_mb - alloc_mem).max(0),
                    cpu_usage_percent: cpu_usage,
                    memory_usage_percent: mem_usage,
                    running_vm_count: running_count,
                    max_host_vcpu,
                    max_host_memory_mb: max_host_mem_mb,
                    sampled_at: Some(Utc::now()),
                })
            }
            Err(err) => {
                if let Ok(vms) = self.list_vms().await {
                    let mut alloc_cpu = 0;
                    let mut alloc_mem = 0;
                    let mut run_cnt = 0;
                    for vm in &vms {
                        if vm.power_state == domain::HCI_POWER_RUNNING
                            || vm.power_state == domain::HCI_POWER_STARTING
                        {
                            alloc_cpu += vm.vcpu;
                            alloc_mem += vm.memory_mb;
                            run_cnt += 1;
                        }
                    }
                    return Ok(domain::HCICapacitySnapshot {
                        total_vcpu,
                        allocated_vcpu: alloc_cpu,
                        available_vcpu: (total_vcpu - alloc_cpu).max(0),
                        total_memory_mb: total_mem_mb,
                        allocated_memory_mb: alloc_mem,
                        available_memory_mb: (total_mem_mb - alloc_mem).max(0),
                        cpu_usage_percent: cpu_usage,
                        memory_usage_percent: mem_usage,
                        running_vm_count: run_cnt,
                        max_host_vcpu,
                        max_host_memory_mb: max_host_mem_mb,
                        sampled_at: Some(Utc::now()),
                    });
                }
                Err(err)
            }
        }
    }

    async fn list_vms(&self) -> ProviderResult<Vec<VMInfo>> {
        let (allowed_groups, _) = self.resolve_group_scope().await?;
        let mut params = BTreeMap::new();
        if !self.az_id.is_empty() {
            params.insert("az_id".into(), self.az_id.clone());
        }
        if !self.project_id.is_empty() {
            params.insert("project_id".into(), self.project_id.clone());
        }
        let rows = self.list_raw_servers(&params).await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let vm = parse_scp_vm(r);
            if vm.vm_id.is_empty() {
                continue;
            }
            if let Some(ref allowed) = allowed_groups {
                if !allowed.contains(&vm.group_id) {
                    continue;
                }
            }
            out.push(vm);
        }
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

    async fn power_on(&self, vm_id: &str, request_id: &str) -> ProviderResult<PowerActionResult> {
        let enc = path_escape(vm_id.trim());
        let res = self
            .request(
                Method::POST,
                &format!("/janus/20180725/servers/{enc}/start"),
                &BTreeMap::new(),
                Some(json!({})),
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
                let low = err.message.to_ascii_lowercase();
                if low.contains("already") || err.message.contains("已开机") {
                    Ok(PowerActionResult {
                        accepted: true,
                        already_in_state: true,
                        power_state: domain::HCI_POWER_RUNNING.into(),
                        ..Default::default()
                    })
                } else {
                    Err(err)
                }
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
        let raw_status = first_non_empty(&[
            &val_str(dm.get("status")),
            &val_str(dm.get("task_status")),
        ])
        .to_ascii_lowercase();
        let norm = match raw_status.as_str() {
            "finish" | "finished" | "success" | "succeeded" | "done" | "ok" => "succeeded",
            "fail" | "failed" | "error" | "timeout" => "failed",
            "pending" | "waiting" | "queued" => "pending",
            _ => "running",
        };
        Ok(Some(ProviderTaskStatus {
            task_id: provider_task_id.into(),
            status: norm.into(),
            message: first_non_empty(&[
                &val_str(dm.get("description")),
                &val_str(dm.get("message")),
            ]),
        }))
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
                let body =
                    serde_json::to_vec(&json!({ "os-getVNCConsole": { "type": "novnc" } }))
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
            return Err(ProviderError::new(
                ErrorKind::Permanent,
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

fn is_scp_retryable_busy(msg: &str) -> bool {
    let low = msg.to_ascii_lowercase();
    [
        "busy",
        "locked",
        "task in progress",
        "正在执行",
        "繁忙",
        "操作冲突",
        "try again",
    ]
    .iter()
    .any(|kw| low.contains(kw))
}

fn is_scp_not_found_msg(msg: &str) -> bool {
    let low = msg.to_ascii_lowercase();
    ["not found", "does not exist", "不存在", "找不到"]
        .iter()
        .any(|kw| low.contains(kw))
}

fn parse_scp_response(status: u16, raw: &[u8]) -> ProviderResult<Value> {
    let text = String::from_utf8_lossy(raw);
    let trimmed = text.trim();
    if status == 401 || status == 403 {
        return Err(ProviderError::with_status(
            ErrorKind::Auth,
            status,
            format!("深信服 SCP 鉴权失败 (HTTP {status}): {}", truncate_text(trimmed, 260)),
        ));
    }
    if status == 404 {
        return Err(ProviderError::with_status(
            ErrorKind::NotFound,
            status,
            format!("深信服 SCP 资源不存在 (HTTP 404): {}", truncate_text(trimmed, 260)),
        ));
    }
    if status == 408 || status == 429 || status >= 500 {
        return Err(ProviderError::with_status(
            ErrorKind::Transient,
            status,
            format!(
                "深信服 SCP 暂不可用或流控 (HTTP {status}): {}",
                truncate_text(trimmed, 260)
            ),
        ));
    }
    if status >= 400 {
        let kind = if status == 423 || is_scp_retryable_busy(trimmed) {
            ErrorKind::Transient
        } else if is_scp_not_found_msg(trimmed) {
            ErrorKind::NotFound
        } else {
            ErrorKind::Permanent
        };
        return Err(ProviderError::with_status(
            kind,
            status,
            format!("深信服 SCP 拒绝请求 (HTTP {status}): {}", truncate_text(trimmed, 260)),
        ));
    }
    if status == 204 || trimmed.is_empty() {
        return Ok(json!({}));
    }
    let parsed: Value = serde_json::from_slice(raw).map_err(|_| {
        ProviderError::new(
            ErrorKind::Permanent,
            format!("深信服 SCP 返回非 JSON 内容: {}", truncate_text(trimmed, 200)),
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
            let kind = if is_scp_retryable_busy(&msg) {
                ErrorKind::Transient
            } else if is_scp_not_found_msg(&msg) {
                ErrorKind::NotFound
            } else {
                ErrorKind::Permanent
            };
            return Err(ProviderError::with_code(
                kind,
                ec_str.clone(),
                format!("深信服 SCP 业务错误 (errcode={ec_str}): {msg}"),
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
            let kind = if is_scp_retryable_busy(&msg) {
                ErrorKind::Transient
            } else if is_scp_not_found_msg(&msg) {
                ErrorKind::NotFound
            } else {
                ErrorKind::Permanent
            };
            return Err(ProviderError::with_code(
                kind,
                code_str.clone(),
                format!("深信服 SCP 业务错误 (code={code_str}): {msg}"),
            ));
        }
        return Ok(data.clone());
    }
    Ok(parsed)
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
    let mut vm = VMInfo {
        vm_id: first_non_empty(&[
            &val_str(raw.get("id")),
            &val_str(raw.get("vm_id")),
            &val_str(raw.get("server_id")),
        ]),
        name: first_non_empty(&[&val_str(raw.get("name")), &val_str(raw.get("vm_name"))]),
        power_state: normalize_power_state(&first_non_empty(&[
            &val_str(raw.get("power_state")),
            &val_str(raw.get("status")),
        ])),
        vcpu: first_positive(&[
            val_i32(raw.get("cores")),
            val_i32(raw.get("vcpu")),
            val_i32(raw.get("cpu")),
        ]),
        memory_mb: first_positive(&[val_i32(raw.get("memory_mb")), val_i32(raw.get("mem_mb"))]),
        ip_addresses: ips,
        mac_addresses: macs,
        hostname: first_non_empty(&[
            &val_str(raw.get("hostname")),
            &val_str(raw.get("host_name")),
            &val_str(raw.get("name")),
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
        group_id: first_non_empty(&[
            &val_str(raw.get("group_id")),
            &val_str(raw.get("server_group_id")),
        ]),
        group_name: first_non_empty(&[
            &val_str(raw.get("group_name")),
            &val_str(raw.get("server_group_name")),
        ]),
        tags: BTreeMap::new(),
    };
    if vm.memory_mb == 0 {
        let m = val_f64(raw.get("memory"));
        if m > 0.0 {
            vm.memory_mb = if m < 512.0 {
                (m * 1024.0) as i32
            } else {
                m as i32
            };
        }
    }
    if let Some(grp) = raw.get("group").and_then(|v| v.as_object()) {
        vm.group_id = first_non_empty(&[&vm.group_id, &val_str(grp.get("id"))]);
        vm.group_name = first_non_empty(&[&vm.group_name, &val_str(grp.get("name"))]);
    }
    vm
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
                for k in ["ips", "real_ips", "networks", "nics", "vif", "interfaces"] {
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

fn first_positive(vals: &[i32]) -> i32 {
    vals.iter().copied().find(|v| *v > 0).unwrap_or(0)
}

fn path_escape(seg: &str) -> String {
    url::form_urlencoded::byte_serialize(seg.as_bytes()).collect()
}
