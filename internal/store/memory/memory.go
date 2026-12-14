package memory

import (
	"context"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/google/uuid"

	"testx/internal/domain"
	"testx/internal/store"
)

type storedShard struct {
	meta    domain.ShardMeta
	payload []byte
}

// Store 提供线程安全的内存存储实现，含平台原生 xrun 用例队列、租约过期回收与自适应批次衰减逻辑。
type Store struct {
	mu          sync.RWMutex
	frameworks  map[string]domain.Framework
	projects    map[string]domain.Project
	machines    map[string]domain.Machine
	tasks       map[string]domain.Task
	cases       map[string]map[string]domain.CaseResult // task_id -> case_id -> CaseResult
	caseOrder   map[string][]string                     // task_id -> ordered case_ids
	allocations map[string]domain.Allocation
	shards      map[string]map[string]storedShard // task_id -> shard_id -> shard
	tokens      map[string]domain.RunToken        // token_hash -> RunToken
	logMaxSeq      map[string]int64                       // session_id -> max_seq
	logsByTask     map[string][]domain.LogBatch           // task_id -> batches
	gitCredentials map[string]domain.GitCredential        // id -> GitCredential
	webhooks       map[string]domain.NotificationWebhook  // id -> NotificationWebhook
	templates       map[string]domain.TaskTemplate    // id -> TaskTemplate
	failureAnalyses map[string]domain.FailureAnalysis // task_id -> FailureAnalysis
	rbacUsers       map[string]domain.User            // id -> User
	rbacRoles       map[string]domain.Role            // id -> Role
	rbacAPIs        map[string]domain.APIRoute        // "METHOD path" -> APIRoute
	casbinRules     []domain.CasbinRule
	favorites       map[string]map[string]time.Time   // user_id -> machine_code -> created_at
	hciClusters     map[string]domain.HCICluster      // id -> HCICluster
	hciPowerOps     map[string]domain.HCIPowerOperation // id -> HCIPowerOperation
	systemAlerts    map[string]domain.SystemAlert     // id -> SystemAlert
}

func New() *Store {
	return &Store{
		frameworks:      make(map[string]domain.Framework),
		projects:        make(map[string]domain.Project),
		machines:        make(map[string]domain.Machine),
		tasks:           make(map[string]domain.Task),
		cases:           make(map[string]map[string]domain.CaseResult),
		caseOrder:       make(map[string][]string),
		allocations:     make(map[string]domain.Allocation),
		shards:          make(map[string]map[string]storedShard),
		tokens:          make(map[string]domain.RunToken),
		logMaxSeq:       make(map[string]int64),
		logsByTask:      make(map[string][]domain.LogBatch),
		gitCredentials:  make(map[string]domain.GitCredential),
		webhooks:        make(map[string]domain.NotificationWebhook),
		templates:       make(map[string]domain.TaskTemplate),
		failureAnalyses: make(map[string]domain.FailureAnalysis),
		rbacUsers:       make(map[string]domain.User),
		rbacRoles:       make(map[string]domain.Role),
		rbacAPIs:        make(map[string]domain.APIRoute),
		casbinRules:     make([]domain.CasbinRule, 0),
		favorites:       make(map[string]map[string]time.Time),
		hciClusters:     make(map[string]domain.HCICluster),
		hciPowerOps:     make(map[string]domain.HCIPowerOperation),
		systemAlerts:    make(map[string]domain.SystemAlert),
	}
}

func keyLower(v string) string {
	return strings.ToLower(strings.TrimSpace(v))
}

func (s *Store) CreateFramework(_ context.Context, fw domain.Framework) (domain.Framework, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	k := keyLower(fw.Name)
	if _, exists := s.frameworks[k]; exists {
		return domain.Framework{}, store.ErrConflict
	}
	fw.Name = k
	now := time.Now().UTC()
	fw.CreatedAt = now
	fw.UpdatedAt = now
	s.frameworks[k] = fw
	return fw, nil
}

