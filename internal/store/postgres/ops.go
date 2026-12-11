package postgres

import (
	"context"
	"encoding/json"
	"time"

	"testx/internal/domain"
	"testx/internal/store"
)

func (s *Store) UpdateProject(ctx context.Context, proj domain.Project) (domain.Project, error) {
	overrideJSON, _ := json.Marshal(proj.ExecutionSpecOverride)
	machinesJSON, _ := json.Marshal(proj.MachineCodes)
	err := s.pool.QueryRow(ctx, `
		UPDATE projects
		SET name = $2, description = $3, repository = $4, framework_name = $5,
		    support_distributed = $6, execution_spec_override = $7, machine_codes = $8,
		    git_credential_id = $9, updated_at = NOW()
		WHERE id = $1
		RETURNING created_at, updated_at
	`, proj.ID, proj.Name, proj.Description, proj.Repository, proj.FrameworkName,
		proj.SupportDistributed, overrideJSON, machinesJSON, proj.GitCredentialID).
		Scan(&proj.CreatedAt, &proj.UpdatedAt)
	if err != nil {
		return domain.Project{}, mapPGError(err)
	}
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
			id, name, description, project_id, branch, parallelism, target_os_types, timeout_seconds,
			params, setup_script, setup_env, teardown_script, teardown_env,
			cron_expr, cron_enabled, last_triggered_at
		)
		VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
		RETURNING created_at, updated_at
	`, tpl.ID, tpl.Name, tpl.Description, tpl.ProjectID, tpl.Branch, tpl.Parallelism, osJSON, tpl.TimeoutSeconds,
		paramsJSON, tpl.SetupScript, setupEnvJSON, tpl.TeardownScript, teardownEnvJSON,
		tpl.CronExpr, tpl.CronEnabled, tpl.LastTriggeredAt).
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
		    target_os_types = $7, timeout_seconds = $8, params = $9,
		    setup_script = $10, setup_env = $11, teardown_script = $12, teardown_env = $13,
		    cron_expr = $14, cron_enabled = $15, last_triggered_at = $16, updated_at = NOW()
		WHERE id = $1
		RETURNING created_at, updated_at
	`, tpl.ID, tpl.Name, tpl.Description, tpl.ProjectID, tpl.Branch, tpl.Parallelism, osJSON, tpl.TimeoutSeconds,
		paramsJSON, tpl.SetupScript, setupEnvJSON, tpl.TeardownScript, teardownEnvJSON,
		tpl.CronExpr, tpl.CronEnabled, tpl.LastTriggeredAt).
		Scan(&tpl.CreatedAt, &tpl.UpdatedAt)
	if err != nil {
		return domain.TaskTemplate{}, mapPGError(err)
	}
	return tpl, nil
}

func (s *Store) GetTemplate(ctx context.Context, id string) (domain.TaskTemplate, error) {
	var t domain.TaskTemplate
	var desc, branch, setupScript, teardownScript, cronExpr *string
	var osB, paramsB, setupEnvB, teardownEnvB []byte
	var lastTrig *time.Time
	err := s.pool.QueryRow(ctx, `
		SELECT id, name, description, project_id, branch, parallelism, target_os_types, timeout_seconds,
		       params, setup_script, setup_env, teardown_script, teardown_env,
		       cron_expr, cron_enabled, last_triggered_at, created_at, updated_at
		FROM task_templates WHERE id = $1
	`, id).Scan(
		&t.ID, &t.Name, &desc, &t.ProjectID, &branch, &t.Parallelism, &osB, &t.TimeoutSeconds,
		&paramsB, &setupScript, &setupEnvB, &teardownScript, &teardownEnvB,
		&cronExpr, &t.CronEnabled, &lastTrig, &t.CreatedAt, &t.UpdatedAt,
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
	if setupScript != nil {
		t.SetupScript = *setupScript
	}
	if teardownScript != nil {
		t.TeardownScript = *teardownScript
	}
	if cronExpr != nil {
		t.CronExpr = *cronExpr
	}
	t.LastTriggeredAt = lastTrig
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

func (s *Store) ListTemplates(ctx context.Context) ([]domain.TaskTemplate, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT id, name, description, project_id, branch, parallelism, target_os_types, timeout_seconds,
		       params, setup_script, setup_env, teardown_script, teardown_env,
		       cron_expr, cron_enabled, last_triggered_at, created_at, updated_at
		FROM task_templates ORDER BY name ASC
	`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []domain.TaskTemplate
	for rows.Next() {
		var t domain.TaskTemplate
		var desc, branch, setupScript, teardownScript, cronExpr *string
		var osB, paramsB, setupEnvB, teardownEnvB []byte
		var lastTrig *time.Time
		if err := rows.Scan(
			&t.ID, &t.Name, &desc, &t.ProjectID, &branch, &t.Parallelism, &osB, &t.TimeoutSeconds,
			&paramsB, &setupScript, &setupEnvB, &teardownScript, &teardownEnvB,
			&cronExpr, &t.CronEnabled, &lastTrig, &t.CreatedAt, &t.UpdatedAt,
		); err != nil {
			return nil, err
		}
		if desc != nil {
			t.Description = *desc
		}
		if branch != nil {
			t.Branch = *branch
		}
		if setupScript != nil {
			t.SetupScript = *setupScript
		}
		if teardownScript != nil {
			t.TeardownScript = *teardownScript
		}
		if cronExpr != nil {
			t.CronExpr = *cronExpr
		}
		t.LastTriggeredAt = lastTrig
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
		out = append(out, t)
	}
	return out, rows.Err()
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
