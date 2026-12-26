use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::domain;
use crate::hci::{
    ClusterConfig, ErrorKind, GenericHTTPProvider, MockProvider, Provider, ProviderError,
    ProviderResult, SangforSCPProvider,
};

/// 描述前端集群表单可选的南向驱动与鉴权方式。
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProviderTypeOption {
    #[serde(rename = "type")]
    pub provider_type: String,
    pub label: String,
    pub description: String,
    pub auth_types: Vec<String>,
}

/// 返回全部已注册的超融合南向驱动清单。
pub fn supported_provider_types() -> Vec<ProviderTypeOption> {
    vec![
        ProviderTypeOption {
            provider_type: domain::HCI_PROVIDER_SANGFOR_SCP.into(),
            label: "深信服 SCP 开放 API（原生直连）".into(),
            description: "直连深信服 SCP 6.3~6.11 开放接口，支持 EC2 AK/SK 无状态签名、RSA Token 双鉴权与分组隔离。".into(),
            auth_types: vec!["sangfor_ec2".into(), "sangfor_token".into()],
        },
        ProviderTypeOption {
            provider_type: domain::HCI_PROVIDER_GENERIC_HTTP.into(),
            label: "标准 HTTP 适配器（generic_http）".into(),
            description: "对接遵循 TestX 超融合标准南向 REST 契约的运维网关或第三方云管适配器。".into(),
            auth_types: vec![
                "bearer_token".into(),
                "api_key".into(),
                "basic".into(),
                "custom_headers".into(),
                "none".into(),
            ],
        },
        ProviderTypeOption {
            provider_type: domain::HCI_PROVIDER_MOCK.into(),
            label: "内置 Mock 演练驱动".into(),
            description: "无需外部超融合环境，内置 Win10 与麒麟多系统模拟虚拟机，用于离线演示、编排演练与回归验收。".into(),
            auth_types: vec!["none".into()],
        },
    ]
}

/// 按集群配置构造对应的超融合驱动实例。
pub fn build_provider(cfg: ClusterConfig) -> ProviderResult<Box<dyn Provider>> {
    match cfg
        .cluster
        .provider_type
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        domain::HCI_PROVIDER_SANGFOR_SCP => Ok(Box::new(SangforSCPProvider::new(cfg)?)),
        domain::HCI_PROVIDER_GENERIC_HTTP => Ok(Box::new(GenericHTTPProvider::new(cfg)?)),
        domain::HCI_PROVIDER_MOCK => Ok(Box::new(MockProvider::new(cfg))),
        other => Err(ProviderError::new(
            ErrorKind::Permanent,
            format!("不支持的超融合驱动类型: {other}"),
        )),
    }
}
