package hci

import (
	"context"
	"crypto/tls"
	"errors"
	"fmt"
	"net/http"
	"strings"
	"time"

	"testx/internal/domain"
)

// ErrorKind 标识超融合南向调用错误级别，便于区分认证失败、瞬时重试与永久业务错误。
type ErrorKind string

const (
	ErrKindAuth      ErrorKind = "auth"
	ErrKindTransient ErrorKind = "transient"
	ErrKindPermanent ErrorKind = "permanent"
	ErrKindNotFound  ErrorKind = "not_found"
)

// ProviderError 包装超融合南向接口调用异常。
type ProviderError struct {
	Kind       ErrorKind
	StatusCode int
	Code       string
	Message    string
	Err        error
}

func (e *ProviderError) Error() string {
	if e == nil {
		return ""
	}
	if e.Message != "" {
		return e.Message
	}
	if e.Err != nil {
		return e.Err.Error()
	}
	return string(e.Kind)
}

func (e *ProviderError) Unwrap() error {
	if e == nil {
		return nil
	}
	return e.Err
}

func IsNotFound(err error) bool {
	var pe *ProviderError
	return errors.As(err, &pe) && pe.Kind == ErrKindNotFound
}

func IsTransient(err error) bool {
	var pe *ProviderError
	return errors.As(err, &pe) && pe.Kind == ErrKindTransient
}

// ClusterConfig 是解密后的集群运行配置，仅在内存传递给南向驱动，严禁打印或序列化到接口响应。
type ClusterConfig struct {
	Cluster         domain.HCICluster
	PlainAuthSecret string
	ExtraHeaders    map[string]string
}

// ClusterHealth 表示超融合集群探活响应。
type ClusterHealth struct {
	Status          string `json:"status"`
	ClusterName     string `json:"cluster_name,omitempty"`
	ProviderVersion string `json:"provider_version,omitempty"`
	Message         string `json:"message,omitempty"`
}

// ServerGroup 表示超融合云主机资源分组（用于分组隔离展示与选择）。
type ServerGroup struct {
	ID       string `json:"id"`
	Name     string `json:"name"`
	ParentID string `json:"parent_id,omitempty"`
	Path     string `json:"path,omitempty"`
	AZID     string `json:"az_id,omitempty"`
	VMCount  int    `json:"vm_count,omitempty"`
}

// VMInfo 表示标准化后的超融合虚拟机信息。
type VMInfo struct {
	VMID         string            `json:"vm_id"`
	Name         string            `json:"name"`
	PowerState   string            `json:"power_state"`
	VCPU         int               `json:"vcpu"`
	MemoryMB     int               `json:"memory_mb"`
	IPAddresses  []string          `json:"ip_addresses,omitempty"`
	MACAddresses []string          `json:"mac_addresses,omitempty"`
	Hostname     string            `json:"hostname,omitempty"`
	OSFamily     string            `json:"os_family,omitempty"`
	HostName     string            `json:"host_name,omitempty"`
	GroupID      string            `json:"group_id,omitempty"`
	GroupName    string            `json:"group_name,omitempty"`
	Tags         map[string]string `json:"tags,omitempty"`
}

// PowerActionResult 表示一次幂等电源控制指令的受理结果。
type PowerActionResult struct {
	Accepted       bool   `json:"accepted"`
	AlreadyInState bool   `json:"already_in_state"`
	PowerState     string `json:"power_state"`
	ProviderTaskID string `json:"provider_task_id,omitempty"`
	Message        string `json:"message,omitempty"`
}

// ProviderTaskStatus 表示超融合异步任务状态。
type ProviderTaskStatus struct {
	TaskID  string `json:"task_id"`
	Status  string `json:"status"` // pending / running / succeeded / failed
	Message string `json:"message,omitempty"`
}

// ConsoleSession 表示上游超融合返回的一次性远程控制台会话凭据。
type ConsoleSession struct {
	URL         string            `json:"url"`
	Protocol    string            `json:"protocol"`
	ConsoleType string            `json:"console_type"`
	ExpiresIn   int               `json:"expires_in,omitempty"`
	Headers     map[string]string `json:"headers,omitempty"`
}

// Provider 定义超融合集群核心南向驱动接口。
type Provider interface {
	Health(ctx context.Context) (ClusterHealth, error)
	GetCapacity(ctx context.Context) (domain.HCICapacitySnapshot, error)
	ListGroups(ctx context.Context) ([]ServerGroup, error)
	ListVMs(ctx context.Context) ([]VMInfo, error)
	GetVM(ctx context.Context, vmID string) (VMInfo, error)
	PowerOn(ctx context.Context, vmID, requestID string) (PowerActionResult, error)
	Shutdown(ctx context.Context, vmID, requestID, reason string) (PowerActionResult, error)
	PowerOff(ctx context.Context, vmID, requestID, reason string) (PowerActionResult, error)
	Reboot(ctx context.Context, vmID, requestID string, force bool) (PowerActionResult, error)
	GetTask(ctx context.Context, providerTaskID string) (*ProviderTaskStatus, error)
	GetConsole(ctx context.Context, vmID string) (ConsoleSession, error)
}

