package service

import (
	"context"
	"errors"
	"fmt"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/casbin/casbin/v2"
	"github.com/casbin/casbin/v2/model"
	"github.com/casbin/casbin/v2/persist"
	"github.com/casbin/casbin/v2/util"
	"golang.org/x/crypto/bcrypt"

	"testx/internal/domain"
	"testx/internal/store"
)

const (
	casbinRBACModelText = `
[request_definition]
r = sub, obj, act

[policy_definition]
p = sub, obj, act

[role_definition]
g = _, _

[policy_effect]
e = some(where (p.eft == allow))

[matchers]
m = g(r.sub, p.sub) && keyMatch3(r.obj, p.obj) && r.act == p.act
`
	menuPolicyPrefix = "menu:"
	menuPolicyAction = "VIEW"
)

var (
	ErrUserDisabled = errors.New("用户已被禁用")
	ErrForbidden    = errors.New("无权执行该操作")
	ErrInvalidInput = errors.New("输入参数不合法")
)

// guestReadPatterns 对齐老版本平台 GUEST_READ_API_PATTERNS：仅放行业务查询 GET 接口，
// 绝不放行 RBAC 管理、Git 凭据、Webhook 通知或测试机控制面敏感接口。
var guestReadPatterns = []struct {
	Method string
	Path   string
}{
	{Method: "GET", Path: "/api/v1/analytics/overview"},
	{Method: "GET", Path: "/api/v1/failure-analyses"},
	{Method: "GET", Path: "/api/v1/tasks"},
	{Method: "GET", Path: "/api/v1/tasks/{task_id}"},
	{Method: "GET", Path: "/api/v1/tasks/{task_id}/cases"},
	{Method: "GET", Path: "/api/v1/tasks/{task_id}/allocations"},
	{Method: "GET", Path: "/api/v1/tasks/{task_id}/logs"},
	{Method: "GET", Path: "/api/v1/tasks/{task_id}/shards"},
	{Method: "GET", Path: "/api/v1/tasks/{task_id}/shards/{shard_id}/download"},
	{Method: "GET", Path: "/api/v1/tasks/{id}/failure-analysis"},
	{Method: "GET", Path: "/api/v1/templates"},
	{Method: "GET", Path: "/api/v1/templates/{id}"},
	{Method: "GET", Path: "/api/v1/templates/{id}/tasks"},
	{Method: "GET", Path: "/api/v1/machines"},
	{Method: "GET", Path: "/api/v1/machines/{machine_code}"},
	{Method: "GET", Path: "/api/v1/machines/{machine_code}/tasks"},
	{Method: "GET", Path: "/api/v1/frameworks"},
	{Method: "GET", Path: "/api/v1/frameworks/{name}"},
	{Method: "GET", Path: "/api/v1/projects"},
	{Method: "GET", Path: "/api/v1/projects/{id}"},
}

// storeCasbinAdapter 将 Casbin persist.Adapter 桥接到平台统一 store.Store（PostgreSQL / 内存双支持）。
type storeCasbinAdapter struct {
	repo store.Store
}

func (a *storeCasbinAdapter) LoadPolicy(m model.Model) error {
	rules, err := a.repo.LoadCasbinRules(context.Background())
	if err != nil {
		return err
	}
	for _, r := range rules {
		tokens := []string{r.PType}
		for _, v := range []string{r.V0, r.V1, r.V2, r.V3, r.V4, r.V5} {
			if v != "" {
				tokens = append(tokens, v)
			}
		}
		if len(tokens) > 1 {
			if err := persist.LoadPolicyLine(strings.Join(tokens, ", "), m); err != nil {
				return err
			}
		}
	}
	return nil
}

func (a *storeCasbinAdapter) SavePolicy(m model.Model) error {
	rules := make([]domain.CasbinRule, 0)
	for ptype, ast := range m["p"] {
		for _, rule := range ast.Policy {
			rules = append(rules, sliceToCasbinRule(ptype, rule))
		}
	}
	for ptype, ast := range m["g"] {
		for _, rule := range ast.Policy {
			rules = append(rules, sliceToCasbinRule(ptype, rule))
		}
	}
	return a.repo.SaveCasbinRules(context.Background(), rules)
}