func (s *Store) UpdateFramework(_ context.Context, fw domain.Framework) (domain.Framework, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	k := keyLower(fw.Name)
	existing, exists := s.frameworks[k]
	if !exists {
		return domain.Framework{}, store.ErrNotFound
	}
	fw.Name = k
	fw.CreatedAt = existing.CreatedAt
	fw.UpdatedAt = time.Now().UTC()
	s.frameworks[k] = fw
	return fw, nil
}

func (s *Store) GetFramework(_ context.Context, name string) (domain.Framework, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	fw, exists := s.frameworks[keyLower(name)]
	if !exists {
		return domain.Framework{}, store.ErrNotFound
	}
	return fw, nil
}

func (s *Store) ListFrameworks(_ context.Context) ([]domain.Framework, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	out := make([]domain.Framework, 0, len(s.frameworks))
	for _, fw := range s.frameworks {
		out = append(out, fw)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Name < out[j].Name })
	return out, nil
}

func (s *Store) DeleteFramework(_ context.Context, name string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	k := keyLower(name)
	if _, exists := s.frameworks[k]; !exists {
		return store.ErrNotFound
	}
	delete(s.frameworks, k)
	return nil
}

func (s *Store) CreateProject(_ context.Context, proj domain.Project) (domain.Project, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, existing := range s.projects {
		if strings.EqualFold(existing.Name, proj.Name) {
			return domain.Project{}, store.ErrConflict
		}
	}
	now := time.Now().UTC()
	proj.CreatedAt = now
	proj.UpdatedAt = now
	s.projects[proj.ID] = proj
	return proj, nil
}

func (s *Store) GetProject(_ context.Context, id string) (domain.Project, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	proj, exists := s.projects[id]
	if !exists {
		return domain.Project{}, store.ErrNotFound
	}
	return proj, nil
}

func (s *Store) ListProjects(_ context.Context) ([]domain.Project, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	out := make([]domain.Project, 0, len(s.projects))
	for _, p := range s.projects {
		out = append(out, p)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Name < out[j].Name })
	return out, nil
}

func (s *Store) UpsertMachine(_ context.Context, m domain.Machine) (domain.Machine, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	m.UpdatedAt = time.Now().UTC()
	m.HCIPowerPolicy = m.EffectiveHCIPowerPolicy()
	if strings.TrimSpace(m.HCIPowerState) == "" {
		m.HCIPowerState = domain.HCIPowerUnknown
	}
	s.machines[m.MachineCode] = m
	return m, nil
}

func (s *Store) GetMachine(_ context.Context, machineCode string) (domain.Machine, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	m, exists := s.machines[machineCode]
	if !exists {
		return domain.Machine{}, store.ErrNotFound
	}
	return m, nil
}

func (s *Store) ListMachines(_ context.Context) ([]domain.Machine, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	out := make([]domain.Machine, 0, len(s.machines))
	for _, m := range s.machines {
		out = append(out, m)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].MachineCode < out[j].MachineCode })
	return out, nil
}

func (s *Store) CreateAllocation(_ context.Context, alloc domain.Allocation) (domain.Allocation, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.allocations[alloc.ID] = alloc
	return alloc, nil
}

func (s *Store) GetAllocation(_ context.Context, id string) (domain.Allocation, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	alloc, exists := s.allocations[id]
	if !exists {
		return domain.Allocation{}, store.ErrNotFound
	}
	return alloc, nil
}

func (s *Store) UpdateAllocation(_ context.Context, alloc domain.Allocation) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, exists := s.allocations[alloc.ID]; !exists {
		return store.ErrNotFound
	}
	s.allocations[alloc.ID] = alloc
	return nil
}

func (s *Store) ListAllocationsByTask(_ context.Context, taskID string) ([]domain.Allocation, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	var out []domain.Allocation
	for _, alloc := range s.allocations {
		if alloc.TaskID == taskID {
			out = append(out, alloc)
		}
	}
	sort.Slice(out, func(i, j int) bool { return out[i].AllocatedAt.Before(out[j].AllocatedAt) })
	return out, nil
}

