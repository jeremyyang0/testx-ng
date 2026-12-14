package service

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"strings"
	"sync"
	"time"

	"github.com/google/uuid"

	"testx/internal/domain"
	"testx/internal/store"
)

// Dispatcher 负责将待执行任务分配给空闲在线的 PZAgent、转发取消指令、
// 监控心跳超时自动重排批次，以及在平台原生 xrun 队列全部终态时自动收敛任务。
type Dispatcher struct {
	repo             store.Store
	tokens           *TokenService
	credentials      *CredentialService
	notifier         *NotifierService
	openAPIBaseURL   string
	heartbeatTimeout time.Duration
	httpClient       *http.Client
	logger           *slog.Logger
	wakeCh           chan struct{}
	hciWake          func()
	reconcileMu      sync.Mutex
}

func (d *Dispatcher) SetHCIWake(fn func()) {
	d.hciWake = fn
}

func (d *Dispatcher) notifyHCI() {
	if d.hciWake != nil {
		d.hciWake()
	}
}

func (d *Dispatcher) SetCredentials(c *CredentialService) {
	d.credentials = c
}

func (d *Dispatcher) SetNotifier(n *NotifierService) {
	d.notifier = n
}

func (d *Dispatcher) notifyTerminal(ctx context.Context, task domain.Task) {
	if d.notifier != nil {
		d.notifier.NotifyTaskTerminal(ctx, task)
	}
}

func NewDispatcher(
	repo store.Store,
	tokens *TokenService,
	openAPIBaseURL string,
	heartbeatTimeout time.Duration,
	logger *slog.Logger,
) *Dispatcher {
	if heartbeatTimeout < 3*time.Second {
		heartbeatTimeout = 30 * time.Second
	}
	if logger == nil {
		logger = slog.Default()
	}
	return &Dispatcher{
		repo:             repo,
		tokens:           tokens,
		openAPIBaseURL:   strings.TrimRight(openAPIBaseURL, "/"),
		heartbeatTimeout: heartbeatTimeout,
		httpClient:       &http.Client{Timeout: 15 * time.Second},
		logger:           logger,
		wakeCh:           make(chan struct{}, 1),
	}
}

// Notify 非阻塞唤醒调度器立即执行一次对账与派发。
func (d *Dispatcher) Notify() {
	select {
	case d.wakeCh <- struct{}{}:
	default:
	}
}

// Run 启动后台调度与心跳超时监控循环，随 ctx 取消优雅退出。
func (d *Dispatcher) Run(ctx context.Context) {
	ticker := time.NewTicker(500 * time.Millisecond)
	defer ticker.Stop()

	for {
		select {
		case <-ctx.Done():
			return
		case <-d.wakeCh:
			d.ReconcileOnce(ctx)
		case <-ticker.C:
			d.ReconcileOnce(ctx)
		}
	}
}

// ReconcileOnce 执行一轮完整对账：失联机器回收 → 分布式完成态收敛 → 空闲机器派发。
func (d *Dispatcher) ReconcileOnce(ctx context.Context) {
	d.reconcileMu.Lock()
	defer d.reconcileMu.Unlock()

	d.reapStaleMachines(ctx)
	d.reconcileDistributedCompletion(ctx)
	d.dispatchPendingTasks(ctx)
}