func (a *storeCasbinAdapter) AddPolicy(_ string, ptype string, rule []string) error {
	return a.repo.AddCasbinRule(context.Background(), sliceToCasbinRule(ptype, rule))
}

func (a *storeCasbinAdapter) RemovePolicy(_ string, ptype string, rule []string) error {
	return a.repo.RemoveCasbinRule(context.Background(), sliceToCasbinRule(ptype, rule))
}

func (a *storeCasbinAdapter) RemoveFilteredPolicy(_ string, ptype string, fieldIndex int, fieldValues ...string) error {
	return a.repo.RemoveFilteredCasbinRules(context.Background(), ptype, fieldIndex, fieldValues...)
}

func sliceToCasbinRule(ptype string, rule []string) domain.CasbinRule {
	out := domain.CasbinRule{PType: ptype}
	if len(rule) > 0 {
		out.V0 = rule[0]
	}
	if len(rule) > 1 {
		out.V1 = rule[1]
	}
	if len(rule) > 2 {
		out.V2 = rule[2]
	}
	if len(rule) > 3 {
		out.V3 = rule[3]
	}
	if len(rule) > 4 {
		out.V4 = rule[4]
	}
	if len(rule) > 5 {
		out.V5 = rule[5]
	}
	return out
}

func userSubject(userID string) string { return "user:" + userID }
func roleSubject(roleID string) string { return "role:" + roleID }

// RBACService 基于 Casbin v2 提供完整的用户、多角色、菜单与接口级权限管理与策略校验。
type RBACService struct {
	repo       store.Store
	enforcer   *casbin.SyncedEnforcer
	mu         sync.RWMutex
	apiScanner func() []domain.APIRoute
}

func NewRBACService(repo store.Store) (*RBACService, error) {
	m, err := model.NewModelFromString(casbinRBACModelText)
	if err != nil {
		return nil, fmt.Errorf("初始化 Casbin RBAC 模型失败: %w", err)
	}
	adapter := &storeCasbinAdapter{repo: repo}
	enforcer, err := casbin.NewSyncedEnforcer(m, adapter)
	if err != nil {
		return nil, fmt.Errorf("初始化 Casbin Enforcer 失败: %w", err)
	}
	enforcer.EnableAutoSave(true)
	return &RBACService{
		repo:     repo,
		enforcer: enforcer,
	}, nil
}

// SetAPIScanner 注入动态路由扫描器，用于启动初始化和手动「同步接口清单」。
func (s *RBACService) SetAPIScanner(fn func() []domain.APIRoute) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.apiScanner = fn
}

