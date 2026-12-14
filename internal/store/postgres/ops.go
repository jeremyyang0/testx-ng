package postgres

import (
	"context"
	"encoding/json"
	"time"

	"testx/internal/domain"
	"testx/internal/store"
)

func (s *Store) UpdateProject(ctx context.Context, proj domain.Project) (domain.Project, error) {
	typesJSON, _ := json.Marshal(nonNilStringSlice(proj.ProjectTypes))
	overrideJSON, _ := json.Marshal(proj.ExecutionSpecOverride)
	machinesJSON, _ := json.Marshal(nonNilStringSlice(proj.MachineCodes))
	err := s.pool.QueryRow(ctx, `
		UPDATE projects
		SET name = $2, description = $3, repository = $4, project_types = $5, framework_name = $6,
		    support_distributed = $7, require_failure_handling = $8, automation_coverage = $9,
		    execution_spec_override = $10, machine_codes = $11,
		    git_credential_id = $12, updated_at = NOW()
		WHERE id = $1
		RETURNING created_at, updated_at
	`, proj.ID, proj.Name, proj.Description, proj.Repository, typesJSON, proj.FrameworkName,
		proj.SupportDistributed, proj.RequireFailureHandling, proj.AutomationCoverage,
		overrideJSON, machinesJSON, proj.GitCredentialID).
		Scan(&proj.CreatedAt, &proj.UpdatedAt)
	if err != nil {
		return domain.Project{}, mapPGError(err)
	}
	s.syncProjectMachinesFromProject(ctx, proj.ID, proj.MachineCodes)
	return proj, nil
}

func (s *Store) DeleteProject(ctx context.Context, id string) error {
	tag, err := s.pool.Exec(ctx, `DELETE FROM projects WHERE id = $1`, id)
	if err != nil {
		return mapPGError(err)
	}
	if tag.RowsAffected() == 0 {
		return store.ErrNotFound
	}
	return nil
}

// --- Git Credentials ---

func (s *Store) CreateGitCredential(ctx context.Context, cred domain.GitCredential) (domain.GitCredential, error) {
	err := s.pool.QueryRow(ctx, `
		INSERT INTO git_credentials (id, name, host_pattern, auth_type, username, secret_ciphertext, secret_nonce)
		VALUES ($1, $2, $3, $4, $5, $6, $7)
		RETURNING created_at, updated_at
	`, cred.ID, cred.Name, cred.HostPattern, cred.AuthType, cred.Username, cred.SecretCiphertext, cred.SecretNonce).
		Scan(&cred.CreatedAt, &cred.UpdatedAt)
	if err != nil {
		return domain.GitCredential{}, mapPGError(err)
	}
	cred.HasSecret = cred.SecretCiphertext != ""
	return cred, nil
}

func (s *Store) GetGitCredential(ctx context.Context, id string) (domain.GitCredential, error) {
	var c domain.GitCredential
	var host, user *string
	err := s.pool.QueryRow(ctx, `
		SELECT id, name, host_pattern, auth_type, username, secret_ciphertext, secret_nonce, created_at, updated_at
		FROM git_credentials WHERE id = $1
	`, id).Scan(&c.ID, &c.Name, &host, &c.AuthType, &user, &c.SecretCiphertext, &c.SecretNonce, &c.CreatedAt, &c.UpdatedAt)
	if err != nil {
		return domain.GitCredential{}, mapPGError(err)
	}
	if host != nil {
		c.HostPattern = *host
	}
	if user != nil {
		c.Username = *user
	}
	c.HasSecret = c.SecretCiphertext != ""
	return c, nil
}

