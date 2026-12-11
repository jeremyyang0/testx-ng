package service

import (
	"context"
	"testing"

	"testx/internal/domain"
	"testx/internal/store/memory"
)

func TestTaskAndTemplateHooksDispatchPayload(t *testing.T) {
	ctx := context.Background()
	repo := memory.New()
	tokens := NewTokenService(repo)
	fwSvc := NewFrameworkService(repo)
	bridge := NewBridgeService(repo, tokens)
	tplSvc := NewTemplateService(repo, bridge, nil)

	fw, err := fwSvc.Register(ctx, domain.Framework{
		Name:        "markrunner",
		DisplayName: "MarkRunner",
		IsActive:    true,
		Capabilities: domain.FrameworkCapabilities{
			CaseResults:          true,
			CaseRetry:            true,
			CaseQueueDistributed: true,
			ShardArtifacts:       true,
			ReportLink:           true,
		},
		ExecutionSpec: domain.ExecutionSpec{
			Env: map[string]string{"GLOBAL_VAR": "1"},
			Commands: domain.StageCommands{
				Collect:   domain.OSCommandSet{Default: "markrunner run --testx-collect"},
				Run:       domain.OSCommandSet{Default: "markrunner run --testx-allure-shard"},
				Aggregate: domain.OSCommandSet{Default: "pytest-testx-aggregate-allure"},
			},
		},
	})
	if err != nil {
		t.Fatalf("register framework: %v", err)
	}

	proj, err := bridge.CreateProject(ctx, domain.Project{
		Name:               "核心交易回归",
		FrameworkName:      fw.Name,
		SupportDistributed: true,
	})
	if err != nil {
		t.Fatalf("create project: %v", err)
	}

	// 1. 创建带多行任务前/任务后脚本与阶段环境变量的执行模板
	tpl, err := tplSvc.Create(ctx, domain.TaskTemplate{
		Name:           "晚间回归模板",
		ProjectID:      proj.ID,
		Branch:         "release/1.0",
		Parallelism:    1,
		Params:         map[string]any{"env_name": "staging"},
		SetupScript:    "echo line1-{{params.env_name}}\necho branch={{project_branch}}",
		SetupEnv:       map[string]string{"HOOK_ENV": "setup-{{params.env_name}}"},
		TeardownScript: "echo clean1\necho clean2-{{params.env_name}}",
		TeardownEnv:    map[string]string{"CLEAN_MODE": "strict"},
	})
	if err != nil {
		t.Fatalf("create template: %v", err)
	}

	// 2. 通过模板触发任务并验证继承
	task, err := tplSvc.RunTemplate(ctx, tpl.ID, "模板触发任务")
	if err != nil {
		t.Fatalf("run template: %v", err)
	}
	if task.SetupScript != tpl.SetupScript || task.TeardownScript != tpl.TeardownScript {
		t.Fatalf("task did not inherit scripts: setup=%q teardown=%q", task.SetupScript, task.TeardownScript)
	}
	if task.SetupEnv["HOOK_ENV"] != "setup-{{params.env_name}}" || task.TeardownEnv["CLEAN_MODE"] != "strict" {
		t.Fatalf("task did not inherit stage envs: setup=%v teardown=%v", task.SetupEnv, task.TeardownEnv)
	}

	// 3. 验证执行节点（execute/standalone）下发渲染后的多行任务级 setup / teardown 与阶段环境变量
	execCmds, err := ResolveExecutionCommands(fw, proj, "execute", "Windows", task.Params, task.RetryTargets, task.Branch)
	if err != nil {
		t.Fatalf("resolve execute commands: %v", err)
	}
	execPayload := buildBridgeExecutionPayload(task, proj, "alloc-exec", "worker", "execute", "batch_worker", execCmds, execCmds.CollectCommand, "http://testx.local", "tok-1")
	if got := execPayload["setup_command"]; got != "echo line1-staging\necho branch=release/1.0" {
		t.Fatalf("unexpected execute setup_command: %#v", got)
	}
	if got := execPayload["teardown_command"]; got != "echo clean1\necho clean2-staging" {
		t.Fatalf("unexpected execute teardown_command: %#v", got)
	}
	if sEnv, _ := execPayload["setup_env"].(map[string]string); sEnv["HOOK_ENV"] != "setup-staging" {
		t.Fatalf("unexpected execute setup_env: %#v", execPayload["setup_env"])
	}
	if tEnv, _ := execPayload["teardown_env"].(map[string]string); tEnv["CLEAN_MODE"] != "strict" {
		t.Fatalf("unexpected execute teardown_env: %#v", execPayload["teardown_env"])
	}

	// 4. 验证聚合节点（aggregate）不会重复执行任务级 setup_script / teardown_script
	aggCmds, err := ResolveExecutionCommands(fw, proj, "aggregate", "Windows", task.Params, task.RetryTargets, task.Branch)
	if err != nil {
		t.Fatalf("resolve aggregate commands: %v", err)
	}
	aggPayload := buildBridgeExecutionPayload(task, proj, "alloc-agg", "aggregator", "aggregate", "oneshot", aggCmds, "", "http://testx.local", "tok-2")
	if aggPayload["setup_command"] != nil || aggPayload["teardown_command"] != nil {
		t.Fatalf("aggregate stage should not run task hooks: setup=%#v teardown=%#v", aggPayload["setup_command"], aggPayload["teardown_command"])
	}

	// 5. 验证重跑任务同样继承源任务的 setup / teardown 脚本与环境变量
	retryTask, err := bridge.RetryCases(ctx, task.ID, []string{"tests/test_a.py::test_1"})
	if err != nil {
		t.Fatalf("retry cases: %v", err)
	}
	if retryTask.SetupScript != task.SetupScript || retryTask.TeardownScript != task.TeardownScript {
		t.Fatalf("retry task lost hooks: setup=%q teardown=%q", retryTask.SetupScript, retryTask.TeardownScript)
	}
	if retryTask.SetupEnv["HOOK_ENV"] != "setup-{{params.env_name}}" || retryTask.TeardownEnv["CLEAN_MODE"] != "strict" {
		t.Fatalf("retry task lost hook envs: setup=%v teardown=%v", retryTask.SetupEnv, retryTask.TeardownEnv)
	}
}