// EnsureSeeded 幂等初始化接口目录、默认超管账号、内置角色及 Casbin 策略。
func (s *RBACService) EnsureSeeded(ctx context.Context, adminUsername, adminPassword string) error {
	if strings.TrimSpace(adminUsername) == "" {
		adminUsername = "admin"
	}
	if strings.TrimSpace(adminPassword) == "" {
		adminPassword = "admin123"
	}

	// 1. 同步受控 API 目录
	if _, err := s.SyncAPIs(ctx); err != nil {
		return err
	}
	apis, err := s.repo.ListAPIRoutes(ctx)
	if err != nil {
		return err
	}
	menus := domain.BuiltinMenus()

	// 2. 幂等初始化内置角色（管理员 / 测试成员 / 普通用户）
	existingRoles, err := s.repo.ListRoles(ctx)
	if err != nil {
		return err
	}
	rolesFresh := len(existingRoles) == 0

	adminRole, err := s.ensureRole(ctx, "admin", "管理员", "拥有全部菜单与接口管理权限", true)
	if err != nil {
		return err
	}
	testerRole, err := s.ensureRole(ctx, "tester", "测试成员", "可执行测试任务、维护模板/项目/失败分析与测试机调试", true)
	if err != nil {
		return err
	}
	viewerRole, err := s.ensureRole(ctx, "viewer", "普通用户", "仅可查看工作台、任务执行、机池与项目数据", true)
	if err != nil {
		return err
	}

	// 3. 首次建库时写入三个内置角色的默认 Casbin 权限；升级已有库时为管理员角色补齐新增接口/菜单
	if rolesFresh {
		allMenuKeys := make([]string, 0, len(menus))
		bizMenuKeys := make([]string, 0, len(menus))
		for _, m := range menus {
			allMenuKeys = append(allMenuKeys, m.Key)
			if m.GuestAllowed {
				bizMenuKeys = append(bizMenuKeys, m.Key)
			}
		}
		allAPIKeys := make([]string, 0, len(apis))
		testerAPIKeys := make([]string, 0, len(apis))
		viewerAPIKeys := make([]string, 0, len(apis))
		for _, a := range apis {
			k := a.APIKey()
			allAPIKeys = append(allAPIKeys, k)
			if isTesterDefaultAPI(a) {
				testerAPIKeys = append(testerAPIKeys, k)
			}
			if isViewerDefaultAPI(a) {
				viewerAPIKeys = append(viewerAPIKeys, k)
			}
		}
		if _, err := s.SetRolePermissions(ctx, adminRole.ID, allMenuKeys, allAPIKeys); err != nil {
			return err
		}
		if _, err := s.SetRolePermissions(ctx, testerRole.ID, bizMenuKeys, testerAPIKeys); err != nil {
			return err
		}
		if _, err := s.SetRolePermissions(ctx, viewerRole.ID, bizMenuKeys, viewerAPIKeys); err != nil {
			return err
		}
	} else {
		// 升级已有数据库时确保内置管理员角色自动拥有最新新增的菜单和接口
		adminSub := roleSubject(adminRole.ID)
		for _, m := range menus {
			_, _ = s.enforcer.AddPolicy(adminSub, menuPolicyPrefix+m.Key, menuPolicyAction)
		}
		for _, a := range apis {
			_, _ = s.enforcer.AddPolicy(adminSub, a.Path, strings.ToUpper(a.Method))
		}
	}

	// 4. 首次初始化超级管理员用户
	users, err := s.repo.ListUsers(ctx)
	if err != nil {
		return err
	}
	if len(users) == 0 {
		hash, err := HashPassword(adminPassword)
		if err != nil {
			return err
		}
		created, err := s.repo.CreateUser(ctx, domain.User{
			Username:     adminUsername,
			DisplayName:  "系统管理员",
			Email:        adminUsername + "@testx.local",
			PasswordHash: hash,
			IsActive:     true,
			IsSuperuser:  true,
		})
		if err != nil {
			return err
		}
		_, _ = s.enforcer.AddGroupingPolicy(userSubject(created.ID), roleSubject(adminRole.ID))
	}

	return nil
}

func (s *RBACService) ensureRole(ctx context.Context, code, name, desc string, builtin bool) (domain.Role, error) {
	if r, err := s.repo.GetRoleByCode(ctx, code); err == nil {
		return r, nil
	}
	return s.repo.CreateRole(ctx, domain.Role{
		Code:        code,
		Name:        name,
		Description: desc,
		IsBuiltin:   builtin,
	})
}

func isViewerDefaultAPI(a domain.APIRoute) bool {
	if !strings.EqualFold(a.Method, "GET") {
		return false
	}
	if strings.HasPrefix(a.Path, "/api/v1/rbac/") ||
		strings.HasPrefix(a.Path, "/api/v1/system/hci-clusters") ||
		strings.HasPrefix(a.Path, "/api/v1/git-credentials") ||
		strings.HasPrefix(a.Path, "/api/v1/webhooks") ||
		strings.Contains(a.Path, "/files/") {
		return false
	}
	return true
}

func isTesterDefaultAPI(a domain.APIRoute) bool {
	if strings.HasPrefix(a.Path, "/api/v1/rbac/") ||
		strings.HasPrefix(a.Path, "/api/v1/system/hci-clusters") ||
		strings.HasPrefix(a.Path, "/api/v1/git-credentials") ||
		strings.HasPrefix(a.Path, "/api/v1/webhooks") ||
		strings.HasSuffix(a.Path, "/self-update") ||
		(strings.EqualFold(a.Method, "DELETE") && a.Path == "/api/v1/machines/{machine_code}") {
		return false
	}
	return true
}

