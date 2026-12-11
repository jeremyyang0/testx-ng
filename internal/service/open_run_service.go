package service

import (
	"context"
	"crypto/sha1"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"math"
	"strings"
	"time"

	"github.com/google/uuid"

	"testx/internal/domain"
	"testx/internal/store"
)

var (
	ErrForbiddenRole      = errors.New("当前 run_token 角色无权调用此接口")
	ErrCapabilityDisabled = errors.New("当前框架未启用该可选能力")
	ErrTaskAlreadyClosed  = errors.New("任务已进入终态")
	ErrInvalidReportURL   = errors.New("result_url 必须为 http:// 或 https:// 协议")
)

// OpenRunService 处理所有来自测试框架与 PZAgent 认领循环的 Open Run Protocol v1.1.0 接口。
type OpenRunService struct {
	repo       store.Store
	tokens     *TokenService
	dispatcher *Dispatcher
	notifier   *NotifierService
	reports    ReportStorage
}

func NewOpenRunService(repo store.Store, tokens *TokenService) *OpenRunService {
	return &OpenRunService{repo: repo, tokens: tokens}
}

func (s *OpenRunService) SetDispatcher(d *Dispatcher) {
	s.dispatcher = d
}

func (s *OpenRunService) SetNotifier(n *NotifierService) {
	s.notifier = n
}

func (s *OpenRunService) SetReportStorage(r ReportStorage) {
	s.reports = r
}

// UploadReportArchive 接收框架或 aggregator 上传的 HTML 报告压缩包并托管至 `/reports/{task_id}/`。
func (s *OpenRunService) UploadReportArchive(ctx context.Context, tok domain.RunToken, zipBytes []byte) (string, int, error) {
	meta, err := s.UploadReportArchiveWithOptions(ctx, tok, zipBytes, ReportUploadOptions{ReportType: "allure"})
	if err != nil {
		return "", 0, err
	}
	return meta.EntryURL, meta.FileCount, nil
}

// UploadReportArchiveWithOptions 支持指定 report_type（默认 allure，预留 playwright/html/custom 等多类型静态报告）与入口文件。
func (s *OpenRunService) UploadReportArchiveWithOptions(ctx context.Context, tok domain.RunToken, zipBytes []byte, opts ReportUploadOptions) (ReportArchiveMeta, error) {
	if !isTaskFinalizerRole(tok.Role) {
		return ReportArchiveMeta{}, ErrForbiddenRole
	}
	if s.reports == nil {
		return ReportArchiveMeta{}, errors.New("平台未启用报告托管存储")
	}
	task, err := s.repo.GetTask(ctx, tok.TaskID)
	if err != nil {
		return ReportArchiveMeta{}, err
	}
	if !task.FrameworkSnapshot.Capabilities.ReportLink {
		return ReportArchiveMeta{}, ErrCapabilityDisabled
	}
	meta, err := s.reports.SaveReportArchiveWithOptions(task.ID, zipBytes, opts)
	if err != nil {
		return ReportArchiveMeta{}, err
	}
	task.ResultURL = meta.EntryURL
	if err := s.repo.UpdateTask(ctx, task); err != nil {
		return ReportArchiveMeta{}, err
	}
	return meta, nil
}

func (s *OpenRunService) notifyDispatcher() {
	if s.dispatcher != nil {
		s.dispatcher.Notify()
	}
}

type StatusUpdateInput struct {
	Status    string
	Phase     string
	Progress  *int
	Summary   string
	ResultURL string
}

type RunAck struct {
	TaskID        string `json:"task_id"`
	Status        string `json:"status"`
	Accepted      bool   `json:"accepted"`
	IgnoredReason string `json:"ignored_reason,omitempty"`
}

func (s *OpenRunService) UpdateStatus(ctx context.Context, tok domain.RunToken, in StatusUpdateInput) (RunAck, error) {
	if !isStatusWriterRole(tok.Role) {
		return RunAck{}, ErrForbiddenRole
	}
	task, err := s.repo.GetTask(ctx, tok.TaskID)
	if err != nil {
		return RunAck{}, err
	}
	if domain.IsTerminalTaskStatus(task.Status) {
		return RunAck{}, ErrTaskAlreadyClosed
	}

	if in.ResultURL != "" {
		if !task.FrameworkSnapshot.Capabilities.ReportLink {
			return RunAck{}, ErrCapabilityDisabled
		}
		if !isSafeHTTPURL(in.ResultURL) {
			return RunAck{}, ErrInvalidReportURL
		}
		task.ResultURL = strings.TrimSpace(in.ResultURL)
	}

	if in.Status != "" {
		if (in.Status == "running" || in.Status == "collecting") && task.StartedAt == nil {
			now := time.Now().UTC()
			task.StartedAt = &now
		}
		task.Status = in.Status
	}
	if in.Progress != nil {
		p := *in.Progress
		if p < 0 {
			p = 0
		} else if p > 100 {
			p = 100
		}
		task.Progress = p
	}
	if strings.TrimSpace(in.Summary) != "" {
		task.Summary = strings.TrimSpace(in.Summary)
	}

	if err := s.repo.UpdateTask(ctx, task); err != nil {
		return RunAck{}, err
	}
	return RunAck{TaskID: task.ID, Status: task.Status, Accepted: true}, nil
}

