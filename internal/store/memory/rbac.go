package memory

import (
	"context"
	"sort"
	"strings"
	"time"

	"github.com/google/uuid"

	"testx/internal/domain"
	"testx/internal/store"
)

// --- RBAC Users ---

func (s *Store) CreateUser(_ context.Context, user domain.User) (domain.User, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	uname := strings.TrimSpace(user.Username)
	for _, existing := range s.rbacUsers {
		if strings.EqualFold(existing.Username, uname) {
			return domain.User{}, store.ErrConflict
		}
	}
	now := time.Now().UTC()
	if strings.TrimSpace(user.ID) == "" {
		user.ID = uuid.NewString()
	}
	user.Username = uname
	user.CreatedAt = now
	user.UpdatedAt = now
	s.rbacUsers[user.ID] = user
	return user, nil
}

func (s *Store) UpdateUser(_ context.Context, user domain.User) (domain.User, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	existing, ok := s.rbacUsers[user.ID]
	if !ok {
		return domain.User{}, store.ErrNotFound
	}
	uname := strings.TrimSpace(user.Username)
	for id, other := range s.rbacUsers {
		if id != user.ID && strings.EqualFold(other.Username, uname) {
			return domain.User{}, store.ErrConflict
		}
	}
	user.Username = uname
	user.CreatedAt = existing.CreatedAt
	user.UpdatedAt = time.Now().UTC()
	s.rbacUsers[user.ID] = user
	return user, nil
}

func (s *Store) GetUser(_ context.Context, id string) (domain.User, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()

	u, ok := s.rbacUsers[id]
	if !ok {
		return domain.User{}, store.ErrNotFound
	}
	return u, nil
}

func (s *Store) GetUserByUsername(_ context.Context, username string) (domain.User, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()

	target := strings.TrimSpace(username)
	for _, u := range s.rbacUsers {
		if strings.EqualFold(u.Username, target) {
			return u, nil
		}
	}
	return domain.User{}, store.ErrNotFound
}

func (s *Store) ListUsers(_ context.Context) ([]domain.User, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()

	out := make([]domain.User, 0, len(s.rbacUsers))
	for _, u := range s.rbacUsers {
		out = append(out, u)
	}
	sort.Slice(out, func(i, j int) bool {
		if out[i].IsSuperuser != out[j].IsSuperuser {
			return out[i].IsSuperuser
		}
		return out[i].CreatedAt.Before(out[j].CreatedAt)
	})
	return out, nil
}

func (s *Store) DeleteUser(_ context.Context, id string) error {
	s.mu.Lock()
	defer s.mu.Unlock()

	if _, ok := s.rbacUsers[id]; !ok {
		return store.ErrNotFound
	}
	delete(s.rbacUsers, id)
	return nil
}

// --- RBAC Roles ---

func (s *Store) CreateRole(_ context.Context, role domain.Role) (domain.Role, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	code := strings.ToLower(strings.TrimSpace(role.Code))
	name := strings.TrimSpace(role.Name)
	for _, existing := range s.rbacRoles {
		if strings.EqualFold(existing.Code, code) || strings.EqualFold(existing.Name, name) {
			return domain.Role{}, store.ErrConflict
		}
	}
	now := time.Now().UTC()
	if strings.TrimSpace(role.ID) == "" {
		role.ID = uuid.NewString()
	}
	role.Code = code
	role.Name = name
	role.CreatedAt = now
	role.UpdatedAt = now
	s.rbacRoles[role.ID] = role
	return role, nil
}

func (s *Store) UpdateRole(_ context.Context, role domain.Role) (domain.Role, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	existing, ok := s.rbacRoles[role.ID]
	if !ok {
		return domain.Role{}, store.ErrNotFound
	}
	code := strings.ToLower(strings.TrimSpace(role.Code))
	name := strings.TrimSpace(role.Name)
	for id, other := range s.rbacRoles {
		if id != role.ID && (strings.EqualFold(other.Code, code) || strings.EqualFold(other.Name, name)) {
			return domain.Role{}, store.ErrConflict
		}
	}
	role.Code = code
	role.Name = name
	role.CreatedAt = existing.CreatedAt
	role.UpdatedAt = time.Now().UTC()
	s.rbacRoles[role.ID] = role
	return role, nil
}

func (s *Store) GetRole(_ context.Context, id string) (domain.Role, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()

	r, ok := s.rbacRoles[id]
	if !ok {
		return domain.Role{}, store.ErrNotFound
	}
	return r, nil
}

