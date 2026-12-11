package service

import (
	"context"
	"strings"
	"testing"
	"time"

	"testx/internal/domain"
	"testx/internal/store/memory"
)

func TestCLIParamAssemblyClearOnRetryAndDefaultSeeds(t *testing.T) {
	ctx := context.Background()
	repo := memory.New()
	tokens := NewTokenService(repo)
	fwSvc := NewFrameworkService(repo)
	bridge := NewBridgeService(repo, tokens)
	tplSvc := NewTemplateService(repo, bridge, nil)

	// 1. 首次启动自动初始化 markrunner 与 pytest，重复调用幂等不覆盖
	seeded, err := fwSvc.EnsureDefaultFrameworks(ctx)
	if err != nil || seeded != 2 {
		t.Fatalf("expected 2 seeded frameworks, got %d err=%v", seeded, err)
	}
	seededAgain, err := fwSvc.EnsureDefaultFrameworks(ctx)
	if err != nil || seededAgain != 0 {
		t.Fatalf("expected idempotent 0 on second seed, got %d err=%v", seededAgain, err)
	}

	mr, err := fwSvc.Get(ctx, "markrunner")
	if err != nil {
		t.Fatalf("get markrunner: %v", err)
	}

	// 2. 验证按适用阶段（collect vs run）与排序拼装 CLI 参数 + OS 安全转义 + extra_cli_args
	proj, err := bridge.CreateProject(ctx, domain.Project{
		Name:               "cli-demo",
		FrameworkName:      mr.Name,
		SupportDistributed: true,
	})
	if err != nil {
		t.Fatalf("create project: %v", err)
	}

	params := map[string]any{
		"-k":               "smoke and not slow",
		"-p":               "tests/order",
		"--reruns":         2,
		"--job-start":      "echo hello world",
		"--force-backfill": true,
	}

	winCmds, err := ResolveExecutionCommandsWithExtra(mr, proj, "run", "Windows", params, nil, "main", "--tb=short")
	if err != nil {
		t.Fatalf("resolve windows cmds: %v", err)
	}
	// collect 仅包含 apply_stage in (collect, both) 的 -k 与 -p，不包含 --reruns / --job-start / --force-backfill / extra_cli_args
	if !strings.Contains(winCmds.CollectCommand, `-k "smoke and not slow" -p tests/order`) {
		t.Fatalf("unexpected win collect command: %s", winCmds.CollectCommand)
	}
	if strings.Contains(winCmds.CollectCommand, "--reruns") || strings.Contains(winCmds.CollectCommand, "--tb=short") {
		t.Fatalf("collect command should not contain run-only flags: %s", winCmds.CollectCommand)
	}
	// run 包含 both + run + boolean 标志 + extra_cli_args，并注入 TESTX_CLI_ARGS
	for _, token := range []string{
		`-k "smoke and not slow"`,
		`-p tests/order`,
		`--reruns 2`,
		`--job-start "echo hello world"`,
		`--force-backfill`,
		`--tb=short`,
	} {
		if !strings.Contains(winCmds.RunCommand, token) {
			t.Fatalf("missing %q in win run command: %s", token, winCmds.RunCommand)
		}
	}
	if winCmds.RunEnv["TESTX_CLI_ARGS"] == "" || winCmds.CollectEnv["TESTX_CLI_ARGS"] == "" {
		t.Fatalf("expected TESTX_CLI_ARGS env injected, run=%v collect=%v", winCmds.RunEnv, winCmds.CollectEnv)
	}

	// Linux 单引号安全转义
	linuxCmds, err := ResolveExecutionCommandsWithExtra(mr, proj, "run", "Ubuntu", params, nil, "main", "")
	if err != nil {
		t.Fatalf("resolve linux cmds: %v", err)
	}
	if !strings.Contains(linuxCmds.RunCommand, `-k 'smoke and not slow'`) {
		t.Fatalf("expected POSIX single-quoted arg on Linux: %s", linuxCmds.RunCommand)
	}

	// 单行无占位符命令自动追加 cli_args；多行无占位符命令不盲目追加
	autoFW := mr
	autoFW.ExecutionSpec.Commands.Run.Default = "markrunner run --no-report"
	autoCmds, err := ResolveExecutionCommandsWithExtra(autoFW, proj, "run", "Linux", map[string]any{"-p": "tests/a.py"}, nil, "main", "-x")
	if err != nil || autoCmds.RunCommand != "markrunner run --no-report -p tests/a.py -x" {
		t.Fatalf("unexpected auto-append run command: %q err=%v", autoCmds.RunCommand, err)
	}
	mlFW := mr
	mlFW.ExecutionSpec.Commands.Run.Default = "echo step1\nmarkrunner run --no-report"
	mlCmds, err := ResolveExecutionCommandsWithExtra(mlFW, proj, "run", "Linux", map[string]any{"-p": "tests/a.py"}, nil, "main", "-x")
	if err != nil || mlCmds.RunCommand != "echo step1\nmarkrunner run --no-report" {
		t.Fatalf("multiline script without {{cli_args}} should not auto-append: %q err=%v", mlCmds.RunCommand, err)
	}

	// 3. 验证行内 clear_on_retry 复选框在重跑时自动清空 -k / -p，但保留 --reruns / --job-start
	srcTask, err := bridge.CreateTask(ctx, CreateTaskInput{
		Name:                 "原始任务",
		ProjectID:            proj.ID,
		Params:               params,
		PreferredMachineCode: "win-01",
		ExtraCLIArgs:         "--tb=short",
	})
	if err != nil {
		t.Fatalf("create source task: %v", err)
	}
	retryTask, err := bridge.RetryCases(ctx, srcTask.ID, []string{"tests/order/test_a.py::test_1"})
	if err != nil {
		t.Fatalf("retry cases: %v", err)
	}
	if _, exists := retryTask.Params["-k"]; exists {
		t.Fatalf("expected -k cleared on retry: %v", retryTask.Params)
	}
	if _, exists := retryTask.Params["-p"]; exists {
		t.Fatalf("expected -p cleared on retry: %v", retryTask.Params)
	}
	if retryTask.Params["--reruns"] != 2 || retryTask.Params["--job-start"] != "echo hello world" {
		t.Fatalf("expected non-clearable params preserved: %v", retryTask.Params)
	}
	if retryTask.PreferredMachineCode != "win-01" || retryTask.ExtraCLIArgs != "--tb=short" {
		t.Fatalf("retry task did not preserve preferred_machine_code / extra_cli_args: %+v", retryTask)
	}

	// 4. 验证模板 interval / cron 定时计算、覆盖名/描述触发与历史任务查询
	tpl, err := tplSvc.Create(ctx, domain.TaskTemplate{
		Name:                 "每30分钟回归",
		Description:          "默认模板描述",
		ProjectID:            proj.ID,
		Parallelism:          1,
		PreferredMachineCode: "win-01",
		TargetOSTypes:        []string{"Win10"},
		RequireScreen:        true,
		Params:               map[string]any{"-m": "smoke"},
		ExtraCLIArgs:         "-x",
		ScheduleType:         "interval",
		IntervalMinutes:      30,
		CronEnabled:          true,
	})
	if err != nil {
		t.Fatalf("create interval template: %v", err)
	}
	if tpl.NextRunAt == nil || tpl.ScheduleType != "interval" {
		t.Fatalf("expected computed NextRunAt for interval template: %+v", tpl)
	}

	triggeredTask, err := tplSvc.RunTemplateWithOptions(ctx, tpl.ID, "手动覆盖任务名", "覆盖描述")
	if err != nil {
		t.Fatalf("run template with options: %v", err)
	}
	if triggeredTask.Name != "手动覆盖任务名" || triggeredTask.Description != "覆盖描述" || triggeredTask.TemplateID != tpl.ID {
		t.Fatalf("unexpected triggered task: %+v", triggeredTask)
	}
	if triggeredTask.Params["require_screen"] != true || triggeredTask.ExtraCLIArgs != "-x" {
		t.Fatalf("template run lost require_screen or extra_cli_args: %+v", triggeredTask)
	}

	history, err := tplSvc.ListTasks(ctx, tpl.ID)
	if err != nil || len(history) != 1 || history[0].ID != triggeredTask.ID {
		t.Fatalf("expected 1 template history task, got %+v err=%v", history, err)
	}

	// 推进 31 分钟后 TickCron 应自动触发固定间隔模板
	fired := tplSvc.TickCron(ctx, time.Now().Add(31*time.Minute))
	if fired != 1 {
		t.Fatalf("expected interval template to fire once after 31m, fired=%d", fired)
	}
	historyAfter, _ := tplSvc.ListTasks(ctx, tpl.ID)
	if len(historyAfter) != 2 {
		t.Fatalf("expected 2 history tasks after interval tick, got %d", len(historyAfter))
	}
}