// VMSnapshotInfo 为动态克隆模板预留的虚拟机快照信息模型。
type VMSnapshotInfo struct {
	SnapshotID  string `json:"snapshot_id"`
	Name        string `json:"name"`
	Description string `json:"description,omitempty"`
	CreatedAt   string `json:"created_at,omitempty"`
}

// CloneCapableProvider 为二期动态克隆扩容、规格改配与回收预留的可选扩展接口。
type CloneCapableProvider interface {
	ListSnapshots(ctx context.Context, vmID string) ([]VMSnapshotInfo, error)
	CloneVM(ctx context.Context, sourceVMID, targetName, cloneType, snapshotID, targetGroupID, requestID string) (newVMID string, providerTaskID string, err error)
	ResizeVM(ctx context.Context, vmID string, vcpu, memoryMB int, requestID string) (providerTaskID string, err error)
	DeleteVM(ctx context.Context, vmID string, force bool, requestID string) (providerTaskID string, err error)
}

// NormalizePowerState 将各厂商常见的虚拟机电源状态别名归一化为标准 5 态。
func NormalizePowerState(raw string) string {
	switch strings.ToLower(strings.TrimSpace(raw)) {
	case "running", "on", "active", "powered_on", "poweredon", "started", "power_on":
		return domain.HCIPowerRunning
	case "stopped", "off", "shutoff", "shutdown", "powered_off", "poweredoff", "halted", "power_off":
		return domain.HCIPowerStopped
	case "starting", "booting", "powering_on", "starting_up", "building":
		return domain.HCIPowerStarting
	case "stopping", "shutting_down", "powering_off", "suspending":
		return domain.HCIPowerStopping
	default:
		return domain.HCIPowerUnknown
	}
}

// BuildTLSConfig 构建兼容深信服 SCP 6.x（TLS 1.2 + AES256-GCM-SHA384）及自签证书的 TLS 配置。
func BuildTLSConfig(verifySSL bool) *tls.Config {
	ciphers := []uint16{
		tls.TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384,
		tls.TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
		tls.TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
		tls.TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
		tls.TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256,
		tls.TLS_RSA_WITH_AES_256_GCM_SHA384,
		tls.TLS_RSA_WITH_AES_128_GCM_SHA256,
		tls.TLS_RSA_WITH_AES_256_CBC_SHA,
		tls.TLS_RSA_WITH_AES_128_CBC_SHA,
	}
	return &tls.Config{
		InsecureSkipVerify: !verifySSL, //nolint:gosec // 深信服 SCP 内网默认自签证书，由集群 verify_ssl 开关显式控制
		MinVersion:         tls.VersionTLS12,
		CipherSuites:       ciphers,
	}
}

// BuildHTTPClient 构造禁用环境代理（避免内网直连受系统代理干扰）的专用 HTTP 客户端。
func BuildHTTPClient(verifySSL bool, timeout time.Duration) *http.Client {
	if timeout <= 0 {
		timeout = 30 * time.Second
	}
	transport := &http.Transport{
		Proxy:               nil,
		TLSClientConfig:     BuildTLSConfig(verifySSL),
		MaxIdleConns:        32,
		IdleConnTimeout:     60 * time.Second,
		TLSHandshakeTimeout: 10 * time.Second,
	}
	return &http.Client{
		Transport: transport,
		Timeout:   timeout,
	}
}

// OptionString 从 provider_options 安全读取字符串配置。
func OptionString(opts map[string]any, key string) string {
	if len(opts) == 0 {
		return ""
	}
	raw, ok := opts[key]
	if !ok || raw == nil {
		return ""
	}
	return strings.TrimSpace(fmt.Sprint(raw))
}

// OptionBool 从 provider_options 安全读取布尔配置。
func OptionBool(opts map[string]any, key string, fallback bool) bool {
	if len(opts) == 0 {
		return fallback
	}
	raw, ok := opts[key]
	if !ok || raw == nil {
		return fallback
	}
	switch v := raw.(type) {
	case bool:
		return v
	case string:
		s := strings.ToLower(strings.TrimSpace(v))
		if s == "true" || s == "1" || s == "yes" || s == "on" {
			return true
		}
		if s == "false" || s == "0" || s == "no" || s == "off" {
			return false
		}
	case float64:
		return v != 0
	case int:
		return v != 0
	}
	return fallback
}
