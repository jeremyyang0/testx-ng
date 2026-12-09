package service

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strconv"
	"testing"
	"time"

	"testx/internal/domain"
	"testx/internal/store/memory"
)

func TestPlatformNativeXrunCaseQueueLifecycle(t *testing.T) {
	ctx := context.Background()
	repo := memory.New()
	tokens := NewTokenService(repo)
	fwSvc := NewFrameworkService(repo)
	bridgeSvc := NewBridgeService(repo, tokens)
	openSvc := NewOpenRunService(repo, tokens)

	_, err := fwSvc.Register(ctx, domain.Framework{
		Name:        "pytest",
		DisplayName: "Pytest",
		IsActive:    true,
		Capabilities: domain.FrameworkCapabilities{
			CaseResults:          true,
			CaseRetry:            true,
			CaseQueueDistributed: true,
		},
		ExecutionSpec: domain.ExecutionSpec{
			Commands: domain.StageCommands{
				Collect: domain.OSCommandSet{Default: "pytest --collect-only"},
				Run:     domain.OSCommandSet{Default: "pytest"},
			},
		},
	})
	if err != nil {
		t.Fatalf("register framework failed: %v", err)
	}

	proj, err := bridgeSvc.CreateProject(ctx, domain.Project{
		Name:               "demo-proj",
		FrameworkName:      "pytest",
		SupportDistributed: true,
	})
	if err != nil {
		t.Fatalf("create project failed: %v", err)
	}

	task, err := bridgeSvc.CreateTask(ctx, CreateTaskInput{
		Name:        "dist-run",
		ProjectID:   proj.ID,
		Parallelism: 2,
	})
	if err != nil {
		t.Fatalf("create task failed: %v", err)
	}
	if task.QueueState != "collecting" {
		t.Fatalf("expected initial queue_state=collecting, got %s", task.QueueState)
	}

	_, w1Tok, _ := tokens.Issue(ctx, task.ID, "alloc-1", "m-1", "worker", time.Hour)
	_, w2Tok, _ := tokens.Issue(ctx, task.ID, "alloc-2", "m-2", "worker", time.Hour)

	// 1. 收集完成前 Worker 认领应返回 collecting 等待态（t=0 并行预热）
	waitResp, err := openSvc.ClaimBatch(ctx, w2Tok, 2, 60)
	if err != nil || waitResp.State != "collecting" {
		t.Fatalf("expected collecting wait state, got %+v err=%v", waitResp, err)
	}

	// 2. 首机注册 3 条用例并标记 is_final=true
	regResp, err := openSvc.RegisterCases(ctx, w1Tok, []domain.CaseResult{
		{CaseKey: "test_a.py::test_1"},
		{CaseKey: "test_a.py::test_2"},
		{CaseKey: "test_a.py::test_3"},
	}, true)
	if err != nil || regResp.QueueState != "ready" || regResp.TotalCases != 3 {
		t.Fatalf("unexpected register resp: %+v err=%v", regResp, err)
	}

	// 3. 两个 Worker 并发抢占（自适应尾部衰减：3 条 / 2 并行 -> 每批最多 2 条，再 1 条）
	b1, err := openSvc.ClaimBatch(ctx, w1Tok, 10, 60)
	if err != nil || b1.State != "claimed" || len(b1.Cases) != 2 {
		t.Fatalf("expected worker 1 to claim 2 cases, got %+v err=%v", b1, err)
	}
	b2, err := openSvc.ClaimBatch(ctx, w2Tok, 10, 60)
	if err != nil || b2.State != "claimed" || len(b2.Cases) != 1 {
		t.Fatalf("expected worker 2 to claim 1 case, got %+v err=%v", b2, err)
	}

	// 4. 模拟 worker 2 主动归还未完成批次，worker 1 立刻接盘
	rel, err := openSvc.ReleaseBatch(ctx, w2Tok, b2.BatchID, true)
	if err != nil || rel.RequeuedCases != 1 {
		t.Fatalf("expected 1 requeued case, got %+v err=%v", rel, err)
	}
	b3, err := openSvc.ClaimBatch(ctx, w1Tok, 10, 60)
	if err != nil || b3.State != "claimed" || len(b3.Cases) != 1 || b3.Cases[0].Attempt != 2 {
		t.Fatalf("expected requeued case with attempt=2, got %+v err=%v", b3, err)
	}

	// 5. 队列耗尽返回 exhausted
	doneResp, err := openSvc.ClaimBatch(ctx, w1Tok, 10, 60)
	if err != nil || doneResp.State != "exhausted" {
		t.Fatalf("expected exhausted, got %+v err=%v", doneResp, err)
	}
}