func (s *Store) ListActiveAllocations(_ context.Context) ([]domain.Allocation, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	var out []domain.Allocation
	for _, alloc := range s.allocations {
		switch alloc.Status {
		case "allocated", "preparing", "running", "releasing":
			out = append(out, alloc)
		}
	}
	return out, nil
}

func (s *Store) CreateTask(_ context.Context, task domain.Task) (domain.Task, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	now := time.Now().UTC()
	task.CreatedAt = now
	task.UpdatedAt = now
	s.tasks[task.ID] = task
	return task, nil
}

func (s *Store) GetTask(_ context.Context, id string) (domain.Task, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	t, exists := s.tasks[id]
	if !exists {
		return domain.Task{}, store.ErrNotFound
	}
	return t, nil
}

func (s *Store) UpdateTask(_ context.Context, task domain.Task) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, exists := s.tasks[task.ID]; !exists {
		return store.ErrNotFound
	}
	task.UpdatedAt = time.Now().UTC()
	s.tasks[task.ID] = task
	return nil
}

func (s *Store) DeleteTask(_ context.Context, id string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, exists := s.tasks[id]; !exists {
		return store.ErrNotFound
	}
	delete(s.tasks, id)
	delete(s.cases, id)
	delete(s.caseOrder, id)
	delete(s.shards, id)
	delete(s.logsByTask, id)
	delete(s.failureAnalyses, id)
	for aid, alloc := range s.allocations {
		if alloc.TaskID == id {
			delete(s.allocations, aid)
		}
	}
	for hash, tok := range s.tokens {
		if tok.TaskID == id {
			delete(s.tokens, hash)
		}
	}
	return nil
}

func (s *Store) ListTasks(_ context.Context) ([]domain.Task, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	out := make([]domain.Task, 0, len(s.tasks))
	for _, t := range s.tasks {
		out = append(out, t)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].CreatedAt.After(out[j].CreatedAt) })
	return out, nil
}

func (s *Store) ListTasksByTemplate(_ context.Context, templateID string) ([]domain.Task, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	out := make([]domain.Task, 0)
	for _, t := range s.tasks {
		if t.TemplateID == templateID {
			out = append(out, t)
		}
	}
	sort.Slice(out, func(i, j int) bool { return out[i].CreatedAt.After(out[j].CreatedAt) })
	return out, nil
}

func (s *Store) RegisterCases(_ context.Context, taskID string, items []domain.CaseResult, isFinal bool) (int, int, string, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	task, exists := s.tasks[taskID]
	if !exists {
		return 0, 0, "", store.ErrNotFound
	}
	bucket, ok := s.cases[taskID]
	if !ok {
		bucket = make(map[string]domain.CaseResult)
		s.cases[taskID] = bucket
	}

	now := time.Now().UTC()
	registered := 0
	for _, item := range items {
		if _, exists := bucket[item.CaseID]; exists {
			continue
		}
		item.TaskID = taskID
		item.Status = "pending"
		item.UpdatedAt = now
		bucket[item.CaseID] = item
		s.caseOrder[taskID] = append(s.caseOrder[taskID], item.CaseID)
		registered++
	}

	total := len(bucket)
	task.TotalCases = total
	if isFinal {
		if total == 0 {
			task.QueueState = "empty"
		} else {
			task.QueueState = "ready"
		}
	} else if task.QueueState == "" || task.QueueState == "none" {
		task.QueueState = "collecting"
	}
	task.UpdatedAt = now
	s.tasks[taskID] = task
	return registered, total, task.QueueState, nil
}

