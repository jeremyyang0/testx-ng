use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::domain::ExecutionSpec;
use crate::serde_helpers::deserialize_null_default;

/// 绑定单个测试框架并支持按需覆写框架执行配方。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Project {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repository: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub project_types: Vec<String>,
    #[serde(default)]
    pub framework_name: String,
    #[serde(default)]
    pub support_distributed: bool,
    #[serde(default)]
    pub require_failure_handling: bool,
    #[serde(default)]
    pub automation_coverage: f64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub execution_spec_override: ExecutionSpec,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub machine_codes: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub git_credential_id: String,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}
