package service

import (
	"context"
	"errors"
	"strings"
	"time"

	"github.com/google/uuid"

	"testx/internal/domain"
	"testx/internal/store"
)

// BridgeService 负责项目/任务基础操作、机器注册心跳与 PZAgent 生命周期接收（含平台原生 xrun 租约回收）。
type BridgeService struct {
	repo       store.Store
	tokens     *TokenService
	dispatcher *Dispatcher
	notifier   *NotifierService
}

func NewBridgeService(repo store.Store, tokens *TokenService) *BridgeService {
	return &BridgeService{repo: repo, tokens: tokens}
}

func (s *BridgeService) SetDispatcher(d *Dispatcher) {
	s.dispatcher = d
}

func (s *BridgeService) SetNotifier(n *NotifierService) {
	s.notifier = n
}

func (s *BridgeService) notifyTerminal(ctx context.Context, task domain.Task) {
	if s.notifier != nil {
		s.notifier.NotifyTaskTerminal(ctx, task)
	}
}

func (s *BridgeService) notifyDispatcher() {
	if s.dispatcher != nil {
		s.dispatcher.Notify()
	}
}

func (s *BridgeService) CreateProject(ctx context.Context, proj domain.Project) (domain.Project, error) {
	fw, err := s.repo.GetFramework(ctx, proj.FrameworkName)
	if err != nil {
		return domain.Project{}, errors.New("所选测试框架不存在")
	}
	if proj.SupportDistributed && !fw.Capabilities.SupportsDistributed() {
		return domain.Project{}, errors.New("所选测试框架未声明分布式能力（case_queue_distributed 或 custom_coordinator），不能开启分布式运行")
	}
	proj.ID = uuid.NewString()
	proj.FrameworkName = fw.Name
	return s.repo.CreateProject(ctx, proj)
}

func (s *BridgeService) GetProject(ctx context.Context, id string) (domain.Project, error) {
	return s.repo.GetProject(ctx, id)
}

func (s *BridgeService) UpdateProject(ctx context.Context, proj domain.Project) (domain.Project, error) {
	fw, err := s.repo.GetFramework(ctx, proj.FrameworkName)
	if err != nil {
		return domain.Project{}, errors.New("所选测试框架不存在")
	}
	if proj.SupportDistributed && !fw.Capabilities.SupportsDistributed() {
		return domain.Project{}, errors.New("所选测试框架未声明分布式能力，不能开启分布式运行")
	}
	proj.FrameworkName = fw.Name
	return s.repo.UpdateProject(ctx, proj)
}

func (s *BridgeService) DeleteProject(ctx context.Context, id string) error {
	return s.repo.DeleteProject(ctx, id)
}

func (s *BridgeService) ListProjects(ctx context.Context) ([]domain.Project, error) {
	return s.repo.ListProjects(ctx)
}

func (s *BridgeService) GetMachine(ctx context.Context, machineCode string) (domain.Machine, error) {
	return s.repo.GetMachine(ctx, machineCode)
}

func (s *BridgeService) UpdateMachineStatus(ctx context.Context, machineCode, executionStatus string) error {
	m, err := s.repo.GetMachine(ctx, machineCode)
	if err != nil {
		return err
	}
	m.ExecutionStatus = executionStatus
	_, err = s.repo.UpsertMachine(ctx, m)
	if err == nil && executionStatus == "idle" {
		s.notifyDispatcher()
	}
	return err
}

func (s *BridgeService) RegisterMachine(ctx context.Context, m domain.Machine) (domain.Machine, error) {
	now := time.Now().UTC()
	m.AgentStatus = "online"
	if m.ExecutionStatus == "" {
		m.ExecutionStatus = "idle"
	}
	m.LastHeartbeatAt = now
	saved, err := s.repo.UpsertMachine(ctx, m)
	if err == nil {
		// 若 Agent 刚重启以 idle 状态注册，立即回收该机在数据库里遗留的旧活跃租约，避免排他索引长期卡死。
		if saved.ExecutionStatus == "idle" {
			if activeAllocs, aErr := s.repo.ListActiveAllocations(ctx); aErr == nil {
				for _, alloc := range activeAllocs {
					if alloc.MachineCode != saved.MachineCode {
						continue
					}
					alloc.Status = "failed"
					alloc.FailureReason = "Agent 重启重新注册，回收旧租约"
					alloc.ReleasedAt = &now
					_ = s.repo.UpdateAllocation(ctx, alloc)
					_ = s.tokens.RevokeAllocation(ctx, alloc.ID, "agent_restarted")
					if alloc.Role == "worker" {
						_, _ = s.repo.ReleaseAllocationBatches(ctx, alloc.TaskID, alloc.ID)
					}
				}
			}
		}
		s.notifyDispatcher()
	}
	return saved, err
}

