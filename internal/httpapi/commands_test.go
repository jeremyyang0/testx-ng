package httpapi_test

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"

	"testx/internal/domain"
	"testx/internal/httpapi"
	"testx/internal/service"
	"testx/internal/store/memory"
)

func setupCommandBusTestServer(t *testing.T, authEnabled, guestRead bool) (http.Handler, *service.RBACService, *service.FrameworkService) {
	t.Helper()
	repo := memory.New()
	tokens := service.NewTokenService(repo)
	fwSvc := service.NewFrameworkService(repo)
	rbacSvc, err := service.NewRBACService(repo)
	if err != nil {
		t.Fatalf("NewRBACService failed: %v", err)
	}
	authSvc := service.NewAuthService(authEnabled, "admin", "admin123", "cmdbus-test-secret")
	authSvc.SetRBAC(rbacSvc)
	authSvc.SetGuestReadEnabled(guestRead)
	bridgeSvc := service.NewBridgeService(repo, tokens)
	tplSvc := service.NewTemplateService(repo, bridgeSvc, nil)
	anaSvc := service.NewAnalyticsService(repo)

	handler := httpapi.NewRouter(httpapi.Dependencies{
		Frameworks: fwSvc,
		Bridge:     bridgeSvc,
		Tokens:     tokens,
		Auth:       authSvc,
		RBAC:       rbacSvc,
		Templates:  tplSvc,
		Analytics:  anaSvc,
	})
	return handler, rbacSvc, fwSvc
}

func doJSONReq(t *testing.T, h http.Handler, method, path, token string, body any) *httptest.ResponseRecorder {
	t.Helper()
	var buf bytes.Buffer
	if body != nil {
		if err := json.NewEncoder(&buf).Encode(body); err != nil {
			t.Fatalf("encode body: %v", err)
		}
	}
	req := httptest.NewRequest(method, path, &buf)
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	return rec
}

