package service

import (
	"context"
	"errors"

	"testx/internal/domain"
	"testx/internal/store"
)

// DefaultFrameworkSeeds 返回系统启动时按名称幂等初始化的标准测试框架清单（MarkRunner 与 Pytest）。
func DefaultFrameworkSeeds() []domain.Framework {
	return []domain.Framework{
		{
			Name:        "markrunner",
			DisplayName: "MarkRunner",
			Description: "基于 MarkRunner + pytest-testx 的分布式 Allure 测试框架",
			IsActive:    true,
			Capabilities: domain.FrameworkCapabilities{
				CaseResults:          true,
				CaseRetry:            true,
				ReportLink:           true,
				CaseQueueDistributed: true,
				ShardArtifacts:       true,
			},
			ExecutionSpec: domain.ExecutionSpec{
				Shell:   "auto",
				Workdir: ".",
				Env:     map[string]string{"PYTHONUNBUFFERED": "1"},
				Commands: domain.StageCommands{
					Collect: domain.OSCommandSet{
						Default: "markrunner run --no-report --ignore-job-start --testx-collect {{cli_args}}",
					},
					Run: domain.OSCommandSet{
						Default: "markrunner run --no-report --no-clean-alluredir --testx-allure-shard {{cli_args}}",
						Env:     map[string]string{"TESTX_ENABLE_SHARDS": "1"},
					},
					Aggregate: domain.OSCommandSet{
						Default: "pytest-testx-aggregate-allure",
						Env: map[string]string{
							"TESTX_REPORT_BACKEND":        "hosted",
							"TESTX_REPORT_TYPE":           "allure",
							"TESTX_ALLURE_SERVER_URL":     "",
							"TESTX_ALLURE_SERVER_VERSION": "3",
						},
					},
				},
			},
			Params: []domain.ParamSpec{
				{Key: "-k", Label: "关键字", Description: "按用例名称关键词筛选，支持 and/or/not 逻辑表达式", FieldType: "string", ApplyStage: "both", ClearOnRetry: true, SortOrder: 1},
				{Key: "-p", Label: "用例路径", Description: "指定用例文件或目录路径", FieldType: "string", ApplyStage: "both", ClearOnRetry: true, SortOrder: 2},
				{Key: "-m", Label: "用例标签", Description: "按标签表达式筛选用例，支持 and/or/not", FieldType: "string", ApplyStage: "both", ClearOnRetry: true, SortOrder: 3},
				{Key: "-w", Label: "工作目录", Description: "覆盖框架内部工作目录（默认使用项目目录）", FieldType: "string", ApplyStage: "both", SortOrder: 4},
				{Key: "--reruns", Label: "失败重跑次数", Description: "单条用例失败时的框架级自动重跑次数", FieldType: "int", ApplyStage: "run", DefaultValue: 0, SortOrder: 5},
				{Key: "--timeout", Label: "单用例超时(秒)", Description: "单条用例执行超时上限", FieldType: "int", ApplyStage: "run", DefaultValue: 300, SortOrder: 6},
				{Key: "-n", Label: "本地多进程", Description: "单机多核并行数（如 auto 或具体数字）", FieldType: "string", ApplyStage: "run", SortOrder: 7},
				{Key: "--job-start", Label: "会话前钩子", Description: "MarkRunner 会话级前置命令，与平台任务级 Setup 独立", FieldType: "string", ApplyStage: "run", SortOrder: 8},
				{Key: "--job-end", Label: "会话后钩子", Description: "MarkRunner 会话级后置命令，与平台任务级 Teardown 独立", FieldType: "string", ApplyStage: "run", SortOrder: 9},
				{Key: "--record-failed-num", Label: "录屏起始次", Description: "从第几次重跑开始录制失败视频", FieldType: "int", ApplyStage: "run", SortOrder: 10},
				{Key: "--cmd-only", Label: "仅执行命令", Description: "仅执行指定命令驱动模式", FieldType: "string", ApplyStage: "run", ClearOnRetry: true, SortOrder: 11},
				{Key: "--zentao-testtask-id", Label: "禅道测试单 ID", Description: "关联禅道测试单 ID 用于用例结果回填", FieldType: "string", ApplyStage: "run", ClearOnRetry: true, SortOrder: 12},
				{Key: "--backfill-mode", Label: "测试单回填模式", Description: "禅道结果回填策略", FieldType: "select", ApplyStage: "run", Options: []any{"passed-only", "failed-only", "all"}, SortOrder: 13},
				{Key: "--force-backfill", Label: "强制覆盖回填", Description: "强制覆盖测试单已有用例结果", FieldType: "boolean", ApplyStage: "run", DefaultValue: false, SortOrder: 14},
			},
		},
		{
			Name:        "pytest",
			DisplayName: "Pytest",
			Description: "标准 Pytest + pytest-testx 分布式测试框架",
			IsActive:    true,
			Capabilities: domain.FrameworkCapabilities{
				CaseResults:          true,
				CaseRetry:            true,
				ReportLink:           true,
				CaseQueueDistributed: true,
				ShardArtifacts:       true,
			},
			ExecutionSpec: domain.ExecutionSpec{
				Shell:   "auto",
				Workdir: ".",
				Env:     map[string]string{"PYTHONUNBUFFERED": "1"},
				Commands: domain.StageCommands{
					Collect: domain.OSCommandSet{
						Default: "pytest --collect-only --testx-collect {{cli_args}}",
					},
					Run: domain.OSCommandSet{
						Default: "pytest --alluredir=.testx-allure-shard --testx-allure-shard {{cli_args}}",
						Env:     map[string]string{"TESTX_ENABLE_SHARDS": "1"},
					},
					Aggregate: domain.OSCommandSet{
						Default: "pytest-testx-aggregate-allure",
						Env: map[string]string{
							"TESTX_REPORT_BACKEND": "hosted",
							"TESTX_REPORT_TYPE":    "allure",
						},
					},
				},
			},
			Params: []domain.ParamSpec{
				{Key: "-k", Label: "关键字", Description: "按用例名称表达式筛选（pytest -k）", FieldType: "string", ApplyStage: "both", ClearOnRetry: true, SortOrder: 1},
				{Key: "-m", Label: "标记表达式", Description: "按 pytest mark 标签表达式筛选（pytest -m）", FieldType: "string", ApplyStage: "both", ClearOnRetry: true, SortOrder: 2},
				{Key: "--maxfail", Label: "最大失败数", Description: "累计失败达到指定条数后立即中止", FieldType: "int", ApplyStage: "run", SortOrder: 3},
				{Key: "--reruns", Label: "失败重跑次数", Description: "依赖 pytest-rerunfailures 插件的重跑次数", FieldType: "int", ApplyStage: "run", DefaultValue: 0, SortOrder: 4},
				{Key: "--tb", Label: "回溯输出风格", Description: "失败堆栈打印格式", FieldType: "select", ApplyStage: "run", DefaultValue: "short", Options: []any{"auto", "long", "short", "line", "native", "no"}, SortOrder: 5},
				{Key: "-v", Label: "详细输出", Description: "开启 pytest verbose 详细日志", FieldType: "boolean", ApplyStage: "run", DefaultValue: false, SortOrder: 6},
				{Key: "-s", Label: "关闭输出捕获", Description: "实时打印用例标准输出", FieldType: "boolean", ApplyStage: "run", DefaultValue: false, SortOrder: 7},
			},
		},
	}
}

// EnsureDefaultFrameworks 按名称幂等初始化默认 MarkRunner 与 Pytest 框架（已存在则跳过，绝不覆盖用户配置）。
func (s *FrameworkService) EnsureDefaultFrameworks(ctx context.Context) (int, error) {
	created := 0
	for _, fw := range DefaultFrameworkSeeds() {
		if _, err := s.repo.GetFramework(ctx, fw.Name); err == nil {
			continue
		} else if !errors.Is(err, store.ErrNotFound) {
			return created, err
		}
		if _, err := s.Register(ctx, fw); err != nil {
			return created, err
		}
		created++
	}
	return created, nil
}