// --- Password Helpers ---

func HashPassword(plain string) (string, error) {
	if len(plain) < 6 {
		return "", fmt.Errorf("%w: 密码长度至少 6 位", ErrInvalidInput)
	}
	b, err := bcrypt.GenerateFromPassword([]byte(plain), bcrypt.DefaultCost)
	if err != nil {
		return "", err
	}
	return string(b), nil
}

func VerifyPassword(plain, hash string) bool {
	return bcrypt.CompareHashAndPassword([]byte(hash), []byte(plain)) == nil
}

// --- Authentication & Enforcement ---

func (s *RBACService) Authenticate(ctx context.Context, username, password string) (domain.User, error) {
	u, err := s.repo.GetUserByUsername(ctx, username)
	if err != nil {
		return domain.User{}, ErrUnauthorized
	}
	if !u.IsActive {
		return domain.User{}, ErrUserDisabled
	}
	if !VerifyPassword(password, u.PasswordHash) {
		return domain.User{}, ErrUnauthorized
	}
	now := time.Now().UTC()
	u.LastLoginAt = &now
	if updated, err := s.repo.UpdateUser(ctx, u); err == nil {
		u = updated
	}
	return s.hydrateUser(ctx, u), nil
}

func (s *RBACService) GetActiveUser(ctx context.Context, userID string) (domain.User, error) {
	u, err := s.repo.GetUser(ctx, userID)
	if err != nil {
		return domain.User{}, ErrUnauthorized
	}
	if !u.IsActive {
		return domain.User{}, ErrUserDisabled
	}
	return s.hydrateUser(ctx, u), nil
}

// EnforceAPI 基于 Casbin keyMatch3 校验用户是否有权访问指定 method + path。
func (s *RBACService) EnforceAPI(user domain.User, method, path string) (bool, error) {
	if !user.IsActive {
		return false, nil
	}
	if user.IsSuperuser {
		return true, nil
	}
	return s.enforcer.Enforce(userSubject(user.ID), path, strings.ToUpper(strings.TrimSpace(method)))
}

// IsGuestReadAllowed 使用 Casbin 内置 KeyMatch3 判断未登录游客是否可只读访问该接口。
func (s *RBACService) IsGuestReadAllowed(method, path string) bool {
	m := strings.ToUpper(strings.TrimSpace(method))
	for _, p := range guestReadPatterns {
		if m == p.Method && util.KeyMatch3(path, p.Path) {
			return true
		}
	}
	return false
}

// GuestAccess 返回游客只读模式下可见菜单与权限码（对齐老版本 /guestmenu 与 /guestapi）。
func (s *RBACService) GuestAccess() (menus []string, perms []string) {
	for _, m := range domain.BuiltinMenus() {
		if m.GuestAllowed {
			menus = append(menus, m.Key)
		}
	}
	for _, p := range guestReadPatterns {
		perms = append(perms, strings.ToLower(p.Method)+p.Path)
	}
	return menus, perms
}