func loginForToken(t *testing.T, h http.Handler, username, password string) string {
	t.Helper()
	rec := doJSONReq(t, h, http.MethodPost, "/api/v1/auth/login", "", map[string]any{
		"username": username,
		"password": password,
	})
	if rec.Code != http.StatusOK {
		t.Fatalf("login %s failed (%d): %s", username, rec.Code, rec.Body.String())
	}
	var out struct {
		AccessToken string `json:"access_token"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &out); err != nil || out.AccessToken == "" {
		t.Fatalf("invalid login response: %s", rec.Body.String())
	}
	return out.AccessToken
}

func TestCommandBusDynamicFormDraftSubmitAndMCPTools(t *testing.T) {
	h, _, fwSvc := setupCommandBusTestServer(t, true, true)
	adminToken := loginForToken(t, h, "admin", "admin123")

	// 1. 注册带动态参数的测试框架
	_, err := fwSvc.Register(context.Background(), domain.Framework{
		Name:        "custom_pytest",
		DisplayName: "Custom Pytest",
		IsActive:    true,
		Capabilities: domain.FrameworkCapabilities{
			CaseResults:          true,
			CaseRetry:            true,
			CaseQueueDistributed: true,
		},
		ExecutionSpec: domain.ExecutionSpec{
			Shell: "auto",
			Commands: domain.StageCommands{
				Collect: domain.OSCommandSet{Default: "pytest --testx-collect {{cli_args}}"},
				Run:     domain.OSCommandSet{Default: "pytest {{cli_args}}"},
			},
		},
		Params: []domain.ParamSpec{
			{Key: "-m", Label: "Mark 表达式", FieldType: "string", ApplyStage: "both", SortOrder: 1},
			{Key: "--retries", Label: "重试次数", FieldType: "int", Required: true, ApplyStage: "run", SortOrder: 2},
			{Key: "--browser", Label: "浏览器", FieldType: "select", Options: []any{"chromium", "firefox"}, DefaultValue: "chromium", SortOrder: 3},
		},
	})
	if err != nil {
		t.Fatalf("register framework: %v", err)
	}

	// 2. 通过 CommandBus SubmitForm 创建项目
	rec := doJSONReq(t, h, http.MethodPost, "/api/v1/commands/project.create/submit", adminToken, map[string]any{
		"values": map[string]any{
			"name":                "统一命令总线演示项目",
			"framework_name":      "custom_pytest",
			"support_distributed": true,
		},
	})
	if rec.Code != http.StatusOK {
		t.Fatalf("project.create submit failed (%d): %s", rec.Code, rec.Body.String())
	}
	var projResp struct {
		OK   bool           `json:"ok"`
		Data domain.Project `json:"data"`
	}
	_ = json.Unmarshal(rec.Body.Bytes(), &projResp)
	if !projResp.OK || projResp.Data.ID == "" {
		t.Fatalf("unexpected project.create response: %s", rec.Body.String())
	}

	// 3. Draft 测试：按项目名称（而非 UUID）传入，自动归一化为 project_id 并带出动态框架参数字段
	rec = doJSONReq(t, h, http.MethodPost, "/api/v1/commands/execution.create/draft", adminToken, map[string]any{
		"values": map[string]any{
			"project_id": "统一命令总线演示项目",
		},
	})
	if rec.Code != http.StatusOK {
		t.Fatalf("execution.create draft failed (%d): %s", rec.Code, rec.Body.String())
	}
	var draftResp struct {
		Valid  bool              `json:"valid"`
		Errors map[string]string `json:"errors"`
		Spec   struct {
			Values map[string]any `json:"values"`
			Fields []struct {
				Key string `json:"key"`
			} `json:"fields"`
		} `json:"spec"`
	}
	_ = json.Unmarshal(rec.Body.Bytes(), &draftResp)
	if draftResp.Spec.Values["project_id"] != projResp.Data.ID {
		t.Fatalf("expected project_id coerced to %s, got %v", projResp.Data.ID, draftResp.Spec.Values["project_id"])
	}
	if draftResp.Valid || draftResp.Errors["params.--retries"] == "" {
		t.Fatalf("expected missing required dynamic param params.--retries error, got valid=%v errors=%v", draftResp.Valid, draftResp.Errors)
	}
	hasDynamicParam := false
	for _, f := range draftResp.Spec.Fields {
		if f.Key == "params.--browser" {
			hasDynamicParam = true
			break
		}
	}
	if !hasDynamicParam {
		t.Fatalf("expected dynamic framework param params.--browser in draft spec")
	}

	// 4. Draft 传入未知字段必须被 422 + field_errors 拦截，不静默丢弃
	rec = doJSONReq(t, h, http.MethodPost, "/api/v1/commands/execution.create/draft", adminToken, map[string]any{
		"values": map[string]any{
			"project_id":    projResp.Data.ID,
			"hallucinated":  "oops",
		},
	})
	if rec.Code != http.StatusUnprocessableEntity {
		t.Fatalf("expected 422 for unknown draft key, got %d: %s", rec.Code, rec.Body.String())
	}
	var errResp struct {
		FieldErrors map[string]string `json:"field_errors"`
	}
	_ = json.Unmarshal(rec.Body.Bytes(), &errResp)
	if errResp.FieldErrors["hallucinated"] == "" {
		t.Fatalf("expected field_errors.hallucinated, got %s", rec.Body.String())
	}

	// 5. SubmitForm 创建任务并验证框架动态参数与 Shell 正确落库
	rec = doJSONReq(t, h, http.MethodPost, "/api/v1/commands/execution.create/submit", adminToken, map[string]any{
		"values": map[string]any{
			"name":             "CommandBus 联调任务",
			"project_id":       projResp.Data.ID,
			"parallelism":      2,
			"setup_shell":      "powershell",
			"setup_script":     "Write-Host 'setup ok'",
			"params.-m":        "smoke",
			"params.--retries": 2,
		},
	})
	if rec.Code != http.StatusOK {
		t.Fatalf("execution.create submit failed (%d): %s", rec.Code, rec.Body.String())
	}
	var taskResp struct {
		OK   bool        `json:"ok"`
		Data domain.Task `json:"data"`
	}
	_ = json.Unmarshal(rec.Body.Bytes(), &taskResp)
	if taskResp.Data.ID == "" || taskResp.Data.SetupShell != "powershell" || taskResp.Data.Params["-m"] != "smoke" {
		t.Fatalf("unexpected created task: %+v", taskResp.Data)
	}

	// 6. 取消后再删除该任务（全链路走 CommandBus SubmitForm）
	rec = doJSONReq(t, h, http.MethodPost, "/api/v1/commands/execution.cancel/submit", adminToken, map[string]any{
		"values": map[string]any{"task_id": taskResp.Data.ID, "reason": "test cancel"},
	})
	if rec.Code != http.StatusOK {
		t.Fatalf("execution.cancel submit failed (%d): %s", rec.Code, rec.Body.String())
	}
	rec = doJSONReq(t, h, http.MethodPost, "/api/v1/commands/execution.delete/submit", adminToken, map[string]any{
		"values": map[string]any{"task_id": taskResp.Data.ID},
	})
	if rec.Code != http.StatusOK {
		t.Fatalf("execution.delete submit failed (%d): %s", rec.Code, rec.Body.String())
	}

	// 7. 模板 Cron 5 段校验：非法 Cron 返回 422 field_errors.cron_expr
	rec = doJSONReq(t, h, http.MethodPost, "/api/v1/commands/template.create/submit", adminToken, map[string]any{
		"values": map[string]any{
			"name":             "非法 Cron 模板",
			"project_id":       projResp.Data.ID,
			"params.--retries": 1,
			"schedule_type":    "cron",
			"cron_expr":        "0 2 *",
			"cron_enabled":     true,
		},
	})
	if rec.Code != http.StatusUnprocessableEntity {
		t.Fatalf("expected 422 for invalid cron, got %d: %s", rec.Code, rec.Body.String())
	}
	var cronErr struct {
		FieldErrors map[string]string `json:"field_errors"`
	}
	_ = json.Unmarshal(rec.Body.Bytes(), &cronErr)
	if cronErr.FieldErrors["cron_expr"] == "" {
		t.Fatalf("expected field_errors.cron_expr, got %s", rec.Body.String())
	}

	// 8. MCP Tools 导出验证
	rec = doJSONReq(t, h, http.MethodGet, "/api/v1/commands/mcp-tools", adminToken, nil)
	if rec.Code != http.StatusOK {
		t.Fatalf("mcp-tools failed (%d): %s", rec.Code, rec.Body.String())
	}
	var mcpResp struct {
		Tools []struct {
			Name        string `json:"name"`
			CommandID   string `json:"command_id"`
			Annotations struct {
				ReadOnlyHint    bool `json:"readOnlyHint"`
				DestructiveHint bool `json:"destructiveHint"`
			} `json:"annotations"`
		} `json:"tools"`
	}
	_ = json.Unmarshal(rec.Body.Bytes(), &mcpResp)
	if len(mcpResp.Tools) < 20 {
		t.Fatalf("expected >= 20 MCP tools for admin, got %d", len(mcpResp.Tools))
	}
	foundCreate, foundDelete := false, false
	for _, tool := range mcpResp.Tools {
		if tool.Name == "testx_execution_create" && !tool.Annotations.ReadOnlyHint && !tool.Annotations.DestructiveHint {
			foundCreate = true
		}
		if tool.Name == "testx_project_delete" && tool.Annotations.DestructiveHint {
			foundDelete = true
		}
	}
	if !foundCreate || !foundDelete {
		t.Fatalf("missing expected MCP tool metadata (foundCreate=%v foundDelete=%v)", foundCreate, foundDelete)
	}
}

func TestCommandBusRBACInheritanceAndLiveRevocation(t *testing.T) {
	h, rbacSvc, _ := setupCommandBusTestServer(t, true, true)
	ctx := context.Background()

	// 1. 游客只读模式：只能看到 read 命令，禁止执行写命令（401）
	rec := doJSONReq(t, h, http.MethodGet, "/api/v1/commands", "", nil)
	if rec.Code != http.StatusOK {
		t.Fatalf("guest list commands failed (%d): %s", rec.Code, rec.Body.String())
	}
	var guestCatalog struct {
		Items []struct {
			ID   string `json:"id"`
			Mode string `json:"mode"`
		} `json:"items"`
	}
	_ = json.Unmarshal(rec.Body.Bytes(), &guestCatalog)
	if len(guestCatalog.Items) == 0 {
		t.Fatalf("expected guest to see read commands")
	}
	for _, item := range guestCatalog.Items {
		if item.Mode != "read" {
			t.Fatalf("guest must not see write command %s", item.ID)
		}
	}

	// 游客调用只读命令成功，调用写命令被拒绝（401）
	rec = doJSONReq(t, h, http.MethodPost, "/api/v1/commands/project.list/execute", "", map[string]any{"payload": map[string]any{}})
	if rec.Code != http.StatusOK {
		t.Fatalf("guest project.list failed (%d): %s", rec.Code, rec.Body.String())
	}
	rec = doJSONReq(t, h, http.MethodPost, "/api/v1/commands/project.create/execute", "", map[string]any{
		"payload": map[string]any{"name": "hack", "framework_name": "pytest"},
	})
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("expected 401 for guest write command, got %d: %s", rec.Code, rec.Body.String())
	}

	// 2. 创建仅拥有「新建任务」权限的自定义角色与用户，验证精确继承与实时撤权
	role, err := rbacSvc.CreateRole(ctx, "ci_bot", "CI 触发机器人", "仅允许查询项目与创建任务")
	if err != nil {
		t.Fatalf("CreateRole: %v", err)
	}
	if _, err := rbacSvc.SetRolePermissions(ctx, role.ID, nil, []string{
		"GET /api/v1/projects",
		"POST /api/v1/tasks",
	}); err != nil {
		t.Fatalf("SetRolePermissions: %v", err)
	}
	if _, err := rbacSvc.CreateUser(ctx, service.CreateUserInput{
		Username: "cibot",
		Password: "password123",
		IsActive: true,
		RoleIDs:  []string{role.ID},
	}); err != nil {
		t.Fatalf("CreateUser: %v", err)
	}

	botToken := loginForToken(t, h, "cibot", "password123")
	rec = doJSONReq(t, h, http.MethodGet, "/api/v1/commands", botToken, nil)
	if rec.Code != http.StatusOK {
		t.Fatalf("cibot list commands failed (%d): %s", rec.Code, rec.Body.String())
	}
	var botCatalog struct {
		Items []struct {
			ID string `json:"id"`
		} `json:"items"`
	}
	_ = json.Unmarshal(rec.Body.Bytes(), &botCatalog)
	ids := map[string]bool{}
	for _, it := range botCatalog.Items {
		ids[it.ID] = true
	}
	if !ids["project.list"] || !ids["execution.create"] || ids["project.delete"] {
		t.Fatalf("unexpected cibot authorized commands: %v", ids)
	}

	// 未授权命令必须返回 403
	rec = doJSONReq(t, h, http.MethodPost, "/api/v1/commands/project.delete/execute", botToken, map[string]any{
		"payload": map[string]any{"project_id": "any"},
	})
	if rec.Code != http.StatusForbidden {
		t.Fatalf("expected 403 for unauthorized project.delete, got %d: %s", rec.Code, rec.Body.String())
	}

	// 撤回 POST /api/v1/tasks 后，CommandBus 立即拒绝 execution.create（无需重新登录）
	if _, err := rbacSvc.SetRolePermissions(ctx, role.ID, nil, []string{"GET /api/v1/projects"}); err != nil {
		t.Fatalf("revoke permission: %v", err)
	}
	rec = doJSONReq(t, h, http.MethodPost, "/api/v1/commands/execution.create/draft", botToken, map[string]any{
		"values": map[string]any{},
	})
	if rec.Code != http.StatusForbidden {
		t.Fatalf("expected immediate 403 after RBAC revocation, got %d: %s", rec.Code, rec.Body.String())
	}
}