// CancelTaskAgents 向任务所有活跃租约的 PZAgent 并发发送取消命令。
func (d *Dispatcher) CancelTaskAgents(ctx context.Context, taskID, reason string) {
	allocs, err := d.repo.ListAllocationsByTask(ctx, taskID)
	if err != nil {
		return
	}
	payload, _ := json.Marshal(map[string]string{"reason": reason})
	var wg sync.WaitGroup
	for _, alloc := range allocs {
		if !isAllocationActive(alloc.Status) || strings.TrimSpace(alloc.AgentURL) == "" {
			continue
		}
		a := alloc
		wg.Add(1)
		go func() {
			defer wg.Done()
			url := strings.TrimRight(a.AgentURL, "/") + "/api/v1/agent/executions/" + a.ID + "/cancel"
			req, err := http.NewRequestWithContext(ctx, http.MethodPost, url, bytes.NewReader(payload))
			if err != nil {
				return
			}
			req.Header.Set("Content-Type", "application/json")
			resp, err := d.httpClient.Do(req)
			if err != nil {
				d.logger.Warn("转发取消指令到 PZAgent 失败，直接回收租约", "allocation_id", a.ID, "error", err)
				now := time.Now().UTC()
				a.Status = "cancelled"
				a.FailureReason = "任务已取消且 Agent 不可达"
				a.ReleasedAt = &now
				_ = d.repo.UpdateAllocation(ctx, a)
				_, _ = d.repo.ReleaseAllocationBatches(ctx, a.TaskID, a.ID)
				return
			}
			_, _ = io.Copy(io.Discard, resp.Body)
			_ = resp.Body.Close()
			if resp.StatusCode == http.StatusNotFound {
				now := time.Now().UTC()
				a.Status = "cancelled"
				a.ReleasedAt = &now
				_ = d.repo.UpdateAllocation(ctx, a)
				_, _ = d.repo.ReleaseAllocationBatches(ctx, a.TaskID, a.ID)
			}
		}()
	}
	wg.Wait()
}

func (d *Dispatcher) reapStaleMachines(ctx context.Context) {
	machines, err := d.repo.ListMachines(ctx)
	if err != nil {
		return
	}
	now := time.Now().UTC()
	staleSet := make(map[string]bool)

	for _, m := range machines {
		if m.AgentStatus == "online" && now.Sub(m.LastHeartbeatAt) > d.heartbeatTimeout {
			staleSet[m.MachineCode] = true
			m.AgentStatus = "offline"
			m.ExecutionStatus = "unknown"
			m.CurrentExecID = ""
			m.CurrentTaskID = ""
			m.HCIIdleSince = nil
			_, _ = d.repo.UpsertMachine(ctx, m)
			d.logger.Warn("检测到 PZAgent 心跳超时，已置为 offline", "machine_code", m.MachineCode)
		}
	}
	if len(staleSet) == 0 {
		return
	}

	activeAllocs, err := d.repo.ListActiveAllocations(ctx)
	if err != nil {
		return
	}
	for _, alloc := range activeAllocs {
		if !staleSet[alloc.MachineCode] {
			continue
		}
		alloc.Status = "failed"
		alloc.FailureReason = "Agent 心跳超时"
		alloc.ReleasedAt = &now
		_ = d.repo.UpdateAllocation(ctx, alloc)
		_ = d.tokens.RevokeAllocation(ctx, alloc.ID, "heartbeat_timeout")

		if alloc.Role == "worker" {
			requeued, _ := d.repo.ReleaseAllocationBatches(ctx, alloc.TaskID, alloc.ID)
			d.logger.Warn("Worker 心跳超时，已重排未完成批次",
				"task_id", alloc.TaskID,
				"machine_code", alloc.MachineCode,
				"requeued_cases", requeued,
			)
			continue
		}

		// standalone / master 失联则收敛主任务为 error。
		if task, err := d.repo.GetTask(ctx, alloc.TaskID); err == nil && !domain.IsTerminalTaskStatus(task.Status) {
			task.Status = "error"
			task.Result = "error"
			task.ErrorMessage = fmt.Sprintf("执行机 %s Agent 心跳超时", alloc.MachineCode)
			task.CompletedAt = &now
			_ = d.repo.UpdateTask(ctx, task)
			_ = d.tokens.RevokeTask(ctx, task.ID, "heartbeat_timeout")
			d.notifyTerminal(ctx, task)
		}
	}
}