func (s *Store) ClaimBatch(_ context.Context, taskID, allocationID, machineCode string, maxBatchSize int, leaseTTL time.Duration) (domain.BatchClaimResult, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	task, exists := s.tasks[taskID]
	if !exists {
		return domain.BatchClaimResult{}, store.ErrNotFound
	}
	if task.QueueState == "collecting" {
		return domain.BatchClaimResult{
			TaskID:       taskID,
			State:        "collecting",
			RetryAfterMS: 1000,
		}, nil
	}
	if task.QueueState == "empty" || domain.IsTerminalTaskStatus(task.Status) {
		return domain.BatchClaimResult{
			TaskID: taskID,
			State:  "exhausted",
		}, nil
	}

	now := time.Now().UTC()
	bucket := s.cases[taskID]
	order := s.caseOrder[taskID]

	// 1. 先回收已超时未续期的租约（包含 leased-pending 与 running），实现零单点故障重排。
	pendingIDs := make([]string, 0)
	for _, cid := range order {
		c := bucket[cid]
		if c.LeaseBatchID != "" && c.LeaseExpiresAt != nil && now.After(*c.LeaseExpiresAt) && domain.CaseStatusRank(c.Status) < 2 {
			c.Status = "pending"
			c.LeaseBatchID = ""
			c.LeaseAllocationID = ""
			c.LeaseClaimedAt = nil
			c.LeaseExpiresAt = nil
			c.UpdatedAt = now
			bucket[cid] = c
		}
		if c.Status == "pending" && c.LeaseBatchID == "" {
			pendingIDs = append(pendingIDs, cid)
		}
	}

	if len(pendingIDs) == 0 {
		return domain.BatchClaimResult{
			TaskID:           taskID,
			State:            "exhausted",
			RemainingPending: 0,
		}, nil
	}

	// 2. 自适应尾部批次衰减：接近尾声时缩小单批大小，防止最后一台机长尾拖尾。
	limit := maxBatchSize
	if limit <= 0 {
		limit = 10
	}
	parallel := task.Parallelism
	if parallel < 1 {
		parallel = 1
	}
	if parallel > 1 && len(pendingIDs) < limit*parallel {
		adaptive := (len(pendingIDs) + parallel - 1) / parallel
		if adaptive < limit {
			limit = adaptive
		}
	}
	if limit < 1 {
		limit = 1
	}
	if limit > len(pendingIDs) {
		limit = len(pendingIDs)
	}

	batchID := uuid.NewString()
	expiresAt := now.Add(leaseTTL)
	claimed := make([]domain.ClaimedCaseItem, 0, limit)
	for _, cid := range pendingIDs[:limit] {
		c := bucket[cid]
		// 保持 status="pending"（仅绑定租约）；只有当框架实际进入用例上报 running 时才置为 running，
		// 以便进程崩溃/看门狗强杀后精准定位罪魁祸首并无损续跑其余未开始用例。
		c.LeaseBatchID = batchID
		c.LeaseAllocationID = allocationID
		c.LeaseClaimedAt = &now
		c.LeaseExpiresAt = &expiresAt
		c.Attempt++
		c.MachineCode = machineCode
		c.UpdatedAt = now
		bucket[cid] = c
		claimed = append(claimed, domain.ClaimedCaseItem{
			CaseID:      c.CaseID,
			CaseKey:     c.CaseKey,
			DisplayName: c.DisplayName,
			Attempt:     c.Attempt,
		})
	}

	if task.Status == "queued" || task.Status == "preparing" || task.Status == "collecting" {
		task.Status = "running"
		if task.StartedAt == nil {
			task.StartedAt = &now
		}
		task.UpdatedAt = now
		s.tasks[taskID] = task
	}

	return domain.BatchClaimResult{
		TaskID:           taskID,
		State:            "claimed",
		BatchID:          batchID,
		LeaseExpiresAt:   &expiresAt,
		Cases:            claimed,
		RemainingPending: len(pendingIDs) - len(claimed),
	}, nil
}