// EffectiveUserAccess 解析登录用户的有效菜单集合与权限码列表（超管返回全量，普通用户聚合多角色 Casbin 策略）。
func (s *RBACService) EffectiveUserAccess(ctx context.Context, user domain.User) (menus []string, perms []string, err error) {
	allMenus := domain.BuiltinMenus()
	allAPIs, err := s.repo.ListAPIRoutes(ctx)
	if err != nil {
		return nil, nil, err
	}
	if user.IsSuperuser {
		menus = make([]string, 0, len(allMenus))
		for _, m := range allMenus {
			menus = append(menus, m.Key)
		}
		perms = make([]string, 0, len(allAPIs))
		for _, a := range allAPIs {
			perms = append(perms, a.PermissionCode())
		}
		return menus, perms, nil
	}

	roleSubs, err := s.enforcer.GetRolesForUser(userSubject(user.ID))
	if err != nil {
		return nil, nil, err
	}
	menuSet := make(map[string]struct{})
	permSet := make(map[string]struct{})
	for _, rsub := range roleSubs {
		policies, _ := s.enforcer.GetFilteredPolicy(0, rsub)
		for _, p := range policies {
			if len(p) < 3 {
				continue
			}
			obj, act := p[1], p[2]
			if strings.HasPrefix(obj, menuPolicyPrefix) && act == menuPolicyAction {
				menuSet[strings.TrimPrefix(obj, menuPolicyPrefix)] = struct{}{}
			} else if strings.HasPrefix(obj, "/api/") {
				permSet[strings.ToLower(act)+obj] = struct{}{}
			}
		}
	}

	menus = make([]string, 0, len(menuSet))
	for _, m := range allMenus {
		if _, ok := menuSet[m.Key]; ok {
			menus = append(menus, m.Key)
		}
	}
	perms = make([]string, 0, len(permSet))
	for code := range permSet {
		perms = append(perms, code)
	}
	sort.Strings(perms)
	return menus, perms, nil
}

// --- User CRUD & Self-Service ---

type CreateUserInput struct {
	Username    string
	DisplayName string
	Email       string
	Password    string
	IsActive    bool
	IsSuperuser bool
	RoleIDs     []string
}

type UpdateUserInput struct {
	DisplayName string
	Email       string
	IsActive    bool
	IsSuperuser bool
	RoleIDs     []string
}

func (s *RBACService) ListUsers(ctx context.Context) ([]domain.User, error) {
	users, err := s.repo.ListUsers(ctx)
	if err != nil {
		return nil, err
	}
	roleMap := s.roleLookupMap(ctx)
	for i := range users {
		users[i].Roles = s.rolesForUserWithMap(users[i].ID, roleMap)
	}
	return users, nil
}

func (s *RBACService) CreateUser(ctx context.Context, in CreateUserInput) (domain.User, error) {
	uname := strings.TrimSpace(in.Username)
	if uname == "" {
		return domain.User{}, fmt.Errorf("%w: 用户名不能为空", ErrInvalidInput)
	}
	hash, err := HashPassword(in.Password)
	if err != nil {
		return domain.User{}, err
	}
	validRoleIDs, err := s.validateRoleIDs(ctx, in.RoleIDs)
	if err != nil {
		return domain.User{}, err
	}
	created, err := s.repo.CreateUser(ctx, domain.User{
		Username:     uname,
		DisplayName:  strings.TrimSpace(in.DisplayName),
		Email:        strings.TrimSpace(in.Email),
		PasswordHash: hash,
		IsActive:     in.IsActive,
		IsSuperuser:  in.IsSuperuser,
	})
	if err != nil {
		return domain.User{}, err
	}
	if err := s.replaceUserRoles(created.ID, validRoleIDs); err != nil {
		return domain.User{}, err
	}
	return s.hydrateUser(ctx, created), nil
}

func (s *RBACService) UpdateUser(ctx context.Context, id string, in UpdateUserInput) (domain.User, error) {
	existing, err := s.repo.GetUser(ctx, id)
	if err != nil {
		return domain.User{}, err
	}
	// 保护：不允许禁用或降权最后一个启用状态的超级管理员
	if existing.IsSuperuser && existing.IsActive && (!in.IsSuperuser || !in.IsActive) {
		if count, _ := s.countActiveSuperusers(ctx); count <= 1 {
			return domain.User{}, fmt.Errorf("%w: 系统至少保留一名启用的超级管理员", ErrInvalidInput)
		}
	}
	validRoleIDs, err := s.validateRoleIDs(ctx, in.RoleIDs)
	if err != nil {
		return domain.User{}, err
	}
	existing.DisplayName = strings.TrimSpace(in.DisplayName)
	existing.Email = strings.TrimSpace(in.Email)
	existing.IsActive = in.IsActive
	existing.IsSuperuser = in.IsSuperuser
	updated, err := s.repo.UpdateUser(ctx, existing)
	if err != nil {
		return domain.User{}, err
	}
	if err := s.replaceUserRoles(updated.ID, validRoleIDs); err != nil {
		return domain.User{}, err
	}
	return s.hydrateUser(ctx, updated), nil
}

