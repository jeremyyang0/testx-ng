use std::env;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 平台执行内核的环境变量配置（100% 兼容既有 TESTX_* 环境变量）。
#[derive(Debug, Clone)]
pub struct Config {
    pub server_addr: String,
    pub database_url: String,
    pub db_max_connections: u32,
    pub open_api_base_url: String,
    pub public_base_url: String,
    pub web_dist_dir: String,
    pub shard_dir: String,
    pub report_dir: String,
    pub agent_release_dir: String,
    pub artifact_ttl_days: i32,
    pub log_ttl_days: i32,
    pub heartbeat_timeout: Duration,
    pub secret_key: String,
    pub auth_enabled: bool,
    pub guest_read_enabled: bool,
    pub admin_username: String,
    pub admin_password: String,
    pub jwt_secret: String,
    pub hci_enabled: bool,
    pub hci_orchestrator_interval: Duration,
    pub ai_service_url: String,
    pub ai_internal_token: String,
}

fn env_trimmed(key: &str) -> String {
    env::var(key).unwrap_or_default().trim().to_string()
}

fn parse_bool(raw: &str) -> bool {
    raw.eq_ignore_ascii_case("true") || raw == "1"
}

impl Config {
    /// 从环境变量加载运行配置并提供本地开发默认值。
    pub fn load_from_env() -> Self {
        let mut addr = env_trimmed("TESTX_SERVER_ADDR");
        if addr.is_empty() {
            addr = ":8080".to_string();
        }

        let host_port = if addr.starts_with(':') {
            format!("127.0.0.1{addr}")
        } else {
            addr.clone()
        };
        let default_public = format!("http://{host_port}");

        let mut open_base = env_trimmed("TESTX_OPEN_API_BASE_URL");
        if open_base.is_empty() {
            open_base = format!("{default_public}/api/v1/open");
        }
        let mut public_base = env_trimmed("TESTX_PUBLIC_BASE_URL");
        if public_base.is_empty() {
            let trimmed = open_base.trim_end_matches('/');
            public_base = trimmed
                .strip_suffix("/api/v1/open")
                .unwrap_or(trimmed)
                .to_string();
        }

        let hb_timeout_secs = env_trimmed("TESTX_HEARTBEAT_TIMEOUT_SECS")
            .parse::<u64>()
            .ok()
            .filter(|v| *v >= 3)
            .unwrap_or(60);

        let db_max_connections = env_trimmed("TESTX_DB_MAX_CONNECTIONS")
            .parse::<u32>()
            .ok()
            .map(|v| v.clamp(4, 256))
            .unwrap_or(64);

        let ttl_days = env_trimmed("TESTX_ARTIFACT_TTL_DAYS")
            .parse::<i32>()
            .ok()
            .filter(|v| *v >= 1)
            .unwrap_or(30);

        let log_ttl_days = {
            let raw = env_trimmed("TESTX_LOG_TTL_DAYS");
            if raw.is_empty() {
                ttl_days
            } else {
                raw.parse::<i32>()
                    .ok()
                    .filter(|v| *v >= 0)
                    .unwrap_or(ttl_days)
            }
        };

        let mut web_dist = env_trimmed("TESTX_WEB_DIST_DIR");
        if web_dist.is_empty() {
            let candidate = Path::new("web").join("dist").join("index.html");
            if candidate.is_file() {
                web_dist = PathBuf::from("web")
                    .join("dist")
                    .to_string_lossy()
                    .into_owned();
            }
        }

        let mut shard_dir = env_trimmed("TESTX_SHARD_STORAGE_DIR");
        if shard_dir.is_empty() {
            shard_dir = PathBuf::from(".")
                .join("data")
                .join("shards")
                .to_string_lossy()
                .into_owned();
        }

        let mut report_dir = env_trimmed("TESTX_REPORT_STORAGE_DIR");
        if report_dir.is_empty() {
            report_dir = PathBuf::from(".")
                .join("data")
                .join("reports")
                .to_string_lossy()
                .into_owned();
        }

        let mut agent_release_dir = env_trimmed("TESTX_AGENT_RELEASE_STORAGE_DIR");
        if agent_release_dir.is_empty() {
            agent_release_dir = PathBuf::from(".")
                .join("data")
                .join("agent-releases")
                .to_string_lossy()
                .into_owned();
        }

        let mut secret_key = env_trimmed("TESTX_SECRET_KEY");
        if secret_key.is_empty() {
            secret_key = "testx-ng-default-aes-key-change-me-in-production".to_string();
        }
        let mut jwt_secret = env_trimmed("TESTX_JWT_SECRET");
        if jwt_secret.is_empty() {
            jwt_secret = secret_key.clone();
        }

        let mut admin_username = env_trimmed("TESTX_ADMIN_USERNAME");
        if admin_username.is_empty() {
            admin_username = "admin".to_string();
        }
        let mut admin_password = env_trimmed("TESTX_ADMIN_PASSWORD");
        if admin_password.is_empty() {
            admin_password = "admin123".to_string();
        }

        let auth_enabled = parse_bool(&env_trimmed("TESTX_AUTH_ENABLED"));

        let guest_read_raw = env_trimmed("TESTX_GUEST_READ_ENABLED");
        let guest_read_enabled = if guest_read_raw.is_empty() {
            true
        } else {
            parse_bool(&guest_read_raw)
        };

        let hci_enabled_raw = env_trimmed("TESTX_HCI_ENABLED");
        let hci_enabled = if hci_enabled_raw.is_empty() {
            true
        } else {
            parse_bool(&hci_enabled_raw)
        };

        let hci_interval_secs = env_trimmed("TESTX_HCI_ORCHESTRATOR_INTERVAL_SECS")
            .parse::<u64>()
            .ok()
            .filter(|v| *v >= 2)
            .unwrap_or(10);

        let ai_service_url = env_trimmed("TESTX_AI_URL")
            .trim_end_matches('/')
            .to_string();
        let mut ai_internal_token = env_trimmed("TESTX_AI_INTERNAL_TOKEN");
        if ai_internal_token.is_empty() {
            use sha2::{Digest, Sha256};
            let mut h = Sha256::new();
            h.update(b"testx-ai-internal-token:");
            h.update(secret_key.as_bytes());
            ai_internal_token = hex::encode(h.finalize());
        }

        Self {
            server_addr: addr,
            database_url: env_trimmed("TESTX_DATABASE_URL"),
            db_max_connections,
            open_api_base_url: open_base.trim_end_matches('/').to_string(),
            public_base_url: public_base.trim_end_matches('/').to_string(),
            web_dist_dir: web_dist,
            shard_dir,
            report_dir,
            agent_release_dir,
            artifact_ttl_days: ttl_days,
            log_ttl_days,
            heartbeat_timeout: Duration::from_secs(hb_timeout_secs),
            secret_key,
            auth_enabled,
            guest_read_enabled,
            admin_username,
            admin_password,
            jwt_secret,
            hci_enabled,
            hci_orchestrator_interval: Duration::from_secs(hci_interval_secs),
            ai_service_url,
            ai_internal_token,
        }
    }

    /// 将 Go 风格的 `:8080` 绑定地址转为 Tokio 可监听的 `0.0.0.0:8080`。
    pub fn bind_addr(&self) -> String {
        if self.server_addr.starts_with(':') {
            format!("0.0.0.0{}", self.server_addr)
        } else {
            self.server_addr.clone()
        }
    }

    /// 用于启动日志打印的可访问基础 URL。
    pub fn display_base_url(&self) -> String {
        if self.server_addr.starts_with(':') {
            format!("http://127.0.0.1{}", self.server_addr)
        } else {
            format!("http://{}", self.server_addr)
        }
    }
}
