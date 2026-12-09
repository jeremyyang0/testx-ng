package domain

import (
	"testing"
	"time"
)

func TestCaseStatusMonotonicity(t *testing.T) {
	if !CanTransitionCaseStatus("", "pending") {
		t.Fatal("expected initial pending transition to be allowed")
	}
	if !CanTransitionCaseStatus("pending", "running") {
		t.Fatal("expected pending -> running to be allowed")
	}
	if !CanTransitionCaseStatus("running", "passed") {
		t.Fatal("expected running -> passed to be allowed")
	}
	if CanTransitionCaseStatus("passed", "running") {
		t.Fatal("terminal state must not regress to running")
	}
	if CanTransitionCaseStatus("failed", "pending") {
		t.Fatal("terminal state must not regress to pending")
	}
	if !CanTransitionCaseStatus("failed", "passed") {
		t.Fatal("terminal -> terminal overwrite (e.g. rerun) should be allowed")
	}
}

func TestSettleFromProcessExitFallback(t *testing.T) {
	zero := 0
	one := 1

	bareTask := &Task{
		FrameworkSnapshot: FrameworkSnapshot{
			Capabilities: FrameworkCapabilities{CaseResults: false},
		},
	}

	st, res, _ := SettleFromProcessExit(bareTask, "run", &zero, false, false, "")
	if st != "completed" || res != "passed" {
		t.Fatalf("expected completed/passed for exit 0, got %s/%s", st, res)
	}

	st, res, _ = SettleFromProcessExit(bareTask, "run", &one, false, false, "exit 1")
	if st != "failed" || res != "failed" {
		t.Fatalf("expected failed/failed for exit 1, got %s/%s", st, res)
	}

	st, res, _ = SettleFromProcessExit(bareTask, "setup", &one, false, false, "pip failed")
	if st != "error" || res != "error" {
		t.Fatalf("expected error/error for setup failure, got %s/%s", st, res)
	}
}

func TestBatchWatchdogAndSettlePrecision(t *testing.T) {
	base := time.Now().UTC().Add(-200 * time.Second)
	tDone := base.Add(10 * time.Second)

	// 场景 1：用例切换卡死（c1 已 passed，无 running，c2 仍 pending，无进展 190s >= 180s）
	cases := []CaseResult{
		{CaseID: "c1", CaseKey: "test.py::c1", Status: "passed", LeaseClaimedAt: &base, UpdatedAt: tDone},
		{CaseID: "c2", CaseKey: "test.py::c2", Status: "pending", LeaseClaimedAt: &base, UpdatedAt: base},
		{CaseID: "c3", CaseKey: "test.py::c3", Status: "pending", LeaseClaimedAt: &base, UpdatedAt: base},
	}
	triggered, reason, _ := EvaluateBatchWatchdog(time.Now().UTC(), cases, BatchWatchdogLimits{
		ActiveCaseStall:   300 * time.Second,
		BetweenCasesStall: 180 * time.Second,
	})
	if !triggered || reason != "worker_between_cases_timeout" {
		t.Fatalf("expected worker_between_cases_timeout, got triggered=%v reason=%s", triggered, reason)
	}

	// 切换卡死且本批已有进展：不误伤任何 pending 用例，全部无损续跑
	done, blamed, requeued := SplitBatchForSettle(cases, reason)
	if len(done) != 1 || len(blamed) != 0 || len(requeued) != 2 {
		t.Fatalf("expected done=1 blamed=0 requeued=2, got %d/%d/%d", len(done), len(blamed), len(requeued))
	}

	// 场景 2：c2 处于 running 时进程崩溃（os._exit/segfault），精准定责 c2，c3 无损续跑
	cases[1].Status = "running"
	done, blamed, requeued = SplitBatchForSettle(cases, "worker_process_failed")
	if len(done) != 1 || len(blamed) != 1 || blamed[0].CaseID != "c2" || len(requeued) != 1 || requeued[0].CaseID != "c3" {
		t.Fatalf("expected blame c2 and requeue c3, got done=%d blamed=%+v requeued=%+v", len(done), blamed, requeued)
	}

	// 场景 3：running 回调丢失且非切换卡死，只定责首条 pending 避免死循环
	cases[1].Status = "pending"
	done, blamed, requeued = SplitBatchForSettle(cases, "worker_process_failed")
	if len(blamed) != 1 || blamed[0].CaseID != "c2" || len(requeued) != 1 || requeued[0].CaseID != "c3" {
		t.Fatalf("expected fallback blame first pending c2, got blamed=%+v requeued=%+v", blamed, requeued)
	}
}
