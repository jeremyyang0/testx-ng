package httpapi

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"testx/internal/domain"
	"testx/internal/service"
	"testx/internal/store/memory"
)

func TestFailureTriageAndAnalyticsOverview(t *testing.T) {
	ctx := context.Background()
	repo := memory.New()
	tokens := service.NewTokenService(repo)
	fwSvc := service.NewFrameworkService(repo)
	openRuns := service.NewOpenRunService(repo, tokens)
	bridge := service.NewBridgeService(repo, tokens)
	analytics := service.NewAnalyticsService(repo)

	_, err := fwSvc.Register(ctx, domain.Framework{
		Name:        "pytest",
		DisplayName: "Pytest",
		IsActive:    true,
		Capabilities: domain.FrameworkCapabilities{
			CaseResults: true,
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
		Name:          "triage-proj",
		FrameworkName: "pytest",
	})
	if err != nil {
		t.Fatal(err)
	}

	// 运行 1：test_stable 通过，test_flaky 通过
	t1, _ := bridge.CreateTask(ctx, service.CreateTaskInput{Name: "run-1", ProjectID: proj.ID})
	_, _ = openRuns.BatchUpsertCases(ctx, domain.RunToken{TaskID: t1.ID, Role: "standalone"}, "", []domain.CaseResult{
		{CaseKey: "tests/test_app.py::test_stable", DisplayName: "test_stable", Status: "passed"},
		{CaseKey: "tests/test_app.py::test_flaky", DisplayName: "test_flaky", Status: "passed"},
	})
	_, _ = openRuns.FinishRun(ctx, domain.RunToken{TaskID: t1.ID, Role: "standalone"}, service.FinishInput{Status: "completed"})

	// 运行 2：test_stable 通过，test_flaky 失败（触发待处理失败任务 + 跨任务 Flaky 识别）
	t2, _ := bridge.CreateTask(ctx, service.CreateTaskInput{Name: "run-2", ProjectID: proj.ID})
	now := time.Now().UTC()
	_, _ = openRuns.BatchUpsertCases(ctx, domain.RunToken{TaskID: t2.ID, Role: "standalone"}, "", []domain.CaseResult{
		{CaseKey: "tests/test_app.py::test_stable", DisplayName: "test_stable", Status: "passed", CompletedAt: &now},
		{CaseKey: "tests/test_app.py::test_flaky", DisplayName: "test_flaky", Status: "failed", CompletedAt: &now},
	})
	_, _ = openRuns.FinishRun(ctx, domain.RunToken{TaskID: t2.ID, Role: "standalone"}, service.FinishInput{Status: "completed"})

	ts := httptest.NewServer(NewRouter(Dependencies{
		Frameworks: fwSvc,
		Bridge:     bridge,
		OpenRuns:   openRuns,
		Tokens:     tokens,
		Analytics:  analytics,
	}))
	defer ts.Close()

	// 1. 验证总览统计：2 任务（1 通过 1 失败 = 50%），待处理失败 = 1，flaky 榜精确命中 test_flaky
	resp, err := http.Get(ts.URL + "/api/v1/analytics/overview?days=7")
	if err != nil || resp.StatusCode != http.StatusOK {
		t.Fatalf("overview request failed: %v %v", resp, err)
	}
	var ov domain.AnalyticsOverview
	_ = json.NewDecoder(resp.Body).Decode(&ov)
	if ov.TotalTasks != 2 || ov.PassedTasks != 1 || ov.FailedTasks != 1 || ov.PendingFailures != 1 {
		t.Fatalf("unexpected overview counts: %+v", ov)
	}
	if ov.TaskPassRate != 50.0 {
		t.Fatalf("expected 50.0 pass rate, got %.1f", ov.TaskPassRate)
	}
	if len(ov.FlakyCases) != 1 || ov.FlakyCases[0].CaseKey != "tests/test_app.py::test_flaky" {
		t.Fatalf("expected test_flaky in flaky_cases, got %+v", ov.FlakyCases)
	}

	// 2. 验证失败任务列表仅返回 t2（待处理）
	resp, _ = http.Get(ts.URL + "/api/v1/failure-analyses?status=pending")
	var listBody struct {
		Items []domain.FailureTriageItem `json:"items"`
	}
	_ = json.NewDecoder(resp.Body).Decode(&listBody)
	if len(listBody.Items) != 1 || listBody.Items[0].Task.ID != t2.ID {
		t.Fatalf("expected pending triage item t2, got %+v", listBody.Items)
	}

	// 3. 归因解决 t2 后，待处理失败数自动归零
	putReq, _ := http.NewRequest(
		http.MethodPut,
		ts.URL+"/api/v1/tasks/"+t2.ID+"/failure-analysis",
		strings.NewReader(`{"status":"resolved","category":"flaky","owner":"alice","root_cause":"等待元素超时","resolution":"已改为显式等待","issue_url":"https://jira.internal/QA-42"}`),
	)
	putReq.Header.Set("Content-Type", "application/json")
	putResp, err := http.DefaultClient.Do(putReq)
	if err != nil || putResp.StatusCode != http.StatusOK {
		t.Fatalf("put failure analysis failed: %v %v", putResp, err)
	}

	resp, _ = http.Get(ts.URL + "/api/v1/analytics/overview?days=7")
	var ovAfter domain.AnalyticsOverview
	_ = json.NewDecoder(resp.Body).Decode(&ovAfter)
	if ovAfter.PendingFailures != 0 {
		t.Fatalf("expected 0 pending failures after resolution, got %d", ovAfter.PendingFailures)
	}
}