func (s *Store) ListGitCredentials(ctx context.Context) ([]domain.GitCredential, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT id, name, host_pattern, auth_type, username, secret_ciphertext, secret_nonce, created_at, updated_at
		FROM git_credentials ORDER BY name ASC
	`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []domain.GitCredential
	for rows.Next() {
		var c domain.GitCredential
		var host, user *string
		if err := rows.Scan(&c.ID, &c.Name, &host, &c.AuthType, &user, &c.SecretCiphertext, &c.SecretNonce, &c.CreatedAt, &c.UpdatedAt); err != nil {
			return nil, err
		}
		if host != nil {
			c.HostPattern = *host
		}
		if user != nil {
			c.Username = *user
		}
		c.HasSecret = c.SecretCiphertext != ""
		out = append(out, c)
	}
	return out, rows.Err()
}

func (s *Store) DeleteGitCredential(ctx context.Context, id string) error {
	tag, err := s.pool.Exec(ctx, `DELETE FROM git_credentials WHERE id = $1`, id)
	if err != nil {
		return mapPGError(err)
	}
	if tag.RowsAffected() == 0 {
		return store.ErrNotFound
	}
	return nil
}

// --- Notification Webhooks ---

func (s *Store) CreateWebhook(ctx context.Context, hook domain.NotificationWebhook) (domain.NotificationWebhook, error) {
	eventsJSON, _ := json.Marshal(hook.Events)
	err := s.pool.QueryRow(ctx, `
		INSERT INTO notification_webhooks (id, name, channel, url, secret, events, project_id, is_active)
		VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
		RETURNING created_at, updated_at
	`, hook.ID, hook.Name, hook.Channel, hook.URL, hook.Secret, eventsJSON, hook.ProjectID, hook.IsActive).
		Scan(&hook.CreatedAt, &hook.UpdatedAt)
	if err != nil {
		return domain.NotificationWebhook{}, mapPGError(err)
	}
	return hook, nil
}

func (s *Store) UpdateWebhook(ctx context.Context, hook domain.NotificationWebhook) (domain.NotificationWebhook, error) {
	eventsJSON, _ := json.Marshal(hook.Events)
	err := s.pool.QueryRow(ctx, `
		UPDATE notification_webhooks
		SET name = $2, channel = $3, url = $4, secret = $5, events = $6, project_id = $7, is_active = $8, updated_at = NOW()
		WHERE id = $1
		RETURNING created_at, updated_at
	`, hook.ID, hook.Name, hook.Channel, hook.URL, hook.Secret, eventsJSON, hook.ProjectID, hook.IsActive).
		Scan(&hook.CreatedAt, &hook.UpdatedAt)
	if err != nil {
		return domain.NotificationWebhook{}, mapPGError(err)
	}
	return hook, nil
}

func (s *Store) GetWebhook(ctx context.Context, id string) (domain.NotificationWebhook, error) {
	var h domain.NotificationWebhook
	var secret, projID *string
	var eventsB []byte
	err := s.pool.QueryRow(ctx, `
		SELECT id, name, channel, url, secret, events, project_id, is_active, created_at, updated_at
		FROM notification_webhooks WHERE id = $1
	`, id).Scan(&h.ID, &h.Name, &h.Channel, &h.URL, &secret, &eventsB, &projID, &h.IsActive, &h.CreatedAt, &h.UpdatedAt)
	if err != nil {
		return domain.NotificationWebhook{}, mapPGError(err)
	}
	if secret != nil {
		h.Secret = *secret
	}
	if projID != nil {
		h.ProjectID = *projID
	}
	_ = json.Unmarshal(eventsB, &h.Events)
	return h, nil
}

func (s *Store) ListWebhooks(ctx context.Context) ([]domain.NotificationWebhook, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT id, name, channel, url, secret, events, project_id, is_active, created_at, updated_at
		FROM notification_webhooks ORDER BY created_at DESC
	`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []domain.NotificationWebhook
	for rows.Next() {
		var h domain.NotificationWebhook
		var secret, projID *string
		var eventsB []byte
		if err := rows.Scan(&h.ID, &h.Name, &h.Channel, &h.URL, &secret, &eventsB, &projID, &h.IsActive, &h.CreatedAt, &h.UpdatedAt); err != nil {
			return nil, err
		}
		if secret != nil {
			h.Secret = *secret
		}
		if projID != nil {
			h.ProjectID = *projID
		}
		_ = json.Unmarshal(eventsB, &h.Events)
		out = append(out, h)
	}
	return out, rows.Err()
}