func (s *RBACService) ResetUserPassword(ctx context.Context, id, newPassword string) error {
	existing, err := s.repo.GetUser(ctx, id)
	if err != nil {
		return err
	}
	hash, err := HashPassword(newPassword)
	if err != nil {
		return err
	}
	existing.PasswordHash = hash
	_, err = s.repo.UpdateUser(ctx, existing)
	return err
}

func (s *RBACService) DeleteUser(ctx context.Context, id, operatorUserID string) error {
	if operatorUserID != "" && id == operatorUserID {
		return fmt.Errorf("%w: 不能删除当前登录账号", ErrInvalidInput)
	}
	existing, err := s.repo.GetUser(ctx, id)
	if err != nil {
		return err
	}
	if existing.IsSuperuser && existing.IsActive {
		if count, _ := s.countActiveSuperusers(ctx); count <= 1 {
			return fmt.Errorf("%w: 系统至少保留一名启用的超级管理员", ErrInvalidInput)
		}
	}
	if err := s.repo.DeleteUser(ctx, id); err != nil {
		return err
	}
	_, _ = s.enforcer.DeleteUser(userSubject(id))
	return nil
}

func (s *RBACService) UpdateSelfProfile(ctx context.Context, userID, displayName, email string) (domain.User, error) {
	u, err := s.repo.GetUser(ctx, userID)
	if err != nil {
		return domain.User{}, err
	}
	u.DisplayName = strings.TrimSpace(displayName)
	u.Email = strings.TrimSpace(email)
	updated, err := s.repo.UpdateUser(ctx, u)
	if err != nil {
		return domain.User{}, err
	}
	return s.hydrateUser(ctx, updated), nil
}

func (s *RBACService) ChangeSelfPassword(ctx context.Context, userID, oldPassword, newPassword string) error {
	u, err := s.repo.GetUser(ctx, userID)
	if err != nil {
		return err
	}
	if !VerifyPassword(oldPassword, u.PasswordHash) {
		return fmt.Errorf("%w: 旧密码验证失败", ErrInvalidInput)
	}
	hash, err := HashPassword(newPassword)
	if err != nil {
		return err
	}
	u.PasswordHash = hash
	_, err = s.repo.UpdateUser(ctx, u)
	return err
}

// --- Role CRUD & Casbin Permission Grants ---

func (s *RBACService) ListRoles(ctx context.Context) ([]domain.Role, error) {
	roles, err := s.repo.ListRoles(ctx)
	if err != nil {
		return nil, err
	}
	for i := range roles {
		rsub := roleSubject(roles[i].ID)
		users, _ := s.enforcer.GetUsersForRole(rsub)
		roles[i].UserCount = len(users)
		policies, _ := s.enforcer.GetFilteredPolicy(0, rsub)
		menuCnt, apiCnt := 0, 0
		for _, p := range policies {
			if len(p) >= 3 && strings.HasPrefix(p[1], menuPolicyPrefix) && p[2] == menuPolicyAction {
				menuCnt++
			} else if len(p) >= 3 && strings.HasPrefix(p[1], "/api/") {
				apiCnt++
			}
		}
		roles[i].MenuCount = menuCnt
		roles[i].APICount = apiCnt
	}
	return roles, nil
}

func (s *RBACService) CreateRole(ctx context.Context, code, name, description string) (domain.Role, error) {
	code = strings.ToLower(strings.TrimSpace(code))
	name = strings.TrimSpace(name)
	if code == "" || name == "" {
		return domain.Role{}, fmt.Errorf("%w: 角色标识与名称不能为空", ErrInvalidInput)
	}
	return s.repo.CreateRole(ctx, domain.Role{
		Code:        code,
		Name:        name,
		Description: strings.TrimSpace(description),
		IsBuiltin:   false,
	})
}

