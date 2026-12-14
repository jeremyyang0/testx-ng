package postgres

import (
	"context"
	"encoding/json"
	"sort"
	"strings"
	"time"

	"testx/internal/domain"
	"testx/internal/store"
)

// --- Machine Delete, Project Sync, Task History & Favorites ---

func (s *Store) syncProjectMachinesFromProject(ctx context.Context, projectID string, machineCodes []string) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return
	}
	defer func() { _ = tx.Rollback(ctx) }()

	_, _ = tx.Exec(ctx, `DELETE FROM project_machines WHERE project_id = $1`, projectID)
	for _, raw := range machineCodes {
		code := strings.TrimSpace(raw)
		if code == "" {
			continue
		}
		_, _ = tx.Exec(ctx, `
			INSERT INTO project_machines (project_id, machine_code)
			SELECT $1, m.machine_code FROM machines m WHERE m.machine_code = $2
			ON CONFLICT (project_id, machine_code) DO NOTHING
		`, projectID, code)
	}
	_ = tx.Commit(ctx)
}

func (s *Store) DeleteMachine(ctx context.Context, machineCode string) error {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return err
	}
	defer func() { _ = tx.Rollback(ctx) }()

	tag, err := tx.Exec(ctx, `DELETE FROM machines WHERE machine_code = $1`, machineCode)
	if err != nil {
		return mapPGError(err)
	}
	if tag.RowsAffected() == 0 {
		return store.ErrNotFound
	}

	// 同步从存量项目 machine_codes JSONB 数组中清理已删除的机器码
	rows, err := tx.Query(ctx, `SELECT id, machine_codes FROM projects`)
	if err == nil {
		type projPatch struct {
			id    string
			codes []string
		}
		var patches []projPatch
		for rows.Next() {
			var pid string
			var raw []byte
			if rows.Scan(&pid, &raw) != nil {
				continue
			}
			var codes []string
			_ = json.Unmarshal(raw, &codes)
			filtered := make([]string, 0, len(codes))
			changed := false
			for _, c := range codes {
				if c == machineCode {
					changed = true
					continue
				}
				filtered = append(filtered, c)
			}
			if changed {
				patches = append(patches, projPatch{id: pid, codes: filtered})
			}
		}
		rows.Close()
		for _, p := range patches {
			b, _ := json.Marshal(p.codes)
			_, _ = tx.Exec(ctx, `UPDATE projects SET machine_codes = $2, updated_at = NOW() WHERE id = $1`, p.id, b)
		}
	}

	return tx.Commit(ctx)
}

func (s *Store) SetMachineProjects(ctx context.Context, machineCode string, projectIDs []string) error {
	if _, err := s.GetMachine(ctx, machineCode); err != nil {
		return err
	}
	want := make(map[string]bool, len(projectIDs))
	for _, raw := range projectIDs {
		if id := strings.TrimSpace(raw); id != "" {
			want[id] = true
		}
	}

	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return err
	}
	defer func() { _ = tx.Rollback(ctx) }()

	if _, err := tx.Exec(ctx, `DELETE FROM project_machines WHERE machine_code = $1`, machineCode); err != nil {
		return mapPGError(err)
	}
	for pid := range want {
		_, _ = tx.Exec(ctx, `
			INSERT INTO project_machines (project_id, machine_code)
			SELECT p.id, $2 FROM projects p WHERE p.id = $1
			ON CONFLICT (project_id, machine_code) DO NOTHING
		`, pid, machineCode)
	}

	rows, err := tx.Query(ctx, `SELECT id, machine_codes FROM projects`)
	if err != nil {
		return mapPGError(err)
	}
	type projPatch struct {
		id    string
		codes []string
	}
	var patches []projPatch
	for rows.Next() {
		var pid string
		var raw []byte
		if rows.Scan(&pid, &raw) != nil {
			continue
		}
		var codes []string
		_ = json.Unmarshal(raw, &codes)
		has := false
		filtered := make([]string, 0, len(codes)+1)
		for _, c := range codes {
			if c == machineCode {
				has = true
				if want[pid] {
					filtered = append(filtered, c)
				}
				continue
			}
			filtered = append(filtered, c)
		}
		if want[pid] && !has {
			filtered = append(filtered, machineCode)
			patches = append(patches, projPatch{id: pid, codes: filtered})
		} else if !want[pid] && has {
			patches = append(patches, projPatch{id: pid, codes: filtered})
		}
	}
	rows.Close()

	for _, p := range patches {
		b, _ := json.Marshal(p.codes)
		if _, err := tx.Exec(ctx, `UPDATE projects SET machine_codes = $2, updated_at = NOW() WHERE id = $1`, p.id, b); err != nil {
			return mapPGError(err)
		}
	}

	return tx.Commit(ctx)
}