func (s *Store) GetRoleByCode(_ context.Context, code string) (domain.Role, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()

	target := strings.ToLower(strings.TrimSpace(code))
	for _, r := range s.rbacRoles {
		if strings.EqualFold(r.Code, target) {
			return r, nil
		}
	}
	return domain.Role{}, store.ErrNotFound
}

func (s *Store) ListRoles(_ context.Context) ([]domain.Role, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()

	out := make([]domain.Role, 0, len(s.rbacRoles))
	for _, r := range s.rbacRoles {
		out = append(out, r)
	}
	sort.Slice(out, func(i, j int) bool {
		if out[i].IsBuiltin != out[j].IsBuiltin {
			return out[i].IsBuiltin
		}
		return out[i].CreatedAt.Before(out[j].CreatedAt)
	})
	return out, nil
}

func (s *Store) DeleteRole(_ context.Context, id string) error {
	s.mu.Lock()
	defer s.mu.Unlock()

	if _, ok := s.rbacRoles[id]; !ok {
		return store.ErrNotFound
	}
	delete(s.rbacRoles, id)
	return nil
}

// --- API Catalog ---

func (s *Store) SyncAPIRoutes(_ context.Context, routes []domain.APIRoute) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	now := time.Now().UTC()
	next := make(map[string]domain.APIRoute, len(routes))
	for _, r := range routes {
		key := r.APIKey()
		if existing, ok := s.rbacAPIs[key]; ok {
			r.ID = existing.ID
		} else if strings.TrimSpace(r.ID) == "" {
			r.ID = uuid.NewString()
		}
		r.Method = strings.ToUpper(strings.TrimSpace(r.Method))
		r.Path = strings.TrimSpace(r.Path)
		r.UpdatedAt = now
		next[key] = r
	}
	s.rbacAPIs = next
	return len(next), nil
}

func (s *Store) ListAPIRoutes(_ context.Context) ([]domain.APIRoute, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()

	out := make([]domain.APIRoute, 0, len(s.rbacAPIs))
	for _, r := range s.rbacAPIs {
		out = append(out, r)
	}
	sort.Slice(out, func(i, j int) bool {
		if out[i].Tags != out[j].Tags {
			return out[i].Tags < out[j].Tags
		}
		if out[i].Path != out[j].Path {
			return out[i].Path < out[j].Path
		}
		return out[i].Method < out[j].Method
	})
	return out, nil
}

// --- Casbin Rules ---

func (s *Store) LoadCasbinRules(_ context.Context) ([]domain.CasbinRule, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()

	out := make([]domain.CasbinRule, len(s.casbinRules))
	copy(out, s.casbinRules)
	return out, nil
}

func (s *Store) SaveCasbinRules(_ context.Context, rules []domain.CasbinRule) error {
	s.mu.Lock()
	defer s.mu.Unlock()

	next := make([]domain.CasbinRule, len(rules))
	copy(next, rules)
	s.casbinRules = next
	return nil
}

func (s *Store) AddCasbinRule(_ context.Context, rule domain.CasbinRule) error {
	s.mu.Lock()
	defer s.mu.Unlock()

	for _, existing := range s.casbinRules {
		if existing == rule {
			return nil
		}
	}
	s.casbinRules = append(s.casbinRules, rule)
	return nil
}

func (s *Store) RemoveCasbinRule(_ context.Context, rule domain.CasbinRule) error {
	s.mu.Lock()
	defer s.mu.Unlock()

	kept := s.casbinRules[:0]
	for _, existing := range s.casbinRules {
		if existing != rule {
			kept = append(kept, existing)
		}
	}
	s.casbinRules = kept
	return nil
}

func (s *Store) RemoveFilteredCasbinRules(_ context.Context, ptype string, fieldIndex int, fieldValues ...string) error {
	s.mu.Lock()
	defer s.mu.Unlock()

	kept := s.casbinRules[:0]
	for _, existing := range s.casbinRules {
		if !casbinRuleMatchesFilter(existing, ptype, fieldIndex, fieldValues) {
			kept = append(kept, existing)
		}
	}
	s.casbinRules = kept
	return nil
}

func casbinRuleMatchesFilter(rule domain.CasbinRule, ptype string, fieldIndex int, fieldValues []string) bool {
	if rule.PType != ptype {
		return false
	}
	vals := [6]string{rule.V0, rule.V1, rule.V2, rule.V3, rule.V4, rule.V5}
	for i, fv := range fieldValues {
		idx := fieldIndex + i
		if idx < 0 || idx >= len(vals) {
			continue
		}
		if fv != "" && vals[idx] != fv {
			return false
		}
	}
	return true
}
