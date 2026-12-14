package httpapi

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"sort"
	"strings"

	"github.com/danielgtaylor/huma/v2"

	"testx/internal/domain"
	"testx/internal/service"
	"testx/internal/store"
)

type rbacUserContextKey struct{}

func withCurrentUser(ctx context.Context, user *domain.User) context.Context {
	return context.WithValue(ctx, rbacUserContextKey{}, user)
}

// CurrentUserFromContext 返回中间件解析出的当前已登录用户（未登录或开放匿名模式返回 nil）。
func CurrentUserFromContext(ctx context.Context) *domain.User {
	if u, ok := ctx.Value(rbacUserContextKey{}).(*domain.User); ok {
		return u
	}
	return nil
}

// authMiddleware 负责 JWT 身份识别与 Casbin 接口级 RBAC 授权：
//   - 放行非 /api/v1/*、Open Run (run_token)、Agent Bridge、登录与 /auth/me；
//   - 若请求携带 Bearer Token（含开放模式下主动登录普通账号），始终校验 Token 并按 Casbin 策略执行权限拦截；
//   - 若未携带 Token 且 TESTX_AUTH_ENABLED=true：若开启游客只读模式且命中只读白名单则放行，否则返回 401。
func authMiddleware(auth *service.AuthService, rbac *service.RBACService) func(http.Handler) http.Handler {
	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			p := r.URL.Path
			if !strings.HasPrefix(p, "/api/v1/") ||
				p == "/api/v1/auth/login" ||
				p == "/api/v1/auth/me" ||
				strings.HasPrefix(p, "/api/v1/open/") ||
				strings.HasPrefix(p, "/api/v1/agent/") ||
				strings.HasPrefix(p, "/api/v1/machines/console-proxy/") {
				next.ServeHTTP(w, r)
				return
			}

			token := extractBearerToken(r.Header.Get("Authorization"), r.URL.Query().Get("token"))
			isSelfAuthAPI := p == "/api/v1/auth/profile" ||
				p == "/api/v1/auth/password" ||
				p == "/api/v1/machines/favorites" ||
				(strings.HasPrefix(p, "/api/v1/machines/") && strings.HasSuffix(p, "/favorite"))
			isCommandBusAPI := p == "/api/v1/commands" || strings.HasPrefix(p, "/api/v1/commands/")

			// 1. 携带 Token 时：无论是否开启 TESTX_AUTH_ENABLED，均严格校验证书与 Casbin 策略
			if token != "" {
				if auth == nil {
					writeJSONError(w, http.StatusUnauthorized, "未初始化鉴权服务")
					return
				}
				claims, err := auth.Verify(token)
				if err != nil {
					writeJSONError(w, http.StatusUnauthorized, "未登录或登录态已过期，请重新登录")
					return
				}
				if rbac != nil && claims.UserID != "" {
					user, err := rbac.GetActiveUser(r.Context(), claims.UserID)
					if err != nil {
						if errors.Is(err, service.ErrUserDisabled) {
							writeJSONError(w, http.StatusUnauthorized, "用户已被禁用，请联系管理员")
							return
						}
						writeJSONError(w, http.StatusUnauthorized, "用户不存在或登录态已失效")
						return
					}
					r = r.WithContext(withCurrentUser(r.Context(), &user))
					// /api/v1/commands/* 由 CommandBus 实时校验每个命令对应的底层业务接口 Casbin 策略，避免重复授权。
					if !isSelfAuthAPI && !isCommandBusAPI {
						allowed, err := rbac.EnforceAPI(user, r.Method, p)
						if err != nil {
							writeJSONError(w, http.StatusInternalServerError, "权限策略校验失败")
							return
						}
						if !allowed {
							writeJSONError(w, http.StatusForbidden, "无权访问该接口: "+strings.ToUpper(r.Method)+" "+p)
							return
						}
					}
				}
				next.ServeHTTP(w, r)
				return
			}

			// 2. 未携带 Token：若未开启强制认证则按开放模式放行
			if auth == nil || !auth.Enabled() {
				next.ServeHTTP(w, r)
				return
			}

			// 3. 开启强制认证但允许游客只读时：放行业务只读 GET 白名单，以及交由 CommandBus 内部做只读裁剪的命令入口
			if !isSelfAuthAPI && auth.GuestReadEnabled() && rbac != nil {
				if rbac.IsGuestReadAllowed(r.Method, p) {
					next.ServeHTTP(w, r)
					return
				}
				if isCommandBusAPI && (r.Method == http.MethodGet || strings.HasSuffix(p, "/execute")) {
					next.ServeHTTP(w, r)
					return
				}
			}

			writeJSONError(w, http.StatusUnauthorized, "未登录或登录态已过期，请重新登录")
		})
	}
}