func (s *BridgeService) MachineHeartbeat(ctx context.Context, m domain.Machine) (domain.Machine, []string, error) {
	existing, err := s.repo.GetMachine(ctx, m.MachineCode)
	if err == nil {
		m.OSType = existing.OSType
		m.OSRaw = existing.OSRaw
		m.Arch = existing.Arch
		m.AgentVersion = existing.AgentVersion
	}
	m.AgentStatus = "online"
	m.LastHeartbeatAt = time.Now().UTC()
	updated, err := s.repo.UpsertMachine(ctx, m)
	if err != nil {
		return domain.Machine{}, nil, err
	}
	if updated.ExecutionStatus == "idle" {
		s.notifyDispatcher()
	}
	return updated, []string{}, nil
}

func (s *BridgeService) ListMachines(ctx context.Context) ([]domain.Machine, error) {
	return s.repo.ListMachines(ctx)
}

type CreateTaskInput struct {
	Name                 string               `json:"name"`
	Description          string               `json:"description"`
	TemplateID           string               `json:"template_id"`
	ProjectID            string               `json:"project_id"`
	Parallelism          int                  `json:"parallelism"`
	PreferredMachineCode string               `json:"preferred_machine_code"`
	TargetOSTypes        []string             `json:"target_os_types"`
	Branch               string               `json:"branch"`
	Params               map[string]any       `json:"params"`
	ExtraCLIArgs         string               `json:"extra_cli_args"`
	SetupScript          string               `json:"setup_script"`
	SetupShell           string               `json:"setup_shell"`
	SetupEnv             map[string]string    `json:"setup_env"`
	TeardownScript       string               `json:"teardown_script"`
	TeardownShell        string               `json:"teardown_shell"`
	TeardownEnv          map[string]string    `json:"teardown_env"`
	TimeoutSeconds       int                  `json:"timeout_seconds"`
	Priority             int                  `json:"priority"`
	RetryTargets         []domain.RetryTarget `json:"retry_targets"`
}

