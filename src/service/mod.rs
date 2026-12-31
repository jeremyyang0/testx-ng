pub mod action_audit_service;
pub mod agent_release_service;
pub mod alert_service;
pub mod allure_server;
pub mod analytics_service;
pub mod auth_service;
pub mod bridge_service;
pub mod credential_service;
pub mod dispatcher;
pub mod framework_seeds;
pub mod framework_service;
pub mod git_branches;
pub mod hci_service;
pub mod notifier_service;
pub mod open_run_service;
pub mod rbac_service;
pub mod report_storage;
pub mod semantic_analytics;
pub mod template_cron_service;
pub mod token_service;

pub use action_audit_service::{
    ActionAuditService, ActionAuditView, ActionItemOutcome, ActionItemPreview, CompositeStepDraft,
    ConfirmActionRequest, ConfirmActionResponse, CreateActionDraftRequest,
};

pub use agent_release_service::{
    evaluate_machine_update, AgentReleaseService, ResolvedDownload, UploadArtifactInput,
    MAX_AGENT_BINARY_BYTES,
};
pub use alert_service::AlertService;
pub use allure_server::{aggregate_shards_to_allure_server, AllureServerOutcome};
pub use analytics_service::AnalyticsService;
pub use auth_service::{AuthClaims, AuthService};
pub use bridge_service::{
    AgentConsoleMeta, BatchDeleteResultItem, BatchEditMachinesInput, BatchEditResultItem,
    BridgeService, CreateTaskInput, LifecycleInput, UpdateMachineInput,
};
pub use credential_service::{inject_credentials_into_repo_url, CredentialService};
pub use dispatcher::{build_bridge_execution_payload, Dispatcher};
pub use framework_seeds::default_framework_seeds;
pub use framework_service::{
    build_stage_cli_args, resolve_execution_commands, resolve_execution_commands_with_extra,
    FrameworkService, ResolvedCommands,
};
pub use git_branches::{
    parse_ls_remote_commit_for_ref, parse_ls_remote_output, query_project_branches,
    query_remote_branches_uncached, resolve_project_branch_commit, validate_repository_address,
    GitBranchQueryResult,
};
pub use hci_service::{
    ClusterVMItem, CreateConsoleResult, HCIClusterUpsertInput, HCIService,
    HCIVmTemplateUpsertInput, MachineHCIBindingInput,
};
pub use notifier_service::NotifierService;
pub use open_run_service::{
    BatchReleaseOutput, CaseBatchOutput, CaseRegisterOutput, FinishInput, OpenRunService, RunAck,
    StatusUpdateInput,
};
pub use rbac_service::{
    hash_password, verify_password, CreateUserInput, RBACService, UpdateUserInput,
};
pub use report_storage::{
    LocalReportStorage, ReportArchiveMeta, ReportStorage, ReportUploadOptions,
};
pub use semantic_analytics::{
    SemanticAnalyticsService, SemanticColumn, SemanticDatasetMeta, SemanticFilter,
    SemanticMemberMeta, SemanticMetaResponse, SemanticOrder, SemanticQueryRequest,
    SemanticQueryResponse, SemanticTimeRange,
};
pub use template_cron_service::{
    compute_next_run_at, match_cron5, next_cron_time, TemplateService,
};
pub use token_service::{extract_bearer_token, hash_token, TokenService};

use thiserror::Error;

use crate::hci::ProviderError;
use crate::store::StoreError;

/// 统一业务服务层错误类型，供 HTTP API 层精准映射 401/403/404/409/422/500 状态码。
#[derive(Debug, Error)]
pub enum ServiceError {
    #[error("未认证或登录态已过期")]
    Unauthorized,
    #[error("用户已被禁用")]
    UserDisabled,
    #[error("无权执行该操作")]
    Forbidden,
    #[error("当前 run_token 角色无权调用此接口")]
    ForbiddenRole,
    #[error("当前框架未启用该可选能力")]
    CapabilityDisabled,
    #[error("任务已进入终态")]
    TaskAlreadyClosed,
    #[error("result_url 必须为 http:// 或 https:// 协议")]
    InvalidReportUrl,
    #[error("run_token 无效或已过期")]
    TokenInvalid,
    #[error("run_token 已被吊销")]
    TokenRevoked,
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    InvalidInput(String),
    #[error("{0}")]
    Internal(String),
}

impl From<StoreError> for ServiceError {
    fn from(err: StoreError) -> Self {
        match err {
            StoreError::NotFound => Self::NotFound("资源不存在".to_string()),
            StoreError::Conflict => Self::Conflict("资源已存在或发生冲突".to_string()),
            StoreError::Other(msg) => Self::Internal(msg),
        }
    }
}

impl From<ProviderError> for ServiceError {
    fn from(err: ProviderError) -> Self {
        Self::InvalidInput(err.to_string())
    }
}

impl From<anyhow::Error> for ServiceError {
    fn from(err: anyhow::Error) -> Self {
        Self::Internal(err.to_string())
    }
}

pub type ServiceResult<T> = Result<T, ServiceError>;

pub(crate) fn is_safe_http_url(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}
