package domain

import "time"

// 超融合电源策略与状态常量。
const (
	HCIPolicyUnmanaged = "unmanaged"
	HCIPolicyElastic   = "elastic"
	HCIPolicyAlwaysOn  = "always_on"
	HCIPolicyManual    = "manual"

	HCIPowerRunning  = "running"
	HCIPowerStarting = "starting"
	HCIPowerStopping = "stopping"
	HCIPowerStopped  = "stopped"
	HCIPowerUnknown  = "unknown"

	HCIProviderSangforSCP  = "sangfor_scp"
	HCIProviderGenericHTTP = "generic_http"
	HCIProviderMock        = "mock"
)

// IsActiveHCIOperationStatus 判断电源操作是否仍处于在途状态。
func IsActiveHCIOperationStatus(status string) bool {
	switch status {
	case "pending", "dispatched", "graceful_stopping", "waiting_ready":
		return true
	default:
		return false
	}
}

// ValidHCIPowerPolicy 校验超融合电源策略取值合法性。
func ValidHCIPowerPolicy(policy string) bool {
	switch policy {
	case HCIPolicyUnmanaged, HCIPolicyElastic, HCIPolicyAlwaysOn, HCIPolicyManual:
		return true
	default:
		return false
	}
}

// HCICapacitySnapshot 记录超融合集群实时/缓存算力容量与单宿主机规格上限。
type HCICapacitySnapshot struct {
	TotalVCPU          int        `json:"total_vcpu"`
	AllocatedVCPU      int        `json:"allocated_vcpu"`
	AvailableVCPU      int        `json:"available_vcpu"`
	TotalMemoryMB      int        `json:"total_memory_mb"`
	AllocatedMemoryMB  int        `json:"allocated_memory_mb"`
	AvailableMemoryMB  int        `json:"available_memory_mb"`
	CPUUsagePercent    *float64   `json:"cpu_usage_percent,omitempty"`
	MemoryUsagePercent *float64   `json:"memory_usage_percent,omitempty"`
	RunningVMCount     int        `json:"running_vm_count"`
	MaxHostVCPU        int        `json:"max_host_vcpu,omitempty"`
	MaxHostMemoryMB    int        `json:"max_host_memory_mb,omitempty"`
	SampledAt          *time.Time `json:"sampled_at,omitempty"`
}

// HCICluster 表示一个接入平台的超融合集群配置与算力预算策略（凭据密文永不通过 JSON 暴露）。
type HCICluster struct {
	ID                             string               `json:"id"`
	Name                           string               `json:"name"`
	ProviderType                   string               `json:"provider_type"` // sangfor_scp / generic_http / mock
	BaseURL                        string               `json:"base_url"`
	AuthType                       string               `json:"auth_type"` // sangfor_ec2 / sangfor_token / bearer_token / api_key / basic / custom_headers / none
	AuthUsername                   string               `json:"auth_username,omitempty"`
	AuthSecretCiphertext           string               `json:"-"`
	AuthSecretNonce                string               `json:"-"`
	HasAuthSecret                  bool                 `json:"has_auth_secret"`
	AuthHeaderName                 string               `json:"auth_header_name,omitempty"`
	ExtraHeadersCiphertext         string               `json:"-"`
	ExtraHeadersNonce              string               `json:"-"`
	ExtraHeaderKeys                []string             `json:"extra_header_keys,omitempty"`
	ProviderOptions                map[string]any       `json:"provider_options,omitempty"`
	VerifySSL                      bool                 `json:"verify_ssl"`
	TimeoutSeconds                 int                  `json:"timeout_seconds"`
	Enabled                        bool                 `json:"enabled"`
	AutoScheduleEnabled            bool                 `json:"auto_schedule_enabled"`
	Description                    string               `json:"description,omitempty"`
	MaxVCPUBudget                  *int                 `json:"max_vcpu_budget,omitempty"`
	MaxMemoryMBBudget              *int                 `json:"max_memory_mb_budget,omitempty"`
	MaxRunningVMs                  *int                 `json:"max_running_vms,omitempty"`
	MinFreeVCPUReserve             int                  `json:"min_free_vcpu_reserve"`
	MinFreeMemoryMBReserve         int                  `json:"min_free_memory_mb_reserve"`
	MaxCPUUsagePercent             float64              `json:"max_cpu_usage_percent"`
	MaxConcurrentBooting           int                  `json:"max_concurrent_booting"`
	IdleShutdownMinutes            int                  `json:"idle_shutdown_minutes"`
	MinBootHoldMinutes             int                  `json:"min_boot_hold_minutes"`
	BootTimeoutSeconds             int                  `json:"boot_timeout_seconds"`
	GracefulShutdownTimeoutSeconds int                  `json:"graceful_shutdown_timeout_seconds"`
	WarmStandbyCount               int                  `json:"warm_standby_count"`
	LastCapacitySnapshot           *HCICapacitySnapshot `json:"last_capacity_snapshot,omitempty"`
	LastSyncedAt                   *time.Time           `json:"last_synced_at,omitempty"`
	LastError                      string               `json:"last_error,omitempty"`
	CreatedAt                      time.Time            `json:"created_at"`
	UpdatedAt                      time.Time            `json:"updated_at"`
}

// HCIPowerOperation 记录单次虚拟机电源编排或人工开关机操作的完整流水。
type HCIPowerOperation struct {
	ID                string     `json:"id"`
	ClusterID         string     `json:"cluster_id"`
	MachineCode       string     `json:"machine_code"`
	VMID              string     `json:"vm_id"`
	Action            string     `json:"action"` // power_on / power_off / force_power_off / reboot / force_reboot
	Status            string     `json:"status"` // pending / dispatched / graceful_stopping / waiting_ready / succeeded / failed / cancelled
	TriggerSource     string     `json:"trigger_source"`
	TriggerTaskID     string     `json:"trigger_task_id,omitempty"`
	Reason            string     `json:"reason,omitempty"`
	ProviderTaskID    string     `json:"provider_task_id,omitempty"`
	RequestedByUserID string     `json:"requested_by_user_id,omitempty"`
	StartedAt         *time.Time `json:"started_at,omitempty"`
	CompletedAt       *time.Time `json:"completed_at,omitempty"`
	ErrorMessage      string     `json:"error_message,omitempty"`
	CreatedAt         time.Time  `json:"created_at"`
	UpdatedAt         time.Time  `json:"updated_at"`
}