func (d *Dispatcher) reconcileDistributedCompletion(ctx context.Context) {
	tasks, err := d.repo.ListTasks(ctx)
	if err != nil {
		return
	}
	now := time.Now().UTC()

	for _, task := range tasks {
		if domain.IsTerminalTaskStatus(task.Status) {
			continue
		}
		if task.QueueState != "ready" && task.QueueState != "empty" {
			continue
		}

		if task.QueueState == "empty" {
			task.Status = "completed"
			task.Result = "passed"
			task.Progress = 100
			task.Summary = "用例收集为空（0 条待执行用例）"
			task.CompletedAt = &now
			_ = d.repo.UpdateTask(ctx, task)
			_ = d.tokens.RevokeTask(ctx, task.ID, "queue_empty")
			d.notifyTerminal(ctx, task)
			continue
		}

		cases, err := d.repo.ListCasesByTask(ctx, task.ID)
		if err != nil || len(cases) == 0 {
			continue
		}
		allTerminal := true
		var passed, failed, errored, skipped int
		for _, c := range cases {
			if domain.CaseStatusRank(c.Status) < 2 {
				allTerminal = false
				break
			}
			switch c.Status {
			case "passed":
				passed++
			case "failed":
				failed++
			case "error":
				errored++
			case "skipped":
				skipped++
			}
		}
		if !allTerminal {
			continue
		}

		// 若框架启用分片产物（如 Playwright blob / Allure / 覆盖率 zip），需等待仍在收尾上传分片的活跃 worker 退出后再进入聚合或收敛。
		allocs, allocErr := d.repo.ListAllocationsByTask(ctx, task.ID)
		var hasActiveWorker, hasAggregatorAlloc, hasActiveAggregator bool
		if allocErr == nil {
			for _, a := range allocs {
				if a.Role == "worker" && isAllocationActive(a.Status) {
					hasActiveWorker = true
				}
				if a.Role == "aggregator" {
					hasAggregatorAlloc = true
					if isAllocationActive(a.Status) {
						hasActiveAggregator = true
					}
				}
			}
		}
		if task.FrameworkSnapshot.Capabilities.ShardArtifacts && hasActiveWorker {
			continue
		}

		// 若框架/项目声明了 commands.aggregate（且开启 shard_artifacts），先转入 aggregating 阶段，
		// 由调度器自动派发 1 台空闲机执行后置报告聚合（如 allure generate / playwright merge-reports）。
		if task.FrameworkSnapshot.Capabilities.ShardArtifacts {
			if hasActiveAggregator {
				continue
			}
			if !hasAggregatorAlloc && d.hasAggregateCommand(ctx, task) {
				task.TotalCases = len(cases)
				task.PassedCases = passed
				task.FailedCases = failed
				task.ErrorCases = errored
				task.SkippedCases = skipped
				if task.Progress < 99 {
					task.Progress = 99
				}
				task.Status = "aggregating"
				task.Summary = fmt.Sprintf(
					"共 %d 条用例已执行完毕（通过 %d，失败 %d，错误 %d，跳过 %d），正在聚合分片报告...",
					len(cases), passed, failed, errored, skipped,
				)
				_ = d.repo.UpdateTask(ctx, task)
				d.logger.Info("全部用例已终态且配置了 aggregate 命令，转入后置聚合阶段", "task_id", task.ID)
				continue
			}
		}

		task.Status = "completed"
		if failed > 0 || errored > 0 {
			task.Result = "failed"
		} else {
			task.Result = "passed"
		}
		task.TotalCases = len(cases)
		task.PassedCases = passed
		task.FailedCases = failed
		task.ErrorCases = errored
		task.SkippedCases = skipped
		task.Progress = 100
		task.Summary = fmt.Sprintf(
			"共 %d 条用例：通过 %d，失败 %d，错误 %d，跳过 %d",
			len(cases), passed, failed, errored, skipped,
		)
		task.CompletedAt = &now
		_ = d.repo.UpdateTask(ctx, task)
		_ = d.tokens.RevokeTask(ctx, task.ID, "task_completed")
		d.notifyTerminal(ctx, task)
		d.logger.Info("平台原生 xrun 任务全部用例终态，已自动收敛", "task_id", task.ID, "result", task.Result)
	}
}

