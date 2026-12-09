package domain

import (
	"fmt"
	"strings"
	"time"
)

// IsTerminalTaskStatus 判断任务是否已进入终态。
func IsTerminalTaskStatus(status string) bool {
	switch strings.ToLower(strings.TrimSpace(status)) {
	case "completed", "failed", "error", "cancelled", "timeout":
		return true
	default:
		return false
	}
}

// CaseStatusRank 返回用例状态的单调收敛等级：pending(0) < running(1) < terminal(2)。
// 客户端无需维护 sync_version，服务端以此防止并发乱序回退。
func CaseStatusRank(status string) int {
	switch strings.ToLower(strings.TrimSpace(status)) {
	case "pending":
		return 0
	case "running":
		return 1
	case "passed", "failed", "error", "skipped", "cancelled":
		return 2
	default:
		return -1
	}
}

// CanTransitionCaseStatus 判断用例状态是否允许从 current 迁移到 incoming。
// 规则：
// - 允许由低等级向高等级迁移（pending -> running -> terminal）；
// - 允许同为终态的幂等覆写（如框架重跑后更新最终结论）；
// - 禁止已终态回退为 pending/running，也禁止 running 回退为 pending。
func CanTransitionCaseStatus(current, incoming string) bool {
	inRank := CaseStatusRank(incoming)
	if inRank < 0 {
		return false
	}
	if strings.TrimSpace(current) == "" {
		return true
	}
	curRank := CaseStatusRank(current)
	return inRank >= curRank
}

// SettleFromProcessExit 在框架未通过 Open HTTP 主动调用 /finish 时，按 PZAgent 退出码自动兜底收敛任务终态。
func SettleFromProcessExit(task *Task, stage string, exitCode *int, cancelled, timedOut bool, errMsg string) (status string, result string, message string) {
	if cancelled {
		return "cancelled", "failed", errMsg
	}
	if timedOut {
		return "timeout", "error", errMsg
	}
	if stage == "git" || stage == "setup" {
		return "error", "error", errMsg
	}
	if exitCode != nil && *exitCode == 0 {
		if task.FrameworkSnapshot.Capabilities.CaseResults && (task.FailedCases > 0 || task.ErrorCases > 0) {
			return "completed", "failed", errMsg
		}
		return "completed", "passed", ""
	}
	return "failed", "failed", errMsg
}

// EvaluateBatchWatchdog 评估服务端三层无进展看门狗（对应老 markrunner/xrun/worker/batch_runner.py）：
// 1. 整批硬超时；
// 2. 用例切换卡死（已有终态用例、无 running、仍有 pending，如 pytest-timeout 的 timer.join() 死锁）；
// 3. 运行中单用例无进展卡死（或首个用例迟迟未推进）。
func EvaluateBatchWatchdog(now time.Time, batchCases []CaseResult, limits BatchWatchdogLimits) (triggered bool, reason string, message string) {
	if len(batchCases) == 0 {
		return false, "", ""
	}
	if limits.ActiveCaseStall <= 0 && limits.BetweenCasesStall <= 0 && limits.BatchHardLimit <= 0 {
		return false, "", ""
	}

	var batchStartedAt time.Time
	var lastProgressAt time.Time
	var runningCase *CaseResult
	var pendingCase *CaseResult
	hasTerminal := false

	for i := range batchCases {
		c := &batchCases[i]
		if c.LeaseClaimedAt != nil && (batchStartedAt.IsZero() || c.LeaseClaimedAt.Before(batchStartedAt)) {
			batchStartedAt = *c.LeaseClaimedAt
		}
		if c.Status != "pending" && c.UpdatedAt.After(lastProgressAt) {
			lastProgressAt = c.UpdatedAt
		}
		if c.Status == "running" && runningCase == nil {
			runningCase = c
		} else if c.Status == "pending" && pendingCase == nil {
			pendingCase = c
		} else if CaseStatusRank(c.Status) >= 2 {
			hasTerminal = true
		}
	}

	if batchStartedAt.IsZero() {
		batchStartedAt = now
	}
	if lastProgressAt.IsZero() || lastProgressAt.Before(batchStartedAt) {
		lastProgressAt = batchStartedAt
	}

	// 全部用例已终态则无需看门狗干预
	if runningCase == nil && pendingCase == nil {
		return false, "", ""
	}

	stalledFor := now.Sub(lastProgressAt)
	totalElapsed := now.Sub(batchStartedAt)

	if limits.BatchHardLimit > 0 && totalElapsed >= limits.BatchHardLimit {
		target := firstNonNilCase(runningCase, pendingCase, &batchCases[0])
		return true, "batch_hard_timeout", fmt.Sprintf(
			"批次执行总超时（%s），总耗时已达 %ds（上限 %ds），强制终止测试进程树",
			target.CaseKey, int(totalElapsed.Seconds()), int(limits.BatchHardLimit.Seconds()),
		)
	}

	if limits.BetweenCasesStall > 0 && runningCase == nil && hasTerminal && pendingCase != nil && stalledFor >= limits.BetweenCasesStall {
		return true, "worker_between_cases_timeout", fmt.Sprintf(
			"用例切换卡死（下一条: %s），无进展已达 %ds（看门狗上限 %ds），强制终止测试进程树",
			pendingCase.CaseKey, int(stalledFor.Seconds()), int(limits.BetweenCasesStall.Seconds()),
		)
	}

	if limits.ActiveCaseStall > 0 && stalledFor >= limits.ActiveCaseStall {
		target := firstNonNilCase(runningCase, pendingCase, &batchCases[0])
		return true, "worker_watchdog_timeout", fmt.Sprintf(
			"用例执行超时（%s），无进展已达 %ds（看门狗上限 %ds），强制终止测试进程树",
			target.CaseKey, int(stalledFor.Seconds()), int(limits.ActiveCaseStall.Seconds()),
		)
	}

	return false, "", ""
}

// SplitBatchForSettle 按老 markrunner/xrun/worker/recovery.py 的精准定责规则拆分批次用例：
// - completed: 已终态，保持不动；
// - blameError: 正在 running 的崩溃/超时罪魁祸首（若 running 回调丢失且非切换卡死，仅取首条 pending 防止无限死循环）；
// - requeuePending: 尚未开始的无辜 pending 用例，无损归还回队列续跑。
func SplitBatchForSettle(batchCases []CaseResult, errorType string) (completed []CaseResult, blameError []CaseResult, requeuePending []CaseResult) {
	var running []CaseResult
	var pending []CaseResult
	for _, c := range batchCases {
		switch {
		case CaseStatusRank(c.Status) >= 2:
			completed = append(completed, c)
		case c.Status == "running":
			running = append(running, c)
		default:
			pending = append(pending, c)
		}
	}

	blameError = append(blameError, running...)
	// 用例切换卡死看门狗触发且本批已有用例完成（如上条 PASSED 后卡在 timer.join()）时，
	// 后续 pending 用例从未开始，绝不误伤，全部无损续跑。
	skipPendingBlame := errorType == "worker_between_cases_timeout" && len(completed) > 0
	if len(blameError) == 0 && len(pending) > 0 && !skipPendingBlame {
		blameError = append(blameError, pending[0])
		pending = pending[1:]
	}
	requeuePending = pending
	return completed, blameError, requeuePending
}

func firstNonNilCase(candidates ...*CaseResult) *CaseResult {
	for _, c := range candidates {
		if c != nil {
			return c
		}
	}
	return &CaseResult{CaseKey: "unknown"}
}