// CreateTask 创建执行任务、冻结框架能力快照，并在平台原生 xrun 模式下初始化队列状态（重跑直接预灌队列跳过 collect）。
func (s *BridgeService) CreateTask(ctx context.Context, in CreateTaskInput) (domain.Task, error) {
	proj, err := s.repo.GetProject(ctx, in.ProjectID)
	if err != nil {
		return domain.Task{}, err
	}
	fw, err := s.repo.GetFramework(ctx, proj.FrameworkName)
	if err != nil {
		return domain.Task{}, err
	}

	parallelism := in.Parallelism
	if parallelism < 1 {
		parallelism = 1
	}
	if parallelism > 1 && (!proj.SupportDistributed || !fw.Capabilities.SupportsDistributed()) {
		return domain.Task{}, errors.New("当前项目或框架不支持分布式执行，并行数必须为 1")
	}

	mode := "standalone"
	if parallelism > 1 {
		mode = "distributed"
	}
	timeout := in.TimeoutSeconds
	if timeout < 0 {
		timeout = 3600
	}
	priority := in.Priority
	if priority < 1 {
		priority = 1
	} else if priority > 10 {
		priority = 10
	}

	queueState := "none"
	if fw.Capabilities.CaseQueueDistributed {
		if len(in.RetryTargets) > 0 {
			queueState = "ready"
		} else {
			queueState = "collecting"
		}
	}

	task := domain.Task{
		ID:            uuid.NewString(),
		Name:          strings.TrimSpace(in.Name),
		Description:   strings.TrimSpace(in.Description),
		TemplateID:    strings.TrimSpace(in.TemplateID),
		ProjectID:     proj.ID,
		FrameworkName: fw.Name,
		FrameworkSnapshot: domain.FrameworkSnapshot{
			Name:         fw.Name,
			DisplayName:  fw.DisplayName,
			Capabilities: fw.Capabilities,
		},
		Status:               "queued",
		QueueState:           queueState,
		ExecutionMode:        mode,
		Parallelism:          parallelism,
		PreferredMachineCode: strings.TrimSpace(in.PreferredMachineCode),
		TargetOSTypes:        in.TargetOSTypes,
		Branch:               strings.TrimSpace(in.Branch),
		Params:               in.Params,
		ExtraCLIArgs:         strings.TrimSpace(in.ExtraCLIArgs),
		SetupScript:          strings.TrimSpace(in.SetupScript),
		SetupShell:           domain.NormalizeShell(in.SetupShell),
		SetupEnv:             cloneStringMap(in.SetupEnv),
		TeardownScript:       strings.TrimSpace(in.TeardownScript),
		TeardownShell:        domain.NormalizeShell(in.TeardownShell),
		TeardownEnv:          cloneStringMap(in.TeardownEnv),
		RetryTargets:         in.RetryTargets,
		TimeoutSeconds:       timeout,
		Priority:             priority,
	}

	created, err := s.repo.CreateTask(ctx, task)
	if err != nil {
		return domain.Task{}, err
	}

	// 若为重跑任务且启用了平台原生 xrun，直接把 retry_targets 预灌进用例队列，完全跳过 collect 阶段。
	if queueState == "ready" && len(in.RetryTargets) > 0 {
		seed := make([]domain.CaseResult, 0, len(in.RetryTargets))
		for _, t := range in.RetryTargets {
			cid := strings.TrimSpace(t.CaseID)
			if cid == "" {
				cid = deriveCaseID(t.CaseKey)
			}
			seed = append(seed, domain.CaseResult{
				CaseID:  cid,
				CaseKey: t.CaseKey,
				Status:  "pending",
			})
		}
		_, _, _, _ = s.repo.RegisterCases(ctx, created.ID, seed, true)
		if refreshed, err := s.repo.GetTask(ctx, created.ID); err == nil {
			created = refreshed
		}
	}

	s.notifyDispatcher()
	return created, nil
}

func (s *BridgeService) ListCasesByTask(ctx context.Context, taskID string) ([]domain.CaseResult, error) {
	return s.repo.ListCasesByTask(ctx, taskID)
}

func (s *BridgeService) ListAllocationsByTask(ctx context.Context, taskID string) ([]domain.Allocation, error) {
	return s.repo.ListAllocationsByTask(ctx, taskID)
}

func (s *BridgeService) ListLogsByTask(ctx context.Context, taskID string) ([]domain.LogBatch, error) {
	return s.repo.ListLogsByTask(ctx, taskID)
}

func (s *BridgeService) ListShardsByTask(ctx context.Context, taskID, kind string) ([]domain.ShardMeta, error) {
	return s.repo.ListShards(ctx, taskID, strings.TrimSpace(kind))
}

func (s *BridgeService) GetShardByTask(ctx context.Context, taskID, shardID string) (domain.ShardMeta, []byte, error) {
	return s.repo.GetShard(ctx, taskID, shardID)
}

func (s *BridgeService) GetTask(ctx context.Context, id string) (domain.Task, error) {
	return s.repo.GetTask(ctx, id)
}

func (s *BridgeService) ListTasks(ctx context.Context) ([]domain.Task, error) {
	return s.repo.ListTasks(ctx)
}

func (s *BridgeService) DeleteTask(ctx context.Context, taskID string) error {
	task, err := s.repo.GetTask(ctx, taskID)
	if err != nil {
		return err
	}
	if !domain.IsTerminalTaskStatus(task.Status) {
		return errors.New("进行中的任务请先取消后再删除")
	}
	return s.repo.DeleteTask(ctx, taskID)
}

