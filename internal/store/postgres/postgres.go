package postgres

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
	"github.com/jackc/pgx/v5/pgxpool"

	"testx/internal/domain"
	"testx/internal/store"
	"testx/migrations"
)

// Store 基于 pgx/v5 实现 store.Store，包含真实 PostgreSQL FOR UPDATE SKIP LOCKED 批次认领队列。
type Store struct {
	pool     *pgxpool.Pool
	shardDir string
}

// New 连接 PostgreSQL 并幂等执行初始建表迁移。
func New(ctx context.Context, databaseURL, shardDir string) (*Store, error) {
	pool, err := pgxpool.New(ctx, databaseURL)
	if err != nil {
		return nil, fmt.Errorf("连接 PostgreSQL 失败: %w", err)
	}
	if err := pool.Ping(ctx); err != nil {
		pool.Close()
		return nil, fmt.Errorf("PostgreSQL 探活失败: %w", err)
	}
	if strings.TrimSpace(shardDir) == "" {
		shardDir = filepath.Join(".", "data", "shards")
	}
	s := &Store{pool: pool, shardDir: shardDir}
	if err := s.Migrate(ctx); err != nil {
		pool.Close()
		return nil, fmt.Errorf("执行 PostgreSQL 迁移失败: %w", err)
	}
	return s, nil
}

func (s *Store) Close() {
	s.pool.Close()
}

func (s *Store) Migrate(ctx context.Context) error {
	if _, err := s.pool.Exec(ctx, migrations.InitCoreSQL); err != nil {
		return err
	}
	if _, err := s.pool.Exec(ctx, migrations.OpsAndAutomationSQL); err != nil {
		return err
	}
	if _, err := s.pool.Exec(ctx, migrations.TriageAndAnalyticsSQL); err != nil {
		return err
	}
	if _, err := s.pool.Exec(ctx, migrations.RBACSQL); err != nil {
		return err
	}
	if _, err := s.pool.Exec(ctx, migrations.TaskHooksSQL); err != nil {
		return err
	}
	if _, err := s.pool.Exec(ctx, migrations.RunnerTemplatesSQL); err != nil {
		return err
	}
	if _, err := s.pool.Exec(ctx, migrations.LegacyUIParitySQL); err != nil {
		return err
	}
	if _, err := s.pool.Exec(ctx, migrations.CommandShellsSQL); err != nil {
		return err
	}
	_, err := s.pool.Exec(ctx, migrations.MachinesHCIAndAlertsSQL)
	return err
}

func mapPGError(err error) error {
	if err == nil {
		return nil
	}
	if errors.Is(err, pgx.ErrNoRows) {
		return store.ErrNotFound
	}
	var pgErr *pgconn.PgError
	if errors.As(err, &pgErr) && pgErr.Code == "23505" {
		return store.ErrConflict
	}
	return err
}

// --- Frameworks ---

func (s *Store) CreateFramework(ctx context.Context, fw domain.Framework) (domain.Framework, error) {
	fw.Name = strings.ToLower(strings.TrimSpace(fw.Name))
	capsJSON, _ := json.Marshal(fw.Capabilities)
	specJSON, _ := json.Marshal(fw.ExecutionSpec)
	retryJSON, _ := json.Marshal(fw.RetryConfig)
	paramsJSON, _ := json.Marshal(fw.Params)

	err := s.pool.QueryRow(ctx, `
		INSERT INTO frameworks (name, display_name, description, is_active, capabilities, execution_spec, retry_config, params)
		VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
		RETURNING created_at, updated_at
	`, fw.Name, fw.DisplayName, fw.Description, fw.IsActive, capsJSON, specJSON, retryJSON, paramsJSON).
		Scan(&fw.CreatedAt, &fw.UpdatedAt)
	if err != nil {
		return domain.Framework{}, mapPGError(err)
	}
	return fw, nil
}

func (s *Store) UpdateFramework(ctx context.Context, fw domain.Framework) (domain.Framework, error) {
	fw.Name = strings.ToLower(strings.TrimSpace(fw.Name))
	capsJSON, _ := json.Marshal(fw.Capabilities)
	specJSON, _ := json.Marshal(fw.ExecutionSpec)
	retryJSON, _ := json.Marshal(fw.RetryConfig)
	paramsJSON, _ := json.Marshal(fw.Params)

	err := s.pool.QueryRow(ctx, `
		UPDATE frameworks
		SET display_name = $2, description = $3, is_active = $4,
		    capabilities = $5, execution_spec = $6, retry_config = $7, params = $8,
		    updated_at = NOW()
		WHERE name = $1
		RETURNING created_at, updated_at
	`, fw.Name, fw.DisplayName, fw.Description, fw.IsActive, capsJSON, specJSON, retryJSON, paramsJSON).
		Scan(&fw.CreatedAt, &fw.UpdatedAt)
	if err != nil {
		return domain.Framework{}, mapPGError(err)
	}
	return fw, nil
}

func (s *Store) GetFramework(ctx context.Context, name string) (domain.Framework, error) {
	var fw domain.Framework
	var desc *string
	var capsB, specB, retryB, paramsB []byte
	err := s.pool.QueryRow(ctx, `
		SELECT name, display_name, description, is_active, capabilities, execution_spec, retry_config, params, created_at, updated_at
		FROM frameworks WHERE name = $1
	`, strings.ToLower(strings.TrimSpace(name))).Scan(
		&fw.Name, &fw.DisplayName, &desc, &fw.IsActive,
		&capsB, &specB, &retryB, &paramsB, &fw.CreatedAt, &fw.UpdatedAt,
	)
	if err != nil {
		return domain.Framework{}, mapPGError(err)
	}
	if desc != nil {
		fw.Description = *desc
	}
	_ = json.Unmarshal(capsB, &fw.Capabilities)
	_ = json.Unmarshal(specB, &fw.ExecutionSpec)
	_ = json.Unmarshal(retryB, &fw.RetryConfig)
	_ = json.Unmarshal(paramsB, &fw.Params)
	return fw, nil
}