func (s *Store) ListMachineProjectMap(ctx context.Context) (map[string][]string, error) {
	result := make(map[string]map[string]struct{})
	add := func(code, pid string) {
		code = strings.TrimSpace(code)
		pid = strings.TrimSpace(pid)
		if code == "" || pid == "" {
			return
		}
		if result[code] == nil {
			result[code] = make(map[string]struct{})
		}
		result[code][pid] = struct{}{}
	}

	rows, err := s.pool.Query(ctx, `SELECT project_id, machine_code FROM project_machines`)
	if err == nil {
		for rows.Next() {
			var pid, code string
			if rows.Scan(&pid, &code) == nil {
				add(code, pid)
			}
		}
		rows.Close()
	}

	prows, err := s.pool.Query(ctx, `SELECT id, machine_codes FROM projects`)
	if err != nil {
		return nil, err
	}
	defer prows.Close()
	for prows.Next() {
		var pid string
		var raw []byte
		if prows.Scan(&pid, &raw) != nil {
			continue
		}
		var codes []string
		_ = json.Unmarshal(raw, &codes)
		for _, c := range codes {
			add(c, pid)
		}
	}

	out := make(map[string][]string, len(result))
	for code, set := range result {
		ids := make([]string, 0, len(set))
		for pid := range set {
			ids = append(ids, pid)
		}
		sort.Strings(ids)
		out[code] = ids
	}
	return out, nil
}

func (s *Store) ListTasksByMachine(ctx context.Context, machineCode string, limit int) ([]domain.Task, error) {
	if limit <= 0 || limit > 200 {
		limit = 30
	}
	rows, err := s.pool.Query(ctx, `
		SELECT DISTINCT t.id, t.created_at
		FROM tasks t
		JOIN task_machine_allocations a ON a.task_id = t.id
		WHERE a.machine_code = $1
		ORDER BY t.created_at DESC
		LIMIT $2
	`, machineCode, limit)
	if err != nil {
		return nil, err
	}
	var ids []string
	for rows.Next() {
		var id string
		var createdAt time.Time
		if rows.Scan(&id, &createdAt) == nil {
			ids = append(ids, id)
		}
	}
	rows.Close()
	out := make([]domain.Task, 0, len(ids))
	for _, id := range ids {
		if t, gErr := s.GetTask(ctx, id); gErr == nil {
			out = append(out, t)
		}
	}
	return out, nil
}

