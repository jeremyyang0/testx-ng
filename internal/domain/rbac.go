package domain

import (
	"strings"
	"time"
)

// RoleRef 用于在用户信息中内嵌精简角色摘要。
type RoleRef struct {
	ID   string `json:"id"`
	Code string `json:"code"`
	Name string `json:"name"`
}

// User 表示平台 RBAC 用户实体。
type User struct {
	ID           string     `json:"id"`
	Username     string     `json:"username"`
	DisplayName  string     `json:"display_name,omitempty"`
	Email        string     `json:"email,omitempty"`
	PasswordHash string     `json:"-"`
	IsActive     bool       `json:"is_active"`
	IsSuperuser  bool       `json:"is_superuser"`
	Roles        []RoleRef  `json:"roles,omitempty"`
	LastLoginAt  *time.Time `json:"last_login_at,omitempty"`
	CreatedAt    time.Time  `json:"created_at"`
	UpdatedAt    time.Time  `json:"updated_at"`
}

// Role 表示平台 RBAC 角色实体。
type Role struct {
	ID          string    `json:"id"`
	Code        string    `json:"code"`
	Name        string    `json:"name"`
	Description string    `json:"description,omitempty"`
	IsBuiltin   bool      `json:"is_builtin"`
	UserCount   int       `json:"user_count,omitempty"`
	MenuCount   int       `json:"menu_count,omitempty"`
	APICount    int       `json:"api_count,omitempty"`
	CreatedAt   time.Time `json:"created_at"`
	UpdatedAt   time.Time `json:"updated_at"`
}

// APIRoute 表示从 OpenAPI / Chi 自动同步的受控接口目录条目。
type APIRoute struct {
	ID        string    `json:"id"`
	Method    string    `json:"method"`
	Path      string    `json:"path"`
	Summary   string    `json:"summary"`
	Tags      string    `json:"tags"`
	UpdatedAt time.Time `json:"updated_at"`
}

// PermissionCode 返回与老版本前端 auth.can(...) 完全一致的权限码格式（如 post/api/v1/tasks）。
func (a APIRoute) PermissionCode() string {
	return strings.ToLower(strings.TrimSpace(a.Method)) + strings.TrimSpace(a.Path)
}

// APIKey 返回授权面板使用的标准接口键（如 "POST /api/v1/tasks"）。
func (a APIRoute) APIKey() string {
	return strings.ToUpper(strings.TrimSpace(a.Method)) + " " + strings.TrimSpace(a.Path)
}

// MenuItem 描述控制台受控页面菜单项（支持按分组展示和游客只读放行标记）。
type MenuItem struct {
	Key          string `json:"key"`
	Name         string `json:"name"`
	Group        string `json:"group"`
	Order        int    `json:"order"`
	GuestAllowed bool   `json:"guest_allowed"`
}

// CasbinRule 对应 casbin_rule 持久化记录，统一保存角色授权策略 (p) 与用户角色关系 (g)。
type CasbinRule struct {
	PType string `json:"ptype"`
	V0    string `json:"v0"`
	V1    string `json:"v1"`
	V2    string `json:"v2"`
	V3    string `json:"v3"`
	V4    string `json:"v4"`
	V5    string `json:"v5"`
}

// RolePermissions 表示角色的菜单权限与接口权限集合。
type RolePermissions struct {
	RoleID   string   `json:"role_id"`
	RoleName string   `json:"role_name"`
	MenuKeys []string `json:"menu_keys"`
	APIKeys  []string `json:"api_keys"`
}

// BuiltinMenus 返回控制台全部受控页面菜单定义（权威单一数据源）。
func BuiltinMenus() []MenuItem {
	return []MenuItem{
		{Key: "/workbench", Name: "工作台", Group: "执行中心", Order: 1, GuestAllowed: true},
		{Key: "/test/execution", Name: "任务执行", Group: "执行中心", Order: 2, GuestAllowed: true},
		{Key: "/test/templates", Name: "任务模板", Group: "执行中心", Order: 3, GuestAllowed: true},
		{Key: "/test/machines", Name: "测试机池", Group: "资产与调度", Order: 4, GuestAllowed: true},
		{Key: "/test/framework", Name: "框架管理", Group: "资产与调度", Order: 5, GuestAllowed: true},
		{Key: "/project/management", Name: "项目管理", Group: "资产与调度", Order: 6, GuestAllowed: true},
		{Key: "/system/hci-clusters", Name: "超融合集群", Group: "平台配置", Order: 7, GuestAllowed: false},
		{Key: "/system/settings", Name: "凭据与通知", Group: "平台配置", Order: 8, GuestAllowed: false},
		{Key: "/system/users", Name: "用户管理", Group: "平台配置", Order: 9, GuestAllowed: false},
		{Key: "/system/roles", Name: "角色与权限", Group: "平台配置", Order: 10, GuestAllowed: false},
	}
}