func (s *Store) ListFrameworks(ctx context.Context) ([]domain.Framework, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT name, display_name, description, is_active, capabilities, execution_spec, retry_config, params, created_at, updated_at
		FROM frameworks ORDER BY name ASC
	`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	var out []domain.Framework
	for rows.Next() {
		var fw domain.Framework
		var desc *string
		var capsB, specB, retryB, paramsB []byte
		if err := rows.Scan(
			&fw.Name, &fw.DisplayName, &desc, &fw.IsActive,
			&capsB, &specB, &retryB, &paramsB, &fw.CreatedAt, &fw.UpdatedAt,
		); err != nil {
			return nil, err
		}
		if desc != nil {
			fw.Description = *desc
		}
		_ = json.Unmarshal(capsB, &fw.Capabilities)
		_ = json.Unmarshal(specB, &fw.ExecutionSpec)
		_ = json.Unmarshal(retryB, &fw.RetryConfig)
		_ = json.Unmarshal(paramsB, &fw.Params)
		out = append(out, fw)
	}
	return out, rows.Err()
}

func (s *Store) DeleteFramework(ctx context.Context, name string) error {
	tag, err := s.pool.Exec(ctx, `DELETE FROM frameworks WHERE name = $1`, strings.ToLower(strings.TrimSpace(name)))
	if err != nil {
		return mapPGError(err)
	}
	if tag.RowsAffected() == 0 {
		return store.ErrNotFound
	}
	return nil
}

// --- Projects ---

func (s *Store) CreateProject(ctx context.Context, proj domain.Project) (domain.Project, error) {
	typesJSON, _ := json.Marshal(nonNilStringSlice(proj.ProjectTypes))
	overrideJSON, _ := json.Marshal(proj.ExecutionSpecOverride)
	machinesJSON, _ := json.Marshal(nonNilStringSlice(proj.MachineCodes))
	err := s.pool.QueryRow(ctx, `
		INSERT INTO projects (id, name, description, repository, project_types, framework_name, support_distributed, require_failure_handling, automation_coverage, execution_spec_override, machine_codes, git_credential_id)
		VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
		RETURNING created_at, updated_at
	`, proj.ID, proj.Name, proj.Description, proj.Repository, typesJSON, proj.FrameworkName, proj.SupportDistributed, proj.RequireFailureHandling, proj.AutomationCoverage, overrideJSON, machinesJSON, proj.GitCredentialID).
		Scan(&proj.CreatedAt, &proj.UpdatedAt)
	if err != nil {
		return domain.Project{}, mapPGError(err)
	}
	s.syncProjectMachinesFromProject(ctx, proj.ID, proj.MachineCodes)
	return proj, nil
}

func (s *Store) GetProject(ctx context.Context, id string) (domain.Project, error) {
	var p domain.Project
	var desc, repo, credID *string
	var typesB, overrideB, machinesB []byte
	err := s.pool.QueryRow(ctx, `
		SELECT id, name, description, repository, project_types, framework_name, support_distributed, require_failure_handling, automation_coverage, execution_spec_override, machine_codes, git_credential_id, created_at, updated_at
		FROM projects WHERE id = $1
	`, id).Scan(
		&p.ID, &p.Name, &desc, &repo, &typesB, &p.FrameworkName, &p.SupportDistributed, &p.RequireFailureHandling, &p.AutomationCoverage,
		&overrideB, &machinesB, &credID, &p.CreatedAt, &p.UpdatedAt,
	)
	if err != nil {
		return domain.Project{}, mapPGError(err)
	}
	if desc != nil {
		p.Description = *desc
	}
	if repo != nil {
		p.Repository = *repo
	}
	if credID != nil {
		p.GitCredentialID = *credID
	}
	_ = json.Unmarshal(typesB, &p.ProjectTypes)
	_ = json.Unmarshal(overrideB, &p.ExecutionSpecOverride)
	_ = json.Unmarshal(machinesB, &p.MachineCodes)
	return p, nil
}

func (s *Store) ListProjects(ctx context.Context) ([]domain.Project, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT id, name, description, repository, project_types, framework_name, support_distributed, require_failure_handling, automation_coverage, execution_spec_override, machine_codes, git_credential_id, created_at, updated_at
		FROM projects ORDER BY name ASC
	`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []domain.Project
	for rows.Next() {
		var p domain.Project
		var desc, repo, credID *string
		var typesB, overrideB, machinesB []byte
		if err := rows.Scan(
			&p.ID, &p.Name, &desc, &repo, &typesB, &p.FrameworkName, &p.SupportDistributed, &p.RequireFailureHandling, &p.AutomationCoverage,
			&overrideB, &machinesB, &credID, &p.CreatedAt, &p.UpdatedAt,
		); err != nil {
			return nil, err
		}
		if desc != nil {
			p.Description = *desc
		}
		if repo != nil {
			p.Repository = *repo
		}
		if credID != nil {
			p.GitCredentialID = *credID
		}
		_ = json.Unmarshal(typesB, &p.ProjectTypes)
		_ = json.Unmarshal(overrideB, &p.ExecutionSpecOverride)
		_ = json.Unmarshal(machinesB, &p.MachineCodes)
		out = append(out, p)
	}
	return out, rows.Err()
}

func nonNilStringSlice(in []string) []string {
	if in == nil {
		return []string{}
	}
	return in
}

// --- Machines & Allocations ---

func nullableText(s string) *string {
	trimmed := strings.TrimSpace(s)
	if trimmed == "" {
		return nil
	}
	return &trimmed
}

func (s *Store) UpsertMachine(ctx context.Context, m domain.Machine) (domain.Machine, error) {
	resJSON, _ := json.Marshal(m.Resources)
	macsJSON, _ := json.Marshal(nonNilStringSlice(m.MACAddresses))
	hist := m.ResourceHistory
	if hist == nil {
		hist = []domain.ResourceSample{}
	}
	histJSON, _ := json.Marshal(hist)
	policy := m.EffectiveHCIPowerPolicy()
	powerState := strings.TrimSpace(m.HCIPowerState)
	if powerState == "" {
		powerState = domain.HCIPowerUnknown
	}
	err := s.pool.QueryRow(ctx, `
		INSERT INTO machines (
			machine_code, name, description, hostname, os_type, os_raw, arch, advertise_host, api_port,
			mac_address, mac_addresses,
			protocol_version, agent_instance_id, agent_version, agent_sync_version,
			agent_status, execution_status, current_execution_id, current_task_id,
			screen_available, screen_reason, resources, resource_history, last_heartbeat_at,
			hci_cluster_id, hci_vm_id, hci_vm_name, hci_power_policy, hci_power_state,
			hci_vcpu, hci_memory_mb, hci_power_updated_at, hci_last_boot_at,
			hci_idle_since, hci_stopped_since, hci_boot_failures, hci_backoff_until,
			hci_last_error, hci_console_active_until, hci_template_id, hci_is_cloned, hci_name_locked
		) VALUES (
			$1,$2,$3,$4,$5,$6,$7,$8,$9,
			$10,$11,
			$12,$13,$14,$15,
			$16,$17,$18,$19,
			$20,$21,$22,$23,$24,
			$25,$26,$27,$28,$29,
			$30,$31,$32,$33,
			$34,$35,$36,$37,
			$38,$39,$40,$41,$42
		)
		ON CONFLICT (machine_code) DO UPDATE SET
			name = EXCLUDED.name,
			description = EXCLUDED.description,
			hostname = EXCLUDED.hostname,
			os_type = EXCLUDED.os_type,
			os_raw = EXCLUDED.os_raw,
			arch = EXCLUDED.arch,
			advertise_host = EXCLUDED.advertise_host,
			api_port = EXCLUDED.api_port,
			mac_address = EXCLUDED.mac_address,
			mac_addresses = EXCLUDED.mac_addresses,
			protocol_version = EXCLUDED.protocol_version,
			agent_instance_id = EXCLUDED.agent_instance_id,
			agent_version = EXCLUDED.agent_version,
			agent_sync_version = GREATEST(machines.agent_sync_version, EXCLUDED.agent_sync_version),
			agent_status = EXCLUDED.agent_status,
			execution_status = EXCLUDED.execution_status,
			current_execution_id = EXCLUDED.current_execution_id,
			current_task_id = EXCLUDED.current_task_id,
			screen_available = EXCLUDED.screen_available,
			screen_reason = EXCLUDED.screen_reason,
			resources = EXCLUDED.resources,
			resource_history = EXCLUDED.resource_history,
			last_heartbeat_at = EXCLUDED.last_heartbeat_at,
			hci_cluster_id = EXCLUDED.hci_cluster_id,
			hci_vm_id = EXCLUDED.hci_vm_id,
			hci_vm_name = EXCLUDED.hci_vm_name,
			hci_power_policy = EXCLUDED.hci_power_policy,
			hci_power_state = EXCLUDED.hci_power_state,
			hci_vcpu = EXCLUDED.hci_vcpu,
			hci_memory_mb = EXCLUDED.hci_memory_mb,
			hci_power_updated_at = EXCLUDED.hci_power_updated_at,
			hci_last_boot_at = EXCLUDED.hci_last_boot_at,
			hci_idle_since = EXCLUDED.hci_idle_since,
			hci_stopped_since = EXCLUDED.hci_stopped_since,
			hci_boot_failures = EXCLUDED.hci_boot_failures,
			hci_backoff_until = EXCLUDED.hci_backoff_until,
			hci_last_error = EXCLUDED.hci_last_error,
			hci_console_active_until = EXCLUDED.hci_console_active_until,
			hci_template_id = EXCLUDED.hci_template_id,
			hci_is_cloned = EXCLUDED.hci_is_cloned,
			hci_name_locked = EXCLUDED.hci_name_locked,
			updated_at = NOW()
		RETURNING updated_at
	`,
		m.MachineCode, m.Name, m.Description, m.Hostname, m.OSType, m.OSRaw, m.Arch, m.AdvertiseHost, m.APIPort,
		m.MACAddress, macsJSON,
		m.ProtocolVersion, m.AgentInstanceID, m.AgentVersion, m.AgentSyncVersion,
		m.AgentStatus, m.ExecutionStatus, m.CurrentExecID, m.CurrentTaskID,
		m.ScreenAvailable, m.ScreenReason, resJSON, histJSON, m.LastHeartbeatAt,
		nullableText(m.HCIClusterID), m.HCIVMID, m.HCIVMName, policy, powerState,
		m.HCIVCPU, m.HCIMemoryMB, m.HCIPowerUpdatedAt, m.HCILastBootAt,
		m.HCIIdleSince, m.HCIStoppedSince, m.HCIBootFailures, m.HCIBackoffUntil,
		m.HCILastError, m.HCIConsoleActiveUntil, m.HCITemplateID, m.HCIIsCloned, m.HCINameLocked,
	).Scan(&m.UpdatedAt)
	if err != nil {
		return domain.Machine{}, mapPGError(err)
	}
	m.HCIPowerPolicy = policy
	m.HCIPowerState = powerState
	return m, nil
}