func (s *RBACService) UpdateRole(ctx context.Context, id, name, description string) (domain.Role, error) {
	existing, err := s.repo.GetRole(ctx, id)
	if err != nil {
		return domain.Role{}, err
	}
	name = strings.TrimSpace(name)
	if name == "" {
		return domain.Role{}, fmt.Errorf("%w: 角色名称不能为空", ErrInvalidInput)
	}
	existing.Name = name
	existing.Description = strings.TrimSpace(description)
	return s.repo.UpdateRole(ctx, existing)
}

func (s *RBACService) DeleteRole(ctx context.Context, id string) error {
	existing, err := s.repo.GetRole(ctx, id)
	if err != nil {
		return err
	}
	if existing.IsBuiltin {
		return fmt.Errorf("%w: 系统内置角色不可删除", ErrInvalidInput)
	}
	if err := s.repo.DeleteRole(ctx, id); err != nil {
		return err
	}
	_, _ = s.enforcer.DeleteRole(roleSubject(id))
	return nil
}

func (s *RBACService) GetRolePermissions(ctx context.Context, roleID string) (domain.RolePermissions, error) {
	role, err := s.repo.GetRole(ctx, roleID)
	if err != nil {
		return domain.RolePermissions{}, err
	}
	policies, err := s.enforcer.GetFilteredPolicy(0, roleSubject(role.ID))
	if err != nil {
		return domain.RolePermissions{}, err
	}
	menuKeys := make([]string, 0)
	apiKeys := make([]string, 0)
	for _, p := range policies {
		if len(p) < 3 {
			continue
		}
		if strings.HasPrefix(p[1], menuPolicyPrefix) && p[2] == menuPolicyAction {
			menuKeys = append(menuKeys, strings.TrimPrefix(p[1], menuPolicyPrefix))
		} else if strings.HasPrefix(p[1], "/api/") {
			apiKeys = append(apiKeys, strings.ToUpper(p[2])+" "+p[1])
		}
	}
	sort.Strings(menuKeys)
	sort.Strings(apiKeys)
	return domain.RolePermissions{
		RoleID:   role.ID,
		RoleName: role.Name,
		MenuKeys: menuKeys,
		APIKeys:  apiKeys,
	}, nil
}

// SetRolePermissions 原子替换指定角色的菜单与接口权限并持久化至 Casbin 策略表。
func (s *RBACService) SetRolePermissions(ctx context.Context, roleID string, menuKeys []string, apiKeys []string) (domain.RolePermissions, error) {
	role, err := s.repo.GetRole(ctx, roleID)
	if err != nil {
		return domain.RolePermissions{}, err
	}

	validMenus := make(map[string]struct{})
	for _, m := range domain.BuiltinMenus() {
		validMenus[m.Key] = struct{}{}
	}
	validAPIs := make(map[string]domain.APIRoute)
	if allAPIs, err := s.repo.ListAPIRoutes(ctx); err == nil {
		for _, a := range allAPIs {
			validAPIs[a.APIKey()] = a
		}
	}

	rsub := roleSubject(role.ID)
	if _, err := s.enforcer.RemoveFilteredPolicy(0, rsub); err != nil {
		return domain.RolePermissions{}, err
	}

	seenMenu := make(map[string]struct{})
	for _, mk := range menuKeys {
		mk = strings.TrimSpace(mk)
		if _, ok := validMenus[mk]; !ok {
			continue
		}
		if _, dup := seenMenu[mk]; dup {
			continue
		}
		seenMenu[mk] = struct{}{}
		if _, err := s.enforcer.AddPolicy(rsub, menuPolicyPrefix+mk, menuPolicyAction); err != nil {
			return domain.RolePermissions{}, err
		}
	}

	seenAPI := make(map[string]struct{})
	for _, ak := range apiKeys {
		parts := strings.SplitN(strings.TrimSpace(ak), " ", 2)
		if len(parts) != 2 {
			continue
		}
		method := strings.ToUpper(strings.TrimSpace(parts[0]))
		path := strings.TrimSpace(parts[1])
		norm := method + " " + path
		if len(validAPIs) > 0 {
			if _, ok := validAPIs[norm]; !ok {
				continue
			}
		}
		if _, dup := seenAPI[norm]; dup {
			continue
		}
		seenAPI[norm] = struct{}{}
		if _, err := s.enforcer.AddPolicy(rsub, path, method); err != nil {
			return domain.RolePermissions{}, err
		}
	}

	return s.GetRolePermissions(ctx, role.ID)
}