type FinishInput struct {
	Status       string
	Result       string
	Summary      string
	ErrorMessage string
	ResultURL    string
}

func (s *OpenRunService) FinishRun(ctx context.Context, tok domain.RunToken, in FinishInput) (RunAck, error) {
	if !isTaskFinalizerRole(tok.Role) {
		return RunAck{}, ErrForbiddenRole
	}
	task, err := s.repo.GetTask(ctx, tok.TaskID)
	if err != nil {
		return RunAck{}, err
	}
	if domain.IsTerminalTaskStatus(task.Status) {
		return RunAck{
			TaskID:        task.ID,
			Status:        task.Status,
			Accepted:      false,
			IgnoredReason: "task_already_terminal",
		}, nil
	}

	if in.ResultURL != "" {
		if !task.FrameworkSnapshot.Capabilities.ReportLink {
			return RunAck{}, ErrCapabilityDisabled
		}
		if !isSafeHTTPURL(in.ResultURL) {
			return RunAck{}, ErrInvalidReportURL
		}
		task.ResultURL = strings.TrimSpace(in.ResultURL)
	}

	now := time.Now().UTC()
	task.Status = in.Status
	task.FrameworkFinalized = true
	task.CompletedAt = &now
	if strings.TrimSpace(in.Summary) != "" {
		task.Summary = strings.TrimSpace(in.Summary)
	}
	if strings.TrimSpace(in.ErrorMessage) != "" {
		task.ErrorMessage = strings.TrimSpace(in.ErrorMessage)
	}

	if strings.TrimSpace(in.Result) != "" {
		task.Result = strings.TrimSpace(in.Result)
	} else if task.FrameworkSnapshot.Capabilities.CaseResults {
		if task.FailedCases > 0 || task.ErrorCases > 0 || in.Status == "failed" || in.Status == "error" {
			task.Result = "failed"
		} else {
			task.Result = "passed"
		}
	} else if in.Status == "completed" {
		task.Result = "passed"
	} else {
		task.Result = in.Status
	}
	if task.Status == "completed" && task.Progress < 100 {
		task.Progress = 100
	}

	if err := s.repo.UpdateTask(ctx, task); err != nil {
		return RunAck{}, err
	}
	_ = s.tokens.RevokeTask(ctx, task.ID, "task_terminal")
	if s.notifier != nil {
		s.notifier.NotifyTaskTerminal(ctx, task)
	}
	return RunAck{TaskID: task.ID, Status: task.Status, Accepted: true}, nil
}

// --- 平台原生 xrun（CaseQueue） ---

type CaseRegisterOutput struct {
	TaskID     string `json:"task_id"`
	Registered int    `json:"registered"`
	TotalCases int    `json:"total_cases"`
	QueueState string `json:"queue_state"`
}

func (s *OpenRunService) RegisterCases(ctx context.Context, tok domain.RunToken, items []domain.CaseResult, isFinal bool) (CaseRegisterOutput, error) {
	if !isCollectorRole(tok.Role) {
		return CaseRegisterOutput{}, ErrForbiddenRole
	}
	task, err := s.repo.GetTask(ctx, tok.TaskID)
	if err != nil {
		return CaseRegisterOutput{}, err
	}
	if !task.FrameworkSnapshot.Capabilities.CaseResults {
		return CaseRegisterOutput{}, ErrCapabilityDisabled
	}
	if domain.IsTerminalTaskStatus(task.Status) {
		return CaseRegisterOutput{}, ErrTaskAlreadyClosed
	}

	normalized := make([]domain.CaseResult, 0, len(items))
	for _, item := range items {
		item.CaseKey = strings.TrimSpace(item.CaseKey)
		if item.CaseID == "" {
			item.CaseID = deriveCaseID(item.CaseKey)
		}
		item.Status = "pending"
		normalized = append(normalized, item)
	}

	registered, total, queueState, err := s.repo.RegisterCases(ctx, task.ID, normalized, isFinal)
	if err != nil {
		return CaseRegisterOutput{}, err
	}
	if isFinal {
		s.notifyDispatcher()
	}
	return CaseRegisterOutput{
		TaskID:     task.ID,
		Registered: registered,
		TotalCases: total,
		QueueState: queueState,
	}, nil
}