const machineSelectColumns = `
	machine_code, name, description, hostname, os_type, os_raw, arch, advertise_host, api_port,
	mac_address, mac_addresses,
	protocol_version, agent_instance_id, agent_version, agent_sync_version,
	agent_status, execution_status, current_execution_id, current_task_id,
	screen_available, screen_reason, resources, resource_history, last_heartbeat_at, updated_at,
	hci_cluster_id, hci_vm_id, hci_vm_name, hci_power_policy, hci_power_state,
	hci_vcpu, hci_memory_mb, hci_power_updated_at, hci_last_boot_at,
	hci_idle_since, hci_stopped_since, hci_boot_failures, hci_backoff_until,
	hci_last_error, hci_console_active_until, hci_template_id, hci_is_cloned, hci_name_locked
`

func scanMachineRow(scanner interface{ Scan(dest ...any) error }) (domain.Machine, error) {
	var m domain.Machine
	var osRaw, instID, ver, screenReason, clusterID *string
	var macsB, resB, histB []byte
	var lastHB *time.Time
	err := scanner.Scan(
		&m.MachineCode, &m.Name, &m.Description, &m.Hostname, &m.OSType, &osRaw, &m.Arch, &m.AdvertiseHost, &m.APIPort,
		&m.MACAddress, &macsB,
		&m.ProtocolVersion, &instID, &ver, &m.AgentSyncVersion,
		&m.AgentStatus, &m.ExecutionStatus, &m.CurrentExecID, &m.CurrentTaskID,
		&m.ScreenAvailable, &screenReason, &resB, &histB, &lastHB, &m.UpdatedAt,
		&clusterID, &m.HCIVMID, &m.HCIVMName, &m.HCIPowerPolicy, &m.HCIPowerState,
		&m.HCIVCPU, &m.HCIMemoryMB, &m.HCIPowerUpdatedAt, &m.HCILastBootAt,
		&m.HCIIdleSince, &m.HCIStoppedSince, &m.HCIBootFailures, &m.HCIBackoffUntil,
		&m.HCILastError, &m.HCIConsoleActiveUntil, &m.HCITemplateID, &m.HCIIsCloned, &m.HCINameLocked,
	)
	if err != nil {
		return domain.Machine{}, err
	}
	if osRaw != nil {
		m.OSRaw = *osRaw
	}
	if instID != nil {
		m.AgentInstanceID = *instID
	}
	if ver != nil {
		m.AgentVersion = *ver
	}
	if screenReason != nil {
		m.ScreenReason = *screenReason
	}
	if clusterID != nil {
		m.HCIClusterID = *clusterID
	}
	if lastHB != nil {
		m.LastHeartbeatAt = *lastHB
	}
	_ = json.Unmarshal(macsB, &m.MACAddresses)
	_ = json.Unmarshal(resB, &m.Resources)
	_ = json.Unmarshal(histB, &m.ResourceHistory)
	m.HCIPowerPolicy = m.EffectiveHCIPowerPolicy()
	if strings.TrimSpace(m.HCIPowerState) == "" {
		m.HCIPowerState = domain.HCIPowerUnknown
	}
	return m, nil
}

func (s *Store) GetMachine(ctx context.Context, machineCode string) (domain.Machine, error) {
	m, err := scanMachineRow(s.pool.QueryRow(ctx, `SELECT `+machineSelectColumns+` FROM machines WHERE machine_code = $1`, machineCode))
	if err != nil {
		return domain.Machine{}, mapPGError(err)
	}
	return m, nil
}