func extractBearerToken(authHeader, queryToken string) string {
	raw := strings.TrimSpace(authHeader)
	if strings.HasPrefix(strings.ToLower(raw), "bearer ") {
		if tok := strings.TrimSpace(raw[7:]); tok != "" {
			return tok
		}
	}
	return strings.TrimSpace(queryToken)
}

func writeJSONError(w http.ResponseWriter, status int, detail string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(map[string]any{"detail": detail})
}

// collectManagedAPIs 从 Huma OpenAPI 3.1 元数据自动扫描全部受控业务接口，
// 并补充直接挂载在 Chi 的流式代理与分片下载接口（无需人工维护路由表）。
func collectManagedAPIs(api huma.API) []domain.APIRoute {
	seen := make(map[string]domain.APIRoute)
	add := func(method, path, summary, tags string) {
		m := strings.ToUpper(strings.TrimSpace(method))
		p := strings.TrimSpace(path)
		if !strings.HasPrefix(p, "/api/v1/") ||
			strings.HasPrefix(p, "/api/v1/auth/") ||
			strings.HasPrefix(p, "/api/v1/open/") ||
			strings.HasPrefix(p, "/api/v1/agent/") ||
			strings.HasPrefix(p, "/api/v1/machines/console-proxy/") ||
			p == "/api/v1/commands" ||
			strings.HasPrefix(p, "/api/v1/commands/") {
			return
		}
		if tags == "" {
			tags = "未分类"
		}
		if summary == "" {
			summary = m + " " + p
		}
		seen[m+" "+p] = domain.APIRoute{
			Method:  m,
			Path:    p,
			Summary: summary,
			Tags:    tags,
		}
	}

	if oapi := api.OpenAPI(); oapi != nil {
		for path, item := range oapi.Paths {
			if item == nil {
				continue
			}
			ops := map[string]*huma.Operation{
				http.MethodGet:     item.Get,
				http.MethodPost:    item.Post,
				http.MethodPut:     item.Put,
				http.MethodPatch:   item.Patch,
				http.MethodDelete:  item.Delete,
				http.MethodOptions: item.Options,
				http.MethodHead:    item.Head,
			}
			for method, op := range ops {
				if op == nil {
					continue
				}
				tag := "未分类"
				if len(op.Tags) > 0 && strings.TrimSpace(op.Tags[0]) != "" {
					tag = op.Tags[0]
				}
				add(method, path, strings.TrimSpace(op.Summary), tag)
			}
		}
	}

	// 补充 Chi 原生流式路由（分片下载、PZAgent 运维反向代理）
	extra := []domain.APIRoute{
		{Method: http.MethodGet, Path: "/api/v1/tasks/{task_id}/shards/{shard_id}/download", Summary: "下载任务分片归档", Tags: "Tasks"},
		{Method: http.MethodPost, Path: "/api/v1/machines/{machine_code}/maintenance", Summary: "切换测试机维护模式", Tags: "Machines"},
		{Method: http.MethodPost, Path: "/api/v1/machines/{machine_code}/debug/commands", Summary: "测试机远程调试命令（NDJSON）", Tags: "Machines"},
		{Method: http.MethodPost, Path: "/api/v1/machines/{machine_code}/debug/commands/{exec_id}/cancel", Summary: "中止测试机远程调试命令", Tags: "Machines"},
		{Method: http.MethodGet, Path: "/api/v1/machines/{machine_code}/files/roots", Summary: "查看测试机磁盘根目录与快捷路径", Tags: "Machines"},
		{Method: http.MethodGet, Path: "/api/v1/machines/{machine_code}/files/list", Summary: "浏览测试机工作区文件", Tags: "Machines"},
		{Method: http.MethodPost, Path: "/api/v1/machines/{machine_code}/files/mkdir", Summary: "在测试机工作区创建目录", Tags: "Machines"},
		{Method: http.MethodPost, Path: "/api/v1/machines/{machine_code}/files/rename", Summary: "重命名测试机文件或目录", Tags: "Machines"},
		{Method: http.MethodDelete, Path: "/api/v1/machines/{machine_code}/files", Summary: "删除测试机工作区文件", Tags: "Machines"},
		{Method: http.MethodPost, Path: "/api/v1/machines/{machine_code}/files/upload", Summary: "上传文件至测试机工作区", Tags: "Machines"},
		{Method: http.MethodGet, Path: "/api/v1/machines/{machine_code}/files/download", Summary: "下载测试机工作区文件", Tags: "Machines"},
		{Method: http.MethodPost, Path: "/api/v1/machines/{machine_code}/self-update", Summary: "触发测试机 PZAgent 原子自升级", Tags: "Machines"},
	}
	for _, r := range extra {
		add(r.Method, r.Path, r.Summary, r.Tags)
	}

	out := make([]domain.APIRoute, 0, len(seen))
	for _, r := range seen {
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
	return out
}

// --- Auth & Self-Service Routes ---

type loginInput struct {
	Body struct {
		Username string `json:"username" minLength:"1"`
		Password string `json:"password" minLength:"1"`
	}
}

type loginOutput struct {
	Body struct {
		AccessToken string             `json:"access_token"`
		TokenType   string             `json:"token_type"`
		User        service.AuthClaims `json:"user"`
		Profile     *domain.User       `json:"profile,omitempty"`
		Menus       []string           `json:"menus,omitempty"`
		Permissions []string           `json:"permissions,omitempty"`
	}
}

type authMeInput struct {
	Authorization string `header:"Authorization" required:"false"`
}

type authMeOutput struct {
	Body struct {
		AuthEnabled      bool         `json:"auth_enabled"`
		GuestReadEnabled bool         `json:"guest_read_enabled"`
		Authenticated    bool         `json:"authenticated"`
		Guest            bool         `json:"guest"`
		Username         string       `json:"username"`
		Role             string       `json:"role"`
		IsSuperuser      bool         `json:"is_superuser"`
		User             *domain.User `json:"user,omitempty"`
		Menus            []string     `json:"menus"`
		Permissions      []string     `json:"permissions"`
	}
}

type updateSelfProfileInput struct {
	Body struct {
		DisplayName string `json:"display_name,omitempty" maxLength:"80"`
		Email       string `json:"email,omitempty" maxLength:"160"`
	}
}

type changeSelfPasswordInput struct {
	Body struct {
		OldPassword string `json:"old_password" minLength:"1"`
		NewPassword string `json:"new_password" minLength:"6"`
	}
}

func registerAuthRoutes(api huma.API, auth *service.AuthService, rbac *service.RBACService) {
	huma.Register(api, huma.Operation{
		OperationID: "auth-login",
		Method:      http.MethodPost,
		Path:        "/api/v1/auth/login",
		Summary:     "管理面多用户登录并换取 HS256 JWT",
		Tags:        []string{"Auth"},
	}, func(ctx context.Context, in *loginInput) (*loginOutput, error) {
		if auth == nil {
			return nil, huma.Error500InternalServerError("未初始化鉴权服务", nil)
		}
		tok, claims, profile, err := auth.Login(ctx, in.Body.Username, in.Body.Password)
		if err != nil {
			if errors.Is(err, service.ErrUserDisabled) {
				return nil, huma.Error403Forbidden("该账号已被禁用，请联系管理员", err)
			}
			return nil, huma.Error401Unauthorized("用户名或密码错误", err)
		}
		out := &loginOutput{}
		out.Body.AccessToken = tok
		out.Body.TokenType = "Bearer"
		out.Body.User = claims
		out.Body.Profile = profile
		if rbac != nil && profile != nil {
			menus, perms, _ := rbac.EffectiveUserAccess(ctx, *profile)
			out.Body.Menus = menus
			out.Body.Permissions = perms
		}
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "auth-me",
		Method:      http.MethodGet,
		Path:        "/api/v1/auth/me",
		Summary:     "查询当前鉴权模式、用户信息、可见菜单与接口权限码",
		Tags:        []string{"Auth"},
	}, func(ctx context.Context, in *authMeInput) (*authMeOutput, error) {
		out := &authMeOutput{}
		out.Body.Menus = []string{}
		out.Body.Permissions = []string{}

		authEnabled := auth != nil && auth.Enabled()
		guestRead := auth != nil && auth.GuestReadEnabled()
		out.Body.AuthEnabled = authEnabled
		out.Body.GuestReadEnabled = guestRead

		// 1. 优先解析显式传入的 Bearer Token（开放模式下主动登录普通账号也会按该用户返回精确权限）
		token := extractBearerToken(in.Authorization, "")
		if token != "" && auth != nil {
			if claims, err := auth.Verify(token); err == nil {
				if rbac != nil && claims.UserID != "" {
					if u, err := rbac.GetActiveUser(ctx, claims.UserID); err == nil {
						menus, perms, _ := rbac.EffectiveUserAccess(ctx, u)
						out.Body.Authenticated = true
						out.Body.Username = u.Username
						out.Body.Role = claims.Role
						out.Body.IsSuperuser = u.IsSuperuser
						out.Body.User = &u
						out.Body.Menus = nonNilStrings(menus)
						out.Body.Permissions = nonNilStrings(perms)
						return out, nil
					}
				} else {
					out.Body.Authenticated = true
					out.Body.Username = claims.Username
					out.Body.Role = claims.Role
					out.Body.IsSuperuser = claims.IsSuperuser
					return out, nil
				}
			}
		}

		// 2. 开放模式且未传 Token：以默认超级管理员视图呈现
		if !authEnabled {
			out.Body.Authenticated = true
			out.Body.Username = "admin"
			out.Body.Role = "admin"
			out.Body.IsSuperuser = true
			if rbac != nil {
				menus, perms, _ := rbac.EffectiveUserAccess(ctx, domain.User{IsSuperuser: true, IsActive: true})
				out.Body.Menus = nonNilStrings(menus)
				out.Body.Permissions = nonNilStrings(perms)
				if u, err := rbac.ListUsers(ctx); err == nil && len(u) > 0 {
					out.Body.Username = u[0].Username
					out.Body.User = &u[0]
				}
			}
			return out, nil
		}

		// 3. 认证模式未登录：若开启游客只读则返回游客只读菜单与只读权限码
		if guestRead && rbac != nil {
			menus, perms := rbac.GuestAccess()
			out.Body.Guest = true
			out.Body.Username = "游客"
			out.Body.Role = "guest"
			out.Body.Menus = nonNilStrings(menus)
			out.Body.Permissions = nonNilStrings(perms)
		}
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "auth-update-profile",
		Method:      http.MethodPut,
		Path:        "/api/v1/auth/profile",
		Summary:     "更新当前登录用户的个人资料",
		Tags:        []string{"Auth"},
	}, func(ctx context.Context, in *updateSelfProfileInput) (*rbacUserOutput, error) {
		if rbac == nil {
			return nil, huma.Error500InternalServerError("未初始化 RBAC 服务", nil)
		}
		u := resolveSelfUser(ctx, auth, rbac)
		if u == nil {
			return nil, huma.Error401Unauthorized("请先登录", nil)
		}
		updated, err := rbac.UpdateSelfProfile(ctx, u.ID, in.Body.DisplayName, in.Body.Email)
		if err != nil {
			return nil, mapRBACError(err)
		}
		return &rbacUserOutput{Body: updated}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "auth-change-password",
		Method:      http.MethodPut,
		Path:        "/api/v1/auth/password",
		Summary:     "修改当前登录用户的密码",
		Tags:        []string{"Auth"},
	}, func(ctx context.Context, in *changeSelfPasswordInput) (*statusOKOutput, error) {
		if rbac == nil {
			return nil, huma.Error500InternalServerError("未初始化 RBAC 服务", nil)
		}
		u := resolveSelfUser(ctx, auth, rbac)
		if u == nil {
			return nil, huma.Error401Unauthorized("请先登录", nil)
		}
		if err := rbac.ChangeSelfPassword(ctx, u.ID, in.Body.OldPassword, in.Body.NewPassword); err != nil {
			return nil, mapRBACError(err)
		}
		out := &statusOKOutput{}
		out.Body.OK = true
		out.Body.Message = "密码已更新"
		return out, nil
	})
}

func resolveSelfUser(ctx context.Context, auth *service.AuthService, rbac *service.RBACService) *domain.User {
	if u := CurrentUserFromContext(ctx); u != nil {
		return u
	}
	if auth == nil || !auth.Enabled() {
		if users, err := rbac.ListUsers(ctx); err == nil && len(users) > 0 {
			return &users[0]
		}
	}
	return nil
}

// --- RBAC Management Routes (/api/v1/rbac/*) ---

type rbacUserOutput struct {
	Body domain.User
}

type rbacUserListOutput struct {
	Body struct {
		Items []domain.User `json:"items"`
	}
}

type createRBACUserInput struct {
	Body struct {
		Username    string   `json:"username" minLength:"2" maxLength:"64"`
		DisplayName string   `json:"display_name,omitempty" maxLength:"80"`
		Email       string   `json:"email,omitempty" maxLength:"160"`
		Password    string   `json:"password" minLength:"6"`
		IsActive    *bool    `json:"is_active,omitempty"`
		IsSuperuser bool     `json:"is_superuser,omitempty"`
		RoleIDs     []string `json:"role_ids,omitempty"`
	}
}

type updateRBACUserInput struct {
	ID   string `path:"id" minLength:"1"`
	Body struct {
		DisplayName string   `json:"display_name,omitempty" maxLength:"80"`
		Email       string   `json:"email,omitempty" maxLength:"160"`
		IsActive    bool     `json:"is_active"`
		IsSuperuser bool     `json:"is_superuser"`
		RoleIDs     []string `json:"role_ids,omitempty"`
	}
}

type resetPasswordInput struct {
	ID   string `path:"id" minLength:"1"`
	Body struct {
		NewPassword string `json:"new_password" minLength:"6"`
	}
}

type rbacRoleOutput struct {
	Body domain.Role
}

type rbacRoleListOutput struct {
	Body struct {
		Items []domain.Role `json:"items"`
	}
}

type createRBACRoleInput struct {
	Body struct {
		Code        string `json:"code" minLength:"2" maxLength:"64"`
		Name        string `json:"name" minLength:"1" maxLength:"64"`
		Description string `json:"description,omitempty" maxLength:"256"`
	}
}

type updateRBACRoleInput struct {
	ID   string `path:"id" minLength:"1"`
	Body struct {
		Name        string `json:"name" minLength:"1" maxLength:"64"`
		Description string `json:"description,omitempty" maxLength:"256"`
	}
}

type rolePermissionsOutput struct {
	Body domain.RolePermissions
}

type updateRolePermissionsInput struct {
	ID   string `path:"id" minLength:"1"`
	Body struct {
		MenuKeys []string `json:"menu_keys"`
		APIKeys  []string `json:"api_keys"`
	}
}

type rbacMenusOutput struct {
	Body struct {
		Items []domain.MenuItem `json:"items"`
	}
}

type rbacAPIsOutput struct {
	Body struct {
		Items []domain.APIRoute `json:"items"`
	}
}

type syncAPIsOutput struct {
	Body struct {
		Synced int `json:"synced"`
	}
}

type statusOKOutput struct {
	Body struct {
		OK      bool   `json:"ok"`
		Message string `json:"message,omitempty"`
	}
}

func registerRBACRoutes(api huma.API, rbac *service.RBACService) {
	if rbac == nil {
		return
	}

	// Users
	huma.Register(api, huma.Operation{
		OperationID: "rbac-list-users",
		Method:      http.MethodGet,
		Path:        "/api/v1/rbac/users",
		Summary:     "查询用户列表及其绑定角色",
		Tags:        []string{"RBAC"},
	}, func(ctx context.Context, _ *struct{}) (*rbacUserListOutput, error) {
		items, err := rbac.ListUsers(ctx)
		if err != nil {
			return nil, mapRBACError(err)
		}
		out := &rbacUserListOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID:   "rbac-create-user",
		Method:        http.MethodPost,
		Path:          "/api/v1/rbac/users",
		Summary:       "创建用户并绑定角色",
		Tags:          []string{"RBAC"},
		DefaultStatus: http.StatusCreated,
	}, func(ctx context.Context, in *createRBACUserInput) (*rbacUserOutput, error) {
		isActive := true
		if in.Body.IsActive != nil {
			isActive = *in.Body.IsActive
		}
		u, err := rbac.CreateUser(ctx, service.CreateUserInput{
			Username:    in.Body.Username,
			DisplayName: in.Body.DisplayName,
			Email:       in.Body.Email,
			Password:    in.Body.Password,
			IsActive:    isActive,
			IsSuperuser: in.Body.IsSuperuser,
			RoleIDs:     in.Body.RoleIDs,
		})
		if err != nil {
			return nil, mapRBACError(err)
		}
		return &rbacUserOutput{Body: u}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "rbac-update-user",
		Method:      http.MethodPut,
		Path:        "/api/v1/rbac/users/{id}",
		Summary:     "更新用户信息、状态与角色绑定",
		Tags:        []string{"RBAC"},
	}, func(ctx context.Context, in *updateRBACUserInput) (*rbacUserOutput, error) {
		u, err := rbac.UpdateUser(ctx, in.ID, service.UpdateUserInput{
			DisplayName: in.Body.DisplayName,
			Email:       in.Body.Email,
			IsActive:    in.Body.IsActive,
			IsSuperuser: in.Body.IsSuperuser,
			RoleIDs:     in.Body.RoleIDs,
		})
		if err != nil {
			return nil, mapRBACError(err)
		}
		return &rbacUserOutput{Body: u}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "rbac-reset-user-password",
		Method:      http.MethodPost,
		Path:        "/api/v1/rbac/users/{id}/reset-password",
		Summary:     "管理员重置指定用户密码",
		Tags:        []string{"RBAC"},
	}, func(ctx context.Context, in *resetPasswordInput) (*statusOKOutput, error) {
		if err := rbac.ResetUserPassword(ctx, in.ID, in.Body.NewPassword); err != nil {
			return nil, mapRBACError(err)
		}
		out := &statusOKOutput{}
		out.Body.OK = true
		out.Body.Message = "密码已重置"
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID:   "rbac-delete-user",
		Method:        http.MethodDelete,
		Path:          "/api/v1/rbac/users/{id}",
		Summary:       "删除用户并清理其角色策略",
		Tags:          []string{"RBAC"},
		DefaultStatus: http.StatusNoContent,
	}, func(ctx context.Context, in *idPathInput) (*struct{}, error) {
		operatorID := ""
		if cur := CurrentUserFromContext(ctx); cur != nil {
			operatorID = cur.ID
		}
		if err := rbac.DeleteUser(ctx, in.ID, operatorID); err != nil {
			return nil, mapRBACError(err)
		}
		return &struct{}{}, nil
	})

	// Roles
	huma.Register(api, huma.Operation{
		OperationID: "rbac-list-roles",
		Method:      http.MethodGet,
		Path:        "/api/v1/rbac/roles",
		Summary:     "查询角色列表及授权统计",
		Tags:        []string{"RBAC"},
	}, func(ctx context.Context, _ *struct{}) (*rbacRoleListOutput, error) {
		items, err := rbac.ListRoles(ctx)
		if err != nil {
			return nil, mapRBACError(err)
		}
		out := &rbacRoleListOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID:   "rbac-create-role",
		Method:        http.MethodPost,
		Path:          "/api/v1/rbac/roles",
		Summary:       "创建自定义角色",
		Tags:          []string{"RBAC"},
		DefaultStatus: http.StatusCreated,
	}, func(ctx context.Context, in *createRBACRoleInput) (*rbacRoleOutput, error) {
		r, err := rbac.CreateRole(ctx, in.Body.Code, in.Body.Name, in.Body.Description)
		if err != nil {
			return nil, mapRBACError(err)
		}
		return &rbacRoleOutput{Body: r}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "rbac-update-role",
		Method:      http.MethodPut,
		Path:        "/api/v1/rbac/roles/{id}",
		Summary:     "更新角色名称与说明",
		Tags:        []string{"RBAC"},
	}, func(ctx context.Context, in *updateRBACRoleInput) (*rbacRoleOutput, error) {
		r, err := rbac.UpdateRole(ctx, in.ID, in.Body.Name, in.Body.Description)
		if err != nil {
			return nil, mapRBACError(err)
		}
		return &rbacRoleOutput{Body: r}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID:   "rbac-delete-role",
		Method:        http.MethodDelete,
		Path:          "/api/v1/rbac/roles/{id}",
		Summary:       "删除自定义角色及其 Casbin 策略",
		Tags:          []string{"RBAC"},
		DefaultStatus: http.StatusNoContent,
	}, func(ctx context.Context, in *idPathInput) (*struct{}, error) {
		if err := rbac.DeleteRole(ctx, in.ID); err != nil {
			return nil, mapRBACError(err)
		}
		return &struct{}{}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "rbac-get-role-permissions",
		Method:      http.MethodGet,
		Path:        "/api/v1/rbac/roles/{id}/permissions",
		Summary:     "查询角色的菜单权限与接口权限清单",
		Tags:        []string{"RBAC"},
	}, func(ctx context.Context, in *idPathInput) (*rolePermissionsOutput, error) {
		perms, err := rbac.GetRolePermissions(ctx, in.ID)
		if err != nil {
			return nil, mapRBACError(err)
		}
		return &rolePermissionsOutput{Body: perms}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "rbac-set-role-permissions",
		Method:      http.MethodPut,
		Path:        "/api/v1/rbac/roles/{id}/permissions",
		Summary:     "保存角色的菜单权限与接口权限至 Casbin 策略表",
		Tags:        []string{"RBAC"},
	}, func(ctx context.Context, in *updateRolePermissionsInput) (*rolePermissionsOutput, error) {
		perms, err := rbac.SetRolePermissions(ctx, in.ID, in.Body.MenuKeys, in.Body.APIKeys)
		if err != nil {
			return nil, mapRBACError(err)
		}
		return &rolePermissionsOutput{Body: perms}, nil
	})

	// Catalogs
	huma.Register(api, huma.Operation{
		OperationID: "rbac-list-menus",
		Method:      http.MethodGet,
		Path:        "/api/v1/rbac/menus",
		Summary:     "获取受控页面菜单目录",
		Tags:        []string{"RBAC"},
	}, func(_ context.Context, _ *struct{}) (*rbacMenusOutput, error) {
		out := &rbacMenusOutput{}
		out.Body.Items = rbac.ListMenus()
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "rbac-list-apis",
		Method:      http.MethodGet,
		Path:        "/api/v1/rbac/apis",
		Summary:     "获取已同步的受控接口目录",
		Tags:        []string{"RBAC"},
	}, func(ctx context.Context, _ *struct{}) (*rbacAPIsOutput, error) {
		items, err := rbac.ListAPIs(ctx)
		if err != nil {
			return nil, mapRBACError(err)
		}
		out := &rbacAPIsOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "rbac-sync-apis",
		Method:      http.MethodPost,
		Path:        "/api/v1/rbac/apis/sync",
		Summary:     "重新扫描 OpenAPI 与 Chi 路由并同步受控接口清单",
		Tags:        []string{"RBAC"},
	}, func(ctx context.Context, _ *struct{}) (*syncAPIsOutput, error) {
		n, err := rbac.SyncAPIs(ctx)
		if err != nil {
			return nil, mapRBACError(err)
		}
		out := &syncAPIsOutput{}
		out.Body.Synced = n
		return out, nil
	})
}

func mapRBACError(err error) error {
	switch {
	case errors.Is(err, store.ErrNotFound):
		return huma.Error404NotFound("资源不存在", err)
	case errors.Is(err, store.ErrConflict):
		return huma.Error409Conflict("用户名或角色标识/名称已存在", err)
	case errors.Is(err, service.ErrInvalidInput):
		return huma.Error400BadRequest(err.Error(), err)
	case errors.Is(err, service.ErrUnauthorized):
		return huma.Error401Unauthorized(err.Error(), err)
	case errors.Is(err, service.ErrForbidden):
		return huma.Error403Forbidden(err.Error(), err)
	default:
		return huma.Error500InternalServerError(err.Error(), err)
	}
}

func nonNilStrings(in []string) []string {
	if in == nil {
		return []string{}
	}
	return in
}