func (s *OpenRunService) ClaimBatch(ctx context.Context, tok domain.RunToken, maxBatchSize int, leaseSeconds int) (domain.BatchClaimResult, error) {
	if tok.Role != "worker" && tok.Role != "standalone" && tok.Role != "collector" {
		return domain.BatchClaimResult{}, ErrForbiddenRole
	}
	task, err := s.repo.GetTask(ctx, tok.TaskID)
	if err != nil {
		return domain.BatchClaimResult{}, err
	}
	if !task.FrameworkSnapshot.Capabilities.CaseQueueDistributed && !task.FrameworkSnapshot.Capabilities.CaseResults {
		return domain.BatchClaimResult{}, ErrCapabilityDisabled
	}
	if leaseSeconds <= 0 {
		leaseSeconds = 600
	}
	return s.repo.ClaimBatch(ctx, task.ID, tok.AllocationID, tok.MachineCode, maxBatchSize, time.Duration(leaseSeconds)*time.Second)
}

func (s *OpenRunService) HeartbeatBatch(ctx context.Context, tok domain.RunToken, batchID string, extendSeconds int, watchdog domain.BatchWatchdogLimits) (domain.BatchHeartbeatResult, error) {
	if extendSeconds <= 0 {
		extendSeconds = 600
	}
	return s.repo.HeartbeatBatch(ctx, tok.TaskID, batchID, tok.AllocationID, time.Duration(extendSeconds)*time.Second, watchdog)
}

func (s *OpenRunService) SettleBatch(ctx context.Context, tok domain.RunToken, batchID string, in domain.BatchSettleInput) (domain.BatchSettleResult, error) {
	task, err := s.repo.GetTask(ctx, tok.TaskID)
	if err != nil {
		return domain.BatchSettleResult{}, err
	}
	if domain.IsTerminalTaskStatus(task.Status) {
		return domain.BatchSettleResult{BatchID: batchID}, nil
	}

	res, allCases, err := s.repo.SettleBatch(ctx, task.ID, batchID, in)
	if err != nil {
		return domain.BatchSettleResult{}, err
	}

	// 重算任务级用例统计与进度
	var total, passed, failed, errored, skipped, terminal int
	total = len(allCases)
	for _, c := range allCases {
		switch c.Status {
		case "passed":
			passed++
			terminal++
		case "failed":
			failed++
			terminal++
		case "error":
			errored++
			terminal++
		case "skipped":
			skipped++
			terminal++
		case "cancelled":
			terminal++
		}
	}
	progress := 0
	if total > 0 {
		progress = int(math.Floor(float64(terminal) / float64(total) * 100.0))
	}
	task.TotalCases = total
	task.PassedCases = passed
	task.FailedCases = failed
	task.ErrorCases = errored
	task.SkippedCases = skipped
	task.Progress = progress
	if err := s.repo.UpdateTask(ctx, task); err != nil {
		return domain.BatchSettleResult{}, err
	}

	if (total > 0 && terminal == total) || res.RequeuedCases > 0 {
		s.notifyDispatcher()
	}
	return res, nil
}

type BatchReleaseOutput struct {
	BatchID       string `json:"batch_id"`
	RequeuedCases int    `json:"requeued_cases"`
}

func (s *OpenRunService) ReleaseBatch(ctx context.Context, tok domain.RunToken, batchID string, onlyUnfinished bool) (BatchReleaseOutput, error) {
	requeued, err := s.repo.ReleaseBatch(ctx, tok.TaskID, batchID, onlyUnfinished)
	if err != nil {
		return BatchReleaseOutput{}, err
	}
	return BatchReleaseOutput{
		BatchID:       batchID,
		RequeuedCases: requeued,
	}, nil
}

// --- 用例执行明细上报 ---

type CaseBatchOutput struct {
	TaskID       string `json:"task_id"`
	Upserted     int    `json:"upserted"`
	Ignored      int    `json:"ignored"`
	TotalCases   int    `json:"total_cases"`
	PassedCases  int    `json:"passed_cases"`
	FailedCases  int    `json:"failed_cases"`
	ErrorCases   int    `json:"error_cases"`
	SkippedCases int    `json:"skipped_cases"`
	Progress     int    `json:"progress"`
}

