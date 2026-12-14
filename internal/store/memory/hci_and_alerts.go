package memory

import (
	"context"
	"sort"
	"strings"
	"time"

	"testx/internal/domain"
	"testx/internal/store"
)

func (s *Store) DeleteMachine(_ context.Context, machineCode string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.machines[machineCode]; !ok {
		return store.ErrNotFound
	}
	delete(s.machines, machineCode)
	for uid, favs := range s.favorites {
		delete(favs, machineCode)
		if len(favs) == 0 {
			delete(s.favorites, uid)
		}
	}
	for pid, proj := range s.projects {
		filtered := make([]string, 0, len(proj.MachineCodes))
		changed := false
		for _, c := range proj.MachineCodes {
			if c == machineCode {
				changed = true
				continue
			}
			filtered = append(filtered, c)
		}
		if changed {
			proj.MachineCodes = filtered
			proj.UpdatedAt = time.Now().UTC()
			s.projects[pid] = proj
		}
	}
	return nil
}

func (s *Store) SetMachineProjects(_ context.Context, machineCode string, projectIDs []string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.machines[machineCode]; !ok {
		return store.ErrNotFound
	}
	want := make(map[string]bool, len(projectIDs))
	for _, raw := range projectIDs {
		if id := strings.TrimSpace(raw); id != "" {
			want[id] = true
		}
	}
	now := time.Now().UTC()
	for pid, proj := range s.projects {
		has := false
		filtered := make([]string, 0, len(proj.MachineCodes)+1)
		for _, c := range proj.MachineCodes {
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
			proj.MachineCodes = append(filtered, machineCode)
			proj.UpdatedAt = now
			s.projects[pid] = proj
		} else if !want[pid] && has {
			proj.MachineCodes = filtered
			proj.UpdatedAt = now
			s.projects[pid] = proj
		}
	}
	return nil
}

func (s *Store) ListMachineProjectMap(_ context.Context) (map[string][]string, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	out := make(map[string][]string)
	for pid, proj := range s.projects {
		for _, raw := range proj.MachineCodes {
			code := strings.TrimSpace(raw)
			if code == "" {
				continue
			}
			out[code] = append(out[code], pid)
		}
	}
	for code := range out {
		sort.Strings(out[code])
	}
	return out, nil
}

func (s *Store) ListTasksByMachine(_ context.Context, machineCode string, limit int) ([]domain.Task, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	if limit <= 0 || limit > 200 {
		limit = 30
	}
	taskIDs := make(map[string]struct{})
	for _, alloc := range s.allocations {
		if alloc.MachineCode == machineCode {
			taskIDs[alloc.TaskID] = struct{}{}
		}
	}
	out := make([]domain.Task, 0, len(taskIDs))
	for tid := range taskIDs {
		if t, ok := s.tasks[tid]; ok {
			out = append(out, t)
		}
	}
	sort.Slice(out, func(i, j int) bool { return out[i].CreatedAt.After(out[j].CreatedAt) })
	if len(out) > limit {
		out = out[:limit]
	}
	return out, nil
}

func (s *Store) ListFavoriteMachineCodes(_ context.Context, userID string) ([]string, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	favs := s.favorites[userID]
	type entry struct {
		code string
		at   time.Time
	}
	list := make([]entry, 0, len(favs))
	for code, at := range favs {
		list = append(list, entry{code: code, at: at})
	}
	sort.Slice(list, func(i, j int) bool { return list[i].at.After(list[j].at) })
	out := make([]string, 0, len(list))
	for _, item := range list {
		out = append(out, item.code)
	}
	return out, nil
}

func (s *Store) AddFavoriteMachine(_ context.Context, userID, machineCode string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.machines[machineCode]; !ok {
		return store.ErrNotFound
	}
	if s.favorites[userID] == nil {
		s.favorites[userID] = make(map[string]time.Time)
	}
	if _, exists := s.favorites[userID][machineCode]; !exists {
		s.favorites[userID][machineCode] = time.Now().UTC()
	}
	return nil
}