func (s *Store) DeleteWebhook(ctx context.Context, id string) error {
	tag, err := s.pool.Exec(ctx, `DELETE FROM notification_webhooks WHERE id = $1`, id)
	if err != nil {
		return mapPGError(err)
	}
	if tag.RowsAffected() == 0 {
		return store.ErrNotFound
	}
	return nil
}

// --- Task Templates ---

func (s *Store) CreateTemplate(ctx context.Context, tpl domain.TaskTemplate) (domain.TaskTemplate, error) {
	osJSON, _ := json.Marshal(tpl.TargetOSTypes)
	paramsJSON, _ := json.Marshal(tpl.Params)
	setupEnvJSON, _ := json.Marshal(nonNilEnvMap(tpl.SetupEnv))
	teardownEnvJSON, _ := json.Marshal(nonNilEnvMap(tpl.TeardownEnv))
	err := s.pool.QueryRow(ctx, `
		INSERT INTO task_templates (
			id, name, description, project_id, branch, parallelism, preferred_machine_code,
			target_os_types, require_screen, timeout_seconds,
			params, extra_cli_args, setup_script, setup_shell, setup_env, teardown_script, teardown_shell, teardown_env,
			schedule_type, cron_expr, interval_minutes, cron_enabled, last_triggered_at, next_run_at
		)
		VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24)
		RETURNING created_at, updated_at
	`, tpl.ID, tpl.Name, tpl.Description, tpl.ProjectID, tpl.Branch, tpl.Parallelism, tpl.PreferredMachineCode,
		osJSON, tpl.RequireScreen, tpl.TimeoutSeconds,
		paramsJSON, tpl.ExtraCLIArgs, tpl.SetupScript, tpl.SetupShell, setupEnvJSON, tpl.TeardownScript, tpl.TeardownShell, teardownEnvJSON,
		tpl.ScheduleType, tpl.CronExpr, tpl.IntervalMinutes, tpl.CronEnabled, tpl.LastTriggeredAt, tpl.NextRunAt).
		Scan(&tpl.CreatedAt, &tpl.UpdatedAt)
	if err != nil {
		return domain.TaskTemplate{}, mapPGError(err)
	}
	return tpl, nil
}

func (s *Store) UpdateTemplate(ctx context.Context, tpl domain.TaskTemplate) (domain.TaskTemplate, error) {
	osJSON, _ := json.Marshal(tpl.TargetOSTypes)
	paramsJSON, _ := json.Marshal(tpl.Params)
	setupEnvJSON, _ := json.Marshal(nonNilEnvMap(tpl.SetupEnv))
	teardownEnvJSON, _ := json.Marshal(nonNilEnvMap(tpl.TeardownEnv))
	err := s.pool.QueryRow(ctx, `
		UPDATE task_templates
		SET name = $2, description = $3, project_id = $4, branch = $5, parallelism = $6,
		    preferred_machine_code = $7, target_os_types = $8, require_screen = $9, timeout_seconds = $10,
		    params = $11, extra_cli_args = $12, setup_script = $13, setup_shell = $14, setup_env = $15,
		    teardown_script = $16, teardown_shell = $17, teardown_env = $18,
		    schedule_type = $19, cron_expr = $20, interval_minutes = $21, cron_enabled = $22,
		    last_triggered_at = $23, next_run_at = $24, updated_at = NOW()
		WHERE id = $1
		RETURNING created_at, updated_at
	`, tpl.ID, tpl.Name, tpl.Description, tpl.ProjectID, tpl.Branch, tpl.Parallelism, tpl.PreferredMachineCode,
		osJSON, tpl.RequireScreen, tpl.TimeoutSeconds,
		paramsJSON, tpl.ExtraCLIArgs, tpl.SetupScript, tpl.SetupShell, setupEnvJSON, tpl.TeardownScript, tpl.TeardownShell, teardownEnvJSON,
		tpl.ScheduleType, tpl.CronExpr, tpl.IntervalMinutes, tpl.CronEnabled, tpl.LastTriggeredAt, tpl.NextRunAt).
		Scan(&tpl.CreatedAt, &tpl.UpdatedAt)
	if err != nil {
		return domain.TaskTemplate{}, mapPGError(err)
	}
	return tpl, nil
}

