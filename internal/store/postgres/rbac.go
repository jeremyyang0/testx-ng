package postgres

import (
	"context"
	"fmt"
	"strings"
	"time"

	"github.com/google/uuid"

	"testx/internal/domain"
	"testx/internal/store"
)

// --- RBAC Users ---

func (s *Store) CreateUser(ctx context.Context, user domain.User) (domain.User, error) {
	if strings.TrimSpace(user.ID) == "" {
		user.ID = uuid.NewString()
	}
	user.Username = strings.TrimSpace(user.Username)
	err := s.pool.QueryRow(ctx, `
		INSERT INTO rbac_users (id, username, display_name, email, password_hash, is_active, is_superuser, last_login_at)
		VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
		RETURNING created_at, updated_at
	`, user.ID, user.Username, user.DisplayName, user.Email, user.PasswordHash, user.IsActive, user.IsSuperuser, user.LastLoginAt).
		Scan(&user.CreatedAt, &user.UpdatedAt)
	if err != nil {
		return domain.User{}, mapPGError(err)
	}
	return user, nil
}

func (s *Store) UpdateUser(ctx context.Context, user domain.User) (domain.User, error) {
	user.Username = strings.TrimSpace(user.Username)
	err := s.pool.QueryRow(ctx, `
		UPDATE rbac_users
		SET username = $2,
		    display_name = $3,
		    email = $4,
		    password_hash = $5,
		    is_active = $6,
		    is_superuser = $7,
		    last_login_at = $8,
		    updated_at = NOW()
		WHERE id = $1
		RETURNING created_at, updated_at
	`, user.ID, user.Username, user.DisplayName, user.Email, user.PasswordHash, user.IsActive, user.IsSuperuser, user.LastLoginAt).
		Scan(&user.CreatedAt, &user.UpdatedAt)
	if err != nil {
		return domain.User{}, mapPGError(err)
	}
	return user, nil
}

func (s *Store) GetUser(ctx context.Context, id string) (domain.User, error) {
	var u domain.User
	err := s.pool.QueryRow(ctx, `
		SELECT id, username, display_name, email, password_hash, is_active, is_superuser, last_login_at, created_at, updated_at
		FROM rbac_users
		WHERE id = $1
	`, id).Scan(&u.ID, &u.Username, &u.DisplayName, &u.Email, &u.PasswordHash, &u.IsActive, &u.IsSuperuser, &u.LastLoginAt, &u.CreatedAt, &u.UpdatedAt)
	if err != nil {
		return domain.User{}, mapPGError(err)
	}
	return u, nil
}

func (s *Store) GetUserByUsername(ctx context.Context, username string) (domain.User, error) {
	var u domain.User
	err := s.pool.QueryRow(ctx, `
		SELECT id, username, display_name, email, password_hash, is_active, is_superuser, last_login_at, created_at, updated_at
		FROM rbac_users
		WHERE LOWER(username) = LOWER($1)
	`, strings.TrimSpace(username)).Scan(&u.ID, &u.Username, &u.DisplayName, &u.Email, &u.PasswordHash, &u.IsActive, &u.IsSuperuser, &u.LastLoginAt, &u.CreatedAt, &u.UpdatedAt)
	if err != nil {
		return domain.User{}, mapPGError(err)
	}
	return u, nil
}

