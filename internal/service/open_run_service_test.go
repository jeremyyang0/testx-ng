package service

import (
	"context"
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