func (s *Store) RemoveFavoriteMachine(_ context.Context, userID, machineCode string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.favorites[userID] != nil {
		delete(s.favorites[userID], machineCode)
	}
	return nil
}

// --- HCI Clusters ---

func (s *Store) CreateHCICluster(_ context.Context, c domain.HCICluster) (domain.HCICluster, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, existing := range s.hciClusters {
		if strings.EqualFold(existing.Name, c.Name) {
			return domain.HCICluster{}, store.ErrConflict
		}
	}
	now := time.Now().UTC()
	c.HasAuthSecret = c.AuthSecretCiphertext != ""
	c.CreatedAt = now
	c.UpdatedAt = now
	s.hciClusters[c.ID] = c
	return c, nil
}

func (s *Store) UpdateHCICluster(_ context.Context, c domain.HCICluster) (domain.HCICluster, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	existing, ok := s.hciClusters[c.ID]
	if !ok {
		return domain.HCICluster{}, store.ErrNotFound
	}
	for id, other := range s.hciClusters {
		if id != c.ID && strings.EqualFold(other.Name, c.Name) {
			return domain.HCICluster{}, store.ErrConflict
		}
	}
	c.HasAuthSecret = c.AuthSecretCiphertext != ""
	c.CreatedAt = existing.CreatedAt
	c.UpdatedAt = time.Now().UTC()
	s.hciClusters[c.ID] = c
	return c, nil
}

func (s *Store) GetHCICluster(_ context.Context, id string) (domain.HCICluster, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	c, ok := s.hciClusters[id]
	if !ok {
		return domain.HCICluster{}, store.ErrNotFound
	}
	return c, nil
}

func (s *Store) ListHCIClusters(_ context.Context) ([]domain.HCICluster, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	out := make([]domain.HCICluster, 0, len(s.hciClusters))
	for _, c := range s.hciClusters {
		out = append(out, c)
	}
	sort.Slice(out, func(i, j int) bool {
		if !out[i].CreatedAt.Equal(out[j].CreatedAt) {
			return out[i].CreatedAt.After(out[j].CreatedAt)
		}
		return out[i].Name < out[j].Name
	})
	return out, nil
}

func (s *Store) DeleteHCICluster(_ context.Context, id string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.hciClusters[id]; !ok {
		return store.ErrNotFound
	}
	delete(s.hciClusters, id)
	for opID, op := range s.hciPowerOps {
		if op.ClusterID == id {
			delete(s.hciPowerOps, opID)
		}
	}
	for code, m := range s.machines {
		if m.HCIClusterID == id {
			m.HCIClusterID = ""
			m.HCIVMID = ""
			m.HCIVMName = ""
			m.HCIPowerPolicy = domain.HCIPolicyUnmanaged
			m.HCIPowerState = domain.HCIPowerUnknown
			s.machines[code] = m
		}
	}
	return nil
}

// --- HCI Power Operations ---

func (s *Store) CreateHCIPowerOperation(_ context.Context, op domain.HCIPowerOperation) (domain.HCIPowerOperation, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if domain.IsActiveHCIOperationStatus(op.Status) {
		for _, existing := range s.hciPowerOps {
			if existing.MachineCode == op.MachineCode && domain.IsActiveHCIOperationStatus(existing.Status) {
				return domain.HCIPowerOperation{}, store.ErrConflict
			}
		}
	}
	now := time.Now().UTC()
	op.CreatedAt = now
	op.UpdatedAt = now
	s.hciPowerOps[op.ID] = op
	return op, nil
}

func (s *Store) UpdateHCIPowerOperation(_ context.Context, op domain.HCIPowerOperation) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	existing, ok := s.hciPowerOps[op.ID]
	if !ok {
		return store.ErrNotFound
	}
	op.CreatedAt = existing.CreatedAt
	op.UpdatedAt = time.Now().UTC()
	s.hciPowerOps[op.ID] = op
	return nil
}

func (s *Store) GetHCIPowerOperation(_ context.Context, id string) (domain.HCIPowerOperation, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	op, ok := s.hciPowerOps[id]
	if !ok {
		return domain.HCIPowerOperation{}, store.ErrNotFound
	}
	return op, nil
}

