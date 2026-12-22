use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::serde_helpers::{deserialize_null_default, is_zero_i32};

/// 用户信息中内嵌的精简角色摘要。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct RoleRef {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub name: String,
}

/// 平台 RBAC 用户实体。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct User {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub email: String,
    #[serde(skip)]
    pub password_hash: String,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default)]
    pub is_superuser: bool,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub roles: Vec<RoleRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_login_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}

/// 平台 RBAC 角色实体。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Role {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub is_builtin: bool,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub user_count: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub menu_count: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub api_count: i32,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}

/// 从 OpenAPI / Router 自动同步的受控接口目录条目。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct APIRoute {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub tags: String,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}

impl APIRoute {
    /// 返回与前端 `auth.can(...)` 完全一致的权限码格式（如 `post/api/v1/tasks`）。
    pub fn permission_code(&self) -> String {
        format!(
            "{}{}",
            self.method.trim().to_ascii_lowercase(),
            self.path.trim()
        )
    }

    /// 返回授权面板使用的标准接口键（如 `"POST /api/v1/tasks"`）。
    pub fn api_key(&self) -> String {
        format!(
            "{} {}",
            self.method.trim().to_ascii_uppercase(),
            self.path.trim()
        )
    }
}

/// 控制台受控页面菜单项。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct MenuItem {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub order: i32,
    #[serde(default)]
    pub guest_allowed: bool,
}

/// 对应 `casbin_rule` 持久化记录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CasbinRule {
    #[serde(default)]
    pub ptype: String,
    #[serde(default)]
    pub v0: String,
    #[serde(default)]
    pub v1: String,
    #[serde(default)]
    pub v2: String,
    #[serde(default)]
    pub v3: String,
    #[serde(default)]
    pub v4: String,
    #[serde(default)]
    pub v5: String,
}

/// 角色的菜单权限与接口权限集合。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct RolePermissions {
    #[serde(default)]
    pub role_id: String,
    #[serde(default)]
    pub role_name: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub menu_keys: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub api_keys: Vec<String>,
}

/// 返回控制台全部受控页面菜单定义（权威单一数据源）。
pub fn builtin_menus() -> Vec<MenuItem> {
    vec![
        MenuItem {
            key: "/workbench".into(),
            name: "工作台".into(),
            group: "执行中心".into(),
            order: 1,
            guest_allowed: true,
        },
        MenuItem {
            key: "/test/execution".into(),
            name: "任务执行".into(),
            group: "执行中心".into(),
            order: 2,
            guest_allowed: true,
        },
        MenuItem {
            key: "/test/templates".into(),
            name: "任务模板".into(),
            group: "执行中心".into(),
            order: 3,
            guest_allowed: true,
        },
        MenuItem {
            key: "/test/machines".into(),
            name: "测试机池".into(),
            group: "资产与调度".into(),
            order: 4,
            guest_allowed: true,
        },
        MenuItem {
            key: "/test/framework".into(),
            name: "框架管理".into(),
            group: "资产与调度".into(),
            order: 5,
            guest_allowed: true,
        },
        MenuItem {
            key: "/project/management".into(),
            name: "项目管理".into(),
            group: "资产与调度".into(),
            order: 6,
            guest_allowed: true,
        },
        MenuItem {
            key: "/knowledge".into(),
            name: "知识库".into(),
            group: "智能与知识".into(),
            order: 7,
            guest_allowed: false,
        },
        MenuItem {
            key: "/system/hci-clusters".into(),
            name: "超融合集群".into(),
            group: "平台配置".into(),
            order: 8,
            guest_allowed: false,
        },
        MenuItem {
            key: "/system/agent-releases".into(),
            name: "Agent 版本".into(),
            group: "平台配置".into(),
            order: 9,
            guest_allowed: false,
        },
        MenuItem {
            key: "/system/settings".into(),
            name: "凭据与通知".into(),
            group: "平台配置".into(),
            order: 10,
            guest_allowed: false,
        },
        MenuItem {
            key: "/system/ai-config".into(),
            name: "AI 配置".into(),
            group: "平台配置".into(),
            order: 11,
            guest_allowed: false,
        },
        MenuItem {
            key: "/system/users".into(),
            name: "用户管理".into(),
            group: "平台配置".into(),
            order: 12,
            guest_allowed: false,
        },
        MenuItem {
            key: "/system/roles".into(),
            name: "角色与权限".into(),
            group: "平台配置".into(),
            order: 13,
            guest_allowed: false,
        },
    ]
}