func (s *Store) ListMachines(ctx context.Context) ([]domain.Machine, error) {
	rows, err := s.pool.Query(ctx, `SELECT `+machineSelectColumns+` FROM machines ORDER BY machine_code ASC`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []domain.Machine
	for rows.Next() {
		m, err := scanMachineRow(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, m)
	}
	return out, rows.Err()
}

func (s *Store) CreateAllocation(ctx context.Context, alloc domain.Allocation) (domain.Allocation, error) {
	_, err := s.pool.Exec(ctx, `
		INSERT INTO task_machine_allocations (id, task_id, machine_code, role, status, agent_url, batches_completed, failure_reason, allocated_at)
		VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
	`, alloc.ID, alloc.TaskID, alloc.MachineCode, alloc.Role, alloc.Status, alloc.AgentURL, alloc.BatchesCompleted, alloc.FailureReason, alloc.AllocatedAt)
	if err != nil {
		return domain.Allocation{}, mapPGError(err)
	}
	return alloc, nil
}

func (s *Store) GetAllocation(ctx context.Context, id string) (domain.Allocation, error) {
	var a domain.Allocation
	var agentURL, reason *string
	err := s.pool.QueryRow(ctx, `
		SELECT id, task_id, machine_code, role, status, agent_url, batches_completed, failure_reason, allocated_at, joined_at, released_at
		FROM task_machine_allocations WHERE id = $1
	`, id).Scan(
		&a.ID, &a.TaskID, &a.MachineCode, &a.Role, &a.Status, &agentURL,
		&a.BatchesCompleted, &reason, &a.AllocatedAt, &a.JoinedAt, &a.ReleasedAt,
	)
	if err != nil {
		return domain.Allocation{}, mapPGError(err)
	}
	if agentURL != nil {
		a.AgentURL = *agentURL
	}
	if reason != nil {
		a.FailureReason = *reason
	}
	return a, nil
}

func (s *Store) UpdateAllocation(ctx context.Context, alloc domain.Allocation) error {
	tag, err := s.pool.Exec(ctx, `
		UPDATE task_machine_allocations
		SET status = $2, batches_completed = $3, failure_reason = $4, joined_at = $5, released_at = $6, updated_at = NOW()
		WHERE id = $1
	`, alloc.ID, alloc.Status, alloc.BatchesCompleted, alloc.FailureReason, alloc.JoinedAt, alloc.ReleasedAt)
	if err != nil {
		return mapPGError(err)
	}
	if tag.RowsAffected() == 0 {
		return store.ErrNotFound
	}
	return nil
}

func (s *Store) ListAllocationsByTask(ctx context.Context, taskID string) ([]domain.Allocation, error) {
	return s.queryAllocations(ctx, `
		SELECT id, task_id, machine_code, role, status, agent_url, batches_completed, failure_reason, allocated_at, joined_at, released_at
		FROM task_machine_allocations WHERE task_id = $1 ORDER BY allocated_at ASC
	`, taskID)
}

func (s *Store) ListActiveAllocations(ctx context.Context) ([]domain.Allocation, error) {
	return s.queryAllocations(ctx, `
		SELECT id, task_id, machine_code, role, status, agent_url, batches_completed, failure_reason, allocated_at, joined_at, released_at
		FROM task_machine_allocations WHERE status IN ('allocated','preparing','running','releasing') ORDER BY allocated_at ASC
	`)
}

func (s *Store) queryAllocations(ctx context.Context, sql string, args ...any) ([]domain.Allocation, error) {
	rows, err := s.pool.Query(ctx, sql, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []domain.Allocation
	for rows.Next() {
		var a domain.Allocation
		var agentURL, reason *string
		if err := rows.Scan(
			&a.ID, &a.TaskID, &a.MachineCode, &a.Role, &a.Status, &agentURL,
			&a.BatchesCompleted, &reason, &a.AllocatedAt, &a.JoinedAt, &a.ReleasedAt,
		); err != nil {
			return nil, err
		}
		if agentURL != nil {
			a.AgentURL = *agentURL
		}
		if reason != nil {
			a.FailureReason = *reason
		}
		out = append(out, a)
	}
	return out, rows.Err()
}

// --- Tasks, Cases & PostgreSQL SKIP LOCKED xrun Queue ---

func (s *Store) CreateTask(ctx context.Context, task domain.Task) (domain.Task, error) {
	snapB, _ := json.Marshal(task.FrameworkSnapshot)
	osB, _ := json.Marshal(task.TargetOSTypes)
	paramsB, _ := json.Marshal(task.Params)
	setupEnvB, _ := json.Marshal(nonNilEnvMap(task.SetupEnv))
	teardownEnvB, _ := json.Marshal(nonNilEnvMap(task.TeardownEnv))
	retryB, _ := json.Marshal(task.RetryTargets)
	coordB, _ := json.Marshal(task.CoordinatorInfo)

	err := s.pool.QueryRow(ctx, `
		INSERT INTO tasks (
			id, name, description, template_id, project_id, framework_name, framework_snapshot, status, queue_state,
			result, progress, summary, error_message, result_url, framework_finalized,
			execution_mode, parallelism, preferred_machine_code, target_os_types, branch, params, extra_cli_args,
			setup_script, setup_shell, setup_env, teardown_script, teardown_shell, teardown_env,
			retry_targets, coordinator_info, timeout_seconds, priority
		) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,$25,$26,$27,$28,$29,$30,$31,$32)
		RETURNING created_at, updated_at
	`, task.ID, task.Name, task.Description, task.TemplateID, task.ProjectID, task.FrameworkName, snapB, task.Status, task.QueueState,
		task.Result, task.Progress, task.Summary, task.ErrorMessage, task.ResultURL, task.FrameworkFinalized,
		task.ExecutionMode, task.Parallelism, task.PreferredMachineCode, osB, task.Branch, paramsB, task.ExtraCLIArgs,
		task.SetupScript, task.SetupShell, setupEnvB, task.TeardownScript, task.TeardownShell, teardownEnvB,
		retryB, coordB, task.TimeoutSeconds, task.Priority,
	).Scan(&task.CreatedAt, &task.UpdatedAt)
	if err != nil {
		return domain.Task{}, mapPGError(err)
	}
	return task, nil
}

const taskSelectColumns = `
		id, name, description, template_id, project_id, framework_name, framework_snapshot, status, queue_state,
		result, progress, summary, error_message, result_url, framework_finalized,
		execution_mode, parallelism, preferred_machine_code, target_os_types, branch, params, extra_cli_args,
		setup_script, setup_shell, setup_env, teardown_script, teardown_shell, teardown_env,
		retry_targets, coordinator_info, timeout_seconds, priority, total_cases, passed_cases, failed_cases, error_cases, skipped_cases,
		started_at, completed_at, created_at, updated_at`

func (s *Store) GetTask(ctx context.Context, id string) (domain.Task, error) {
	return s.scanTask(s.pool.QueryRow(ctx, `SELECT `+taskSelectColumns+` FROM tasks WHERE id = $1`, id))
}

func (s *Store) ListTasks(ctx context.Context) ([]domain.Task, error) {
	rows, err := s.pool.Query(ctx, `SELECT `+taskSelectColumns+` FROM tasks ORDER BY created_at DESC`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []domain.Task
	for rows.Next() {
		t, err := s.scanTask(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, t)
	}
	return out, rows.Err()
}

func (s *Store) ListTasksByTemplate(ctx context.Context, templateID string) ([]domain.Task, error) {
	rows, err := s.pool.Query(ctx, `SELECT `+taskSelectColumns+` FROM tasks WHERE template_id = $1 ORDER BY created_at DESC`, templateID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []domain.Task
	for rows.Next() {
		t, err := s.scanTask(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, t)
	}
	return out, rows.Err()
}

func (s *Store) scanTask(row pgx.Row) (domain.Task, error) {
	var t domain.Task
	var snapB, osB, paramsB, setupEnvB, teardownEnvB, retryB, coordB []byte
	var desc, tplID, res, summary, errMsg, resURL, prefMachine, branch, extraCLI, setupScript, setupShell, teardownScript, teardownShell *string
	err := row.Scan(
		&t.ID, &t.Name, &desc, &tplID, &t.ProjectID, &t.FrameworkName, &snapB, &t.Status, &t.QueueState,
		&res, &t.Progress, &summary, &errMsg, &resURL, &t.FrameworkFinalized,
		&t.ExecutionMode, &t.Parallelism, &prefMachine, &osB, &branch, &paramsB, &extraCLI,
		&setupScript, &setupShell, &setupEnvB, &teardownScript, &teardownShell, &teardownEnvB,
		&retryB, &coordB, &t.TimeoutSeconds, &t.Priority, &t.TotalCases, &t.PassedCases, &t.FailedCases, &t.ErrorCases, &t.SkippedCases,
		&t.StartedAt, &t.CompletedAt, &t.CreatedAt, &t.UpdatedAt,
	)
	if err != nil {
		return domain.Task{}, mapPGError(err)
	}
	if desc != nil {
		t.Description = *desc
	}
	if tplID != nil {
		t.TemplateID = *tplID
	}
	if res != nil {
		t.Result = *res
	}
	if summary != nil {
		t.Summary = *summary
	}
	if errMsg != nil {
		t.ErrorMessage = *errMsg
	}
	if resURL != nil {
		t.ResultURL = *resURL
	}
	if prefMachine != nil {
		t.PreferredMachineCode = *prefMachine
	}
	if branch != nil {
		t.Branch = *branch
	}
	if extraCLI != nil {
		t.ExtraCLIArgs = *extraCLI
	}
	if setupScript != nil {
		t.SetupScript = *setupScript
	}
	if setupShell != nil {
		t.SetupShell = *setupShell
	}
	if teardownScript != nil {
		t.TeardownScript = *teardownScript
	}
	if teardownShell != nil {
		t.TeardownShell = *teardownShell
	}
	_ = json.Unmarshal(snapB, &t.FrameworkSnapshot)
	_ = json.Unmarshal(osB, &t.TargetOSTypes)
	_ = json.Unmarshal(paramsB, &t.Params)
	_ = json.Unmarshal(setupEnvB, &t.SetupEnv)
	_ = json.Unmarshal(teardownEnvB, &t.TeardownEnv)
	_ = json.Unmarshal(retryB, &t.RetryTargets)
	_ = json.Unmarshal(coordB, &t.CoordinatorInfo)
	if len(t.SetupEnv) == 0 {
		t.SetupEnv = nil
	}
	if len(t.TeardownEnv) == 0 {
		t.TeardownEnv = nil
	}
	return t, nil
}

func nonNilEnvMap(m map[string]string) map[string]string {
	if m == nil {
		return map[string]string{}
	}
	return m
}

func (s *Store) UpdateTask(ctx context.Context, task domain.Task) error {
	coordB, _ := json.Marshal(task.CoordinatorInfo)
	tag, err := s.pool.Exec(ctx, `
		UPDATE tasks
		SET status = $2, queue_state = $3, result = $4, progress = $5, summary = $6,
		    error_message = $7, result_url = $8, framework_finalized = $9,
		    coordinator_info = $10, total_cases = $11, passed_cases = $12,
		    failed_cases = $13, error_cases = $14, skipped_cases = $15,
		    started_at = $16, completed_at = $17, updated_at = NOW()
		WHERE id = $1
	`, task.ID, task.Status, task.QueueState, task.Result, task.Progress, task.Summary,
		task.ErrorMessage, task.ResultURL, task.FrameworkFinalized, coordB,
		task.TotalCases, task.PassedCases, task.FailedCases, task.ErrorCases, task.SkippedCases,
		task.StartedAt, task.CompletedAt,
	)
	if err != nil {
		return mapPGError(err)
	}
	if tag.RowsAffected() == 0 {
		return store.ErrNotFound
	}
	return nil
}

func (s *Store) DeleteTask(ctx context.Context, id string) error {
	tag, err := s.pool.Exec(ctx, `DELETE FROM tasks WHERE id = $1`, id)
	if err != nil {
		return mapPGError(err)
	}
	if tag.RowsAffected() == 0 {
		return store.ErrNotFound
	}
	return nil
}

func (s *Store) RegisterCases(ctx context.Context, taskID string, items []domain.CaseResult, isFinal bool) (int, int, string, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return 0, 0, "", err
	}
	defer tx.Rollback(ctx)

	registered := 0
	for _, item := range items {
		tag, err := tx.Exec(ctx, `
			INSERT INTO task_cases (task_id, case_id, case_key, display_name, status, estimated_duration_secs)
			VALUES ($1, $2, $3, $4, 'pending', $5)
			ON CONFLICT (task_id, case_id) DO NOTHING
		`, taskID, item.CaseID, item.CaseKey, item.DisplayName, item.EstimatedDurationSecs)
		if err != nil {
			return 0, 0, "", mapPGError(err)
		}
		registered += int(tag.RowsAffected())
	}

	var total int
	if err := tx.QueryRow(ctx, `SELECT COUNT(*) FROM task_cases WHERE task_id = $1`, taskID).Scan(&total); err != nil {
		return 0, 0, "", err
	}

	queueState := "collecting"
	if isFinal {
		if total == 0 {
			queueState = "empty"
		} else {
			queueState = "ready"
		}
	}
	if _, err := tx.Exec(ctx, `
		UPDATE tasks SET total_cases = $2, queue_state = $3, updated_at = NOW() WHERE id = $1
	`, taskID, total, queueState); err != nil {
		return 0, 0, "", err
	}

	if err := tx.Commit(ctx); err != nil {
		return 0, 0, "", err
	}
	return registered, total, queueState, nil
}

// ClaimBatch 使用 PostgreSQL FOR UPDATE SKIP LOCKED 无锁冲突批量认领用例，并自动回收已过期的租约。
func (s *Store) ClaimBatch(ctx context.Context, taskID, allocationID, machineCode string, maxBatchSize int, leaseTTL time.Duration) (domain.BatchClaimResult, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return domain.BatchClaimResult{}, err
	}
	defer tx.Rollback(ctx)

	var status, queueState string
	var parallelism int
	err = tx.QueryRow(ctx, `SELECT status, queue_state, parallelism FROM tasks WHERE id = $1`, taskID).
		Scan(&status, &queueState, &parallelism)
	if err != nil {
		return domain.BatchClaimResult{}, mapPGError(err)
	}
	if queueState == "collecting" {
		return domain.BatchClaimResult{TaskID: taskID, State: "collecting", RetryAfterMS: 1000}, nil
	}
	if queueState == "empty" || domain.IsTerminalTaskStatus(status) {
		return domain.BatchClaimResult{TaskID: taskID, State: "exhausted"}, nil
	}

	// 1. 先回收超时租约（含 leased-pending 与 running）
	if _, err := tx.Exec(ctx, `
		UPDATE task_cases
		SET status = 'pending', lease_batch_id = NULL, lease_allocation_id = NULL, lease_claimed_at = NULL, lease_expires_at = NULL, updated_at = NOW()
		WHERE task_id = $1 AND lease_batch_id IS NOT NULL AND status IN ('pending', 'running') AND lease_expires_at IS NOT NULL AND lease_expires_at < NOW()
	`, taskID); err != nil {
		return domain.BatchClaimResult{}, err
	}

	var pendingCount int
	if err := tx.QueryRow(ctx, `SELECT COUNT(*) FROM task_cases WHERE task_id = $1 AND status = 'pending' AND lease_batch_id IS NULL`, taskID).Scan(&pendingCount); err != nil {
		return domain.BatchClaimResult{}, err
	}
	if pendingCount == 0 {
		return domain.BatchClaimResult{TaskID: taskID, State: "exhausted", RemainingPending: 0}, nil
	}

	limit := maxBatchSize
	if limit <= 0 {
		limit = 10
	}
	if parallelism > 1 && pendingCount < limit*parallelism {
		adaptive := (pendingCount + parallelism - 1) / parallelism
		if adaptive < limit {
			limit = adaptive
		}
	}
	if limit < 1 {
		limit = 1
	}

	batchID := uuid.NewString()
	expiresAt := time.Now().UTC().Add(leaseTTL)

	rows, err := tx.Query(ctx, `
		WITH picked AS (
			SELECT id FROM task_cases
			WHERE task_id = $1 AND status = 'pending' AND lease_batch_id IS NULL
			ORDER BY id ASC
			LIMIT $2
			FOR UPDATE SKIP LOCKED
		)
		UPDATE task_cases c
		SET lease_batch_id = $3,
		    lease_allocation_id = $4,
		    lease_claimed_at = NOW(),
		    lease_expires_at = $5,
		    attempt_count = c.attempt_count + 1,
		    machine_code = $6,
		    updated_at = NOW()
		FROM picked
		WHERE c.id = picked.id
		RETURNING c.case_id, c.case_key, COALESCE(c.display_name, ''), c.attempt_count
	`, taskID, limit, batchID, allocationID, expiresAt, machineCode)
	if err != nil {
		return domain.BatchClaimResult{}, err
	}
	defer rows.Close()

	var claimed []domain.ClaimedCaseItem
	for rows.Next() {
		var item domain.ClaimedCaseItem
		if err := rows.Scan(&item.CaseID, &item.CaseKey, &item.DisplayName, &item.Attempt); err != nil {
			return domain.BatchClaimResult{}, err
		}
		claimed = append(claimed, item)
	}
	if err := rows.Err(); err != nil {
		return domain.BatchClaimResult{}, err
	}
	if len(claimed) == 0 {
		return domain.BatchClaimResult{TaskID: taskID, State: "exhausted", RemainingPending: 0}, nil
	}

	if _, err := tx.Exec(ctx, `
		UPDATE tasks
		SET status = CASE WHEN status IN ('queued','preparing','collecting') THEN 'running' ELSE status END,
		    started_at = COALESCE(started_at, NOW()),
		    updated_at = NOW()
		WHERE id = $1
	`, taskID); err != nil {
		return domain.BatchClaimResult{}, err
	}

	if err := tx.Commit(ctx); err != nil {
		return domain.BatchClaimResult{}, err
	}

	rem := pendingCount - len(claimed)
	if rem < 0 {
		rem = 0
	}
	return domain.BatchClaimResult{
		TaskID:           taskID,
		State:            "claimed",
		BatchID:          batchID,
		LeaseExpiresAt:   &expiresAt,
		Cases:            claimed,
		RemainingPending: rem,
	}, nil
}

func (s *Store) HeartbeatBatch(ctx context.Context, taskID, batchID, allocationID string, extendTTL time.Duration, watchdog domain.BatchWatchdogLimits) (domain.BatchHeartbeatResult, error) {
	var status string
	if err := s.pool.QueryRow(ctx, `SELECT status FROM tasks WHERE id = $1`, taskID).Scan(&status); err != nil {
		return domain.BatchHeartbeatResult{}, mapPGError(err)
	}
	if domain.IsTerminalTaskStatus(status) {
		return domain.BatchHeartbeatResult{BatchID: batchID, Revoked: true, RevokeReason: "task_terminal"}, nil
	}

	rows, err := s.pool.Query(ctx, `
		SELECT task_id, case_id, case_key, COALESCE(display_name,''), status,
		       COALESCE(lease_batch_id,''), COALESCE(lease_allocation_id,''), lease_claimed_at, lease_expires_at, updated_at
		FROM task_cases
		WHERE task_id = $1 AND lease_batch_id = $2
		ORDER BY id ASC
	`, taskID, batchID)
	if err != nil {
		return domain.BatchHeartbeatResult{}, err
	}
	defer rows.Close()

	var batchCases []domain.CaseResult
	for rows.Next() {
		var c domain.CaseResult
		if err := rows.Scan(
			&c.TaskID, &c.CaseID, &c.CaseKey, &c.DisplayName, &c.Status,
			&c.LeaseBatchID, &c.LeaseAllocationID, &c.LeaseClaimedAt, &c.LeaseExpiresAt, &c.UpdatedAt,
		); err != nil {
			return domain.BatchHeartbeatResult{}, err
		}
		if allocationID != "" && c.LeaseAllocationID != allocationID {
			return domain.BatchHeartbeatResult{BatchID: batchID, Revoked: true, RevokeReason: "allocation_mismatch"}, nil
		}
		batchCases = append(batchCases, c)
	}
	if err := rows.Err(); err != nil {
		return domain.BatchHeartbeatResult{}, err
	}
	if len(batchCases) == 0 {
		return domain.BatchHeartbeatResult{BatchID: batchID, Revoked: true, RevokeReason: "batch_not_found"}, nil
	}

	now := time.Now().UTC()
	if triggered, reason, message := domain.EvaluateBatchWatchdog(now, batchCases, watchdog); triggered {
		return domain.BatchHeartbeatResult{
			BatchID:       batchID,
			Revoked:       true,
			RevokeReason:  reason,
			RevokeMessage: message,
		}, nil
	}

	nextExpiry := now.Add(extendTTL)
	if _, err := s.pool.Exec(ctx, `
		UPDATE task_cases
		SET lease_expires_at = $3
		WHERE task_id = $1 AND lease_batch_id = $2 AND status IN ('pending', 'running')
	`, taskID, batchID, nextExpiry); err != nil {
		return domain.BatchHeartbeatResult{}, err
	}
	return domain.BatchHeartbeatResult{
		BatchID:        batchID,
		LeaseExpiresAt: &nextExpiry,
		Revoked:        false,
	}, nil
}

func (s *Store) SettleBatch(ctx context.Context, taskID, batchID string, in domain.BatchSettleInput) (domain.BatchSettleResult, []domain.CaseResult, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return domain.BatchSettleResult{}, nil, err
	}
	defer tx.Rollback(ctx)

	rows, err := tx.Query(ctx, `
		SELECT task_id, case_id, case_key, COALESCE(display_name,''), status,
		       COALESCE(lease_batch_id,''), COALESCE(lease_allocation_id,''), lease_claimed_at, lease_expires_at, updated_at
		FROM task_cases
		WHERE task_id = $1 AND lease_batch_id = $2
		ORDER BY id ASC
		FOR UPDATE
	`, taskID, batchID)
	if err != nil {
		return domain.BatchSettleResult{}, nil, err
	}
	var batchCases []domain.CaseResult
	for rows.Next() {
		var c domain.CaseResult
		if err := rows.Scan(
			&c.TaskID, &c.CaseID, &c.CaseKey, &c.DisplayName, &c.Status,
			&c.LeaseBatchID, &c.LeaseAllocationID, &c.LeaseClaimedAt, &c.LeaseExpiresAt, &c.UpdatedAt,
		); err != nil {
			rows.Close()
			return domain.BatchSettleResult{}, nil, err
		}
		batchCases = append(batchCases, c)
	}
	rows.Close()

	completed, blameError, requeuePending := domain.SplitBatchForSettle(batchCases, in.ErrorType)
	errType := strings.TrimSpace(in.ErrorType)
	if errType == "" {
		errType = "worker_process_failed"
	}
	errMsg := strings.TrimSpace(in.ErrorMessage)
	if errMsg == "" {
		errMsg = "批次进程异常退出"
	}

	for _, c := range completed {
		if _, err := tx.Exec(ctx, `
			UPDATE task_cases SET lease_batch_id = NULL, lease_allocation_id = NULL, lease_claimed_at = NULL, lease_expires_at = NULL
			WHERE task_id = $1 AND case_id = $2
		`, taskID, c.CaseID); err != nil {
			return domain.BatchSettleResult{}, nil, err
		}
	}
	for _, c := range blameError {
		if _, err := tx.Exec(ctx, `
			UPDATE task_cases
			SET status = 'error', error_type = $3, error_message = $4, completed_at = NOW(),
			    lease_batch_id = NULL, lease_allocation_id = NULL, lease_claimed_at = NULL, lease_expires_at = NULL, updated_at = NOW()
			WHERE task_id = $1 AND case_id = $2
		`, taskID, c.CaseID, errType, errMsg); err != nil {
			return domain.BatchSettleResult{}, nil, err
		}
	}
	for _, c := range requeuePending {
		if _, err := tx.Exec(ctx, `
			UPDATE task_cases
			SET status = 'pending', lease_batch_id = NULL, lease_allocation_id = NULL, lease_claimed_at = NULL, lease_expires_at = NULL, updated_at = NOW()
			WHERE task_id = $1 AND case_id = $2
		`, taskID, c.CaseID); err != nil {
			return domain.BatchSettleResult{}, nil, err
		}
	}

	if err := tx.Commit(ctx); err != nil {
		return domain.BatchSettleResult{}, nil, err
	}
	all, err := s.ListCasesByTask(ctx, taskID)
	return domain.BatchSettleResult{
		BatchID:        batchID,
		ErroredCases:   len(blameError),
		RequeuedCases:  len(requeuePending),
		CompletedCases: len(completed),
	}, all, err
}

func (s *Store) ReleaseBatch(ctx context.Context, taskID, batchID string, onlyUnfinished bool) (int, error) {
	query := `
		UPDATE task_cases
		SET status = 'pending', lease_batch_id = NULL, lease_allocation_id = NULL, lease_expires_at = NULL, updated_at = NOW()
		WHERE task_id = $1 AND lease_batch_id = $2
	`
	if onlyUnfinished {
		query += ` AND status IN ('pending', 'running')`
	}
	tag, err := s.pool.Exec(ctx, query, taskID, batchID)
	if err != nil {
		return 0, err
	}
	return int(tag.RowsAffected()), nil
}

func (s *Store) ReleaseAllocationBatches(ctx context.Context, taskID, allocationID string) (int, error) {
	tag, err := s.pool.Exec(ctx, `
		UPDATE task_cases
		SET status = 'pending', lease_batch_id = NULL, lease_allocation_id = NULL, lease_expires_at = NULL, updated_at = NOW()
		WHERE task_id = $1 AND lease_allocation_id = $2 AND status IN ('pending', 'running')
	`, taskID, allocationID)
	if err != nil {
		return 0, err
	}
	return int(tag.RowsAffected()), nil
}

func (s *Store) BatchUpsertCases(ctx context.Context, taskID string, items []domain.CaseResult) (int, int, []domain.CaseResult, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return 0, 0, nil, err
	}
	defer tx.Rollback(ctx)

	upserted := 0
	ignored := 0
	for _, item := range items {
		var curStatus string
		err := tx.QueryRow(ctx, `SELECT status FROM task_cases WHERE task_id = $1 AND case_id = $2 FOR UPDATE`, taskID, item.CaseID).Scan(&curStatus)
		if err != nil && !errors.Is(err, pgx.ErrNoRows) {
			return 0, 0, nil, err
		}
		if err == nil && !domain.CanTransitionCaseStatus(curStatus, item.Status) {
			ignored++
			continue
		}
		clearLease := domain.CaseStatusRank(item.Status) >= 2
		_, err = tx.Exec(ctx, `
			INSERT INTO task_cases (
				task_id, case_id, case_key, display_name, status, lease_batch_id,
				execution_time, error_message, error_type, stack_trace, output, machine_code, started_at, completed_at
			) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)
			ON CONFLICT (task_id, case_id) DO UPDATE SET
				case_key = EXCLUDED.case_key,
				display_name = COALESCE(NULLIF(EXCLUDED.display_name, ''), task_cases.display_name),
				status = EXCLUDED.status,
				lease_batch_id = COALESCE(NULLIF(EXCLUDED.lease_batch_id, ''), task_cases.lease_batch_id),
				lease_expires_at = CASE WHEN $15 THEN NULL ELSE task_cases.lease_expires_at END,
				execution_time = COALESCE(EXCLUDED.execution_time, task_cases.execution_time),
				error_message = COALESCE(NULLIF(EXCLUDED.error_message, ''), task_cases.error_message),
				error_type = COALESCE(NULLIF(EXCLUDED.error_type, ''), task_cases.error_type),
				stack_trace = COALESCE(NULLIF(EXCLUDED.stack_trace, ''), task_cases.stack_trace),
				output = COALESCE(NULLIF(EXCLUDED.output, ''), task_cases.output),
				machine_code = COALESCE(NULLIF(EXCLUDED.machine_code, ''), task_cases.machine_code),
				started_at = COALESCE(EXCLUDED.started_at, task_cases.started_at),
				completed_at = COALESCE(EXCLUDED.completed_at, task_cases.completed_at),
				updated_at = NOW()
		`, taskID, item.CaseID, item.CaseKey, item.DisplayName, item.Status, item.LeaseBatchID,
			item.ExecutionTime, item.ErrorMessage, item.ErrorType, item.StackTrace, item.Output,
			item.MachineCode, item.StartedAt, item.CompletedAt, clearLease,
		)
		if err != nil {
			return 0, 0, nil, err
		}
		upserted++
	}

	if err := tx.Commit(ctx); err != nil {
		return 0, 0, nil, err
	}
	all, err := s.ListCasesByTask(ctx, taskID)
	return upserted, ignored, all, err
}

