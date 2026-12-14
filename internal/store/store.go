package store

import (
	"context"
	"errors"
	"time"

	"testx/internal/domain"
)

var (
	ErrNotFound = errors.New("resource not found")
	ErrConflict = errors.New("resource conflict")
)

// Store 定义核心领域仓储接口（对齐 OpenAPI v1.1.0 平台原生 xrun 队列与分片产物）。
type Store interface {
	// Frameworks
	CreateFramework(ctx context.Context, fw domain.Framework) (domain.Framework, error)
	UpdateFramework(ctx context.Context, fw domain.Framework) (domain.Framework, error)
	GetFramework(ctx context.Context, name string) (domain.Framework, error)
	ListFrameworks(ctx context.Context) ([]domain.Framework, error)
	DeleteFramework(ctx context.Context, name string) error

	// Projects
	CreateProject(ctx context.Context, proj domain.Project) (domain.Project, error)
	UpdateProject(ctx context.Context, proj domain.Project) (domain.Project, error)
	DeleteProject(ctx context.Context, id string) error
	GetProject(ctx context.Context, id string) (domain.Project, error)
	ListProjects(ctx context.Context) ([]domain.Project, error)

	// Machines & Allocations
	UpsertMachine(ctx context.Context, m domain.Machine) (domain.Machine, error)
	GetMachine(ctx context.Context, machineCode string) (domain.Machine, error)
	ListMachines(ctx context.Context) ([]domain.Machine, error)
	DeleteMachine(ctx context.Context, machineCode string) error
	SetMachineProjects(ctx context.Context, machineCode string, projectIDs []string) error
	ListMachineProjectMap(ctx context.Context) (map[string][]string, error)
	ListTasksByMachine(ctx context.Context, machineCode string, limit int) ([]domain.Task, error)

	// User Machine Favorites
	ListFavoriteMachineCodes(ctx context.Context, userID string) ([]string, error)
	AddFavoriteMachine(ctx context.Context, userID, machineCode string) error
	RemoveFavoriteMachine(ctx context.Context, userID, machineCode string) error

	// HCI Clusters & Power Operations
	CreateHCICluster(ctx context.Context, cluster domain.HCICluster) (domain.HCICluster, error)
	UpdateHCICluster(ctx context.Context, cluster domain.HCICluster) (domain.HCICluster, error)
	GetHCICluster(ctx context.Context, id string) (domain.HCICluster, error)
	ListHCIClusters(ctx context.Context) ([]domain.HCICluster, error)
	DeleteHCICluster(ctx context.Context, id string) error

	CreateHCIPowerOperation(ctx context.Context, op domain.HCIPowerOperation) (domain.HCIPowerOperation, error)
	UpdateHCIPowerOperation(ctx context.Context, op domain.HCIPowerOperation) error
	GetHCIPowerOperation(ctx context.Context, id string) (domain.HCIPowerOperation, error)
	ListHCIPowerOperations(ctx context.Context, clusterID string, limit int) ([]domain.HCIPowerOperation, error)
	ListActiveHCIPowerOperations(ctx context.Context) ([]domain.HCIPowerOperation, error)

	// System Alerts
	UpsertSystemAlert(ctx context.Context, alert domain.SystemAlert) (domain.SystemAlert, error)
	GetSystemAlert(ctx context.Context, id string) (domain.SystemAlert, error)
	ListSystemAlerts(ctx context.Context, status, source string, limit int) ([]domain.SystemAlert, error)
	ResolveSystemAlert(ctx context.Context, id, resolvedBy string) (domain.SystemAlert, error)
	ResolveSystemAlertsBatch(ctx context.Context, ids []string, resolvedBy string) (int, error)
	CountOpenSystemAlerts(ctx context.Context) (int, error)

	CreateAllocation(ctx context.Context, alloc domain.Allocation) (domain.Allocation, error)
	GetAllocation(ctx context.Context, id string) (domain.Allocation, error)
	UpdateAllocation(ctx context.Context, alloc domain.Allocation) error
	ListAllocationsByTask(ctx context.Context, taskID string) ([]domain.Allocation, error)
	ListActiveAllocations(ctx context.Context) ([]domain.Allocation, error)

	// Tasks, Cases & Platform-Native xrun Queue
	CreateTask(ctx context.Context, task domain.Task) (domain.Task, error)
	GetTask(ctx context.Context, id string) (domain.Task, error)
	UpdateTask(ctx context.Context, task domain.Task) error
	DeleteTask(ctx context.Context, id string) error
	ListTasks(ctx context.Context) ([]domain.Task, error)
	ListTasksByTemplate(ctx context.Context, templateID string) ([]domain.Task, error)

	RegisterCases(ctx context.Context, taskID string, items []domain.CaseResult, isFinal bool) (registered int, totalCases int, queueState string, err error)
	ClaimBatch(ctx context.Context, taskID, allocationID, machineCode string, maxBatchSize int, leaseTTL time.Duration) (domain.BatchClaimResult, error)
	HeartbeatBatch(ctx context.Context, taskID, batchID, allocationID string, extendTTL time.Duration, watchdog domain.BatchWatchdogLimits) (domain.BatchHeartbeatResult, error)
	SettleBatch(ctx context.Context, taskID, batchID string, in domain.BatchSettleInput) (domain.BatchSettleResult, []domain.CaseResult, error)
	ReleaseBatch(ctx context.Context, taskID, batchID string, onlyUnfinished bool) (requeued int, err error)
	ReleaseAllocationBatches(ctx context.Context, taskID, allocationID string) (requeued int, err error)

	BatchUpsertCases(ctx context.Context, taskID string, items []domain.CaseResult) (upserted int, ignored int, allCases []domain.CaseResult, err error)
	ListCasesByTask(ctx context.Context, taskID string) ([]domain.CaseResult, error)

	// Shards
	SaveShard(ctx context.Context, meta domain.ShardMeta, payload []byte) (domain.ShardMeta, error)
	ListShards(ctx context.Context, taskID, kind string) ([]domain.ShardMeta, error)
	GetShard(ctx context.Context, taskID, shardID string) (domain.ShardMeta, []byte, error)

	// Run Tokens
	CreateRunToken(ctx context.Context, tok domain.RunToken) error
	GetRunTokenByHash(ctx context.Context, tokenHash string) (domain.RunToken, error)
	RevokeRunTokensByTask(ctx context.Context, taskID, reason string) error
	RevokeRunTokensByAllocation(ctx context.Context, allocationID, reason string) error

	// Logs
	AppendLogBatch(ctx context.Context, batch domain.LogBatch) (ackSequence int64, err error)
	ListLogsByTask(ctx context.Context, taskID string) ([]domain.LogBatch, error)

	// Git Credentials
	CreateGitCredential(ctx context.Context, cred domain.GitCredential) (domain.GitCredential, error)
	GetGitCredential(ctx context.Context, id string) (domain.GitCredential, error)
	ListGitCredentials(ctx context.Context) ([]domain.GitCredential, error)
	DeleteGitCredential(ctx context.Context, id string) error

	// Notification Webhooks
	CreateWebhook(ctx context.Context, hook domain.NotificationWebhook) (domain.NotificationWebhook, error)
	UpdateWebhook(ctx context.Context, hook domain.NotificationWebhook) (domain.NotificationWebhook, error)
	GetWebhook(ctx context.Context, id string) (domain.NotificationWebhook, error)
	ListWebhooks(ctx context.Context) ([]domain.NotificationWebhook, error)
	DeleteWebhook(ctx context.Context, id string) error

	// Task Templates & Cron
	CreateTemplate(ctx context.Context, tpl domain.TaskTemplate) (domain.TaskTemplate, error)
	UpdateTemplate(ctx context.Context, tpl domain.TaskTemplate) (domain.TaskTemplate, error)
	GetTemplate(ctx context.Context, id string) (domain.TaskTemplate, error)
	ListTemplates(ctx context.Context) ([]domain.TaskTemplate, error)
	DeleteTemplate(ctx context.Context, id string) error

	// Failure Analysis & Quality Triage
	UpsertFailureAnalysis(ctx context.Context, fa domain.FailureAnalysis) (domain.FailureAnalysis, error)
	GetFailureAnalysis(ctx context.Context, taskID string) (domain.FailureAnalysis, error)
	ListFailureAnalyses(ctx context.Context) ([]domain.FailureAnalysis, error)

	// RBAC Users, Roles, API Catalog & Casbin Rules
	CreateUser(ctx context.Context, user domain.User) (domain.User, error)
	UpdateUser(ctx context.Context, user domain.User) (domain.User, error)
	GetUser(ctx context.Context, id string) (domain.User, error)
	GetUserByUsername(ctx context.Context, username string) (domain.User, error)
	ListUsers(ctx context.Context) ([]domain.User, error)
	DeleteUser(ctx context.Context, id string) error

	CreateRole(ctx context.Context, role domain.Role) (domain.Role, error)
	UpdateRole(ctx context.Context, role domain.Role) (domain.Role, error)
	GetRole(ctx context.Context, id string) (domain.Role, error)
	GetRoleByCode(ctx context.Context, code string) (domain.Role, error)
	ListRoles(ctx context.Context) ([]domain.Role, error)
	DeleteRole(ctx context.Context, id string) error

	SyncAPIRoutes(ctx context.Context, routes []domain.APIRoute) (int, error)
	ListAPIRoutes(ctx context.Context) ([]domain.APIRoute, error)

	LoadCasbinRules(ctx context.Context) ([]domain.CasbinRule, error)
	SaveCasbinRules(ctx context.Context, rules []domain.CasbinRule) error
	AddCasbinRule(ctx context.Context, rule domain.CasbinRule) error
	RemoveCasbinRule(ctx context.Context, rule domain.CasbinRule) error
	RemoveFilteredCasbinRules(ctx context.Context, ptype string, fieldIndex int, fieldValues ...string) error
}
