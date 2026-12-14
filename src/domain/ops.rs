use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use utoipa::ToSchema;

use crate::serde_helpers::{deserialize_null_default, is_zero_i32};

/// 加密后的 Git 凭据（密文与 Nonce 落盘，接口永远不回传明文 Secret）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct GitCredential {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host_pattern: String,
    #[serde(default)]
    pub auth_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(skip)]
    pub secret_ciphertext: String,
    #[serde(skip)]
    pub secret_nonce: String,
    #[serde(default)]
    pub has_secret: bool,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}

/// 任务终态异步通知通道（Webhook / 飞书 / 钉钉 / 企业微信）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct NotificationWebhook {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub secret: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub events: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_id: String,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}

/// 可复用的测试执行模板与定时触发配置（手动 / 固定间隔 / 5 段 Cron）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct TaskTemplate {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
    #[serde(default)]
    pub parallelism: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preferred_machine_code: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub target_os_types: Vec<String>,
    #[serde(default)]
    pub require_screen: bool,
    #[serde(default)]
    pub timeout_seconds: i32,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub params: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub extra_cli_args: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub setup_script: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub setup_shell: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub setup_env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub teardown_script: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub teardown_shell: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub teardown_env: BTreeMap<String, String>,
    #[serde(default)]
    pub schedule_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cron_expr: String,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub interval_minutes: i32,
    #[serde(default)]
    pub cron_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_triggered_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}