func (s *Store) ListCasesByTask(ctx context.Context, taskID string) ([]domain.CaseResult, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT task_id, case_id, case_key, COALESCE(display_name,''), status,
		       COALESCE(lease_batch_id,''), COALESCE(lease_allocation_id,''), lease_expires_at, attempt_count,
		       execution_time, started_at, completed_at, COALESCE(error_message,''), COALESCE(error_type,''),
		       COALESCE(stack_trace,''), COALESCE(output,''), COALESCE(machine_code,''), updated_at
		FROM task_cases WHERE task_id = $1 ORDER BY id ASC
	`, taskID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []domain.CaseResult
	for rows.Next() {
		var c domain.CaseResult
		if err := rows.Scan(
			&c.TaskID, &c.CaseID, &c.CaseKey, &c.DisplayName, &c.Status,
			&c.LeaseBatchID, &c.LeaseAllocationID, &c.LeaseExpiresAt, &c.Attempt,
			&c.ExecutionTime, &c.StartedAt, &c.CompletedAt, &c.ErrorMessage, &c.ErrorType,
			&c.StackTrace, &c.Output, &c.MachineCode, &c.UpdatedAt,
		); err != nil {
			return nil, err
		}
		out = append(out, c)
	}
	return out, rows.Err()
}

// --- Shards ---

func (s *Store) SaveShard(ctx context.Context, meta domain.ShardMeta, payload []byte) (domain.ShardMeta, error) {
	taskDir := filepath.Join(s.shardDir, meta.TaskID)
	if err := os.MkdirAll(taskDir, 0o755); err != nil {
		return domain.ShardMeta{}, err
	}
	fullPath := filepath.Join(taskDir, meta.ShardID+".bin")
	if err := os.WriteFile(fullPath, payload, 0o644); err != nil {
		return domain.ShardMeta{}, err
	}
	meta.SizeBytes = int64(len(payload))
	err := s.pool.QueryRow(ctx, `
		INSERT INTO task_shards (shard_id, task_id, batch_id, machine_code, kind, shard_name, storage_path, size_bytes, sha256)
		VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
		RETURNING created_at
	`, meta.ShardID, meta.TaskID, meta.BatchID, meta.MachineCode, meta.Kind, meta.ShardName, fullPath, meta.SizeBytes, meta.SHA256).
		Scan(&meta.CreatedAt)
	if err != nil {
		_ = os.Remove(fullPath)
		return domain.ShardMeta{}, mapPGError(err)
	}
	return meta, nil
}

func (s *Store) ListShards(ctx context.Context, taskID, kind string) ([]domain.ShardMeta, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT shard_id, task_id, COALESCE(batch_id,''), COALESCE(machine_code,''), kind, shard_name, size_bytes, COALESCE(sha256,''), created_at
		FROM task_shards
		WHERE task_id = $1 AND ($2 = '' OR LOWER(kind) = LOWER($2))
		ORDER BY created_at ASC
	`, taskID, kind)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []domain.ShardMeta
	for rows.Next() {
		var m domain.ShardMeta
		if err := rows.Scan(&m.ShardID, &m.TaskID, &m.BatchID, &m.MachineCode, &m.Kind, &m.ShardName, &m.SizeBytes, &m.SHA256, &m.CreatedAt); err != nil {
			return nil, err
		}
		m.DownloadPath = fmt.Sprintf("/api/v1/open/runs/%s/shards/%s/download", m.TaskID, m.ShardID)
		out = append(out, m)
	}
	return out, rows.Err()
}