func (s *Store) ListFavoriteMachineCodes(ctx context.Context, userID string) ([]string, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT machine_code FROM user_machine_favorites
		WHERE user_id = $1 ORDER BY created_at DESC
	`, userID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	out := make([]string, 0)
	for rows.Next() {
		var code string
		if err := rows.Scan(&code); err != nil {
			return nil, err
		}
		out = append(out, code)
	}
	return out, rows.Err()
}

func (s *Store) AddFavoriteMachine(ctx context.Context, userID, machineCode string) error {
	if _, err := s.GetMachine(ctx, machineCode); err != nil {
		return err
	}
	_, err := s.pool.Exec(ctx, `
		INSERT INTO user_machine_favorites (user_id, machine_code)
		VALUES ($1, $2)
		ON CONFLICT (user_id, machine_code) DO NOTHING
	`, userID, machineCode)
	return mapPGError(err)
}

func (s *Store) RemoveFavoriteMachine(ctx context.Context, userID, machineCode string) error {
	_, err := s.pool.Exec(ctx, `
		DELETE FROM user_machine_favorites WHERE user_id = $1 AND machine_code = $2
	`, userID, machineCode)
	return mapPGError(err)
}

// --- HCI Clusters ---

const hciClusterSelectColumns = `
	id, name, provider_type, base_url, auth_type, auth_username,
	auth_secret_ciphertext, auth_secret_nonce, auth_header_name,
	extra_headers_ciphertext, extra_headers_nonce, extra_header_keys,
	provider_options, verify_ssl, timeout_seconds, enabled, auto_schedule_enabled, description,
	max_vcpu_budget, max_memory_mb_budget, max_running_vms,
	min_free_vcpu_reserve, min_free_memory_mb_reserve, max_cpu_usage_percent,
	max_concurrent_booting, idle_shutdown_minutes, min_boot_hold_minutes,
	boot_timeout_seconds, graceful_shutdown_timeout_seconds, warm_standby_count,
	last_capacity_snapshot, last_synced_at, last_error, created_at, updated_at
`

func scanHCIClusterRow(scanner interface{ Scan(dest ...any) error }) (domain.HCICluster, error) {
	var c domain.HCICluster
	var extraKeysB, optsB, capB []byte
	err := scanner.Scan(
		&c.ID, &c.Name, &c.ProviderType, &c.BaseURL, &c.AuthType, &c.AuthUsername,
		&c.AuthSecretCiphertext, &c.AuthSecretNonce, &c.AuthHeaderName,
		&c.ExtraHeadersCiphertext, &c.ExtraHeadersNonce, &extraKeysB,
		&optsB, &c.VerifySSL, &c.TimeoutSeconds, &c.Enabled, &c.AutoScheduleEnabled, &c.Description,
		&c.MaxVCPUBudget, &c.MaxMemoryMBBudget, &c.MaxRunningVMs,
		&c.MinFreeVCPUReserve, &c.MinFreeMemoryMBReserve, &c.MaxCPUUsagePercent,
		&c.MaxConcurrentBooting, &c.IdleShutdownMinutes, &c.MinBootHoldMinutes,
		&c.BootTimeoutSeconds, &c.GracefulShutdownTimeoutSeconds, &c.WarmStandbyCount,
		&capB, &c.LastSyncedAt, &c.LastError, &c.CreatedAt, &c.UpdatedAt,
	)
	if err != nil {
		return domain.HCICluster{}, err
	}
	c.HasAuthSecret = c.AuthSecretCiphertext != ""
	_ = json.Unmarshal(extraKeysB, &c.ExtraHeaderKeys)
	_ = json.Unmarshal(optsB, &c.ProviderOptions)
	if len(capB) > 0 && string(capB) != "null" {
		var snap domain.HCICapacitySnapshot
		if json.Unmarshal(capB, &snap) == nil {
			c.LastCapacitySnapshot = &snap
		}
	}
	return c, nil
}

func (s *Store) CreateHCICluster(ctx context.Context, c domain.HCICluster) (domain.HCICluster, error) {
	extraKeysB, _ := json.Marshal(nonNilStringSlice(c.ExtraHeaderKeys))
	opts := c.ProviderOptions
	if opts == nil {
		opts = map[string]any{}
	}
	optsB, _ := json.Marshal(opts)
	var capJSON []byte
	if c.LastCapacitySnapshot != nil {
		capJSON, _ = json.Marshal(c.LastCapacitySnapshot)
	}
	err := s.pool.QueryRow(ctx, `
		INSERT INTO hci_clusters (
			id, name, provider_type, base_url, auth_type, auth_username,
			auth_secret_ciphertext, auth_secret_nonce, auth_header_name,
			extra_headers_ciphertext, extra_headers_nonce, extra_header_keys,
			provider_options, verify_ssl, timeout_seconds, enabled, auto_schedule_enabled, description,
			max_vcpu_budget, max_memory_mb_budget, max_running_vms,
			min_free_vcpu_reserve, min_free_memory_mb_reserve, max_cpu_usage_percent,
			max_concurrent_booting, idle_shutdown_minutes, min_boot_hold_minutes,
			boot_timeout_seconds, graceful_shutdown_timeout_seconds, warm_standby_count,
			last_capacity_snapshot, last_synced_at, last_error
		) VALUES (
			$1,$2,$3,$4,$5,$6,
			$7,$8,$9,
			$10,$11,$12,
			$13,$14,$15,$16,$17,$18,
			$19,$20,$21,
			$22,$23,$24,
			$25,$26,$27,
			$28,$29,$30,
			$31,$32,$33
		)
		RETURNING created_at, updated_at
	`,
		c.ID, c.Name, c.ProviderType, c.BaseURL, c.AuthType, c.AuthUsername,
		c.AuthSecretCiphertext, c.AuthSecretNonce, c.AuthHeaderName,
		c.ExtraHeadersCiphertext, c.ExtraHeadersNonce, extraKeysB,
		optsB, c.VerifySSL, c.TimeoutSeconds, c.Enabled, c.AutoScheduleEnabled, c.Description,
		c.MaxVCPUBudget, c.MaxMemoryMBBudget, c.MaxRunningVMs,
		c.MinFreeVCPUReserve, c.MinFreeMemoryMBReserve, c.MaxCPUUsagePercent,
		c.MaxConcurrentBooting, c.IdleShutdownMinutes, c.MinBootHoldMinutes,
		c.BootTimeoutSeconds, c.GracefulShutdownTimeoutSeconds, c.WarmStandbyCount,
		capJSON, c.LastSyncedAt, c.LastError,
	).Scan(&c.CreatedAt, &c.UpdatedAt)
	if err != nil {
		return domain.HCICluster{}, mapPGError(err)
	}
	c.HasAuthSecret = c.AuthSecretCiphertext != ""
	return c, nil
}

func (s *Store) UpdateHCICluster(ctx context.Context, c domain.HCICluster) (domain.HCICluster, error) {
	extraKeysB, _ := json.Marshal(nonNilStringSlice(c.ExtraHeaderKeys))
	opts := c.ProviderOptions
	if opts == nil {
		opts = map[string]any{}
	}
	optsB, _ := json.Marshal(opts)
	var capJSON []byte
	if c.LastCapacitySnapshot != nil {
		capJSON, _ = json.Marshal(c.LastCapacitySnapshot)
	}
	err := s.pool.QueryRow(ctx, `
		UPDATE hci_clusters SET
			name = $2, provider_type = $3, base_url = $4, auth_type = $5, auth_username = $6,
			auth_secret_ciphertext = $7, auth_secret_nonce = $8, auth_header_name = $9,
			extra_headers_ciphertext = $10, extra_headers_nonce = $11, extra_header_keys = $12,
			provider_options = $13, verify_ssl = $14, timeout_seconds = $15, enabled = $16,
			auto_schedule_enabled = $17, description = $18,
			max_vcpu_budget = $19, max_memory_mb_budget = $20, max_running_vms = $21,
			min_free_vcpu_reserve = $22, min_free_memory_mb_reserve = $23, max_cpu_usage_percent = $24,
			max_concurrent_booting = $25, idle_shutdown_minutes = $26, min_boot_hold_minutes = $27,
			boot_timeout_seconds = $28, graceful_shutdown_timeout_seconds = $29, warm_standby_count = $30,
			last_capacity_snapshot = $31, last_synced_at = $32, last_error = $33, updated_at = NOW()
		WHERE id = $1
		RETURNING created_at, updated_at
	`,
		c.ID, c.Name, c.ProviderType, c.BaseURL, c.AuthType, c.AuthUsername,
		c.AuthSecretCiphertext, c.AuthSecretNonce, c.AuthHeaderName,
		c.ExtraHeadersCiphertext, c.ExtraHeadersNonce, extraKeysB,
		optsB, c.VerifySSL, c.TimeoutSeconds, c.Enabled, c.AutoScheduleEnabled, c.Description,
		c.MaxVCPUBudget, c.MaxMemoryMBBudget, c.MaxRunningVMs,
		c.MinFreeVCPUReserve, c.MinFreeMemoryMBReserve, c.MaxCPUUsagePercent,
		c.MaxConcurrentBooting, c.IdleShutdownMinutes, c.MinBootHoldMinutes,
		c.BootTimeoutSeconds, c.GracefulShutdownTimeoutSeconds, c.WarmStandbyCount,
		capJSON, c.LastSyncedAt, c.LastError,
	).Scan(&c.CreatedAt, &c.UpdatedAt)
	if err != nil {
		return domain.HCICluster{}, mapPGError(err)
	}
	c.HasAuthSecret = c.AuthSecretCiphertext != ""
	return c, nil
}

func (s *Store) GetHCICluster(ctx context.Context, id string) (domain.HCICluster, error) {
	c, err := scanHCIClusterRow(s.pool.QueryRow(ctx, `SELECT `+hciClusterSelectColumns+` FROM hci_clusters WHERE id = $1`, id))
	if err != nil {
		return domain.HCICluster{}, mapPGError(err)
	}
	return c, nil
}

func (s *Store) ListHCIClusters(ctx context.Context) ([]domain.HCICluster, error) {
	rows, err := s.pool.Query(ctx, `SELECT `+hciClusterSelectColumns+` FROM hci_clusters ORDER BY created_at DESC, name ASC`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	out := make([]domain.HCICluster, 0)
	for rows.Next() {
		c, err := scanHCIClusterRow(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, c)
	}
	return out, rows.Err()
}

func (s *Store) DeleteHCICluster(ctx context.Context, id string) error {
	tag, err := s.pool.Exec(ctx, `DELETE FROM hci_clusters WHERE id = $1`, id)
	if err != nil {
		return mapPGError(err)
	}
	if tag.RowsAffected() == 0 {
		return store.ErrNotFound
	}
	return nil
}

// --- HCI Power Operations ---

const hciPowerOpSelectColumns = `
	id, cluster_id, machine_code, vm_id, action, status, trigger_source,
	trigger_task_id, reason, provider_task_id, requested_by_user_id,
	started_at, completed_at, error_message, created_at, updated_at
`

func scanHCIPowerOp(scanner interface{ Scan(dest ...any) error }) (domain.HCIPowerOperation, error) {
	var op domain.HCIPowerOperation
	err := scanner.Scan(
		&op.ID, &op.ClusterID, &op.MachineCode, &op.VMID, &op.Action, &op.Status, &op.TriggerSource,
		&op.TriggerTaskID, &op.Reason, &op.ProviderTaskID, &op.RequestedByUserID,
		&op.StartedAt, &op.CompletedAt, &op.ErrorMessage, &op.CreatedAt, &op.UpdatedAt,
	)
	return op, err
}

func (s *Store) CreateHCIPowerOperation(ctx context.Context, op domain.HCIPowerOperation) (domain.HCIPowerOperation, error) {
	err := s.pool.QueryRow(ctx, `
		INSERT INTO hci_power_operations (
			id, cluster_id, machine_code, vm_id, action, status, trigger_source,
			trigger_task_id, reason, provider_task_id, requested_by_user_id,
			started_at, completed_at, error_message
		) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)
		RETURNING created_at, updated_at
	`,
		op.ID, op.ClusterID, op.MachineCode, op.VMID, op.Action, op.Status, op.TriggerSource,
		op.TriggerTaskID, op.Reason, op.ProviderTaskID, op.RequestedByUserID,
		op.StartedAt, op.CompletedAt, op.ErrorMessage,
	).Scan(&op.CreatedAt, &op.UpdatedAt)
	if err != nil {
		return domain.HCIPowerOperation{}, mapPGError(err)
	}
	return op, nil
}

func (s *Store) UpdateHCIPowerOperation(ctx context.Context, op domain.HCIPowerOperation) error {
	tag, err := s.pool.Exec(ctx, `
		UPDATE hci_power_operations SET
			status = $2, provider_task_id = $3, reason = $4,
			started_at = $5, completed_at = $6, error_message = $7, updated_at = NOW()
		WHERE id = $1
	`, op.ID, op.Status, op.ProviderTaskID, op.Reason, op.StartedAt, op.CompletedAt, op.ErrorMessage)
	if err != nil {
		return mapPGError(err)
	}
	if tag.RowsAffected() == 0 {
		return store.ErrNotFound
	}
	return nil
}

func (s *Store) GetHCIPowerOperation(ctx context.Context, id string) (domain.HCIPowerOperation, error) {
	op, err := scanHCIPowerOp(s.pool.QueryRow(ctx, `SELECT `+hciPowerOpSelectColumns+` FROM hci_power_operations WHERE id = $1`, id))
	if err != nil {
		return domain.HCIPowerOperation{}, mapPGError(err)
	}
	return op, nil
}

func (s *Store) ListHCIPowerOperations(ctx context.Context, clusterID string, limit int) ([]domain.HCIPowerOperation, error) {
	if limit <= 0 || limit > 200 {
		limit = 50
	}
	var rows interface {
		Next() bool
		Scan(...any) error
		Close()
		Err() error
	}
	var err error
	if strings.TrimSpace(clusterID) != "" {
		rows, err = s.pool.Query(ctx, `
			SELECT `+hciPowerOpSelectColumns+` FROM hci_power_operations
			WHERE cluster_id = $1 ORDER BY created_at DESC LIMIT $2
		`, clusterID, limit)
	} else {
		rows, err = s.pool.Query(ctx, `
			SELECT `+hciPowerOpSelectColumns+` FROM hci_power_operations
			ORDER BY created_at DESC LIMIT $1
		`, limit)
	}
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	out := make([]domain.HCIPowerOperation, 0)
	for rows.Next() {
		op, err := scanHCIPowerOp(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, op)
	}
	return out, rows.Err()
}

func (s *Store) ListActiveHCIPowerOperations(ctx context.Context) ([]domain.HCIPowerOperation, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT `+hciPowerOpSelectColumns+` FROM hci_power_operations
		WHERE status IN ('pending', 'dispatched', 'graceful_stopping', 'waiting_ready')
		ORDER BY created_at ASC
	`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	out := make([]domain.HCIPowerOperation, 0)
	for rows.Next() {
		op, err := scanHCIPowerOp(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, op)
	}
	return out, rows.Err()
}