const templateSelectColumns = `
		id, name, description, project_id, branch, parallelism, preferred_machine_code,
		target_os_types, require_screen, timeout_seconds,
		params, extra_cli_args, setup_script, setup_shell, setup_env, teardown_script, teardown_shell, teardown_env,
		schedule_type, cron_expr, interval_minutes, cron_enabled, last_triggered_at, next_run_at,
		created_at, updated_at`

func (s *Store) GetTemplate(ctx context.Context, id string) (domain.TaskTemplate, error) {
	return s.scanTemplate(s.pool.QueryRow(ctx, `SELECT `+templateSelectColumns+` FROM task_templates WHERE id = $1`, id))
}

func (s *Store) ListTemplates(ctx context.Context) ([]domain.TaskTemplate, error) {
	rows, err := s.pool.Query(ctx, `SELECT `+templateSelectColumns+` FROM task_templates ORDER BY updated_at DESC, name ASC`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []domain.TaskTemplate
	for rows.Next() {
		t, err := s.scanTemplate(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, t)
	}
	return out, rows.Err()
}

func (s *Store) scanTemplate(row interface{ Scan(dest ...any) error }) (domain.TaskTemplate, error) {
	var t domain.TaskTemplate
	var desc, branch, prefMachine, extraCLI, setupScript, setupShell, teardownScript, teardownShell, scheduleType, cronExpr *string
	var osB, paramsB, setupEnvB, teardownEnvB []byte
	var lastTrig, nextRun *time.Time
	err := row.Scan(
		&t.ID, &t.Name, &desc, &t.ProjectID, &branch, &t.Parallelism, &prefMachine,
		&osB, &t.RequireScreen, &t.TimeoutSeconds,
		&paramsB, &extraCLI, &setupScript, &setupShell, &setupEnvB, &teardownScript, &teardownShell, &teardownEnvB,
		&scheduleType, &cronExpr, &t.IntervalMinutes, &t.CronEnabled, &lastTrig, &nextRun,
		&t.CreatedAt, &t.UpdatedAt,
	)
	if err != nil {
		return domain.TaskTemplate{}, mapPGError(err)
	}
	if desc != nil {
		t.Description = *desc
	}
	if branch != nil {
		t.Branch = *branch
	}
	if prefMachine != nil {
		t.PreferredMachineCode = *prefMachine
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
	if scheduleType != nil {
		t.ScheduleType = *scheduleType
	}
	if cronExpr != nil {
		t.CronExpr = *cronExpr
	}
	if t.ScheduleType == "" {
		if t.CronExpr != "" {
			t.ScheduleType = "cron"
		} else {
			t.ScheduleType = "none"
		}
	}
	t.LastTriggeredAt = lastTrig
	t.NextRunAt = nextRun
	_ = json.Unmarshal(osB, &t.TargetOSTypes)
	_ = json.Unmarshal(paramsB, &t.Params)
	_ = json.Unmarshal(setupEnvB, &t.SetupEnv)
	_ = json.Unmarshal(teardownEnvB, &t.TeardownEnv)
	if len(t.SetupEnv) == 0 {
		t.SetupEnv = nil
	}
	if len(t.TeardownEnv) == 0 {
		t.TeardownEnv = nil
	}
	return t, nil
}

func (s *Store) DeleteTemplate(ctx context.Context, id string) error {
	tag, err := s.pool.Exec(ctx, `DELETE FROM task_templates WHERE id = $1`, id)
	if err != nil {
		return mapPGError(err)
	}
	if tag.RowsAffected() == 0 {
		return store.ErrNotFound
	}
	return nil
}

// --- Failure Analysis & Quality Triage ---

func (s *Store) UpsertFailureAnalysis(ctx context.Context, fa domain.FailureAnalysis) (domain.FailureAnalysis, error) {
	err := s.pool.QueryRow(ctx, `
		INSERT INTO task_failure_analyses (task_id, status, category, owner, root_cause, resolution, issue_url, updated_by)
		VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
		ON CONFLICT (task_id) DO UPDATE SET
			status = EXCLUDED.status,
			category = EXCLUDED.category,
			owner = EXCLUDED.owner,
			root_cause = EXCLUDED.root_cause,
			resolution = EXCLUDED.resolution,
			issue_url = EXCLUDED.issue_url,
			updated_by = EXCLUDED.updated_by,
			updated_at = NOW()
		RETURNING created_at, updated_at
	`, fa.TaskID, fa.Status, fa.Category, fa.Owner, fa.RootCause, fa.Resolution, fa.IssueURL, fa.UpdatedBy).
		Scan(&fa.CreatedAt, &fa.UpdatedAt)
	if err != nil {
		return domain.FailureAnalysis{}, mapPGError(err)
	}
	return fa, nil
}

func (s *Store) GetFailureAnalysis(ctx context.Context, taskID string) (domain.FailureAnalysis, error) {
	var fa domain.FailureAnalysis
	var owner, rootCause, resolution, issueURL, updatedBy *string
	err := s.pool.QueryRow(ctx, `
		SELECT task_id, status, category, owner, root_cause, resolution, issue_url, updated_by, created_at, updated_at
		FROM task_failure_analyses WHERE task_id = $1
	`, taskID).Scan(
		&fa.TaskID, &fa.Status, &fa.Category, &owner, &rootCause, &resolution, &issueURL, &updatedBy, &fa.CreatedAt, &fa.UpdatedAt,
	)
	if err != nil {
		return domain.FailureAnalysis{}, mapPGError(err)
	}
	if owner != nil {
		fa.Owner = *owner
	}
	if rootCause != nil {
		fa.RootCause = *rootCause
	}
	if resolution != nil {
		fa.Resolution = *resolution
	}
	if issueURL != nil {
		fa.IssueURL = *issueURL
	}
	if updatedBy != nil {
		fa.UpdatedBy = *updatedBy
	}
	return fa, nil
}

func (s *Store) ListFailureAnalyses(ctx context.Context) ([]domain.FailureAnalysis, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT task_id, status, category, owner, root_cause, resolution, issue_url, updated_by, created_at, updated_at
		FROM task_failure_analyses ORDER BY updated_at DESC
	`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []domain.FailureAnalysis
	for rows.Next() {
		var fa domain.FailureAnalysis
		var owner, rootCause, resolution, issueURL, updatedBy *string
		if err := rows.Scan(
			&fa.TaskID, &fa.Status, &fa.Category, &owner, &rootCause, &resolution, &issueURL, &updatedBy, &fa.CreatedAt, &fa.UpdatedAt,
		); err != nil {
			return nil, err
		}
		if owner != nil {
			fa.Owner = *owner
		}
		if rootCause != nil {
			fa.RootCause = *rootCause
		}
		if resolution != nil {
			fa.Resolution = *resolution
		}
		if issueURL != nil {
			fa.IssueURL = *issueURL
		}
		if updatedBy != nil {
			fa.UpdatedBy = *updatedBy
		}
		out = append(out, fa)
	}
	return out, rows.Err()
}
