package domain

import "time"

// RetryTarget 标识选中重跑的目标用例。
type RetryTarget struct {
	CaseID  string `json:"case_id,omitempty"`
	CaseKey string `json:"case_key"`
}

// CoordinatorInfo 保存自定义分布式（custom_coordinator）Master 节点上报的接入地址与扩容余量状态。
type CoordinatorInfo struct {
	Ready             bool           `json:"ready"`
	EndpointURL       string         `json:"endpoint_url,omitempty"`
	Metadata          map[string]any `json:"metadata,omitempty"`
	AcceptMoreWorkers bool           `json:"accept_more_workers"`
	RemainingWork     *int           `json:"remaining_work,omitempty"`
	UpdatedAt         *time.Time     `json:"updated_at,omitempty"`
}

// Task 是平台核心执行任务聚合根。
type Task struct {
	ID                   string            `json:"id"`
	Name                 string            `json:"name"`
	Description          string            `json:"description,omitempty"`
	TemplateID           string            `json:"template_id,omitempty"`
	ProjectID            string            `json:"project_id"`
	FrameworkName      string            `json:"framework_name"`
	FrameworkSnapshot  FrameworkSnapshot `json:"framework_snapshot"`
	Status             string            `json:"status"`      // queued / preparing / collecting / running / aggregating / completed / failed / error / cancelled / timeout
	QueueState         string            `json:"queue_state"` // none / collecting / ready / empty
	Result             string            `json:"result,omitempty"`
	Progress           int               `json:"progress"`
	Summary            string            `json:"summary,omitempty"`
	ErrorMessage       string            `json:"error_message,omitempty"`
	ResultURL          string            `json:"result_url,omitempty"`
	FrameworkFinalized bool              `json:"framework_finalized"`
	ExecutionMode        string            `json:"execution_mode"` // standalone / distributed
	Parallelism          int               `json:"parallelism"`
	PreferredMachineCode string            `json:"preferred_machine_code,omitempty"`
	TargetOSTypes        []string          `json:"target_os_types,omitempty"`
	Branch               string            `json:"branch,omitempty"`
	Params               map[string]any    `json:"params,omitempty"`
	ExtraCLIArgs         string            `json:"extra_cli_args,omitempty"`
	SetupScript          string            `json:"setup_script,omitempty"`
	SetupShell           string            `json:"setup_shell,omitempty"`
	SetupEnv             map[string]string `json:"setup_env,omitempty"`
	TeardownScript       string            `json:"teardown_script,omitempty"`
	TeardownShell        string            `json:"teardown_shell,omitempty"`
	TeardownEnv          map[string]string `json:"teardown_env,omitempty"`
	RetryTargets       []RetryTarget     `json:"retry_targets,omitempty"`
	CoordinatorInfo    CoordinatorInfo   `json:"coordinator_info"`
	TimeoutSeconds     int               `json:"timeout_seconds"`
	Priority           int               `json:"priority"`
	TotalCases         int               `json:"total_cases"`
	PassedCases        int               `json:"passed_cases"`
	FailedCases        int               `json:"failed_cases"`
	ErrorCases         int               `json:"error_cases"`
	SkippedCases       int               `json:"skipped_cases"`
	StartedAt          *time.Time        `json:"started_at,omitempty"`
	CompletedAt        *time.Time        `json:"completed_at,omitempty"`
	CreatedAt          time.Time         `json:"created_at"`
	UpdatedAt          time.Time         `json:"updated_at"`
}

// CaseResult 表示单条用例执行与平台原生 xrun 队列租约状态。
type CaseResult struct {
	TaskID                string     `json:"task_id"`
	CaseID                string     `json:"case_id"`
	CaseKey               string     `json:"case_key"`
	DisplayName           string     `json:"display_name,omitempty"`
	Status                string     `json:"status"`
	LeaseBatchID          string     `json:"lease_batch_id,omitempty"`
	LeaseAllocationID     string     `json:"lease_allocation_id,omitempty"`
	LeaseClaimedAt        *time.Time `json:"lease_claimed_at,omitempty"`
	LeaseExpiresAt        *time.Time `json:"lease_expires_at,omitempty"`
	Attempt               int        `json:"attempt"`
	EstimatedDurationSecs *float64   `json:"estimated_duration_secs,omitempty"`
	ExecutionTime         *float64   `json:"execution_time,omitempty"`
	StartedAt             *time.Time `json:"started_at,omitempty"`
	CompletedAt           *time.Time `json:"completed_at,omitempty"`
	ErrorMessage          string     `json:"error_message,omitempty"`
	ErrorType             string     `json:"error_type,omitempty"`
	StackTrace            string     `json:"stack_trace,omitempty"`
	Output                string     `json:"output,omitempty"`
	MachineCode           string     `json:"machine_code,omitempty"`
	UpdatedAt             time.Time  `json:"updated_at"`
}