func (d *Dispatcher) dispatchPendingTasks(ctx context.Context) {
	tasks, err := d.repo.ListTasks(ctx)
	if err != nil || len(tasks) == 0 {
		return
	}
	machines, err := d.repo.ListMachines(ctx)
	if err != nil || len(machines) == 0 {
		return
	}
	activeAllocs, err := d.repo.ListActiveAllocations(ctx)
	if err != nil {
		return
	}

	busyMachines := make(map[string]bool, len(activeAllocs))
	activeCountByTask := make(map[string]int)
	for _, a := range activeAllocs {
		busyMachines[a.MachineCode] = true
		activeCountByTask[a.TaskID]++
	}

	for _, task := range tasks {
		if domain.IsTerminalTaskStatus(task.Status) {
			continue
		}

		proj, err := d.repo.GetProject(ctx, task.ProjectID)
		if err != nil {
			continue
		}
		fw, err := d.repo.GetFramework(ctx, task.FrameworkName)
		if err != nil {
			continue
		}

		// 后置聚合阶段：仅派发 1 台空闲机器以 role=aggregator + dispatch_mode=oneshot 执行 commands.aggregate。
		if task.Status == "aggregating" {
			allTaskAllocs, _ := d.repo.ListAllocationsByTask(ctx, task.ID)
			alreadyDispatched := false
			for _, a := range allTaskAllocs {
				if a.Role == "aggregator" {
					alreadyDispatched = true
					break
				}
			}
			if alreadyDispatched {
				continue
			}
			for _, m := range machines {
				if !isMachineEligible(m, proj, task, busyMachines) {
					continue
				}
				cmds, err := ResolveExecutionCommandsWithExtra(
					fw, proj, "aggregate", m.OSType, task.Params, task.RetryTargets, task.Branch, task.ExtraCLIArgs,
				)
				if err != nil {
					d.logger.Warn("解析 aggregate 命令失败，跳过派发", "task_id", task.ID, "machine", m.MachineCode, "error", err)
					continue
				}
				allocID := uuid.NewString()
				agentURL := fmt.Sprintf("http://%s:%d", m.AdvertiseHost, m.APIPort)
				alloc := domain.Allocation{
					ID:          allocID,
					TaskID:      task.ID,
					MachineCode: m.MachineCode,
					Role:        "aggregator",
					Status:      "allocated",
					AgentURL:    agentURL,
					AllocatedAt: time.Now().UTC(),
				}
				if _, err := d.repo.CreateAllocation(ctx, alloc); err != nil {
					continue
				}
				ttl := time.Duration(task.TimeoutSeconds+1800) * time.Second
				rawToken, _, err := d.tokens.Issue(ctx, task.ID, allocID, m.MachineCode, "aggregator", ttl)
				if err != nil {
					alloc.Status = "cancelled"
					_ = d.repo.UpdateAllocation(ctx, alloc)
					continue
				}
				dispatchProj := d.withResolvedGitCredential(ctx, proj, &cmds)
				bridgeReq := buildBridgeExecutionPayload(
					task, dispatchProj, allocID, "aggregator", "aggregate", "oneshot", cmds, "", d.openAPIBaseURL, rawToken,
				)
				if err := d.postExecutionToAgent(ctx, agentURL, bridgeReq); err != nil {
					d.logger.Warn("派发 aggregator 到 PZAgent 失败，待重试", "task_id", task.ID, "machine", m.MachineCode, "error", err)
					alloc.Status = "cancelled"
					alloc.FailureReason = err.Error()
					_ = d.repo.UpdateAllocation(ctx, alloc)
					_ = d.tokens.RevokeAllocation(ctx, allocID, "dispatch_failed")
					continue
				}
				busyMachines[m.MachineCode] = true
				activeCountByTask[task.ID]++
				m.ExecutionStatus = "preparing"
				m.CurrentExecID = allocID
				m.CurrentTaskID = task.ID
				m.HCIIdleSince = nil
				_, _ = d.repo.UpsertMachine(ctx, m)
				d.logger.Info("已向 PZAgent 派发后置聚合阶段 (aggregator)",
					"task_id", task.ID, "allocation_id", allocID, "machine", m.MachineCode,
				)
				break
			}
			continue
		}

		useBatchQueue := fw.Capabilities.CaseQueueDistributed
		desired := 1
		if task.Parallelism > 1 {
			desired = task.Parallelism
		}

		// 若队列已就绪，动态扩容上限不超过剩余未认领（未绑定租约）的用例数，避免空转。
		if useBatchQueue && task.QueueState == "ready" {
			cases, err := d.repo.ListCasesByTask(ctx, task.ID)
			if err == nil {
				pending := 0
				for _, c := range cases {
					if c.Status == "pending" && c.LeaseBatchID == "" {
						pending++
					}
				}
				if pending == 0 {
					continue
				}
				neededTotal := activeCountByTask[task.ID] + pending
				if neededTotal < desired {
					desired = neededTotal
				}
			}
		}

		if activeCountByTask[task.ID] >= desired {
			continue
		}

		allTaskAllocs, _ := d.repo.ListAllocationsByTask(ctx, task.ID)
		hasEverAllocated := len(allTaskAllocs) > 0

		for _, m := range machines {
			if activeCountByTask[task.ID] >= desired {
				break
			}
			if !isMachineEligible(m, proj, task, busyMachines) {
				continue
			}
			// 指定执行机器/主节点亲和：单机固定绑定该机器排队等待；分布式首机优先绑定该机器，其余 Worker 从匹配池动态扩容。
			if pref := strings.TrimSpace(task.PreferredMachineCode); pref != "" {
				if (desired == 1 || !hasEverAllocated) && !strings.EqualFold(m.MachineCode, pref) {
					continue
				}
			}

			role := "standalone"
			stage := "standalone"
			dispatchMode := "oneshot"
			assignCollector := false
			if useBatchQueue {
				role = "worker"
				stage = "execute"
				dispatchMode = "batch_worker"
				if task.QueueState == "collecting" && !hasEverAllocated {
					assignCollector = true
				}
			}

			cmds, err := ResolveExecutionCommandsWithExtra(
				fw,
				proj,
				stage,
				m.OSType,
				task.Params,
				task.RetryTargets,
				task.Branch,
				task.ExtraCLIArgs,
			)
			if err != nil {
				d.logger.Warn("解析框架命令失败，跳过派发", "task_id", task.ID, "machine", m.MachineCode, "error", err)
				continue
			}
			if useBatchQueue && cmds.BatchMode == "framework_loop" {
				dispatchMode = "oneshot"
			}

			allocID := uuid.NewString()
			agentURL := fmt.Sprintf("http://%s:%d", m.AdvertiseHost, m.APIPort)
			alloc := domain.Allocation{
				ID:          allocID,
				TaskID:      task.ID,
				MachineCode: m.MachineCode,
				Role:        role,
				Status:      "allocated",
				AgentURL:    agentURL,
				AllocatedAt: time.Now().UTC(),
			}
			if _, err := d.repo.CreateAllocation(ctx, alloc); err != nil {
				continue
			}

			ttl := time.Duration(task.TimeoutSeconds+1800) * time.Second
			rawToken, _, err := d.tokens.Issue(ctx, task.ID, allocID, m.MachineCode, role, ttl)
			if err != nil {
				alloc.Status = "cancelled"
				_ = d.repo.UpdateAllocation(ctx, alloc)
				continue
			}

			collectCmd := ""
			if assignCollector {
				collectCmd = cmds.CollectCommand
			}

			dispatchProj := d.withResolvedGitCredential(ctx, proj, &cmds)
			bridgeReq := buildBridgeExecutionPayload(
				task,
				dispatchProj,
				allocID,
				role,
				stage,
				dispatchMode,
				cmds,
				collectCmd,
				d.openAPIBaseURL,
				rawToken,
			)

			if err := d.postExecutionToAgent(ctx, agentURL, bridgeReq); err != nil {
				d.logger.Warn("派发执行到 PZAgent 失败，回收租约待重试",
					"task_id", task.ID,
					"machine", m.MachineCode,
					"error", err,
				)
				alloc.Status = "cancelled"
				alloc.FailureReason = err.Error()
				_ = d.repo.UpdateAllocation(ctx, alloc)
				_ = d.tokens.RevokeAllocation(ctx, allocID, "dispatch_failed")
				continue
			}

			busyMachines[m.MachineCode] = true
			activeCountByTask[task.ID]++
			hasEverAllocated = true

			// 乐观标记机器占用态，防止下一轮心跳到达前重复派发。
			m.ExecutionStatus = "preparing"
			m.CurrentExecID = allocID
			m.CurrentTaskID = task.ID
			m.HCIIdleSince = nil
			_, _ = d.repo.UpsertMachine(ctx, m)

			if task.Status == "queued" {
				task.Status = "preparing"
				_ = d.repo.UpdateTask(ctx, task)
			}
			d.logger.Info("已向 PZAgent 派发执行指令",
				"task_id", task.ID,
				"allocation_id", allocID,
				"machine", m.MachineCode,
				"role", role,
				"dispatch_mode", dispatchMode,
				"has_collect", collectCmd != "",
			)
		}
		if activeCountByTask[task.ID] < desired {
			d.notifyHCI()
		}
	}
}

