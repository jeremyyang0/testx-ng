package domain

import (
	"strings"
	"time"
)

// MachineResources 记录心跳采集的宿主机资源占用。
type MachineResources struct {
	CPUPercent    *float64 `json:"cpu_percent,omitempty"`
	MemoryPercent *float64 `json:"memory_percent,omitempty"`
	DiskPercent   *float64 `json:"disk_percent,omitempty"`
	DiskPath      string   `json:"disk_path,omitempty"`
}

// ResourceSample 记录单次心跳的资源采样，用于前端展示最近 10 次迷你趋势图。
type ResourceSample struct {
	CPUPercent    *float64  `json:"cpu_percent,omitempty"`
	MemoryPercent *float64  `json:"memory_percent,omitempty"`
	DiskPercent   *float64  `json:"disk_percent,omitempty"`
	DiskPath      string    `json:"disk_path,omitempty"`
	SampledAt     time.Time `json:"sampled_at"`
}

// Machine 表示统一资源池中的一台 PZAgent 机器（含三维度状态：Agent 控制域、执行域、超融合电源域）。
type Machine struct {
	MachineCode      string           `json:"machine_code"`
	Name             string           `json:"name,omitempty"`
	Description      string           `json:"description,omitempty"`
	ProtocolVersion  int              `json:"protocol_version"`
	AgentInstanceID  string           `json:"agent_instance_id"`
	AgentVersion     string           `json:"agent_version"`
	Hostname         string           `json:"hostname"`
	OSType           string           `json:"os_type"`
	OSRaw            string           `json:"os_raw,omitempty"`
	Arch             string           `json:"arch"`
	AdvertiseHost    string           `json:"advertise_host"`
	APIPort          int              `json:"api_port"`
	MACAddress       string           `json:"mac_address,omitempty"`
	MACAddresses     []string         `json:"mac_addresses,omitempty"`
	AgentSyncVersion int64            `json:"agent_sync_version"`
	AgentStatus      string           `json:"agent_status"`
	ExecutionStatus  string           `json:"execution_status"`
	CurrentExecID    string           `json:"current_execution_id,omitempty"`
	CurrentTaskID    string           `json:"current_task_id,omitempty"`
	ScreenAvailable  bool             `json:"screen_available"`
	ScreenReason     string           `json:"screen_reason,omitempty"`
	Resources        MachineResources `json:"resources"`
	ResourceHistory  []ResourceSample `json:"resource_history,omitempty"`
	LastHeartbeatAt  time.Time        `json:"last_heartbeat_at"`
	UpdatedAt        time.Time        `json:"updated_at"`

	// 超融合基础架构电源状态域（与 Agent 控制域、执行域严格解耦）
	HCIClusterID          string     `json:"hci_cluster_id,omitempty"`
	HCIVMID               string     `json:"hci_vm_id,omitempty"`
	HCIVMName             string     `json:"hci_vm_name,omitempty"`
	HCIPowerPolicy        string     `json:"hci_power_policy,omitempty"`
	HCIPowerState         string     `json:"hci_power_state,omitempty"`
	HCIVCPU               int        `json:"hci_vcpu,omitempty"`
	HCIMemoryMB           int        `json:"hci_memory_mb,omitempty"`
	HCIPowerUpdatedAt     *time.Time `json:"hci_power_updated_at,omitempty"`
	HCILastBootAt         *time.Time `json:"hci_last_boot_at,omitempty"`
	HCIIdleSince          *time.Time `json:"hci_idle_since,omitempty"`
	HCIStoppedSince       *time.Time `json:"hci_stopped_since,omitempty"`
	HCIBootFailures       int        `json:"hci_boot_failures,omitempty"`
	HCIBackoffUntil       *time.Time `json:"hci_backoff_until,omitempty"`
	HCILastError          string     `json:"hci_last_error,omitempty"`
	HCIConsoleActiveUntil *time.Time `json:"hci_console_active_until,omitempty"`
	HCITemplateID         string     `json:"hci_template_id,omitempty"`
	HCIIsCloned           bool       `json:"hci_is_cloned,omitempty"`
	HCINameLocked         bool       `json:"hci_name_locked,omitempty"`

	// 聚合展示字段（由服务/API层按上下文填充）
	HCIClusterName string   `json:"hci_cluster_name,omitempty"`
	ProjectIDs     []string `json:"project_ids,omitempty"`
	IsFavorite     bool     `json:"is_favorite,omitempty"`
}