// CancelTask 取消任务并立即吊销其所有 run_token（防止僵尸框架进程继续写库）。
func (s *BridgeService) CancelTask(ctx context.Context, taskID, reason string) (domain.Task, error) {
	task, err := s.repo.GetTask(ctx, taskID)
	if err != nil {
		return domain.Task{}, err
	}
	if !domain.IsTerminalTaskStatus(task.Status) {
		now := time.Now().UTC()
		task.Status = "cancelled"
		task.ErrorMessage = strings.TrimSpace(reason)
		task.CompletedAt = &now
		if err := s.repo.UpdateTask(ctx, task); err != nil {
			return domain.Task{}, err
		}
		s.notifyTerminal(ctx, task)
	}
	_ = s.tokens.RevokeTask(ctx, task.ID, "task_cancelled")
	if s.dispatcher != nil {
		s.dispatcher.CancelTaskAgents(ctx, task.ID, reason)
	}
	return task, nil
}

// RetryCases 基于框架声明的 case_retry 能力与 RetryConfig 创建通用选中用例重跑任务。
func (s *BridgeService) RetryCases(ctx context.Context, sourceTaskID string, caseKeys []string) (domain.Task, error) {
	src, err := s.repo.GetTask(ctx, sourceTaskID)
	if err != nil {
		return domain.Task{}, err
	}
	if !src.FrameworkSnapshot.Capabilities.CaseRetry {
		return domain.Task{}, ErrCapabilityDisabled
	}
	fw, err := s.repo.GetFramework(ctx, src.FrameworkName)
	if err != nil {
		return domain.Task{}, err
	}

	targets := make([]domain.RetryTarget, 0, len(caseKeys))
	if len(caseKeys) == 0 {
		cases, err := s.repo.ListCasesByTask(ctx, src.ID)
		if err != nil {
			return domain.Task{}, err
		}
		for _, c := range cases {
			if c.Status == "failed" || c.Status == "error" {
				targets = append(targets, domain.RetryTarget{CaseID: c.CaseID, CaseKey: c.CaseKey})
			}
		}
	} else {
		for _, key := range caseKeys {
			if trimmed := strings.TrimSpace(key); trimmed != "" {
				targets = append(targets, domain.RetryTarget{CaseKey: trimmed})
			}
		}
	}
	if len(targets) == 0 {
		return domain.Task{}, errors.New("没有可重跑的目标用例")
	}

	nextParams := make(map[string]any, len(src.Params))
	for k, v := range src.Params {
		nextParams[k] = v
	}
	for _, clearKey := range fw.RetryConfig.ClearParams {
		delete(nextParams, clearKey)
	}
	for _, p := range fw.Params {
		if p.ClearOnRetry {
			delete(nextParams, p.Key)
		}
	}
	for k, v := range fw.RetryConfig.OverrideParams {
		nextParams[k] = v
	}
	if tp := strings.TrimSpace(fw.RetryConfig.TargetParam); tp != "" {
		keys := make([]string, 0, len(targets))
		for _, t := range targets {
			keys = append(keys, t.CaseKey)
		}
		nextParams[tp] = keys
	}

	return s.CreateTask(ctx, CreateTaskInput{
		Name:                 src.Name + " (重跑)",
		Description:          src.Description,
		TemplateID:           src.TemplateID,
		ProjectID:            src.ProjectID,
		Parallelism:          src.Parallelism,
		PreferredMachineCode: src.PreferredMachineCode,
		TargetOSTypes:        src.TargetOSTypes,
		Branch:               src.Branch,
		Params:               nextParams,
		ExtraCLIArgs:         src.ExtraCLIArgs,
		SetupScript:          src.SetupScript,
		SetupShell:           src.SetupShell,
		SetupEnv:             src.SetupEnv,
		TeardownScript:       src.TeardownScript,
		TeardownShell:        src.TeardownShell,
		TeardownEnv:          src.TeardownEnv,
		TimeoutSeconds:       src.TimeoutSeconds,
		Priority:             src.Priority,
		RetryTargets:         targets,
	})
}

type LifecycleInput struct {
	ExecutionID      string
	TaskID           string
	MachineCode      string
	Phase            string
	Stage            string
	ExitCode         *int
	BatchesCompleted int
	Cancelled        bool
	TimedOut         bool
	ErrorMessage     string
}

