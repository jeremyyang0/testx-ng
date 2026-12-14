use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use utoipa::ToSchema;

use crate::serde_helpers::deserialize_null_default;

pub const ALERT_LEVEL_INFO: &str = "info";
pub const ALERT_LEVEL_WARNING: &str = "warning";
pub const ALERT_LEVEL_ERROR: &str = "error";
pub const ALERT_LEVEL_CRITICAL: &str = "critical";

pub const ALERT_STATUS_OPEN: &str = "open";
pub const ALERT_STATUS_RESOLVED: &str = "resolved";

/// 站内系统告警（同指纹在 open 状态下去重合并）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SystemAlert {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fingerprint: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub message: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub payload: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resolved_by: String,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}