// ClaimedCaseItem 返回给 Worker 的已认领用例条目。
type ClaimedCaseItem struct {
	CaseID      string `json:"case_id"`
	CaseKey     string `json:"case_key"`
	DisplayName string `json:"display_name,omitempty"`
	Attempt     int    `json:"attempt"`
}

// BatchClaimResult 对应 `POST /runs/{task_id}/batches:claim` 的响应结构。
type BatchClaimResult struct {
	TaskID           string            `json:"task_id"`
	State            string            `json:"state"` // collecting / claimed / exhausted
	BatchID          string            `json:"batch_id,omitempty"`
	LeaseExpiresAt   *time.Time        `json:"lease_expires_at,omitempty"`
	Cases            []ClaimedCaseItem `json:"cases,omitempty"`
	RemainingPending int               `json:"remaining_pending"`
	RetryAfterMS     int               `json:"retry_after_ms,omitempty"`
}

// BatchWatchdogLimits 定义服务端三层无进展看门狗阈值。
type BatchWatchdogLimits struct {
	ActiveCaseStall   time.Duration
	BetweenCasesStall time.Duration
	BatchHardLimit    time.Duration
}

// BatchHeartbeatResult 表示批次续期与服务端三层看门狗检测结论。
type BatchHeartbeatResult struct {
	BatchID        string     `json:"batch_id"`
	LeaseExpiresAt *time.Time `json:"lease_expires_at,omitempty"`
	Revoked        bool       `json:"revoked"`
	RevokeReason   string     `json:"revoke_reason,omitempty"`
	RevokeMessage  string     `json:"revoke_message,omitempty"`
}

// BatchSettleInput 描述批次进程退出后的定责入参。
type BatchSettleInput struct {
	ExitCode         *int
	ErrorType        string
	ErrorMessage     string
	KilledByWatchdog bool
	TimedOut         bool
}

// BatchSettleResult 表示批次精准定责与无损续跑归还结果。
type BatchSettleResult struct {
	BatchID        string `json:"batch_id"`
	ErroredCases   int    `json:"errored_cases"`
	RequeuedCases  int    `json:"requeued_cases"`
	CompletedCases int    `json:"completed_cases"`
}

// ShardMeta 记录多机分片产物元数据（二进制主体流式落盘或存对象存储）。
type ShardMeta struct {
	ShardID      string    `json:"shard_id"`
	TaskID       string    `json:"task_id"`
	BatchID      string    `json:"batch_id,omitempty"`
	MachineCode  string    `json:"machine_code,omitempty"`
	Kind         string    `json:"kind"`
	ShardName    string    `json:"shard_name"`
	SizeBytes    int64     `json:"size_bytes"`
	SHA256       string    `json:"sha256,omitempty"`
	DownloadPath string    `json:"download_path"`
	CreatedAt    time.Time `json:"created_at"`
}

// RunToken 绑定单次派发角色，仅持久化 SHA-256 哈希。
type RunToken struct {
	ID           string
	TokenHash    string
	TaskID       string
	AllocationID string
	MachineCode  string
	Role         string // standalone / collector / worker / aggregator / master / external
	ExpiresAt    time.Time
	RevokedAt    *time.Time
	RevokeReason string
	CreatedAt    time.Time
}

// LogItem 与 agent-bridge-v1.yaml 的日志条目对应。
type LogItem struct {
	Sequence  int64     `json:"sequence"`
	Stream    string    `json:"stream"`
	Content   string    `json:"content"`
	Timestamp time.Time `json:"timestamp"`
}

// LogBatch 存储 PZAgent 批量直传的执行日志。
type LogBatch struct {
	TaskID      string    `json:"task_id"`
	ExecutionID string    `json:"execution_id"`
	MachineCode string    `json:"machine_code"`
	SessionID   string    `json:"session_id"`
	Items       []LogItem `json:"items"`
}