func (s *OpenRunService) BatchUpsertCases(ctx context.Context, tok domain.RunToken, batchID string, items []domain.CaseResult) (CaseBatchOutput, error) {
	task, err := s.repo.GetTask(ctx, tok.TaskID)
	if err != nil {
		return CaseBatchOutput{}, err
	}
	if !task.FrameworkSnapshot.Capabilities.CaseResults {
		return CaseBatchOutput{}, ErrCapabilityDisabled
	}
	if domain.IsTerminalTaskStatus(task.Status) {
		return CaseBatchOutput{}, ErrTaskAlreadyClosed
	}

	normalized := make([]domain.CaseResult, 0, len(items))
	for _, item := range items {
		item.CaseKey = strings.TrimSpace(item.CaseKey)
		if item.CaseID == "" {
			item.CaseID = deriveCaseID(item.CaseKey)
		}
		if item.MachineCode == "" {
			item.MachineCode = tok.MachineCode
		}
		if item.LeaseBatchID == "" && batchID != "" {
			item.LeaseBatchID = batchID
		}
		normalized = append(normalized, item)
	}

	upserted, ignored, allCases, err := s.repo.BatchUpsertCases(ctx, task.ID, normalized)
	if err != nil {
		return CaseBatchOutput{}, err
	}

	var total, passed, failed, errored, skipped, terminal int
	total = len(allCases)
	for _, c := range allCases {
		switch c.Status {
		case "passed":
			passed++
			terminal++
		case "failed":
			failed++
			terminal++
		case "error":
			errored++
			terminal++
		case "skipped":
			skipped++
			terminal++
		case "cancelled":
			terminal++
		}
	}

	progress := 0
	if total > 0 {
		progress = int(math.Floor(float64(terminal) / float64(total) * 100.0))
	}

	task.TotalCases = total
	task.PassedCases = passed
	task.FailedCases = failed
	task.ErrorCases = errored
	task.SkippedCases = skipped
	task.Progress = progress
	if task.Status == "queued" || task.Status == "preparing" || task.Status == "collecting" {
		now := time.Now().UTC()
		task.Status = "running"
		if task.StartedAt == nil {
			task.StartedAt = &now
		}
	}
	if err := s.repo.UpdateTask(ctx, task); err != nil {
		return CaseBatchOutput{}, err
	}

	if total > 0 && terminal == total {
		s.notifyDispatcher()
	}
	return CaseBatchOutput{
		TaskID:       task.ID,
		Upserted:     upserted,
		Ignored:      ignored,
		TotalCases:   total,
		PassedCases:  passed,
		FailedCases:  failed,
		ErrorCases:   errored,
		SkippedCases: skipped,
		Progress:     progress,
	}, nil
}

// --- 多机分片产物上传与聚合下载 ---

func (s *OpenRunService) SaveShard(ctx context.Context, tok domain.RunToken, kind, shardName, batchID string, payload []byte) (domain.ShardMeta, error) {
	task, err := s.repo.GetTask(ctx, tok.TaskID)
	if err != nil {
		return domain.ShardMeta{}, err
	}
	if !task.FrameworkSnapshot.Capabilities.ShardArtifacts {
		return domain.ShardMeta{}, ErrCapabilityDisabled
	}
	if domain.IsTerminalTaskStatus(task.Status) {
		return domain.ShardMeta{}, ErrTaskAlreadyClosed
	}

	shardID := uuid.NewString()
	sum := sha256.Sum256(payload)
	if strings.TrimSpace(shardName) == "" {
		shardName = fmt.Sprintf("%s-%s.bin", kind, shardID[:8])
	}
	meta := domain.ShardMeta{
		ShardID:      shardID,
		TaskID:       task.ID,
		BatchID:      strings.TrimSpace(batchID),
		MachineCode:  tok.MachineCode,
		Kind:         strings.TrimSpace(kind),
		ShardName:    strings.TrimSpace(shardName),
		SHA256:       hex.EncodeToString(sum[:]),
		DownloadPath: fmt.Sprintf("/api/v1/open/runs/%s/shards/%s/download", task.ID, shardID),
	}
	return s.repo.SaveShard(ctx, meta, payload)
}

func (s *OpenRunService) ListShards(ctx context.Context, tok domain.RunToken, kind string) ([]domain.ShardMeta, error) {
	task, err := s.repo.GetTask(ctx, tok.TaskID)
	if err != nil {
		return nil, err
	}
	if !task.FrameworkSnapshot.Capabilities.ShardArtifacts {
		return nil, ErrCapabilityDisabled
	}
	return s.repo.ListShards(ctx, task.ID, strings.TrimSpace(kind))
}