func (s *Store) HeartbeatBatch(_ context.Context, taskID, batchID, allocationID string, extendTTL time.Duration, watchdog domain.BatchWatchdogLimits) (domain.BatchHeartbeatResult, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	task, exists := s.tasks[taskID]
	if !exists {
		return domain.BatchHeartbeatResult{}, store.ErrNotFound
	}
	if domain.IsTerminalTaskStatus(task.Status) {
		return domain.BatchHeartbeatResult{
			BatchID:      batchID,
			Revoked:      true,
			RevokeReason: "task_terminal",
		}, nil
	}

	bucket := s.cases[taskID]
	order := s.caseOrder[taskID]
	now := time.Now().UTC()

	batchCases := make([]domain.CaseResult, 0)
	for _, cid := range order {
		c := bucket[cid]
		if c.LeaseBatchID != batchID {
			continue
		}
		if allocationID != "" && c.LeaseAllocationID != allocationID {
			return domain.BatchHeartbeatResult{
				BatchID:      batchID,
				Revoked:      true,
				RevokeReason: "allocation_mismatch",
			}, nil
		}
		batchCases = append(batchCases, c)
	}
	if len(batchCases) == 0 {
		return domain.BatchHeartbeatResult{
			BatchID:      batchID,
			Revoked:      true,
			RevokeReason: "batch_not_found",
		}, nil
	}

	if triggered, reason, message := domain.EvaluateBatchWatchdog(now, batchCases, watchdog); triggered {
		return domain.BatchHeartbeatResult{
			BatchID:       batchID,
			Revoked:       true,
			RevokeReason:  reason,
			RevokeMessage: message,
		}, nil
	}

	nextExpiry := now.Add(extendTTL)
	for _, c := range batchCases {
		if domain.CaseStatusRank(c.Status) < 2 {
			c.LeaseExpiresAt = &nextExpiry
			bucket[c.CaseID] = c
		}
	}
	return domain.BatchHeartbeatResult{
		BatchID:        batchID,
		LeaseExpiresAt: &nextExpiry,
		Revoked:        false,
	}, nil
}

func (s *Store) SettleBatch(_ context.Context, taskID, batchID string, in domain.BatchSettleInput) (domain.BatchSettleResult, []domain.CaseResult, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, exists := s.tasks[taskID]; !exists {
		return domain.BatchSettleResult{}, nil, store.ErrNotFound
	}
	bucket := s.cases[taskID]
	order := s.caseOrder[taskID]
	now := time.Now().UTC()

	batchCases := make([]domain.CaseResult, 0)
	for _, cid := range order {
		c := bucket[cid]
		if c.LeaseBatchID == batchID {
			batchCases = append(batchCases, c)
		}
	}

	completed, blameError, requeuePending := domain.SplitBatchForSettle(batchCases, in.ErrorType)

	errType := strings.TrimSpace(in.ErrorType)
	if errType == "" {
		errType = "worker_process_failed"
	}
	errMsg := strings.TrimSpace(in.ErrorMessage)
	if errMsg == "" {
		if in.ExitCode != nil {
			errMsg = "批次进程异常退出"
		} else {
			errMsg = "批次进程异常中断"
		}
	}

	for _, c := range completed {
		c.LeaseBatchID = ""
		c.LeaseAllocationID = ""
		c.LeaseClaimedAt = nil
		c.LeaseExpiresAt = nil
		bucket[c.CaseID] = c
	}
	for _, c := range blameError {
		c.Status = "error"
		c.ErrorType = errType
		c.ErrorMessage = errMsg
		c.CompletedAt = &now
		c.LeaseBatchID = ""
		c.LeaseAllocationID = ""
		c.LeaseClaimedAt = nil
		c.LeaseExpiresAt = nil
		c.UpdatedAt = now
		bucket[c.CaseID] = c
	}
	for _, c := range requeuePending {
		c.Status = "pending"
		c.LeaseBatchID = ""
		c.LeaseAllocationID = ""
		c.LeaseClaimedAt = nil
		c.LeaseExpiresAt = nil
		c.UpdatedAt = now
		bucket[c.CaseID] = c
	}

	all := make([]domain.CaseResult, 0, len(bucket))
	for _, c := range bucket {
		all = append(all, c)
	}
	return domain.BatchSettleResult{
		BatchID:        batchID,
		ErroredCases:   len(blameError),
		RequeuedCases:  len(requeuePending),
		CompletedCases: len(completed),
	}, all, nil
}

