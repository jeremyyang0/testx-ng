package domain

import "time"

// MachineResources 记录心跳采集的宿主机资源占用。
type MachineResources struct {
	CPUPercent    *float64 `json:"cpu_percent,omitempty"`
	MemoryPercent *float64 `json:"memory_percent,omitempty"`
	DiskPercent   *float64 `json:"disk_percent,omitempty"`
	DiskPath      string   `json:"disk_path,omitempty"`
}

// Machine 表示统一资源池中的一台 PZAgent 机器（无静态框架或主从角色绑定）。
type Machine struct {
	MachineCode      string           `json:"machine_code"`
	ProtocolVersion  int              `json:"protocol_version"`
	AgentInstanceID  string           `json:"agent_instance_id"`
	AgentVersion     string           `json:"agent_version"`
	Hostname         string           `json:"hostname"`
	OSType           string           `json:"os_type"`
	OSRaw            string           `json:"os_raw,omitempty"`
	Arch             string           `json:"arch"`
	AdvertiseHost    string           `json:"advertise_host"`
	APIPort          int              `json:"api_port"`
	AgentSyncVersion int64            `json:"agent_sync_version"`
	AgentStatus      string           `json:"agent_status"`
	ExecutionStatus  string           `json:"execution_status"`
	CurrentExecID    string           `json:"current_execution_id,omitempty"`
	CurrentTaskID    string           `json:"current_task_id,omitempty"`
	ScreenAvailable  bool             `json:"screen_available"`
	ScreenReason     string           `json:"screen_reason,omitempty"`
	Resources        MachineResources `json:"resources"`
	LastHeartbeatAt  time.Time        `json:"last_heartbeat_at"`
	UpdatedAt        time.Time        `json:"updated_at"`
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