func (s *Store) ListHCIPowerOperations(_ context.Context, clusterID string, limit int) ([]domain.HCIPowerOperation, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	if limit <= 0 || limit > 200 {
		limit = 50
	}
	out := make([]domain.HCIPowerOperation, 0)
	for _, op := range s.hciPowerOps {
		if clusterID != "" && op.ClusterID != clusterID {
			continue
		}
		out = append(out, op)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].CreatedAt.After(out[j].CreatedAt) })
	if len(out) > limit {
		out = out[:limit]
	}
	return out, nil
}

func (s *Store) ListActiveHCIPowerOperations(_ context.Context) ([]domain.HCIPowerOperation, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	out := make([]domain.HCIPowerOperation, 0)
	for _, op := range s.hciPowerOps {
		if domain.IsActiveHCIOperationStatus(op.Status) {
			out = append(out, op)
		}
	}
	sort.Slice(out, func(i, j int) bool { return out[i].CreatedAt.Before(out[j].CreatedAt) })
	return out, nil
}

// --- System Alerts ---

func (s *Store) UpsertSystemAlert(_ context.Context, alert domain.SystemAlert) (domain.SystemAlert, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	now := time.Now().UTC()
	if alert.Fingerprint != "" && alert.Status == domain.AlertStatusOpen {
		for id, existing := range s.systemAlerts {
			if existing.Fingerprint == alert.Fingerprint && existing.Status == domain.AlertStatusOpen {
				existing.Level = alert.Level
				existing.Source = alert.Source
				existing.Title = alert.Title
				existing.Message = alert.Message
				existing.Payload = alert.Payload
				existing.UpdatedAt = now
				s.systemAlerts[id] = existing
				return existing, nil
			}
		}
	}
	alert.CreatedAt = now
	alert.UpdatedAt = now
	s.systemAlerts[alert.ID] = alert
	return alert, nil
}

func (s *Store) GetSystemAlert(_ context.Context, id string) (domain.SystemAlert, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	a, ok := s.systemAlerts[id]
	if !ok {
		return domain.SystemAlert{}, store.ErrNotFound
	}
	return a, nil
}

func (s *Store) ListSystemAlerts(_ context.Context, status, source string, limit int) ([]domain.SystemAlert, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	if limit <= 0 || limit > 200 {
		limit = 50
	}
	out := make([]domain.SystemAlert, 0)
	for _, a := range s.systemAlerts {
		if status != "" && a.Status != status {
			continue
		}
		if source != "" && a.Source != source {
			continue
		}
		out = append(out, a)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].UpdatedAt.After(out[j].UpdatedAt) })
	if len(out) > limit {
		out = out[:limit]
	}
	return out, nil
}

func (s *Store) ResolveSystemAlert(_ context.Context, id, resolvedBy string) (domain.SystemAlert, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	a, ok := s.systemAlerts[id]
	if !ok {
		return domain.SystemAlert{}, store.ErrNotFound
	}
	now := time.Now().UTC()
	a.Status = domain.AlertStatusResolved
	a.ResolvedAt = &now
	a.ResolvedBy = resolvedBy
	a.UpdatedAt = now
	s.systemAlerts[id] = a
	return a, nil
}

func (s *Store) ResolveSystemAlertsBatch(_ context.Context, ids []string, resolvedBy string) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	idSet := make(map[string]bool, len(ids))
	for _, id := range ids {
		idSet[id] = true
	}
	now := time.Now().UTC()
	count := 0
	for id, a := range s.systemAlerts {
		if a.Status != domain.AlertStatusOpen {
			continue
		}
		if len(idSet) > 0 && !idSet[id] {
			continue
		}
		a.Status = domain.AlertStatusResolved
		a.ResolvedAt = &now
		a.ResolvedBy = resolvedBy
		a.UpdatedAt = now
		s.systemAlerts[id] = a
		count++
	}
	return count, nil
}

func (s *Store) CountOpenSystemAlerts(_ context.Context) (int, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	count := 0
	for _, a := range s.systemAlerts {
		if a.Status == domain.AlertStatusOpen {
			count++
		}
	}
	return count, nil
}