func (d *Dispatcher) hasAggregateCommand(ctx context.Context, task domain.Task) bool {
	fw, err := d.repo.GetFramework(ctx, task.FrameworkName)
	if err != nil {
		return false
	}
	spec := fw.ExecutionSpec
	if proj, pErr := d.repo.GetProject(ctx, task.ProjectID); pErr == nil {
		spec = spec.MergeWith(proj.ExecutionSpecOverride)
	}
	return !spec.Commands.Aggregate.IsEmpty()
}

func (d *Dispatcher) postExecutionToAgent(ctx context.Context, agentURL string, payload any) error {
	body, err := json.Marshal(payload)
	if err != nil {
		return err
	}
	url := strings.TrimRight(agentURL, "/") + "/api/v1/agent/executions"
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, url, bytes.NewReader(body))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := d.httpClient.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		msg, _ := io.ReadAll(io.LimitReader(resp.Body, 1024))
		return fmt.Errorf("HTTP %d: %s", resp.StatusCode, strings.TrimSpace(string(msg)))
	}
	return nil
}

func buildBridgeExecutionPayload(
	task domain.Task,
	proj domain.Project,
	allocID, role, stage, dispatchMode string,
	cmds ResolvedCommands,
	collectCmd, openAPIBaseURL, rawToken string,
) map[string]any {
	batchCfg := cmds.BatchConfig
	if batchCfg.MaxBatchSize <= 0 {
		batchCfg.MaxBatchSize = 10
	}
	if batchCfg.LeaseSeconds <= 0 {
		batchCfg.LeaseSeconds = 600
	}
	if batchCfg.HeartbeatIntervalSeconds <= 0 {
		batchCfg.HeartbeatIntervalSeconds = 30
	}
	if batchCfg.BetweenCasesStallSeconds <= 0 {
		batchCfg.BetweenCasesStallSeconds = 180
	}
	if batchCfg.MaxCollectWaitSeconds <= 0 {
		batchCfg.MaxCollectWaitSeconds = 600
	}
	continueOnFail := true
	if batchCfg.ContinueOnBatchFailure != nil {
		continueOnFail = *batchCfg.ContinueOnBatchFailure
	}

	setupCmd := cmds.SetupCommand
	teardownCmd := cmds.TeardownCommand
	setupShell := cmds.SetupShell
	teardownShell := cmds.TeardownShell
	setupEnv := cloneStringMap(cmds.SetupEnv)
	teardownEnv := cloneStringMap(cmds.TeardownEnv)

	// 任务级前置准备（setup_script）与后置清理（teardown_script）仅在执行节点触发，不在后置聚合器上重复执行。
	if stage != "aggregate" {
		if rendered := renderCommandTemplate(task.SetupScript, task.Params, task.RetryTargets, task.Branch); rendered != "" {
			setupCmd = rendered
		}
		if sh := domain.NormalizeShell(task.SetupShell); sh != "" {
			setupShell = sh
		}
		if rendered := renderCommandTemplate(task.TeardownScript, task.Params, task.RetryTargets, task.Branch); rendered != "" {
			teardownCmd = rendered
		}
		if sh := domain.NormalizeShell(task.TeardownShell); sh != "" {
			teardownShell = sh
		}
		if renderedEnv := renderEnvMap(task.SetupEnv, task.Params, task.RetryTargets, task.Branch); len(renderedEnv) > 0 {
			setupEnv = mergeStringMaps(setupEnv, renderedEnv)
		}
		if renderedEnv := renderEnvMap(task.TeardownEnv, task.Params, task.RetryTargets, task.Branch); len(renderedEnv) > 0 {
			teardownEnv = mergeStringMaps(teardownEnv, renderedEnv)
		}
	}

	req := map[string]any{
		"execution_id":                    allocID,
		"task_id":                         task.ID,
		"role":                            role,
		"dispatch_mode":                   dispatchMode,
		"project":                         proj.Name,
		"repository":                      nullableString(proj.Repository),
		"branch":                          nullableString(task.Branch),
		"workdir":                         cmds.Workdir,
		"shell":                           cmds.Shell,
		"setup_shell":                     nullableString(setupShell),
		"collect_shell":                   nullableString(cmds.CollectShell),
		"run_shell":                       nullableString(cmds.RunShell),
		"teardown_shell":                  nullableString(teardownShell),
		"setup_command":                   nullableString(setupCmd),
		"collect_command":                 nullableString(collectCmd),
		"run_command":                     cmds.RunCommand,
		"teardown_command":                nullableString(teardownCmd),
		"timeout_seconds":                 task.TimeoutSeconds,
		"graceful_cancel_timeout_seconds": cmds.GracefulCancelTimeout,
		"open_api_base_url":               openAPIBaseURL,
		"run_token":                       rawToken,
		"env":                             nonNilStringMap(cmds.Env),
		"setup_env":                       nonNilStringMap(setupEnv),
		"collect_env":                     nonNilStringMap(cmds.CollectEnv),
		"run_env":                         nonNilStringMap(cmds.RunEnv),
		"teardown_env":                    nonNilStringMap(teardownEnv),
		"spec": map[string]any{
			"protocol_version": "open_http_v1",
			"task_id":          task.ID,
			"allocation_id":    allocID,
			"role":             role,
			"stage":            stage,
			"batch_mode":       cmds.BatchMode,
			"framework":        task.FrameworkName,
			"capabilities":     task.FrameworkSnapshot.Capabilities,
			"project": map[string]any{
				"name":       proj.Name,
				"repository": nullableString(proj.Repository),
				"branch":     nullableString(task.Branch),
			},
			"params":        nonNilAnyMap(task.Params),
			"retry_targets": nonNilRetryTargets(task.RetryTargets),
		},
	}

	if dispatchMode == "batch_worker" {
		req["batch_config"] = map[string]any{
			"max_batch_size":              batchCfg.MaxBatchSize,
			"lease_seconds":               batchCfg.LeaseSeconds,
			"heartbeat_interval_seconds":  batchCfg.HeartbeatIntervalSeconds,
			"active_case_stall_seconds":   batchCfg.ActiveCaseStallSeconds,
			"between_cases_stall_seconds": batchCfg.BetweenCasesStallSeconds,
			"batch_timeout_seconds":       batchCfg.BatchTimeoutSeconds,
			"continue_on_batch_failure":   continueOnFail,
			"fatal_exit_codes":            nonNilInts(batchCfg.FatalExitCodes),
			"max_collect_wait_seconds":    batchCfg.MaxCollectWaitSeconds,
		}
	}
	return req
}