func (s *OpenRunService) GetShard(ctx context.Context, tok domain.RunToken, shardID string) (domain.ShardMeta, []byte, error) {
	task, err := s.repo.GetTask(ctx, tok.TaskID)
	if err != nil {
		return domain.ShardMeta{}, nil, err
	}
	if !task.FrameworkSnapshot.Capabilities.ShardArtifacts {
		return domain.ShardMeta{}, nil, ErrCapabilityDisabled
	}
	return s.repo.GetShard(ctx, task.ID, shardID)
}

// --- 自定义协调分布式（custom_coordinator 预留扩展） ---

func (s *OpenRunService) ReportCoordinator(ctx context.Context, tok domain.RunToken, info domain.CoordinatorInfo) (domain.CoordinatorInfo, error) {
	if tok.Role != "master" {
		return domain.CoordinatorInfo{}, ErrForbiddenRole
	}
	task, err := s.repo.GetTask(ctx, tok.TaskID)
	if err != nil {
		return domain.CoordinatorInfo{}, err
	}
	if !task.FrameworkSnapshot.Capabilities.CustomCoordinator {
		return domain.CoordinatorInfo{}, ErrCapabilityDisabled
	}
	if domain.IsTerminalTaskStatus(task.Status) {
		return domain.CoordinatorInfo{}, ErrTaskAlreadyClosed
	}

	now := time.Now().UTC()
	info.UpdatedAt = &now
	if info.RemainingWork != nil && *info.RemainingWork == 0 {
		info.AcceptMoreWorkers = false
	}
	task.CoordinatorInfo = info
	if err := s.repo.UpdateTask(ctx, task); err != nil {
		return domain.CoordinatorInfo{}, err
	}
	return info, nil
}

func (s *OpenRunService) GetCoordinator(ctx context.Context, tok domain.RunToken) (domain.CoordinatorInfo, error) {
	if tok.Role != "worker" && tok.Role != "master" {
		return domain.CoordinatorInfo{}, ErrForbiddenRole
	}
	task, err := s.repo.GetTask(ctx, tok.TaskID)
	if err != nil {
		return domain.CoordinatorInfo{}, err
	}
	if !task.FrameworkSnapshot.Capabilities.CustomCoordinator {
		return domain.CoordinatorInfo{}, ErrCapabilityDisabled
	}
	return task.CoordinatorInfo, nil
}

func (s *OpenRunService) ReportWorkerStatus(ctx context.Context, tok domain.RunToken, allocationID, status, reason string) (RunAck, error) {
	if tok.Role != "master" && (tok.Role != "worker" || tok.AllocationID != allocationID) {
		return RunAck{}, ErrForbiddenRole
	}
	alloc, err := s.repo.GetAllocation(ctx, allocationID)
	if err != nil {
		return RunAck{}, err
	}
	if alloc.TaskID != tok.TaskID {
		return RunAck{}, store.ErrNotFound
	}

	now := time.Now().UTC()
	switch status {
	case "registered":
		alloc.Status = "running"
		if alloc.JoinedAt == nil {
			alloc.JoinedAt = &now
		}
	case "failed":
		alloc.Status = "failed"
		alloc.FailureReason = reason
		alloc.ReleasedAt = &now
		_ = s.tokens.RevokeAllocation(ctx, allocationID, "worker_failed")
	case "released":
		alloc.Status = "released"
		alloc.ReleasedAt = &now
		_ = s.tokens.RevokeAllocation(ctx, allocationID, "worker_released")
	}

	if err := s.repo.UpdateAllocation(ctx, alloc); err != nil {
		return RunAck{}, err
	}
	return RunAck{TaskID: tok.TaskID, Status: alloc.Status, Accepted: true}, nil
}

func isStatusWriterRole(role string) bool {
	return role == "standalone" || role == "collector" || role == "aggregator" || role == "master" || role == "external"
}

func isTaskFinalizerRole(role string) bool {
	return role == "standalone" || role == "aggregator" || role == "master" || role == "external"
}

func isCollectorRole(role string) bool {
	return role == "collector" || role == "standalone" || role == "worker" || role == "master" || role == "external"
}

func isSafeHTTPURL(raw string) bool {
	lower := strings.ToLower(strings.TrimSpace(raw))
	return strings.HasPrefix(lower, "http://") || strings.HasPrefix(lower, "https://")
}

func deriveCaseID(caseKey string) string {
	sum := sha1.Sum([]byte(caseKey))
	return hex.EncodeToString(sum[:])[:24]
}
