package httpapi

import (
	"bytes"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"testx/internal/domain"
	"testx/internal/service"
	"testx/internal/store/memory"
)

func TestRBACCasbinFullWorkflow(t *testing.T) {
	repo := memory.New()
	tokens := service.NewTokenService(repo)
	fwSvc := service.NewFrameworkService(repo)
	rbacSvc, err := service.NewRBACService(repo)
	if err != nil {
		t.Fatalf("NewRBACService failed: %v", err)
	}
	authSvc := service.NewAuthService(true, "admin", "admin123", "rbac-jwt-secret")
	authSvc.SetRBAC(rbacSvc)
	authSvc.SetGuestReadEnabled(true)

	credSvc := service.NewCredentialService(repo, "aes-master-secret")
	notifier := service.NewNotifierService(repo, "http://testx.local", nil)
	openRuns := service.NewOpenRunService(repo, tokens)
	bridge := service.NewBridgeService(repo, tokens)
	templates := service.NewTemplateService(repo, bridge, nil)
	analytics := service.NewAnalyticsService(repo)

	router := NewRouter(Dependencies{
		Frameworks:  fwSvc,
		Bridge:      bridge,
		OpenRuns:    openRuns,
		Tokens:      tokens,
		Auth:        authSvc,
		RBAC:        rbacSvc,
		Credentials: credSvc,
		Notifier:    notifier,
		Templates:   templates,
		Analytics:   analytics,
	})
	ts := httptest.NewServer(router)
	defer ts.Close()

	doReq := func(method, path, token, body string) *http.Response {
		t.Helper()
		var reader *bytes.Reader
		if body != "" {
			reader = bytes.NewReader([]byte(body))
		} else {
			reader = bytes.NewReader(nil)
		}
		req, err := http.NewRequest(method, ts.URL+path, reader)
		if err != nil {
			t.Fatal(err)
		}
		if token != "" {
			req.Header.Set("Authorization", "Bearer "+token)
		}
		if body != "" {
			req.Header.Set("Content-Type", "application/json")
		}
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		return resp
	}

	login := func(username, password string) string {
		t.Helper()
		resp := doReq(http.MethodPost, "/api/v1/auth/login", "", `{"username":"`+username+`","password":"`+password+`"}`)
		defer resp.Body.Close()
		if resp.StatusCode != http.StatusOK {
			t.Fatalf("login(%s) expected 200, got %d", username, resp.StatusCode)
		}
		var out struct {
			AccessToken string `json:"access_token"`
		}
		if err := json.NewDecoder(resp.Body).Decode(&out); err != nil || out.AccessToken == "" {
			t.Fatalf("login(%s) invalid token response: %v", username, err)
		}
		return out.AccessToken
	}

	// 1. 游客只读模式（对标老版本 GUEST_READ_API_PATTERNS）：放行只读业务查询，拒绝写操作与敏感配置
	if resp := doReq(http.MethodGet, "/api/v1/projects", "", ""); resp.StatusCode != http.StatusOK {
		t.Fatalf("guest GET /api/v1/projects expected 200, got %d", resp.StatusCode)
	}
	if resp := doReq(http.MethodGet, "/api/v1/analytics/overview", "", ""); resp.StatusCode != http.StatusOK {
		t.Fatalf("guest GET /api/v1/analytics/overview expected 200, got %d", resp.StatusCode)
	}
	if resp := doReq(http.MethodPost, "/api/v1/projects", "", `{"name":"p1","framework_name":"shell"}`); resp.StatusCode != http.StatusUnauthorized {
		t.Fatalf("guest POST /api/v1/projects expected 401, got %d", resp.StatusCode)
	}
	if resp := doReq(http.MethodGet, "/api/v1/rbac/users", "", ""); resp.StatusCode != http.StatusUnauthorized {
		t.Fatalf("guest GET /api/v1/rbac/users expected 401, got %d", resp.StatusCode)
	}
	if resp := doReq(http.MethodGet, "/api/v1/git-credentials", "", ""); resp.StatusCode != http.StatusUnauthorized {
		t.Fatalf("guest GET /api/v1/git-credentials expected 401, got %d", resp.StatusCode)
	}

	// 游客 /auth/me 返回 guest=true 且仅含非系统菜单与只读权限码
	guestMeResp := doReq(http.MethodGet, "/api/v1/auth/me", "", "")
	var guestMe struct {
		Guest       bool     `json:"guest"`
		Menus       []string `json:"menus"`
		Permissions []string `json:"permissions"`
	}
	_ = json.NewDecoder(guestMeResp.Body).Decode(&guestMe)
	guestMeResp.Body.Close()
	if !guestMe.Guest || len(guestMe.Menus) == 0 || len(guestMe.Permissions) == 0 {
		t.Fatalf("unexpected guest /auth/me: %+v", guestMe)
	}
	for _, m := range guestMe.Menus {
		if strings.HasPrefix(m, "/system/") {
			t.Fatalf("guest should not see system menu: %s", m)
		}
	}

	// 2. 超级管理员登录、检查自动同步的 API 目录与 3 个内置角色
	adminTok := login("admin", "admin123")
	apisResp := doReq(http.MethodGet, "/api/v1/rbac/apis", adminTok, "")
	var apisBody struct {
		Items []domain.APIRoute `json:"items"`
	}
	_ = json.NewDecoder(apisResp.Body).Decode(&apisBody)
	apisResp.Body.Close()
	if len(apisBody.Items) < 25 {
		t.Fatalf("expected >= 25 auto-discovered APIs, got %d", len(apisBody.Items))
	}

	rolesResp := doReq(http.MethodGet, "/api/v1/rbac/roles", adminTok, "")
	var rolesBody struct {
		Items []domain.Role `json:"items"`
	}
	_ = json.NewDecoder(rolesResp.Body).Decode(&rolesBody)
	rolesResp.Body.Close()
	var viewerRoleID, adminRoleID string
	for _, r := range rolesBody.Items {
		if r.Code == "viewer" {
			viewerRoleID = r.ID
		}
		if r.Code == "admin" {
			adminRoleID = r.ID
		}
	}
	if viewerRoleID == "" || adminRoleID == "" {
		t.Fatalf("builtin roles not seeded: %+v", rolesBody.Items)
	}

	// 内置角色不允许删除
	if resp := doReq(http.MethodDelete, "/api/v1/rbac/roles/"+adminRoleID, adminTok, ""); resp.StatusCode != http.StatusBadRequest {
		t.Fatalf("deleting builtin role should fail with 400, got %d", resp.StatusCode)
	}

	// 3. 创建自定义角色 project_editor（仅授予项目创建与更新，不含删除），通过 Casbin keyMatch3 校验路径参数权限
	customRoleResp := doReq(http.MethodPost, "/api/v1/rbac/roles", adminTok, `{"code":"project_editor","name":"项目维护员","description":"仅可维护项目"}`)
	if customRoleResp.StatusCode != http.StatusCreated {
		t.Fatalf("create custom role expected 201, got %d", customRoleResp.StatusCode)
	}
	var customRole domain.Role
	_ = json.NewDecoder(customRoleResp.Body).Decode(&customRole)
	customRoleResp.Body.Close()

	permResp := doReq(http.MethodPut, "/api/v1/rbac/roles/"+customRole.ID+"/permissions", adminTok, `{
		"menu_keys": ["/project/management"],
		"api_keys": [
			"GET /api/v1/projects",
			"POST /api/v1/projects",
			"PUT /api/v1/projects/{id}"
		]
	}`)
	if permResp.StatusCode != http.StatusOK {
		t.Fatalf("set role permissions expected 200, got %d", permResp.StatusCode)
	}
	permResp.Body.Close()

	// 4. 创建普通用户 alice 并绑定双角色（viewer + project_editor）
	createUserResp := doReq(http.MethodPost, "/api/v1/rbac/users", adminTok, `{
		"username": "alice",
		"display_name": "测试工程师 Alice",
		"email": "alice@testx.local",
		"password": "password123",
		"is_active": true,
		"is_superuser": false,
		"role_ids": ["`+viewerRoleID+`", "`+customRole.ID+`"]
	}`)
	if createUserResp.StatusCode != http.StatusCreated {
		t.Fatalf("create user alice expected 201, got %d", createUserResp.StatusCode)
	}
	var alice domain.User
	_ = json.NewDecoder(createUserResp.Body).Decode(&alice)
	createUserResp.Body.Close()

	aliceTok := login("alice", "password123")

	// Alice 可读任务（来自 viewer）、可创建和按 UUID 参数更新项目（来自 project_editor + Casbin keyMatch3），
	// 但无权删除项目（403）也无权访问 RBAC/凭据接口（403）
	if resp := doReq(http.MethodGet, "/api/v1/tasks", aliceTok, ""); resp.StatusCode != http.StatusOK {
		t.Fatalf("alice GET /api/v1/tasks expected 200, got %d", resp.StatusCode)
	}
	if resp := doReq(http.MethodGet, "/api/v1/rbac/users", aliceTok, ""); resp.StatusCode != http.StatusForbidden {
		t.Fatalf("alice GET /api/v1/rbac/users expected 403, got %d", resp.StatusCode)
	}
	if resp := doReq(http.MethodGet, "/api/v1/git-credentials", aliceTok, ""); resp.StatusCode != http.StatusForbidden {
		t.Fatalf("alice GET /api/v1/git-credentials expected 403, got %d", resp.StatusCode)
	}

	// 先由超管创建一个框架供项目绑定
	if resp := doReq(http.MethodPost, "/api/v1/frameworks", adminTok, `{
		"name":"shell","display_name":"Shell","is_active":true,
		"capabilities":{"case_results":true},
		"execution_spec":{"commands":{"run":{"default":"echo ok"}}}
	}`); resp.StatusCode != http.StatusCreated {
		t.Fatalf("create framework expected 201, got %d", resp.StatusCode)
	}

	createProjResp := doReq(http.MethodPost, "/api/v1/projects", aliceTok, `{"name":"rbac-proj","framework_name":"shell"}`)
	if createProjResp.StatusCode != http.StatusCreated {
		t.Fatalf("alice POST /api/v1/projects expected 201, got %d", createProjResp.StatusCode)
	}
	var proj domain.Project
	_ = json.NewDecoder(createProjResp.Body).Decode(&proj)
	createProjResp.Body.Close()

	// keyMatch3 匹配 /api/v1/projects/{id} -> 200
	if resp := doReq(http.MethodPut, "/api/v1/projects/"+proj.ID, aliceTok, `{"name":"rbac-proj-v2","framework_name":"shell"}`); resp.StatusCode != http.StatusOK {
		t.Fatalf("alice PUT /api/v1/projects/{id} expected 200, got %d", resp.StatusCode)
	}
	// 未授权 DELETE -> 403
	if resp := doReq(http.MethodDelete, "/api/v1/projects/"+proj.ID, aliceTok, ""); resp.StatusCode != http.StatusForbidden {
		t.Fatalf("alice DELETE /api/v1/projects/{id} expected 403, got %d", resp.StatusCode)
	}

	// 5. 动态回收 project_editor 的 PUT 权限 -> Casbin 即时生效返回 403
	revokeResp := doReq(http.MethodPut, "/api/v1/rbac/roles/"+customRole.ID+"/permissions", adminTok, `{
		"menu_keys": ["/project/management"],
		"api_keys": ["GET /api/v1/projects"]
	}`)
	if revokeResp.StatusCode != http.StatusOK {
		t.Fatalf("revoke role permissions expected 200, got %d", revokeResp.StatusCode)
	}
	revokeResp.Body.Close()
	if resp := doReq(http.MethodPut, "/api/v1/projects/"+proj.ID, aliceTok, `{"name":"rbac-proj-v3","framework_name":"shell"}`); resp.StatusCode != http.StatusForbidden {
		t.Fatalf("alice PUT after revoke expected 403, got %d", resp.StatusCode)
	}

	// 6. 自助修改密码 + 禁用账号后旧 Token 立即失效（401）
	if resp := doReq(http.MethodPut, "/api/v1/auth/password", aliceTok, `{"old_password":"password123","new_password":"newpass456"}`); resp.StatusCode != http.StatusOK {
		t.Fatalf("alice change self password expected 200, got %d", resp.StatusCode)
	}
	aliceNewTok := login("alice", "newpass456")

	disableResp := doReq(http.MethodPut, "/api/v1/rbac/users/"+alice.ID, adminTok, `{
		"display_name": "测试工程师 Alice",
		"email": "alice@testx.local",
		"is_active": false,
		"is_superuser": false,
		"role_ids": ["`+viewerRoleID+`"]
	}`)
	if disableResp.StatusCode != http.StatusOK {
		t.Fatalf("disable alice expected 200, got %d", disableResp.StatusCode)
	}
	disableResp.Body.Close()

	if resp := doReq(http.MethodGet, "/api/v1/tasks", aliceNewTok, ""); resp.StatusCode != http.StatusUnauthorized {
		t.Fatalf("disabled user with valid JWT should get 401, got %d", resp.StatusCode)
	}

	// 7. 最后一个启用的超级管理员禁止自我降权或删除
	usersResp := doReq(http.MethodGet, "/api/v1/rbac/users", adminTok, "")
	var usersBody struct {
		Items []domain.User `json:"items"`
	}
	_ = json.NewDecoder(usersResp.Body).Decode(&usersBody)
	usersResp.Body.Close()
	var adminID string
	for _, u := range usersBody.Items {
		if u.Username == "admin" {
			adminID = u.ID
		}
	}
	if resp := doReq(http.MethodDelete, "/api/v1/rbac/users/"+adminID, adminTok, ""); resp.StatusCode != http.StatusBadRequest {
		t.Fatalf("deleting self/last superuser expected 400, got %d", resp.StatusCode)
	}
}