// DisplayName 返回优先展示名（name -> hci_vm_name -> hostname -> machine_code）。
func (m Machine) DisplayName() string {
	for _, candidate := range []string{m.Name, m.Hostname, m.HCIVMName, m.MachineCode} {
		if s := strings.TrimSpace(candidate); s != "" {
			return s
		}
	}
	return m.MachineCode
}

// IsHCIManaged 判断机器是否已绑定超融合集群与虚拟机。
func (m Machine) IsHCIManaged() bool {
	return strings.TrimSpace(m.HCIClusterID) != "" && strings.TrimSpace(m.HCIVMID) != ""
}

// IsManagedStopped 判断机器是否处于正常的「已关机待唤醒」节能状态（非故障离线）。
func (m Machine) IsManagedStopped() bool {
	return m.IsHCIManaged() && strings.EqualFold(m.HCIPowerState, "stopped") && m.AgentStatus != "online"
}

// EffectiveHCIPowerPolicy 返回规范化后的超融合电源策略，空值回退为 unmanaged。
func (m Machine) EffectiveHCIPowerPolicy() string {
	p := strings.ToLower(strings.TrimSpace(m.HCIPowerPolicy))
	switch p {
	case "elastic", "always_on", "manual", "unmanaged":
		return p
	default:
		return "unmanaged"
	}
}

// NormalizeMACAddress 将常见 MAC 格式归一化为小写冒号分隔（aa:bb:cc:dd:ee:ff），非法返回空串。
func NormalizeMACAddress(raw string) string {
	var b strings.Builder
	b.Grow(12)
	for _, r := range strings.ToLower(strings.TrimSpace(raw)) {
		if (r >= '0' && r <= '9') || (r >= 'a' && r <= 'f') {
			b.WriteRune(r)
		}
	}
	hexStr := b.String()
	if len(hexStr) != 12 {
		return ""
	}
	return hexStr[0:2] + ":" + hexStr[2:4] + ":" + hexStr[4:6] + ":" + hexStr[6:8] + ":" + hexStr[8:10] + ":" + hexStr[10:12]
}

// NormalizeMACList 对主 MAC 与多网卡 MAC 列表做归一化并保序去重。
func NormalizeMACList(primary string, all []string) (string, []string) {
	seen := make(map[string]struct{}, len(all)+1)
	out := make([]string, 0, len(all)+1)
	add := func(raw string) {
		norm := NormalizeMACAddress(raw)
		if norm == "" {
			return
		}
		if _, ok := seen[norm]; ok {
			return
		}
		seen[norm] = struct{}{}
		out = append(out, norm)
	}
	add(primary)
	for _, item := range all {
		add(item)
	}
	if len(out) == 0 {
		return "", nil
	}
	return out[0], out
}

// Allocation 表示任务对一台资源池机器的排他租约。
type Allocation struct {
	ID               string     `json:"id"`
	TaskID           string     `json:"task_id"`
	MachineCode      string     `json:"machine_code"`
	Role             string     `json:"role"`   // standalone / collector / worker / aggregator / master
	Status           string     `json:"status"` // allocated / preparing / running / releasing / released / failed / cancelled
	AgentURL         string     `json:"agent_url,omitempty"`
	BatchesCompleted int        `json:"batches_completed"`
	FailureReason    string     `json:"failure_reason,omitempty"`
	AllocatedAt      time.Time  `json:"allocated_at"`
	JoinedAt         *time.Time `json:"joined_at,omitempty"`
	ReleasedAt       *time.Time `json:"released_at,omitempty"`
}