func (s *Store) GetShard(ctx context.Context, taskID, shardID string) (domain.ShardMeta, []byte, error) {
	var m domain.ShardMeta
	var storagePath string
	err := s.pool.QueryRow(ctx, `
		SELECT shard_id, task_id, COALESCE(batch_id,''), COALESCE(machine_code,''), kind, shard_name, storage_path, size_bytes, COALESCE(sha256,''), created_at
		FROM task_shards WHERE task_id = $1 AND shard_id = $2
	`, taskID, shardID).Scan(&m.ShardID, &m.TaskID, &m.BatchID, &m.MachineCode, &m.Kind, &m.ShardName, &storagePath, &m.SizeBytes, &m.SHA256, &m.CreatedAt)
	if err != nil {
		return domain.ShardMeta{}, nil, mapPGError(err)
	}
	data, err := os.ReadFile(storagePath)
	if err != nil {
		return domain.ShardMeta{}, nil, err
	}
	m.DownloadPath = fmt.Sprintf("/api/v1/open/runs/%s/shards/%s/download", m.TaskID, m.ShardID)
	return m, data, nil
}

// --- Run Tokens ---

func (s *Store) CreateRunToken(ctx context.Context, tok domain.RunToken) error {
	var allocID *string
	if strings.TrimSpace(tok.AllocationID) != "" {
		allocID = &tok.AllocationID
	}
	_, err := s.pool.Exec(ctx, `
		INSERT INTO task_run_tokens (id, token_hash, task_id, allocation_id, machine_code, role, expires_at)
		VALUES ($1,$2,$3,$4,$5,$6,$7)
	`, tok.ID, tok.TokenHash, tok.TaskID, allocID, tok.MachineCode, tok.Role, tok.ExpiresAt)
	return mapPGError(err)
}

