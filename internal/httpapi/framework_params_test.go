package httpapi

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"testx/internal/domain"
	"testx/internal/service"
	"testx/internal/store/memory"
)

func TestFrameworkParamsStageEnvTeardownAndExtensibleReport(t *testing.T) {
	ctx := context.Background()
	repo := memory.New()
	tokens := service.NewTokenService(repo)
	fwSvc := service.NewFrameworkService(repo)
	reportDir := t.TempDir()
	reports := service.NewLocalReportStorage(reportDir, t.TempDir(), "http://testx.local", nil)
	openRuns := service.NewOpenRunService(repo, tokens)
	openRuns.SetReportStorage(reports)
	bridge := service.NewBridgeService(repo, tokens)

	router := NewRouter(Dependencies{
		Frameworks: fwSvc,
		Bridge:     bridge,
		OpenRuns:   openRuns,
		Tokens:     tokens,
		Reports:    reports,
	})
	ts := httptest.NewServer(router)
	defer ts.Close()

	// 1. 注册带全局 env、各阶段独立 env、任务级 setup/teardown 与初始参数的 markrunner 框架
	createFWBody := `{
		"name": "markrunner",
		"display_name": "MarkRunner (Allure)",
		"is_active": true,
		"capabilities": {"case_results": true, "case_retry": true, "case_queue_distributed": true, "shard_artifacts": true, "report_link": true},
		"execution_spec": {
			"env": {"GLOBAL_KEY": "from-global", "OVERRIDE_KEY": "global-val"},
			"setup": {"default": "echo setup", "env": {"STAGE_NAME": "setup", "OVERRIDE_KEY": "setup-val"}},
			"teardown": {"default": "echo teardown-{{params.env_name}}", "env": {"STAGE_NAME": "teardown", "TARGET_ENV": "{{params.env_name}}"}},
			"commands": {
				"collect": {"default": "markrunner run --testx-collect", "env": {"STAGE_NAME": "collect"}},
				"run": {"default": "markrunner run --testx-allure-shard", "env": {"STAGE_NAME": "run", "TESTX_ENABLE_SHARDS": "1"}},
				"aggregate": {"default": "pytest-testx-aggregate-allure", "env": {"TESTX_REPORT_BACKEND": "both", "TESTX_REPORT_TYPE": "allure"}}
			}
		},
		"params": [
			{"key": "env_name", "label": "环境", "field_type": "string", "default_value": "staging", "sort_order": 1}
		]
	}`
	resp, err := http.Post(ts.URL+"/api/v1/frameworks", "application/json", strings.NewReader(createFWBody))
	if err != nil || resp.StatusCode != http.StatusCreated {
		t.Fatalf("create framework failed: %v %v", resp, err)
	}
	resp.Body.Close()

	// 2. 框架参数独立 CRUD（新增 / 更新 / 删除）
	addParamResp, err := http.Post(
		ts.URL+"/api/v1/frameworks/markrunner/params",
		"application/json",
		strings.NewReader(`{"key":"tags","label":"用例标签","field_type":"string","required":false,"default_value":"smoke","sort_order":2}`),
	)
	if err != nil || addParamResp.StatusCode != http.StatusCreated {
		t.Fatalf("add param failed: %v %v", addParamResp, err)
	}
	addParamResp.Body.Close()

	updReq, _ := http.NewRequest(
		http.MethodPut,
		ts.URL+"/api/v1/frameworks/markrunner/params/tags",
		strings.NewReader(`{"key":"tags","label":"业务标签","field_type":"multi_select","options":["smoke","regression"],"default_value":["smoke"],"sort_order":2}`),
	)
	updReq.Header.Set("Content-Type", "application/json")
	updResp, err := http.DefaultClient.Do(updReq)
	if err != nil || updResp.StatusCode != http.StatusOK {
		t.Fatalf("update param failed: %v %v", updResp, err)
	}
	var fwAfterUpdate domain.Framework
	_ = json.NewDecoder(updResp.Body).Decode(&fwAfterUpdate)
	updResp.Body.Close()
	if len(fwAfterUpdate.Params) != 2 || fwAfterUpdate.Params[1].Label != "业务标签" || fwAfterUpdate.Params[1].FieldType != "multi_select" {
		t.Fatalf("unexpected updated params: %+v", fwAfterUpdate.Params)
	}

	// 3. 校验分阶段环境变量解析与任务级 teardown 模板渲染
	proj := domain.Project{ID: "p-1", Name: "demo", FrameworkName: "markrunner"}
	resolved, err := service.ResolveExecutionCommands(
		fwAfterUpdate, proj, "run", "Linux",
		map[string]any{"env_name": "prod"}, nil, "main",
	)
	if err != nil {
		t.Fatalf("ResolveExecutionCommands failed: %v", err)
	}
	if resolved.TeardownCommand != "echo teardown-prod" {
		t.Fatalf("unexpected teardown command: %q", resolved.TeardownCommand)
	}
	if resolved.Env["GLOBAL_KEY"] != "from-global" ||
		resolved.SetupEnv["OVERRIDE_KEY"] != "setup-val" ||
		resolved.CollectEnv["STAGE_NAME"] != "collect" ||
		resolved.RunEnv["TESTX_ENABLE_SHARDS"] != "1" ||
		resolved.TeardownEnv["TARGET_ENV"] != "prod" {
		t.Fatalf("stage env mismatch: global=%v setup=%v collect=%v run=%v teardown=%v",
			resolved.Env, resolved.SetupEnv, resolved.CollectEnv, resolved.RunEnv, resolved.TeardownEnv)
	}

	resolvedAgg, err := service.ResolveExecutionCommands(fwAfterUpdate, proj, "aggregate", "Linux", nil, nil, "main")
	if err != nil || resolvedAgg.RunEnv["TESTX_REPORT_BACKEND"] != "both" {
		t.Fatalf("aggregate stage env mismatch: %+v err=%v", resolvedAgg, err)
	}

	// 删除刚加的 tags 参数
	delReq, _ := http.NewRequest(http.MethodDelete, ts.URL+"/api/v1/frameworks/markrunner/params/tags", nil)
	delResp, err := http.DefaultClient.Do(delReq)
	if err != nil || delResp.StatusCode != http.StatusOK {
		t.Fatalf("delete param failed: %v %v", delResp, err)
	}
	delResp.Body.Close()

	// 4. 验证托管报告预留多类型扩展（report_type=playwright + 自定义 entry）
	createdProj, _ := bridge.CreateProject(ctx, domain.Project{Name: "report-proj", FrameworkName: "markrunner"})
	task, _ := bridge.CreateTask(ctx, service.CreateTaskInput{Name: "report-task", ProjectID: createdProj.ID})
	rawTok, _, _ := tokens.Issue(ctx, task.ID, "alloc-agg", "m-1", "aggregator", time.Hour)
	zipBytes := buildTestZIP(t, map[string]string{
		"custom-report.html": "<html><body>Playwright Custom Report</body></html>",
	})
	upReq, _ := http.NewRequest(
		http.MethodPost,
		ts.URL+"/api/v1/open/runs/"+task.ID+"/report?report_type=playwright&entry=custom-report.html",
		bytes.NewReader(zipBytes),
	)
	upReq.Header.Set("Authorization", "Bearer "+rawTok)
	upResp, err := http.DefaultClient.Do(upReq)
	if err != nil || upResp.StatusCode != http.StatusCreated {
		t.Fatalf("upload custom report failed: %v %v", upResp, err)
	}
	var upOut struct {
		OK         bool   `json:"ok"`
		ReportType string `json:"report_type"`
		EntryFile  string `json:"entry_file"`
		ResultURL  string `json:"result_url"`
	}
	_ = json.NewDecoder(upResp.Body).Decode(&upOut)
	upResp.Body.Close()
	if !upOut.OK || upOut.ReportType != "playwright" || upOut.EntryFile != "custom-report.html" || !strings.HasSuffix(upOut.ResultURL, "/custom-report.html") {
		t.Fatalf("unexpected custom report response: %+v", upOut)
	}
	if _, err := os.Stat(filepath.Join(reportDir, task.ID, ".testx-report.json")); err != nil {
		t.Fatalf("expected .testx-report.json metadata file, err=%v", err)
	}
}