func (s *Store) ReleaseBatch(_ context.Context, taskID, batchID string, onlyUnfinished bool) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, exists := s.tasks[taskID]; !exists {
		return 0, store.ErrNotFound
	}
	bucket := s.cases[taskID]
	now := time.Now().UTC()
	requeued := 0
	for cid, c := range bucket {
		if c.LeaseBatchID != batchID {
			continue
		}
		if onlyUnfinished && domain.CaseStatusRank(c.Status) >= 2 {
			continue
		}
		c.Status = "pending"
		c.LeaseBatchID = ""
		c.LeaseAllocationID = ""
		c.LeaseExpiresAt = nil
		c.UpdatedAt = now
		bucket[cid] = c
		requeued++
	}
	return requeued, nil
}

func (s *Store) ReleaseAllocationBatches(_ context.Context, taskID, allocationID string) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, exists := s.tasks[taskID]; !exists {
		return 0, store.ErrNotFound
	}
	bucket := s.cases[taskID]
	now := time.Now().UTC()
	requeued := 0
	for cid, c := range bucket {
		if c.LeaseAllocationID != allocationID {
			continue
		}
		if domain.CaseStatusRank(c.Status) >= 2 {
			continue
		}
		c.Status = "pending"
		c.LeaseBatchID = ""
		c.LeaseAllocationID = ""
		c.LeaseExpiresAt = nil
		c.UpdatedAt = now
		bucket[cid] = c
		requeued++
	}
	return requeued, nil
}

func (s *Store) BatchUpsertCases(_ context.Context, taskID string, items []domain.CaseResult) (int, int, []domain.CaseResult, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, exists := s.tasks[taskID]; !exists {
		return 0, 0, nil, store.ErrNotFound
	}
	bucket, ok := s.cases[taskID]
	if !ok {
		bucket = make(map[string]domain.CaseResult)
		s.cases[taskID] = bucket
	}

	now := time.Now().UTC()
	upserted := 0
	ignored := 0
	for _, item := range items {
		existing, exists := bucket[item.CaseID]
		if exists && !domain.CanTransitionCaseStatus(existing.Status, item.Status) {
			ignored++
			continue
		}
		if !exists {
			s.caseOrder[taskID] = append(s.caseOrder[taskID], item.CaseID)
		} else {
			// 保留队列元数据（尝试次数、认领时间与批次关联），进入终态后释放租约有效期。
			if item.Attempt == 0 {
				item.Attempt = existing.Attempt
			}
			if item.LeaseBatchID == "" {
				item.LeaseBatchID = existing.LeaseBatchID
			}
			if item.LeaseAllocationID == "" {
				item.LeaseAllocationID = existing.LeaseAllocationID
			}
			if item.LeaseClaimedAt == nil {
				item.LeaseClaimedAt = existing.LeaseClaimedAt
			}
			if item.LeaseExpiresAt == nil {
				item.LeaseExpiresAt = existing.LeaseExpiresAt
			}
			if item.DisplayName == "" {
				item.DisplayName = existing.DisplayName
			}
		}
		if domain.CaseStatusRank(item.Status) >= 2 {
			item.LeaseExpiresAt = nil
		}
		item.TaskID = taskID
		item.UpdatedAt = now
		bucket[item.CaseID] = item
		upserted++
	}

	all := make([]domain.CaseResult, 0, len(bucket))
	for _, c := range bucket {
		all = append(all, c)
	}
	return upserted, ignored, all, nil
}