func (s *Store) ListUsers(ctx context.Context) ([]domain.User, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT id, username, display_name, email, password_hash, is_active, is_superuser, last_login_at, created_at, updated_at
		FROM rbac_users
		ORDER BY is_superuser DESC, created_at ASC
	`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	out := make([]domain.User, 0)
	for rows.Next() {
		var u domain.User
		if err := rows.Scan(&u.ID, &u.Username, &u.DisplayName, &u.Email, &u.PasswordHash, &u.IsActive, &u.IsSuperuser, &u.LastLoginAt, &u.CreatedAt, &u.UpdatedAt); err != nil {
			return nil, err
		}
		out = append(out, u)
	}
	return out, rows.Err()
}

func (s *Store) DeleteUser(ctx context.Context, id string) error {
	tag, err := s.pool.Exec(ctx, `DELETE FROM rbac_users WHERE id = $1`, id)
	if err != nil {
		return mapPGError(err)
	}
	if tag.RowsAffected() == 0 {
		return store.ErrNotFound
	}
	return nil
}

// --- RBAC Roles ---

func (s *Store) CreateRole(ctx context.Context, role domain.Role) (domain.Role, error) {
	if strings.TrimSpace(role.ID) == "" {
		role.ID = uuid.NewString()
	}
	role.Code = strings.ToLower(strings.TrimSpace(role.Code))
	role.Name = strings.TrimSpace(role.Name)
	err := s.pool.QueryRow(ctx, `
		INSERT INTO rbac_roles (id, code, name, description, is_builtin)
		VALUES ($1, $2, $3, $4, $5)
		RETURNING created_at, updated_at
	`, role.ID, role.Code, role.Name, role.Description, role.IsBuiltin).
		Scan(&role.CreatedAt, &role.UpdatedAt)
	if err != nil {
		return domain.Role{}, mapPGError(err)
	}
	return role, nil
}

func (s *Store) UpdateRole(ctx context.Context, role domain.Role) (domain.Role, error) {
	role.Code = strings.ToLower(strings.TrimSpace(role.Code))
	role.Name = strings.TrimSpace(role.Name)
	err := s.pool.QueryRow(ctx, `
		UPDATE rbac_roles
		SET code = $2,
		    name = $3,
		    description = $4,
		    updated_at = NOW()
		WHERE id = $1
		RETURNING created_at, updated_at
	`, role.ID, role.Code, role.Name, role.Description).
		Scan(&role.CreatedAt, &role.UpdatedAt)
	if err != nil {
		return domain.Role{}, mapPGError(err)
	}
	return role, nil
}

func (s *Store) GetRole(ctx context.Context, id string) (domain.Role, error) {
	var r domain.Role
	err := s.pool.QueryRow(ctx, `
		SELECT id, code, name, description, is_builtin, created_at, updated_at
		FROM rbac_roles
		WHERE id = $1
	`, id).Scan(&r.ID, &r.Code, &r.Name, &r.Description, &r.IsBuiltin, &r.CreatedAt, &r.UpdatedAt)
	if err != nil {
		return domain.Role{}, mapPGError(err)
	}
	return r, nil
}

func (s *Store) GetRoleByCode(ctx context.Context, code string) (domain.Role, error) {
	var r domain.Role
	err := s.pool.QueryRow(ctx, `
		SELECT id, code, name, description, is_builtin, created_at, updated_at
		FROM rbac_roles
		WHERE LOWER(code) = LOWER($1)
	`, strings.TrimSpace(code)).Scan(&r.ID, &r.Code, &r.Name, &r.Description, &r.IsBuiltin, &r.CreatedAt, &r.UpdatedAt)
	if err != nil {
		return domain.Role{}, mapPGError(err)
	}
	return r, nil
}

func (s *Store) ListRoles(ctx context.Context) ([]domain.Role, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT id, code, name, description, is_builtin, created_at, updated_at
		FROM rbac_roles
		ORDER BY is_builtin DESC, created_at ASC
	`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	out := make([]domain.Role, 0)
	for rows.Next() {
		var r domain.Role
		if err := rows.Scan(&r.ID, &r.Code, &r.Name, &r.Description, &r.IsBuiltin, &r.CreatedAt, &r.UpdatedAt); err != nil {
			return nil, err
		}
		out = append(out, r)
	}
	return out, rows.Err()
}

func (s *Store) DeleteRole(ctx context.Context, id string) error {
	tag, err := s.pool.Exec(ctx, `DELETE FROM rbac_roles WHERE id = $1`, id)
	if err != nil {
		return mapPGError(err)
	}
	if tag.RowsAffected() == 0 {
		return store.ErrNotFound
	}
	return nil
}

// --- API Catalog ---

func (s *Store) SyncAPIRoutes(ctx context.Context, routes []domain.APIRoute) (int, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return 0, err
	}
	defer func() { _ = tx.Rollback(ctx) }()

	keepKeys := make(map[string]struct{}, len(routes))
	now := time.Now().UTC()
	for _, r := range routes {
		method := strings.ToUpper(strings.TrimSpace(r.Method))
		path := strings.TrimSpace(r.Path)
		if method == "" || path == "" {
			continue
		}
		id := strings.TrimSpace(r.ID)
		if id == "" {
			id = uuid.NewString()
		}
		keepKeys[method+" "+path] = struct{}{}
		_, err := tx.Exec(ctx, `
			INSERT INTO rbac_apis (id, method, path, summary, tags, updated_at)
			VALUES ($1, $2, $3, $4, $5, $6)
			ON CONFLICT (method, path) DO UPDATE
			SET summary = EXCLUDED.summary,
			    tags = EXCLUDED.tags,
			    updated_at = EXCLUDED.updated_at
		`, id, method, path, r.Summary, r.Tags, now)
		if err != nil {
			return 0, err
		}
	}

	// 删除已下线路由，保持接口清单与运行态 OpenAPI 路由一致
	existingRows, err := tx.Query(ctx, `SELECT id, method, path FROM rbac_apis`)
	if err != nil {
		return 0, err
	}
	var obsoleteIDs []string
	for existingRows.Next() {
		var id, method, path string
		if err := existingRows.Scan(&id, &method, &path); err != nil {
			existingRows.Close()
			return 0, err
		}
		if _, ok := keepKeys[strings.ToUpper(method)+" "+path]; !ok {
			obsoleteIDs = append(obsoleteIDs, id)
		}
	}
	existingRows.Close()
	for _, id := range obsoleteIDs {
		if _, err := tx.Exec(ctx, `DELETE FROM rbac_apis WHERE id = $1`, id); err != nil {
			return 0, err
		}
	}

	if err := tx.Commit(ctx); err != nil {
		return 0, err
	}
	return len(keepKeys), nil
}