// --- System Alerts ---

func scanSystemAlert(scanner interface{ Scan(dest ...any) error }) (domain.SystemAlert, error) {
	var a domain.SystemAlert
	var payloadB []byte
	err := scanner.Scan(
		&a.ID, &a.Level, &a.Status, &a.Source, &a.Fingerprint,
		&a.Title, &a.Message, &payloadB, &a.ResolvedAt, &a.ResolvedBy,
		&a.CreatedAt, &a.UpdatedAt,
	)
	if err != nil {
		return domain.SystemAlert{}, err
	}
	_ = json.Unmarshal(payloadB, &a.Payload)
	return a, nil
}

func (s *Store) UpsertSystemAlert(ctx context.Context, alert domain.SystemAlert) (domain.SystemAlert, error) {
	payload := alert.Payload
	if payload == nil {
		payload = map[string]any{}
	}
	payloadB, _ := json.Marshal(payload)

	// 同指纹存在未处理告警时原地刷新，避免周期巡检重复刷屏
	if alert.Fingerprint != "" && alert.Status == domain.AlertStatusOpen {
		var existingID string
		err := s.pool.QueryRow(ctx, `
			SELECT id FROM system_alerts
			WHERE fingerprint = $1 AND status = 'open'
			ORDER BY created_at DESC LIMIT 1
		`, alert.Fingerprint).Scan(&existingID)
		if err == nil && existingID != "" {
			updated, uErr := scanSystemAlert(s.pool.QueryRow(ctx, `
				UPDATE system_alerts SET
					level = $2, source = $3, title = $4, message = $5, payload = $6, updated_at = NOW()
				WHERE id = $1
				RETURNING id, level, status, source, fingerprint, title, message, payload, resolved_at, resolved_by, created_at, updated_at
			`, existingID, alert.Level, alert.Source, alert.Title, alert.Message, payloadB))
			if uErr == nil {
				return updated, nil
			}
		}
	}

	created, err := scanSystemAlert(s.pool.QueryRow(ctx, `
		INSERT INTO system_alerts (id, level, status, source, fingerprint, title, message, payload)
		VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
		RETURNING id, level, status, source, fingerprint, title, message, payload, resolved_at, resolved_by, created_at, updated_at
	`, alert.ID, alert.Level, alert.Status, alert.Source, alert.Fingerprint, alert.Title, alert.Message, payloadB))
	if err != nil {
		return domain.SystemAlert{}, mapPGError(err)
	}
	return created, nil
}

