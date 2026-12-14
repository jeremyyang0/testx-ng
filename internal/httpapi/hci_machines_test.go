package httpapi

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"testx/internal/command"
	"testx/internal/domain"
	"testx/internal/hci"
	"testx/internal/service"
	"testx/internal/store/memory"
)

func TestHCIClustersMachinesConsoleAlertsAndRBAC(t *testing.T) {
	hci.ResetMockClusters()
	ctx := context.Background()
	repo := memory.New()
	tokens := service.NewTokenService(repo)
	fws := service.NewFrameworkService(repo)
	_, _ = fws.EnsureDefaultFrameworks(ctx)
	rbacSvc, err := service.NewRBACService(repo)
	if err != nil {
		t.Fatalf("NewRBACService: %v", err)
	}
	authSvc := service.NewAuthService(true, "admin", "admin123", "jwt-secret")
	authSvc.SetRBAC(rbacSvc)
	authSvc.SetGuestReadEnabled(true)
	alerts := service.NewAlertService(repo)
	hciSvc := service.NewHCIService(repo, "aes-secret-key", alerts, 10*time.Second, nil)
	bridge := service.NewBridgeService(repo, tokens)
	analytics := service.NewAnalyticsService(repo)
	templates := service.NewTemplateService(repo, bridge, nil)

	bus, err := command.NewRegistry(command.Deps{
		Frameworks: fws,
		Bridge:     bridge,
		Templates:  templates,
		Analytics:  analytics,
		RBAC:       rbacSvc,
		HCI:        hciSvc,
	})
	if err != nil {
		t.Fatalf("NewRegistry: %v", err)
	}

	router := NewRouter(Dependencies{
		Frameworks: fws,
		Bridge:     bridge,
		Tokens:     tokens,
		Auth:       authSvc,
		RBAC:       rbacSvc,
		Templates:  templates,
		Analytics:  analytics,
		HCI:        hciSvc,
		Alerts:     alerts,
		Commands:   bus,
	})

	// 登录 admin 并创建一个 tester 用户
	adminToken := mustLogin(t, router, "admin", "admin123")
	roles, _ := rbacSvc.ListRoles(ctx)
	var testerRoleID string
	for _, r := range roles {
		if r.Code == "tester" {
			testerRoleID = r.ID
		}
	}
	if _, err := rbacSvc.CreateUser(ctx, service.CreateUserInput{
		Username: "qa1", DisplayName: "QA1", Password: "qa123456", IsActive: true, RoleIDs: []string{testerRoleID},
	}); err != nil {
		t.Fatalf("CreateUser qa1: %v", err)
	}
	testerToken := mustLogin(t, router, "qa1", "qa123456")

	// 1. 权限隔离：tester 访问 /api/v1/system/hci-clusters 应返回 403，且命令总线禁止注册该前缀
	if !command.IsForbiddenPermissionPath("/api/v1/system/hci-clusters") {
		t.Fatalf("/api/v1/system/hci-clusters must be forbidden in command bus")
	}
	rec := doJSONReq(router, http.MethodGet, "/api/v1/system/hci-clusters", testerToken, nil)
	if rec.Code != http.StatusForbidden {
		t.Fatalf("expected 403 for tester on hci-clusters, got %d: %s", rec.Code, rec.Body.String())
	}

	// 2. admin 创建 Mock 超融合集群（带密钥确认响应脱敏）
	rec = doJSONReq(router, http.MethodPost, "/api/v1/system/hci-clusters", adminToken, map[string]any{
		"name":          "本地Mock集群",
		"provider_type": "mock",
		"base_url":      "mock://http-test",
		"auth_secret":   "super-secret-value",
	})
	if rec.Code != http.StatusOK {
		t.Fatalf("create cluster failed: %d %s", rec.Code, rec.Body.String())
	}
	if strings.Contains(rec.Body.String(), "super-secret-value") {
		t.Fatalf("cluster response leaked auth_secret!")
	}
	var cluster domain.HCICluster
	_ = json.Unmarshal(rec.Body.Bytes(), &cluster)
	if !cluster.HasAuthSecret {
		t.Fatalf("expected has_auth_secret=true")
	}

	// 3. 测试连接 & 查询分组 & 注册一台带 MAC 的测试机 & 上报 2 次心跳
	rec = doJSONReq(router, http.MethodPost, "/api/v1/system/hci-clusters/"+cluster.ID+"/test", adminToken, nil)
	if rec.Code != http.StatusOK {
		t.Fatalf("test cluster failed: %d %s", rec.Code, rec.Body.String())
	}

	rec = doJSONReq(router, http.MethodPost, "/api/v1/agent/machines/register", "", map[string]any{
		"machine_code":      "m-http-win1",
		"protocol_version":  3,
		"agent_instance_id": "inst-1",
		"agent_version":     "0.1.1",
		"hostname":          "win10-pool-01",
		"os_type":           "Win10",
		"arch":              "amd64",
		"advertise_host":    "10.10.1.11",
		"api_port":          19700,
		"mac_address":       "52:54:00:10:01:01",
		"mac_addresses":     []string{"52:54:00:10:01:01"},
	})
	if rec.Code != http.StatusOK {
		t.Fatalf("register machine failed: %d %s", rec.Code, rec.Body.String())
	}

	cpuVal := 42.5
	rec = doJSONReq(router, http.MethodPost, "/api/v1/agent/machines/heartbeat", "", map[string]any{
		"machine_code":       "m-http-win1",
		"protocol_version":   3,
		"agent_instance_id":  "inst-1",
		"agent_sync_version": 2,
		"execution_status":   "idle",
		"screen_available":   true,
		"hostname":           "win10-pool-01",
		"advertise_host":     "10.10.1.11",
		"api_port":           19700,
		"mac_address":        "52:54:00:10:01:01",
		"mac_addresses":      []string{"52:54:00:10:01:01"},
		"resources":          map[string]any{"cpu_percent": cpuVal},
		"timestamp":          time.Now().UTC(),
	})
	if rec.Code != http.StatusOK {
		t.Fatalf("heartbeat failed: %d %s", rec.Code, rec.Body.String())
	}

	// 4. 同步并自动绑定（按 MAC 强一致命中 vm-win10-01）
	rec = doJSONReq(router, http.MethodPost, "/api/v1/system/hci-clusters/"+cluster.ID+"/sync", adminToken, map[string]any{"auto_bind": true})
	if rec.Code != http.StatusOK {
		t.Fatalf("sync cluster failed: %d %s", rec.Code, rec.Body.String())
	}
	var syncRes hci.SyncResult
	_ = json.Unmarshal(rec.Body.Bytes(), &syncRes)
	if len(syncRes.AutoBound) != 1 || syncRes.AutoBound[0].MatchBy != "mac" {
		t.Fatalf("expected 1 MAC auto-bound, got %+v", syncRes)
	}

	// 5. tester 个人收藏 + 打开远程控制台 + 代理访问（免 JWT）+ 关机/开机 + 机器编辑与项目双向同步
	proj, _ := bridge.CreateProject(ctx, domain.Project{Name: "P1", FrameworkName: "pytest"})
	rec = doJSONReq(router, http.MethodPost, "/api/v1/machines/m-http-win1/favorite", testerToken, nil)
	if rec.Code != http.StatusOK {
		t.Fatalf("favorite failed: %d %s", rec.Code, rec.Body.String())
	}
	rec = doJSONReq(router, http.MethodPut, "/api/v1/machines/m-http-win1", testerToken, map[string]any{
		"name":        "桌面主力机-01",
		"description": "Win10 回归机",
		"project_ids": []string{proj.ID},
	})
	if rec.Code != http.StatusOK {
		t.Fatalf("update machine failed: %d %s", rec.Code, rec.Body.String())
	}
	refreshedProj, _ := bridge.GetProject(ctx, proj.ID)
	if len(refreshedProj.MachineCodes) != 1 || refreshedProj.MachineCodes[0] != "m-http-win1" {
		t.Fatalf("expected bidirectional project sync, got %+v", refreshedProj.MachineCodes)
	}

	rec = doJSONReq(router, http.MethodPost, "/api/v1/machines/m-http-win1/console", testerToken, map[string]any{"auto_wake": true})
	if rec.Code != http.StatusOK {
		t.Fatalf("open console failed: %d %s", rec.Code, rec.Body.String())
	}
	var consoleRes service.CreateConsoleResult
	_ = json.Unmarshal(rec.Body.Bytes(), &consoleRes)
	if consoleRes.Status != "ready" || consoleRes.ProxyURL == "" {
		t.Fatalf("unexpected console response: %+v", consoleRes)
	}
	// 无 JWT 直接访问同源代理页
	proxyRec := doJSONReq(router, http.MethodGet, consoleRes.ProxyURL, "", nil)
	if proxyRec.Code != http.StatusOK || !strings.Contains(proxyRec.Body.String(), "Mock noVNC") {
		t.Fatalf("console proxy entry failed: %d %s", proxyRec.Code, proxyRec.Body.String())
	}

	// 6. 站内告警产生、未读数查询与标记已处理
	a, _ := alerts.Raise(ctx, domain.AlertLevelWarning, "hci", "fp:test:1", "测试告警", "内容", nil)
	rec = doJSONReq(router, http.MethodGet, "/api/v1/alerts/unread-count", testerToken, nil)
	if rec.Code != http.StatusOK || !strings.Contains(rec.Body.String(), `"open_count":1`) {
		t.Fatalf("unread-count failed: %d %s", rec.Code, rec.Body.String())
	}
	rec = doJSONReq(router, http.MethodPost, "/api/v1/alerts/"+a.ID+"/resolve", testerToken, nil)
	if rec.Code != http.StatusOK {
		t.Fatalf("resolve alert failed: %d %s", rec.Code, rec.Body.String())
	}
	rec = doJSONReq(router, http.MethodGet, "/api/v1/alerts/unread-count", testerToken, nil)
	if rec.Code != http.StatusOK || !strings.Contains(rec.Body.String(), `"open_count":0`) {
		t.Fatalf("expected 0 open alerts after resolve, got %d %s", rec.Code, rec.Body.String())
	}

	// 7. tester 删除机器被 RBAC 拦截（403），admin 可删除（200）
	rec = doJSONReq(router, http.MethodDelete, "/api/v1/machines/m-http-win1", testerToken, nil)
	if rec.Code != http.StatusForbidden {
		t.Fatalf("expected 403 for tester deleting machine, got %d", rec.Code)
	}
	rec = doJSONReq(router, http.MethodDelete, "/api/v1/machines/m-http-win1", adminToken, nil)
	if rec.Code != http.StatusOK {
		t.Fatalf("expected 200 for admin deleting machine, got %d %s", rec.Code, rec.Body.String())
	}
}

func doJSONReq(h http.Handler, method, path, bearer string, body any) *httptest.ResponseRecorder {
	var buf bytes.Buffer
	if body != nil {
		_ = json.NewEncoder(&buf).Encode(body)
	}
	req := httptest.NewRequest(method, path, &buf)
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if bearer != "" {
		req.Header.Set("Authorization", "Bearer "+bearer)
	}
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	return rec
}

func mustLogin(t *testing.T, h http.Handler, username, password string) string {
	t.Helper()
	rec := doJSONReq(h, http.MethodPost, "/api/v1/auth/login", "", map[string]any{
		"username": username,
		"password": password,
	})
	if rec.Code != http.StatusOK {
		t.Fatalf("login %s failed: %d %s", username, rec.Code, rec.Body.String())
	}
	var resp struct {
		AccessToken string `json:"access_token"`
	}
	_ = json.Unmarshal(rec.Body.Bytes(), &resp)
	if resp.AccessToken == "" {
		t.Fatalf("empty token for %s", username)
	}
	return resp.AccessToken
}