// --- Catalogs ---

func (s *RBACService) ListMenus() []domain.MenuItem {
	return domain.BuiltinMenus()
}

func (s *RBACService) ListAPIs(ctx context.Context) ([]domain.APIRoute, error) {
	return s.repo.ListAPIRoutes(ctx)
}

func (s *RBACService) SyncAPIs(ctx context.Context) (int, error) {
	s.mu.RLock()
	scanner := s.apiScanner
	s.mu.RUnlock()
	if scanner == nil {
		return 0, nil
	}
	routes := scanner()
	return s.repo.SyncAPIRoutes(ctx, routes)
}

// --- Internal Helpers ---

func (s *RBACService) replaceUserRoles(userID string, roleIDs []string) error {
	usub := userSubject(userID)
	if _, err := s.enforcer.DeleteRolesForUser(usub); err != nil {
		return err
	}
	seen := make(map[string]struct{})
	for _, rid := range roleIDs {
		rid = strings.TrimSpace(rid)
		if rid == "" {
			continue
		}
		if _, dup := seen[rid]; dup {
			continue
		}
		seen[rid] = struct{}{}
		if _, err := s.enforcer.AddGroupingPolicy(usub, roleSubject(rid)); err != nil {
			return err
		}
	}
	return nil
}

func (s *RBACService) validateRoleIDs(ctx context.Context, roleIDs []string) ([]string, error) {
	if len(roleIDs) == 0 {
		return nil, nil
	}
	roles, err := s.repo.ListRoles(ctx)
	if err != nil {
		return nil, err
	}
	known := make(map[string]struct{}, len(roles))
	for _, r := range roles {
		known[r.ID] = struct{}{}
	}
	out := make([]string, 0, len(roleIDs))
	for _, rid := range roleIDs {
		rid = strings.TrimSpace(rid)
		if rid == "" {
			continue
		}
		if _, ok := known[rid]; !ok {
			return nil, fmt.Errorf("%w: 角色不存在 (%s)", ErrInvalidInput, rid)
		}
		out = append(out, rid)
	}
	return out, nil
}

func (s *RBACService) roleLookupMap(ctx context.Context) map[string]domain.Role {
	roles, err := s.repo.ListRoles(ctx)
	if err != nil {
		return nil
	}
	m := make(map[string]domain.Role, len(roles))
	for _, r := range roles {
		m[r.ID] = r
	}
	return m
}

func (s *RBACService) rolesForUserWithMap(userID string, roleMap map[string]domain.Role) []domain.RoleRef {
	subs, err := s.enforcer.GetRolesForUser(userSubject(userID))
	if err != nil || len(subs) == 0 {
		return nil
	}
	refs := make([]domain.RoleRef, 0, len(subs))
	for _, sub := range subs {
		rid := strings.TrimPrefix(sub, "role:")
		if r, ok := roleMap[rid]; ok {
			refs = append(refs, domain.RoleRef{ID: r.ID, Code: r.Code, Name: r.Name})
		}
	}
	sort.Slice(refs, func(i, j int) bool { return refs[i].Code < refs[j].Code })
	return refs
}

func (s *RBACService) hydrateUser(ctx context.Context, u domain.User) domain.User {
	u.Roles = s.rolesForUserWithMap(u.ID, s.roleLookupMap(ctx))
	return u
}

func (s *RBACService) countActiveSuperusers(ctx context.Context) (int, error) {
	users, err := s.repo.ListUsers(ctx)
	if err != nil {
		return 0, err
	}
	count := 0
	for _, u := range users {
		if u.IsSuperuser && u.IsActive {
			count++
		}
	}
	return count, nil
}