func (s *Store) GetRunTokenByHash(ctx context.Context, tokenHash string) (domain.RunToken, error) {
	var t domain.RunToken
	var allocID, machineCode, revokeReason *string
	err := s.pool.QueryRow(ctx, `
		SELECT id, token_hash, task_id, allocation_id, machine_code, role, expires_at, revoked_at, revoke_reason, created_at
		FROM task_run_tokens WHERE token_hash = $1
	`, tokenHash).Scan(&t.ID, &t.TokenHash, &t.TaskID, &allocID, &machineCode, &t.Role, &t.ExpiresAt, &t.RevokedAt, &revokeReason, &t.CreatedAt)
	if err != nil {
		return domain.RunToken{}, mapPGError(err)
	}
	if allocID != nil {
		t.AllocationID = *allocID
	}
	if machineCode != nil {
		t.MachineCode = *machineCode
	}
	if revokeReason != nil {
		t.RevokeReason = *revokeReason
	}
	return t, nil
}

func (s *Store) RevokeRunTokensByTask(ctx context.Context, taskID, reason string) error {
	_, err := s.pool.Exec(ctx, `
		UPDATE task_run_tokens SET revoked_at = NOW(), revoke_reason = $2
		WHERE task_id = $1 AND revoked_at IS NULL
	`, taskID, reason)
	return err
}

