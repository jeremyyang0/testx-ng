package httpapi

import (
	"archive/zip"
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"testx/internal/domain"
	"testx/internal/service"
	"testx/internal/store/memory"
)

func buildTestZIP(t *testing.T, files map[string]string) []byte {
	t.Helper()
	var buf bytes.Buffer
	zw := zip.NewWriter(&buf)
	for name, content := range files {
		w, err := zw.Create(name)
		if err != nil {
			t.Fatal(err)
		}
		if _, err := w.Write([]byte(content)); err != nil {
			t.Fatal(err)
		}
	}
	if err := zw.Close(); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

func TestOpsAndSecurityFullSuite(t *testing.T) {
	ctx := context.Background()
	repo := memory.New()
	tokens := service.NewTokenService(repo)
	fwSvc := service.NewFrameworkService(repo)
	authSvc := service.NewAuthService(true, "admin", "secret-pass", "jwt-test-secret")
	credSvc := service.NewCredentialService(repo, "aes-master-secret")
	notifier := service.NewNotifierService(repo, "http://testx.local", nil)
	reportDir := t.TempDir()
	reports := service.NewLocalReportStorage(reportDir, t.TempDir(), "", nil)

	openRuns := service.NewOpenRunService(repo, tokens)
	openRuns.SetNotifier(notifier)
	openRuns.SetReportStorage(reports)

	bridge := service.NewBridgeService(repo, tokens)
	bridge.SetNotifier(notifier)
	templates := service.NewTemplateService(repo, bridge, nil)

	router := NewRouter(Dependencies{
		Frameworks:  fwSvc,
		Bridge:      bridge,
		OpenRuns:    openRuns,
		Tokens:      tokens,
		Auth:        authSvc,
		Credentials: credSvc,
		Notifier:    notifier,
		Templates:   templates,
		Reports:     reports,
	})
	ts := httptest.NewServer(router)
	defer ts.Close()

	// 1. JWT Auth 守卫验证：未携带 Token 访问管理面返回 401，/healthz 正常放行
	resp, err := http.Get(ts.URL + "/healthz")
	if err != nil || resp.StatusCode != http.StatusOK {
		t.Fatalf("expected /healthz 200, got %v %v", resp, err)
	}
	resp, _ = http.Get(ts.URL + "/api/v1/projects")
	if resp.StatusCode != http.StatusUnauthorized {
		t.Fatalf("expected unauthenticated /api/v1/projects 401, got %d", resp.StatusCode)
	}

	// 登录获取 JWT
	loginResp, err := http.Post(
		ts.URL+"/api/v1/auth/login",
		"application/json",
		strings.NewReader(`{"username":"admin","password":"secret-pass"}`),
	)
	if err != nil || loginResp.StatusCode != http.StatusOK {
		t.Fatalf("login failed: %v %v", loginResp, err)
	}
	var loginBody struct {
		AccessToken string `json:"access_token"`
	}
	_ = json.NewDecoder(loginResp.Body).Decode(&loginBody)
	if loginBody.AccessToken == "" {
		t.Fatal("empty access_token")
	}

	authedReq := func(method, path string, body string) *http.Response {
		req, err := http.NewRequest(method, ts.URL+path, strings.NewReader(body))
		if err != nil {
			t.Fatal(err)
		}
		req.Header.Set("Authorization", "Bearer "+loginBody.AccessToken)
		if body != "" {
			req.Header.Set("Content-Type", "application/json")
		}
		r, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		return r
	}

	// 2. 创建加密 Git 凭据，验证响应永不回传明文，且服务端可正确解密注入
	credResp := authedReq(http.MethodPost, "/api/v1/git-credentials", `{
		"name":"internal-gitlab",
		"host_pattern":"git.internal",
		"auth_type":"token",
		"username":"ci-bot",
		"secret":"glpat-super-secret-123"
	}`)
	if credResp.StatusCode != http.StatusCreated {
		raw, _ := io.ReadAll(credResp.Body)
		t.Fatalf("create cred failed (%d): %s", credResp.StatusCode, string(raw))
	}
	rawCred, _ := io.ReadAll(credResp.Body)
	if strings.Contains(string(rawCred), "glpat-super-secret-123") {
		t.Fatal("git credential plaintext secret leaked in HTTP response!")
	}
	var savedCred domain.GitCredential
	_ = json.Unmarshal(rawCred, &savedCred)
	if !savedCred.HasSecret {
		t.Fatal("expected has_secret=true")
	}

	// 创建框架与项目并验证凭据解析
	_, err = fwSvc.Register(ctx, domain.Framework{
		Name:        "pytest",
		DisplayName: "Pytest",
		IsActive:    true,
		Capabilities: domain.FrameworkCapabilities{
			CaseResults: true,
			ReportLink:  true,
		},
		ExecutionSpec: domain.ExecutionSpec{
			Commands: domain.StageCommands{
				Run: domain.OSCommandSet{Default: "pytest"},
			},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	proj, err := bridge.CreateProject(ctx, domain.Project{
		Name:            "demo-proj",
		Repository:      "http://git.internal/qa/demo.git",
		FrameworkName:   "pytest",
		GitCredentialID: savedCred.ID,
	})
	if err != nil {
		t.Fatal(err)
	}
	user, sec, ok := credSvc.ResolveForProject(ctx, proj)
	if !ok || user != "ci-bot" || sec != "glpat-super-secret-123" {
		t.Fatalf("unexpected resolved credential: ok=%v user=%s", ok, user)
	}
	injected := service.InjectCredentialsIntoRepoURL(proj.Repository, user, sec)
	if injected != "http://ci-bot:glpat-super-secret-123@git.internal/qa/demo.git" {
		t.Fatalf("unexpected injected repo url: %s", injected)
	}

	// 3. 模板 CRUD + 5 段 Cron 匹配与 TickCron 自动触发
	match, err := service.MatchCron5("*/15 2 * * 1-5", time.Date(2026, 12, 9, 2, 30, 0, 0, time.UTC))
	if err != nil || !match {
		t.Fatalf("expected cron match, got match=%v err=%v", match, err)
	}
	tplResp := authedReq(http.MethodPost, "/api/v1/templates", `{
		"name":"nightly-smoke",
		"project_id":"`+proj.ID+`",
		"branch":"main",
		"parallelism":1,
		"cron_expr":"30 2 * * *",
		"cron_enabled":true
	}`)
	if tplResp.StatusCode != http.StatusCreated {
		raw, _ := io.ReadAll(tplResp.Body)
		t.Fatalf("create template failed (%d): %s", tplResp.StatusCode, string(raw))
	}
	var tpl domain.TaskTemplate
	_ = json.NewDecoder(tplResp.Body).Decode(&tpl)
	if triggered := templates.TickCron(ctx, time.Date(2026, 12, 9, 2, 30, 5, 0, time.UTC)); triggered != 1 {
		t.Fatalf("expected cron tick to trigger 1 task, got %d", triggered)
	}
	// 同一分钟内不应重复触发
	if triggered := templates.TickCron(ctx, time.Date(2026, 12, 9, 2, 30, 40, 0, time.UTC)); triggered != 0 {
		t.Fatalf("expected same-minute dedup 0, got %d", triggered)
	}

	// 4. 终态 Webhook 通知 + 托管 HTML 报告 ZIP 上传与 `/reports/{task_id}/index.html` 在线访问
	var webhookMu sync.Mutex
	webhookReceived := make(chan string, 2)
	webhookSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		sig := r.Header.Get("X-TestX-Signature")
		webhookMu.Lock()
		webhookReceived <- sig + "|" + string(body)
		webhookMu.Unlock()
		w.WriteHeader(http.StatusOK)
	}))
	defer webhookSrv.Close()

	_, err = notifier.Create(ctx, domain.NotificationWebhook{
		Name:     "qa-hook",
		Channel:  "webhook",
		URL:      webhookSrv.URL,
		Secret:   "hook-secret",
		Events:   []string{"completed", "failed"},
		IsActive: true,
	})
	if err != nil {
		t.Fatal(err)
	}

	task, err := bridge.CreateTask(ctx, service.CreateTaskInput{Name: "report-e2e", ProjectID: proj.ID})
	if err != nil {
		t.Fatal(err)
	}
	rawTok, _, err := tokens.Issue(ctx, task.ID, "alloc-1", "m-1", "standalone", time.Hour)
	if err != nil {
		t.Fatal(err)
	}

	zipBytes := buildTestZIP(t, map[string]string{
		"index.html":    "<html><body><h1>Hosted Allure Report</h1></body></html>",
		"../escape.txt": "must-be-ignored",
	})
	upReq, _ := http.NewRequest(http.MethodPost, ts.URL+"/api/v1/open/runs/"+task.ID+"/report", bytes.NewReader(zipBytes))
	upReq.Header.Set("Authorization", "Bearer "+rawTok)
	upResp, err := http.DefaultClient.Do(upReq)
	if err != nil || upResp.StatusCode != http.StatusCreated {
		raw, _ := io.ReadAll(upResp.Body)
		t.Fatalf("upload report failed (%d): %s", upResp.StatusCode, string(raw))
	}
	var upOut struct {
		ResultURL string `json:"result_url"`
		FileCount int    `json:"file_count"`
	}
	_ = json.NewDecoder(upResp.Body).Decode(&upOut)
	if upOut.FileCount != 1 || !strings.HasSuffix(upOut.ResultURL, "/reports/"+task.ID+"/index.html") {
		t.Fatalf("unexpected upload output: %+v", upOut)
	}

	// 验证静态报告可直接在线访问（无需登录 JWT，且仅包含安全解压文件）
	htmlResp, err := http.Get(ts.URL + "/reports/" + task.ID + "/index.html")
	if err != nil || htmlResp.StatusCode != http.StatusOK {
		t.Fatalf("expected hosted HTML 200, got %v %v", htmlResp, err)
	}
	htmlBody, _ := io.ReadAll(htmlResp.Body)
	if !strings.Contains(string(htmlBody), "Hosted Allure Report") {
		t.Fatalf("unexpected hosted report content: %s", string(htmlBody))
	}

	// 调用 /finish 触发终态通知
	_, err = openRuns.FinishRun(ctx, domain.RunToken{TaskID: task.ID, Role: "standalone"}, service.FinishInput{
		Status:  "completed",
		Summary: "all green",
	})
	if err != nil {
		t.Fatal(err)
	}
	select {
	case msg := <-webhookReceived:
		if !strings.HasPrefix(msg, "sha256=") || !strings.Contains(msg, "report-e2e") {
			t.Fatalf("unexpected webhook delivery: %s", msg)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("timed out waiting for terminal webhook notification")
	}

	// 5. PZAgent 运维反向代理验证（维护开关 + NDJSON 流式调试）
	mockAgent := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/api/v1/agent/maintenance":
			w.Header().Set("Content-Type", "application/json")
			_, _ = w.Write([]byte(`{"maintenance":true,"reason":"ops","active_operations":0}`))
		case "/api/v1/agent/debug/commands":
			w.Header().Set("Content-Type", "application/x-ndjson")
			_, _ = w.Write([]byte("{\"type\":\"stdout\",\"data\":\"proxy-stream-ok\\n\"}\n{\"type\":\"done\",\"timed_out\":false}\n"))
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	}))
	defer mockAgent.Close()
	parsedAgent, _ := url.Parse(mockAgent.URL)
	agentPort, _ := strconv.Atoi(parsedAgent.Port())
	_, err = bridge.RegisterMachine(ctx, domain.Machine{
		MachineCode:     "m-proxy-1",
		AgentInstanceID: "inst-proxy-1",
		Hostname:        "win7-node",
		OSType:          "Win7",
		Arch:            "x86_64",
		AdvertiseHost:   parsedAgent.Hostname(),
		APIPort:         agentPort,
		ScreenAvailable: true,
	})
	if err != nil {
		t.Fatal(err)
	}

	maintResp := authedReq(http.MethodPost, "/api/v1/machines/m-proxy-1/maintenance", `{"enabled":true,"reason":"ops"}`)
	if maintResp.StatusCode != http.StatusOK {
		t.Fatalf("maintenance proxy failed: %d", maintResp.StatusCode)
	}
	mAfter, _ := bridge.GetMachine(ctx, "m-proxy-1")
	if mAfter.ExecutionStatus != "maintenance" {
		t.Fatalf("expected machine status maintenance, got %s", mAfter.ExecutionStatus)
	}

	dbgResp := authedReq(http.MethodPost, "/api/v1/machines/m-proxy-1/debug/commands", `{"command":"echo ok"}`)
	dbgRaw, _ := io.ReadAll(dbgResp.Body)
	if dbgResp.StatusCode != http.StatusOK || !strings.Contains(string(dbgRaw), "proxy-stream-ok") {
		t.Fatalf("debug proxy failed (%d): %s", dbgResp.StatusCode, string(dbgRaw))
	}
}
