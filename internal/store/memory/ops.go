package memory

import (
	"context"
	"sort"
	"strings"
	"time"

	"testx/internal/domain"
	"testx/internal/store"
)

func (s *Store) UpdateProject(_ context.Context, proj domain.Project) (domain.Project, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	existing, ok := s.projects[proj.ID]
	if !ok {
		return domain.Project{}, store.ErrNotFound
	}
	for id, other := range s.projects {
		if id != proj.ID && strings.EqualFold(other.Name, proj.Name) {
			return domain.Project{}, store.ErrConflict
		}
	}
	proj.CreatedAt = existing.CreatedAt
	proj.UpdatedAt = time.Now().UTC()
	s.projects[proj.ID] = proj
	return proj, nil
}

func (s *Store) DeleteProject(_ context.Context, id string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.projects[id]; !ok {
		return store.ErrNotFound
	}
	delete(s.projects, id)
	return nil
}

// --- Git Credentials ---

func (s *Store) CreateGitCredential(_ context.Context, cred domain.GitCredential) (domain.GitCredential, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, existing := range s.gitCredentials {
		if strings.EqualFold(existing.Name, cred.Name) {
			return domain.GitCredential{}, store.ErrConflict
		}
	}
	now := time.Now().UTC()
	cred.HasSecret = cred.SecretCiphertext != ""
	cred.CreatedAt = now
	cred.UpdatedAt = now
	s.gitCredentials[cred.ID] = cred
	return cred, nil
}

func (s *Store) GetGitCredential(_ context.Context, id string) (domain.GitCredential, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	cred, ok := s.gitCredentials[id]
	if !ok {
		return domain.GitCredential{}, store.ErrNotFound
	}
	return cred, nil
}

func (s *Store) ListGitCredentials(_ context.Context) ([]domain.GitCredential, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	out := make([]domain.GitCredential, 0, len(s.gitCredentials))
	for _, c := range s.gitCredentials {
		out = append(out, c)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Name < out[j].Name })
	return out, nil
}

func (s *Store) DeleteGitCredential(_ context.Context, id string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.gitCredentials[id]; !ok {
		return store.ErrNotFound
	}
	delete(s.gitCredentials, id)
	return nil
}

// --- Notification Webhooks ---

func (s *Store) CreateWebhook(_ context.Context, hook domain.NotificationWebhook) (domain.NotificationWebhook, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	now := time.Now().UTC()
	hook.CreatedAt = now
	hook.UpdatedAt = now
	s.webhooks[hook.ID] = hook
	return hook, nil
}

func (s *Store) UpdateWebhook(_ context.Context, hook domain.NotificationWebhook) (domain.NotificationWebhook, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	existing, ok := s.webhooks[hook.ID]
	if !ok {
		return domain.NotificationWebhook{}, store.ErrNotFound
	}
	hook.CreatedAt = existing.CreatedAt
	hook.UpdatedAt = time.Now().UTC()
	s.webhooks[hook.ID] = hook
	return hook, nil
}

func (s *Store) GetWebhook(_ context.Context, id string) (domain.NotificationWebhook, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	hook, ok := s.webhooks[id]
	if !ok {
		return domain.NotificationWebhook{}, store.ErrNotFound
	}
	return hook, nil
}

func (s *Store) ListWebhooks(_ context.Context) ([]domain.NotificationWebhook, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	out := make([]domain.NotificationWebhook, 0, len(s.webhooks))
	for _, h := range s.webhooks {
		out = append(out, h)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].CreatedAt.After(out[j].CreatedAt) })
	return out, nil
}

func (s *Store) DeleteWebhook(_ context.Context, id string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.webhooks[id]; !ok {
		return store.ErrNotFound
	}
	delete(s.webhooks, id)
	return nil
}

// --- Task Templates ---

func (s *Store) CreateTemplate(_ context.Context, tpl domain.TaskTemplate) (domain.TaskTemplate, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, existing := range s.templates {
		if strings.EqualFold(existing.Name, tpl.Name) {
			return domain.TaskTemplate{}, store.ErrConflict
		}
	}
	now := time.Now().UTC()
	tpl.CreatedAt = now
	tpl.UpdatedAt = now
	s.templates[tpl.ID] = tpl
	return tpl, nil
}

func (s *Store) UpdateTemplate(_ context.Context, tpl domain.TaskTemplate) (domain.TaskTemplate, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	existing, ok := s.templates[tpl.ID]
	if !ok {
		return domain.TaskTemplate{}, store.ErrNotFound
	}
	for id, other := range s.templates {
		if id != tpl.ID && strings.EqualFold(other.Name, tpl.Name) {
			return domain.TaskTemplate{}, store.ErrConflict
		}
	}
	tpl.CreatedAt = existing.CreatedAt
	tpl.UpdatedAt = time.Now().UTC()
	s.templates[tpl.ID] = tpl
	return tpl, nil
}

func (s *Store) GetTemplate(_ context.Context, id string) (domain.TaskTemplate, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	tpl, ok := s.templates[id]
	if !ok {
		return domain.TaskTemplate{}, store.ErrNotFound
	}
	return tpl, nil
}

func (s *Store) ListTemplates(_ context.Context) ([]domain.TaskTemplate, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	out := make([]domain.TaskTemplate, 0, len(s.templates))
	for _, t := range s.templates {
		out = append(out, t)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Name < out[j].Name })
	return out, nil
}

func (s *Store) DeleteTemplate(_ context.Context, id string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.templates[id]; !ok {
		return store.ErrNotFound
	}
	delete(s.templates, id)
	return nil
}

// --- Failure Analysis & Quality Triage ---

func (s *Store) UpsertFailureAnalysis(_ context.Context, fa domain.FailureAnalysis) (domain.FailureAnalysis, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	now := time.Now().UTC()
	if existing, ok := s.failureAnalyses[fa.TaskID]; ok {
		fa.CreatedAt = existing.CreatedAt
	} else {
		fa.CreatedAt = now
	}
	fa.UpdatedAt = now
	s.failureAnalyses[fa.TaskID] = fa
	return fa, nil
}

func (s *Store) GetFailureAnalysis(_ context.Context, taskID string) (domain.FailureAnalysis, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	fa, ok := s.failureAnalyses[taskID]
	if !ok {
		return domain.FailureAnalysis{}, store.ErrNotFound
	}
	return fa, nil
}

func (s *Store) ListFailureAnalyses(_ context.Context) ([]domain.FailureAnalysis, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	out := make([]domain.FailureAnalysis, 0, len(s.failureAnalyses))
	for _, fa := range s.failureAnalyses {
		out = append(out, fa)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].UpdatedAt.After(out[j].UpdatedAt) })
	return out, nil
}