func (s *Store) ListAPIRoutes(ctx context.Context) ([]domain.APIRoute, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT id, method, path, summary, tags, updated_at
		FROM rbac_apis
		ORDER BY tags ASC, path ASC, method ASC
	`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	out := make([]domain.APIRoute, 0)
	for rows.Next() {
		var r domain.APIRoute
		if err := rows.Scan(&r.ID, &r.Method, &r.Path, &r.Summary, &r.Tags, &r.UpdatedAt); err != nil {
			return nil, err
		}
		out = append(out, r)
	}
	return out, rows.Err()
}

// --- Casbin Rules ---

func (s *Store) LoadCasbinRules(ctx context.Context) ([]domain.CasbinRule, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT ptype, v0, v1, v2, v3, v4, v5
		FROM casbin_rule
		ORDER BY id ASC
	`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	out := make([]domain.CasbinRule, 0)
	for rows.Next() {
		var r domain.CasbinRule
		if err := rows.Scan(&r.PType, &r.V0, &r.V1, &r.V2, &r.V3, &r.V4, &r.V5); err != nil {
			return nil, err
		}
		out = append(out, r)
	}
	return out, rows.Err()
}

func (s *Store) SaveCasbinRules(ctx context.Context, rules []domain.CasbinRule) error {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return err
	}
	defer func() { _ = tx.Rollback(ctx) }()

	if _, err := tx.Exec(ctx, `DELETE FROM casbin_rule`); err != nil {
		return err
	}
	for _, r := range rules {
		if _, err := tx.Exec(ctx, `
			INSERT INTO casbin_rule (ptype, v0, v1, v2, v3, v4, v5)
			VALUES ($1, $2, $3, $4, $5, $6, $7)
		`, r.PType, r.V0, r.V1, r.V2, r.V3, r.V4, r.V5); err != nil {
			return err
		}
	}
	return tx.Commit(ctx)
}

func (s *Store) AddCasbinRule(ctx context.Context, rule domain.CasbinRule) error {
	_, err := s.pool.Exec(ctx, `
		INSERT INTO casbin_rule (ptype, v0, v1, v2, v3, v4, v5)
		SELECT $1, $2, $3, $4, $5, $6, $7
		WHERE NOT EXISTS (
			SELECT 1 FROM casbin_rule
			WHERE ptype = $1 AND v0 = $2 AND v1 = $3 AND v2 = $4 AND v3 = $5 AND v4 = $6 AND v5 = $7
		)
	`, rule.PType, rule.V0, rule.V1, rule.V2, rule.V3, rule.V4, rule.V5)
	return err
}

func (s *Store) RemoveCasbinRule(ctx context.Context, rule domain.CasbinRule) error {
	_, err := s.pool.Exec(ctx, `
		DELETE FROM casbin_rule
		WHERE ptype = $1 AND v0 = $2 AND v1 = $3 AND v2 = $4 AND v3 = $5 AND v4 = $6 AND v5 = $7
	`, rule.PType, rule.V0, rule.V1, rule.V2, rule.V3, rule.V4, rule.V5)
	return err
}

func (s *Store) RemoveFilteredCasbinRules(ctx context.Context, ptype string, fieldIndex int, fieldValues ...string) error {
	clauses := []string{"ptype = $1"}
	args := []any{ptype}
	argIdx := 2
	for i, fv := range fieldValues {
		colIdx := fieldIndex + i
		if colIdx < 0 || colIdx > 5 || fv == "" {
			continue
		}
		clauses = append(clauses, fmt.Sprintf("v%d = $%d", colIdx, argIdx))
		args = append(args, fv)
		argIdx++
	}
	query := "DELETE FROM casbin_rule WHERE " + strings.Join(clauses, " AND ")
	_, err := s.pool.Exec(ctx, query, args...)
	return err
}