func TestPlatformNativeXrunAggregatorAutoOrchestration(t *testing.T) {
	ctx := context.Background()
	repo := memory.New()
	tokens := NewTokenService(repo)
	fwSvc := NewFrameworkService(repo)
	bridgeSvc := NewBridgeService(repo, tokens)
	openSvc := NewOpenRunService(repo, tokens)

	var dispatched []map[string]any
	mockAgent := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var body map[string]any
		_ = json.NewDecoder(r.Body).Decode(&body)
		dispatched = append(dispatched, body)
		w.WriteHeader(http.StatusAccepted)
		_, _ = w.Write([]byte(`{"accepted":true}`))
	}))
	defer mockAgent.Close()

	u, _ := url.Parse(mockAgent.URL)
	port, _ := strconv.Atoi(u.Port())

	disp := NewDispatcher(repo, tokens, "http://127.0.0.1:8080/api/v1/open", 30*time.Second, nil)
	bridgeSvc.SetDispatcher(disp)
	openSvc.SetDispatcher(disp)

	_, err := fwSvc.Register(ctx, domain.Framework{
		Name:        "markrunner-open",
		DisplayName: "MarkRunner Open Run",
		IsActive:    true,
		Capabilities: domain.FrameworkCapabilities{
			CaseResults:          true,
			CaseRetry:            true,
			ReportLink:           true,
			CaseQueueDistributed: true,
			ShardArtifacts:       true,
		},
		ExecutionSpec: domain.ExecutionSpec{
			Commands: domain.StageCommands{
				Collect:   domain.OSCommandSet{Default: "markrunner open-run --collect"},
				Run:       domain.OSCommandSet{Default: "markrunner open-run --run"},
				Aggregate: domain.OSCommandSet{Default: "markrunner open-run --aggregate"},
			},
		},
	})
	if err != nil {
		t.Fatalf("register framework failed: %v", err)
	}

	proj, err := bridgeSvc.CreateProject(ctx, domain.Project{
		Name:               "mr-demo",
		FrameworkName:      "markrunner-open",
		SupportDistributed: true,
	})
	if err != nil {
		t.Fatalf("create project failed: %v", err)
	}

	_, err = bridgeSvc.RegisterMachine(ctx, domain.Machine{
		MachineCode:     "m-agg-1",
		Hostname:        "host-1",
		OSType:          "windows",
		Arch:            "amd64",
		AdvertiseHost:   u.Hostname(),
		APIPort:         port,
		ExecutionStatus: "idle",
	})
	if err != nil {
		t.Fatalf("register machine failed: %v", err)
	}

	task, err := bridgeSvc.CreateTask(ctx, CreateTaskInput{
		Name:        "agg-e2e",
		ProjectID:   proj.ID,
		Parallelism: 1,
	})
	if err != nil {
		t.Fatalf("create task failed: %v", err)
	}

	// 1. 首次对账派发 worker 租约
	disp.ReconcileOnce(ctx)
	if len(dispatched) != 1 || dispatched[0]["role"] != "worker" {
		t.Fatalf("expected 1 worker dispatch, got %+v", dispatched)
	}
	wTokenRaw := dispatched[0]["run_token"].(string)
	wAllocID := dispatched[0]["execution_id"].(string)
	wTok, err := tokens.Verify(ctx, "Bearer "+wTokenRaw, task.ID)
	if err != nil {
		t.Fatalf("verify worker token failed: %v", err)
	}

	// 2. Worker 收集、上报用例终态并上传分片，随后退出释放机器
	_, err = openSvc.RegisterCases(ctx, wTok, []domain.CaseResult{{CaseKey: "tests/test_a.py::test_ok"}}, true)
	if err != nil {
		t.Fatalf("register cases failed: %v", err)
	}
	_, err = openSvc.BatchUpsertCases(ctx, wTok, "", []domain.CaseResult{{CaseKey: "tests/test_a.py::test_ok", Status: "passed"}})
	if err != nil {
		t.Fatalf("upsert cases failed: %v", err)
	}
	_, err = openSvc.SaveShard(ctx, wTok, "allure_results", "batch-1.zip", "", []byte("PK\x03\x04fake-zip"))
	if err != nil {
		t.Fatalf("save shard failed: %v", err)
	}
	zero := 0
	if err := bridgeSvc.HandleExecutionLifecycle(ctx, LifecycleInput{
		ExecutionID: wAllocID, TaskID: task.ID, MachineCode: "m-agg-1", Phase: "exited", Stage: "run", ExitCode: &zero, BatchesCompleted: 1,
	}); err != nil {
		t.Fatalf("worker exit lifecycle failed: %v", err)
	}

	// 3. 对账进入 aggregating 并自动派发 aggregator（oneshot + commands.aggregate）
	disp.ReconcileOnce(ctx)
	midTask, _ := bridgeSvc.GetTask(ctx, task.ID)
	if midTask.Status != "aggregating" {
		t.Fatalf("expected status=aggregating, got %s", midTask.Status)
	}
	if len(dispatched) != 2 || dispatched[1]["role"] != "aggregator" || dispatched[1]["dispatch_mode"] != "oneshot" || dispatched[1]["run_command"] != "markrunner open-run --aggregate" {
		t.Fatalf("expected aggregator dispatch, got %+v", dispatched)
	}

	// 4. Aggregator 使用独立 run_token 拉取分片并调用 /finish 回填 result_url
	aggTok, err := tokens.Verify(ctx, "Bearer "+dispatched[1]["run_token"].(string), task.ID)
	if err != nil {
		t.Fatalf("verify aggregator token failed: %v", err)
	}
	shards, err := openSvc.ListShards(ctx, aggTok, "allure_results")
	if err != nil || len(shards) != 1 {
		t.Fatalf("expected 1 shard for aggregator, got %+v err=%v", shards, err)
	}
	_, err = openSvc.FinishRun(ctx, aggTok, FinishInput{
		Status:    "completed",
		Summary:   "聚合完成（1 条通过，1 份 Allure 分片）",
		ResultURL: "http://127.0.0.1:18090/reports/test-agg",
	})
	if err != nil {
		t.Fatalf("aggregator finish failed: %v", err)
	}

	finalTask, _ := bridgeSvc.GetTask(ctx, task.ID)
	if finalTask.Status != "completed" || finalTask.Result != "passed" || finalTask.ResultURL != "http://127.0.0.1:18090/reports/test-agg" {
		t.Fatalf("unexpected final task: %+v", finalTask)
	}
}