func (s *Store) ListCasesByTask(_ context.Context, taskID string) ([]domain.CaseResult, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	bucket := s.cases[taskID]
	out := make([]domain.CaseResult, 0, len(bucket))
	for _, c := range bucket {
		out = append(out, c)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].CaseKey < out[j].CaseKey })
	return out, nil
}

func (s *Store) SaveShard(_ context.Context, meta domain.ShardMeta, payload []byte) (domain.ShardMeta, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, exists := s.tasks[meta.TaskID]; !exists {
		return domain.ShardMeta{}, store.ErrNotFound
	}
	bucket, ok := s.shards[meta.TaskID]
	if !ok {
		bucket = make(map[string]storedShard)
		s.shards[meta.TaskID] = bucket
	}
	cp := make([]byte, len(payload))
	copy(cp, payload)
	meta.SizeBytes = int64(len(cp))
	meta.CreatedAt = time.Now().UTC()
	bucket[meta.ShardID] = storedShard{meta: meta, payload: cp}
	return meta, nil
}

func (s *Store) ListShards(_ context.Context, taskID, kind string) ([]domain.ShardMeta, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	bucket := s.shards[taskID]
	out := make([]domain.ShardMeta, 0, len(bucket))
	for _, item := range bucket {
		if kind != "" && !strings.EqualFold(item.meta.Kind, kind) {
			continue
		}
		out = append(out, item.meta)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].CreatedAt.Before(out[j].CreatedAt) })
	return out, nil
}

func (s *Store) GetShard(_ context.Context, taskID, shardID string) (domain.ShardMeta, []byte, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	bucket, ok := s.shards[taskID]
	if !ok {
		return domain.ShardMeta{}, nil, store.ErrNotFound
	}
	item, ok := bucket[shardID]
	if !ok {
		return domain.ShardMeta{}, nil, store.ErrNotFound
	}
	cp := make([]byte, len(item.payload))
	copy(cp, item.payload)
	return item.meta, cp, nil
}

func (s *Store) CreateRunToken(_ context.Context, tok domain.RunToken) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.tokens[tok.TokenHash] = tok
	return nil
}

func (s *Store) GetRunTokenByHash(_ context.Context, tokenHash string) (domain.RunToken, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	tok, exists := s.tokens[tokenHash]
	if !exists {
		return domain.RunToken{}, store.ErrNotFound
	}
	return tok, nil
}

func (s *Store) RevokeRunTokensByTask(_ context.Context, taskID, reason string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	now := time.Now().UTC()
	for hash, tok := range s.tokens {
		if tok.TaskID == taskID && tok.RevokedAt == nil {
			tok.RevokedAt = &now
			tok.RevokeReason = reason
			s.tokens[hash] = tok
		}
	}
	return nil
}

func (s *Store) RevokeRunTokensByAllocation(_ context.Context, allocationID, reason string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	now := time.Now().UTC()
	for hash, tok := range s.tokens {
		if tok.AllocationID == allocationID && tok.RevokedAt == nil {
			tok.RevokedAt = &now
			tok.RevokeReason = reason
			s.tokens[hash] = tok
		}
	}
	return nil
}

func (s *Store) AppendLogBatch(_ context.Context, batch domain.LogBatch) (int64, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	maxSeq := s.logMaxSeq[batch.SessionID]
	for _, item := range batch.Items {
		if item.Sequence > maxSeq {
			maxSeq = item.Sequence
		}
	}
	s.logMaxSeq[batch.SessionID] = maxSeq
	s.logsByTask[batch.TaskID] = append(s.logsByTask[batch.TaskID], batch)
	return maxSeq, nil
}

func (s *Store) ListLogsByTask(_ context.Context, taskID string) ([]domain.LogBatch, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	batches := s.logsByTask[taskID]
	out := make([]domain.LogBatch, len(batches))
	copy(out, batches)
	return out, nil
}