// HandleExecutionLifecycle 处理 PZAgent 上报的进程生命周期（含 worker 故障即时重排未完成用例 + 退出码兜底收敛）。
func (s *BridgeService) HandleExecutionLifecycle(ctx context.Context, in LifecycleInput) error {
	task, err := s.repo.GetTask(ctx, in.TaskID)
	if err != nil {
		return err
	}

	alloc, allocErr := s.repo.GetAllocation(ctx, in.ExecutionID)
	now := time.Now().UTC()

	switch in.Phase {
	case "preparing":
		if task.Status == "queued" {
			task.Status = "preparing"
			_ = s.repo.UpdateTask(ctx, task)
		}
		if allocErr == nil && alloc.Status == "allocated" {
			alloc.Status = "preparing"
			_ = s.repo.UpdateAllocation(ctx, alloc)
		}
	case "running":
		if in.Stage == "collect" && (task.Status == "queued" || task.Status == "preparing") {
			task.Status = "collecting"
			if task.StartedAt == nil {
				task.StartedAt = &now
			}
			_ = s.repo.UpdateTask(ctx, task)
		} else if task.Status == "queued" || task.Status == "preparing" || task.Status == "collecting" {
			task.Status = "running"
			if task.StartedAt == nil {
				task.StartedAt = &now
			}
			_ = s.repo.UpdateTask(ctx, task)
		}
		if allocErr == nil && (alloc.Status == "allocated" || alloc.Status == "preparing") {
			alloc.Status = "running"
			alloc.JoinedAt = &now
			_ = s.repo.UpdateAllocation(ctx, alloc)
		}
	case "exited":
		if allocErr == nil && in.BatchesCompleted > 0 {
			alloc.BatchesCompleted = in.BatchesCompleted
		}

		// 分布式 worker 退出：立即归还该机尚未终态的租约用例给其他在线节点，不影响主任务继续推进。
		if allocErr == nil && alloc.Role == "worker" {
			_, _ = s.repo.ReleaseAllocationBatches(ctx, task.ID, alloc.ID)
			if in.ExitCode != nil && *in.ExitCode == 0 && !in.Cancelled && !in.TimedOut {
				alloc.Status = "released"
			} else {
				alloc.Status = "failed"
				alloc.FailureReason = in.ErrorMessage
			}
			alloc.ReleasedAt = &now
			_ = s.repo.UpdateAllocation(ctx, alloc)
			_ = s.tokens.RevokeAllocation(ctx, alloc.ID, "worker_exited")
			if m, mErr := s.repo.GetMachine(ctx, in.MachineCode); mErr == nil {
				m.ExecutionStatus = "idle"
				m.CurrentExecID = ""
				m.CurrentTaskID = ""
				_, _ = s.repo.UpsertMachine(ctx, m)
			}
			s.notifyDispatcher()
			return nil
		}

		// standalone / master / aggregator 退出：若框架未主动调 /finish，按退出码兜底收敛。
		if !task.FrameworkFinalized && !domain.IsTerminalTaskStatus(task.Status) {
			status, result, msg := domain.SettleFromProcessExit(
				&task,
				in.Stage,
				in.ExitCode,
				in.Cancelled,
				in.TimedOut,
				in.ErrorMessage,
			)
			task.Status = status
			task.Result = result
			if msg != "" {
				task.ErrorMessage = msg
			}
			task.CompletedAt = &now
			if status == "completed" && task.Progress < 100 {
				task.Progress = 100
			}
			_ = s.repo.UpdateTask(ctx, task)
			s.notifyTerminal(ctx, task)
		}
		if allocErr == nil {
			alloc.Status = "released"
			alloc.ReleasedAt = &now
			_ = s.repo.UpdateAllocation(ctx, alloc)
		}
		if m, mErr := s.repo.GetMachine(ctx, in.MachineCode); mErr == nil {
			m.ExecutionStatus = "idle"
			m.CurrentExecID = ""
			m.CurrentTaskID = ""
			_, _ = s.repo.UpsertMachine(ctx, m)
		}
		_ = s.tokens.RevokeTask(ctx, task.ID, "owner_exited")
		s.notifyDispatcher()
	}
	return nil
}

func (s *BridgeService) AppendLogBatch(ctx context.Context, batch domain.LogBatch) (int64, error) {
	return s.repo.AppendLogBatch(ctx, batch)
}