func (d *Dispatcher) withResolvedGitCredential(ctx context.Context, proj domain.Project, cmds *ResolvedCommands) domain.Project {
	if d.credentials == nil || strings.TrimSpace(proj.Repository) == "" {
		return proj
	}
	user, secret, ok := d.credentials.ResolveForProject(ctx, proj)
	if !ok || secret == "" {
		return proj
	}
	cloned := proj
	cloned.Repository = InjectCredentialsIntoRepoURL(proj.Repository, user, secret)
	if cmds.Env == nil {
		cmds.Env = map[string]string{}
	}
	if user != "" {
		cmds.Env["TESTX_GIT_USERNAME"] = user
	}
	return cloned
}

func isMachineEligible(m domain.Machine, proj domain.Project, task domain.Task, busy map[string]bool) bool {
	if m.AgentStatus != "online" || m.ExecutionStatus != "idle" || busy[m.MachineCode] {
		return false
	}
	// 关机途中或已关机的超融合托管机不得抢占新任务，防止与优雅关机竞态。
	if m.IsHCIManaged() && (m.HCIPowerState == domain.HCIPowerStopping || m.HCIPowerState == domain.HCIPowerStopped) {
		return false
	}
	if reqScreen, ok := task.Params["require_screen"].(bool); ok && reqScreen && !m.ScreenAvailable {
		return false
	}
	if len(proj.MachineCodes) > 0 {
		matched := false
		for _, code := range proj.MachineCodes {
			if code == m.MachineCode {
				matched = true
				break
			}
		}
		if !matched {
			return false
		}
	}
	if len(task.TargetOSTypes) > 0 {
		matched := false
		for _, osTarget := range task.TargetOSTypes {
			if strings.EqualFold(strings.TrimSpace(osTarget), strings.TrimSpace(m.OSType)) {
				matched = true
				break
			}
		}
		if !matched {
			return false
		}
	}
	return true
}

