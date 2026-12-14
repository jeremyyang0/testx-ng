package hci

import (
	"fmt"
	"strings"

	"testx/internal/domain"
)

// ProviderTypeOption 描述前端集群表单可选的南向驱动与鉴权方式。
type ProviderTypeOption struct {
	Type        string   `json:"type"`
	Label       string   `json:"label"`
	Description string   `json:"description"`
	AuthTypes   []string `json:"auth_types"`
}

// SupportedProviderTypes 返回全部已注册的超融合南向驱动清单。
func SupportedProviderTypes() []ProviderTypeOption {
	return []ProviderTypeOption{
		{
			Type:        domain.HCIProviderSangforSCP,
			Label:       "深信服 SCP 开放 API（原生直连）",
			Description: "直连深信服 SCP 6.3~6.11 开放接口，支持 EC2 AK/SK 无状态签名、RSA Token 双鉴权与分组隔离。",
			AuthTypes:   []string{"sangfor_ec2", "sangfor_token"},
		},
		{
			Type:        domain.HCIProviderGenericHTTP,
			Label:       "标准 HTTP 适配器（generic_http）",
			Description: "对接遵循 TestX 超融合标准南向 REST 契约的运维网关或第三方云管适配器。",
			AuthTypes:   []string{"bearer_token", "api_key", "basic", "custom_headers", "none"},
		},
		{
			Type:        domain.HCIProviderMock,
			Label:       "内置 Mock 演练驱动",
			Description: "无需外部超融合环境，内置 Win10 与麒麟多系统模拟虚拟机，用于离线演示、编排演练与回归验收。",
			AuthTypes:   []string{"none"},
		},
	}
}

// BuildProvider 按集群配置构造对应的超融合驱动实例。
func BuildProvider(cfg ClusterConfig) (Provider, error) {
	switch strings.ToLower(strings.TrimSpace(cfg.Cluster.ProviderType)) {
	case domain.HCIProviderSangforSCP:
		return NewSangforSCPProvider(cfg)
	case domain.HCIProviderGenericHTTP:
		return NewGenericHTTPProvider(cfg)
	case domain.HCIProviderMock:
		return NewMockProvider(cfg), nil
	default:
		return nil, &ProviderError{
			Kind:    ErrKindPermanent,
			Message: fmt.Sprintf("不支持的超融合驱动类型: %s", cfg.Cluster.ProviderType),
		}
	}
}