func (s *Store) RevokeRunTokensByAllocation(ctx context.Context, allocationID, reason string) error {
	_, err := s.pool.Exec(ctx, `
		UPDATE task_run_tokens SET revoked_at = NOW(), revoke_reason = $2
		WHERE allocation_id = $1 AND revoked_at IS NULL
	`, allocationID, reason)
	return err
}

// --- Logs ---

func (s *Store) AppendLogBatch(ctx context.Context, batch domain.LogBatch) (int64, error) {
	if len(batch.Items) == 0 {
		return 0, nil
	}
	startSeq := batch.Items[0].Sequence
	endSeq := batch.Items[len(batch.Items)-1].Sequence
	itemsJSON, _ := json.Marshal(batch.Items)
	_, err := s.pool.Exec(ctx, `
		INSERT INTO execution_log_batches (task_id, execution_id, machine_code, session_id, start_sequence, end_sequence, items)
		VALUES ($1,$2,$3,$4,$5,$6,$7)
		ON CONFLICT (session_id, start_sequence, end_sequence) DO NOTHING
	`, batch.TaskID, batch.ExecutionID, batch.MachineCode, batch.SessionID, startSeq, endSeq, itemsJSON)
	if err != nil {
		return 0, err
	}
	return endSeq, nil
}

func (s *Store) ListLogsByTask(ctx context.Context, taskID string) ([]domain.LogBatch, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT task_id, execution_id, machine_code, session_id, items
		FROM execution_log_batches WHERE task_id = $1 ORDER BY id ASC
	`, taskID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []domain.LogBatch
	for rows.Next() {
		var b domain.LogBatch
		var itemsB []byte
		if err := rows.Scan(&b.TaskID, &b.ExecutionID, &b.MachineCode, &b.SessionID, &itemsB); err != nil {
			return nil, err
		}
		_ = json.Unmarshal(itemsB, &b.Items)
		out = append(out, b)
	}
	return out, rows.Err()
}