func isAllocationActive(status string) bool {
	switch status {
	case "allocated", "preparing", "running", "releasing":
		return true
	default:
		return false
	}
}

func nullableString(v string) any {
	if strings.TrimSpace(v) == "" {
		return nil
	}
	return strings.TrimSpace(v)
}

func nonNilStringMap(m map[string]string) map[string]string {
	if m == nil {
		return map[string]string{}
	}
	return m
}

func cloneStringMap(m map[string]string) map[string]string {
	if len(m) == 0 {
		return nil
	}
	out := make(map[string]string, len(m))
	for k, v := range m {
		k = strings.TrimSpace(k)
		if k == "" {
			continue
		}
		out[k] = v
	}
	if len(out) == 0 {
		return nil
	}
	return out
}

func mergeStringMaps(base, override map[string]string) map[string]string {
	if len(base) == 0 && len(override) == 0 {
		return nil
	}
	out := make(map[string]string, len(base)+len(override))
	for k, v := range base {
		out[k] = v
	}
	for k, v := range override {
		out[k] = v
	}
	return out
}

func nonNilAnyMap(m map[string]any) map[string]any {
	if m == nil {
		return map[string]any{}
	}
	return m
}

func nonNilRetryTargets(items []domain.RetryTarget) []domain.RetryTarget {
	if items == nil {
		return []domain.RetryTarget{}
	}
	return items
}

func nonNilInts(items []int) []int {
	if items == nil {
		return []int{}
	}
	return items
}