func (s *Store) GetSystemAlert(ctx context.Context, id string) (domain.SystemAlert, error) {
	a, err := scanSystemAlert(s.pool.QueryRow(ctx, `
		SELECT id, level, status, source, fingerprint, title, message, payload, resolved_at, resolved_by, created_at, updated_at
		FROM system_alerts WHERE id = $1
	`, id))
	if err != nil {
		return domain.SystemAlert{}, mapPGError(err)
	}
	return a, nil
}

func (s *Store) ListSystemAlerts(ctx context.Context, status, source string, limit int) ([]domain.SystemAlert, error) {
	if limit <= 0 || limit > 200 {
		limit = 50
	}
	query := `
		SELECT id, level, status, source, fingerprint, title, message, payload, resolved_at, resolved_by, created_at, updated_at
		FROM system_alerts WHERE 1=1
	`
	args := make([]any, 0, 3)
	idx := 1
	if status != "" {
		query += ` AND status = $` + string(rune('0'+idx))
		args = append(args, status)
		idx++
	}
	if source != "" {
		query += ` AND source = $` + string(rune('0'+idx))
		args = append(args, source)
		idx++
	}
	query += ` ORDER BY updated_at DESC LIMIT $` + string(rune('0'+idx))
	args = append(args, limit)

	rows, err := s.pool.Query(ctx, query, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	out := make([]domain.SystemAlert, 0)
	for rows.Next() {
		a, err := scanSystemAlert(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, a)
	}
	return out, rows.Err()
}

func (s *Store) ResolveSystemAlert(ctx context.Context, id, resolvedBy string) (domain.SystemAlert, error) {
	a, err := scanSystemAlert(s.pool.QueryRow(ctx, `
		UPDATE system_alerts
		SET status = 'resolved', resolved_at = NOW(), resolved_by = $2, updated_at = NOW()
		WHERE id = $1
		RETURNING id, level, status, source, fingerprint, title, message, payload, resolved_at, resolved_by, created_at, updated_at
	`, id, resolvedBy))
	if err != nil {
		return domain.SystemAlert{}, mapPGError(err)
	}
	return a, nil
}

func (s *Store) ResolveSystemAlertsBatch(ctx context.Context, ids []string, resolvedBy string) (int, error) {
	if len(ids) == 0 {
		tag, err := s.pool.Exec(ctx, `
			UPDATE system_alerts
			SET status = 'resolved', resolved_at = NOW(), resolved_by = $1, updated_at = NOW()
			WHERE status = 'open'
		`, resolvedBy)
		if err != nil {
			return 0, mapPGError(err)
		}
		return int(tag.RowsAffected()), nil
	}
	tag, err := s.pool.Exec(ctx, `
		UPDATE system_alerts
		SET status = 'resolved', resolved_at = NOW(), resolved_by = $2, updated_at = NOW()
		WHERE id = ANY($1) AND status = 'open'
	`, ids, resolvedBy)
	if err != nil {
		return 0, mapPGError(err)
	}
	return int(tag.RowsAffected()), nil
}

func (s *Store) CountOpenSystemAlerts(ctx context.Context) (int, error) {
	var count int
	err := s.pool.QueryRow(ctx, `SELECT COUNT(*) FROM system_alerts WHERE status = 'open'`).Scan(&count)
	return count, err
}
