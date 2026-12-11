package service

import (
	"context"
	"errors"
	"fmt"
	"regexp"
	"sort"
	"strings"

	"testx/internal/domain"
	"testx/internal/store"
)

var templatePlaceholderPattern = regexp.MustCompile(`\{\{\s*([a-zA-Z0-9_.-]+)\s*\}\}`)

// FrameworkService 管理框架中心注册、能力校验以及跨 OS 命令配方合并与渲染。
type FrameworkService struct {
	repo store.Store
}

func NewFrameworkService(repo store.Store) *FrameworkService {
	return &FrameworkService{repo: repo}
}

func (s *FrameworkService) Register(ctx context.Context, fw domain.Framework) (domain.Framework, error) {
	fw.Params = normalizeFrameworkParams(fw.Params)
	if err := validateFramework(fw); err != nil {
		return domain.Framework{}, err
	}
	return s.repo.CreateFramework(ctx, fw)
}

func (s *FrameworkService) Update(ctx context.Context, fw domain.Framework) (domain.Framework, error) {
	fw.Params = normalizeFrameworkParams(fw.Params)
	if err := validateFramework(fw); err != nil {
		return domain.Framework{}, err
	}
	return s.repo.UpdateFramework(ctx, fw)
}

func (s *FrameworkService) AddParam(ctx context.Context, frameworkName string, param domain.ParamSpec) (domain.Framework, error) {
	param.Key = strings.TrimSpace(param.Key)
	param.Label = strings.TrimSpace(param.Label)
	if err := domain.ValidateParamSpec(param); err != nil {
		return domain.Framework{}, err
	}
	fw, err := s.repo.GetFramework(ctx, frameworkName)
	if err != nil {
		return domain.Framework{}, err
	}
	for _, existing := range fw.Params {
		if existing.Key == param.Key {
			return domain.Framework{}, store.ErrConflict
		}
	}
	fw.Params = normalizeFrameworkParams(append(fw.Params, param))
	return s.repo.UpdateFramework(ctx, fw)
}

func (s *FrameworkService) UpdateParam(ctx context.Context, frameworkName, key string, param domain.ParamSpec) (domain.Framework, error) {
	param.Key = strings.TrimSpace(key)
	param.Label = strings.TrimSpace(param.Label)
	if err := domain.ValidateParamSpec(param); err != nil {
		return domain.Framework{}, err
	}
	fw, err := s.repo.GetFramework(ctx, frameworkName)
	if err != nil {
		return domain.Framework{}, err
	}
	found := false
	for i := range fw.Params {
		if fw.Params[i].Key == param.Key {
			fw.Params[i] = param
			found = true
			break
		}
	}
	if !found {
		return domain.Framework{}, store.ErrNotFound
	}
	fw.Params = normalizeFrameworkParams(fw.Params)
	return s.repo.UpdateFramework(ctx, fw)
}

func (s *FrameworkService) DeleteParam(ctx context.Context, frameworkName, key string) (domain.Framework, error) {
	key = strings.TrimSpace(key)
	fw, err := s.repo.GetFramework(ctx, frameworkName)
	if err != nil {
		return domain.Framework{}, err
	}
	kept := make([]domain.ParamSpec, 0, len(fw.Params))
	found := false
	for _, existing := range fw.Params {
		if existing.Key == key {
			found = true
			continue
		}
		kept = append(kept, existing)
	}
	if !found {
		return domain.Framework{}, store.ErrNotFound
	}
	fw.Params = normalizeFrameworkParams(kept)
	return s.repo.UpdateFramework(ctx, fw)
}

func normalizeFrameworkParams(params []domain.ParamSpec) []domain.ParamSpec {
	if len(params) == 0 {
		return nil
	}
	out := make([]domain.ParamSpec, len(params))
	copy(out, params)
	for i := range out {
		out[i].Key = strings.TrimSpace(out[i].Key)
		out[i].Label = strings.TrimSpace(out[i].Label)
		out[i].Description = strings.TrimSpace(out[i].Description)
		stage := strings.TrimSpace(strings.ToLower(out[i].ApplyStage))
		if stage == "" {
			stage = "run"
		}
		out[i].ApplyStage = stage
	}
	sort.SliceStable(out, func(i, j int) bool {
		if out[i].SortOrder != out[j].SortOrder {
			return out[i].SortOrder < out[j].SortOrder
		}
		return out[i].Key < out[j].Key
	})
	return out
}

func (s *FrameworkService) Get(ctx context.Context, name string) (domain.Framework, error) {
	return s.repo.GetFramework(ctx, name)
}

func (s *FrameworkService) List(ctx context.Context) ([]domain.Framework, error) {
	return s.repo.ListFrameworks(ctx)
}

func (s *FrameworkService) Delete(ctx context.Context, name string) error {
	return s.repo.DeleteFramework(ctx, name)
}

func validateFramework(fw domain.Framework) error {
	if strings.TrimSpace(fw.Name) == "" {
		return errors.New("框架标识 name 不能为空")
	}
	if strings.TrimSpace(fw.DisplayName) == "" {
		return errors.New("框架展示名称 display_name 不能为空")
	}
	if err := fw.Capabilities.Validate(); err != nil {
		return err
	}
	if fw.ExecutionSpec.Commands.Run.IsEmpty() && !fw.Capabilities.CustomCoordinator {
		return errors.New("必须配置 commands.run 核心执行命令")
	}
	if fw.Capabilities.CaseQueueDistributed && fw.ExecutionSpec.Commands.Collect.IsEmpty() {
		return errors.New("开启 case_queue_distributed 能力必须配置 commands.collect 用例收集命令")
	}
	if fw.Capabilities.CustomCoordinator {
		if fw.ExecutionSpec.Commands.Master.IsEmpty() || fw.ExecutionSpec.Commands.Worker.IsEmpty() {
			return errors.New("开启 custom_coordinator 能力必须同时配置 commands.master 与 commands.worker 命令")
		}
	}
	seenParamKeys := make(map[string]struct{}, len(fw.Params))
	for _, p := range fw.Params {
		if err := domain.ValidateParamSpec(p); err != nil {
			return err
		}
		if _, dup := seenParamKeys[p.Key]; dup {
			return fmt.Errorf("框架参数键重复: %s", p.Key)
		}
		seenParamKeys[p.Key] = struct{}{}
	}
	return nil
}

// ResolvedCommands 表示按项目覆写与目标机器 OS 合并渲染后的最终执行命令及各阶段环境变量。
type ResolvedCommands struct {
	Shell                 string
	SetupShell            string
	CollectShell          string
	RunShell              string
	TeardownShell         string
	Workdir               string
	Env                   map[string]string
	SetupEnv              map[string]string
	CollectEnv            map[string]string
	RunEnv                map[string]string
	TeardownEnv           map[string]string
	GracefulCancelTimeout int
	BatchMode             string
	BatchConfig           domain.BatchWorkerConfig
	SetupCommand          string
	CollectCommand        string
	RunCommand            string
	TeardownCommand       string
	CollectCLIArgs        string
	RunCLIArgs            string
}

// ResolveExecutionCommands 合并框架默认配方与项目级覆写，按阶段/角色与目标机器 OS 解析命令。
func ResolveExecutionCommands(
	fw domain.Framework,
	project domain.Project,
	stage string,
	targetOSType string,
	params map[string]any,
	retryTargets []domain.RetryTarget,
	branch string,
) (ResolvedCommands, error) {
	return ResolveExecutionCommandsWithExtra(fw, project, stage, targetOSType, params, retryTargets, branch, "")
}

// ResolveExecutionCommandsWithExtra 支持注入任务级附加命令行参数（extraCLIArgs），按参数表适用阶段自动拼装 {{cli_args}}。
func ResolveExecutionCommandsWithExtra(
	fw domain.Framework,
	project domain.Project,
	stage string,
	targetOSType string,
	params map[string]any,
	retryTargets []domain.RetryTarget,
	branch string,
	extraCLIArgs string,
) (ResolvedCommands, error) {
	spec := fw.ExecutionSpec.MergeWith(project.ExecutionSpecOverride)

	var primarySet domain.OSCommandSet
	switch stage {
	case "standalone", "run", "execute":
		primarySet = spec.Commands.Run
	case "collect":
		primarySet = spec.Commands.Collect
	case "aggregate":
		primarySet = spec.Commands.Aggregate
	case "master":
		primarySet = spec.Commands.Master
	case "worker":
		if fw.Capabilities.CustomCoordinator && !spec.Commands.Worker.IsEmpty() {
			primarySet = spec.Commands.Worker
		} else {
			primarySet = spec.Commands.Run
		}
	default:
		return ResolvedCommands{}, fmt.Errorf("未知执行阶段或角色: %s", stage)
	}

	baseShell := domain.NormalizeShell(spec.Shell)
	if baseShell == "" {
		baseShell = "auto"
	}

	rawRun, runShell := primarySet.ResolveWithShell(targetOSType, baseShell)
	if rawRun == "" {
		return ResolvedCommands{}, fmt.Errorf("框架 %s 未配置阶段 %s 在系统 %s 下的命令", fw.Name, stage, targetOSType)
	}

	rawSetup, setupShell := spec.Setup.ResolveWithShell(targetOSType, baseShell)
	rawTeardown, teardownShell := spec.Teardown.ResolveWithShell(targetOSType, baseShell)
	rawCollect, collectShell := spec.Commands.Collect.ResolveWithShell(targetOSType, baseShell)

	collectCLIArgs := BuildStageCLIArgs(fw.Params, params, "collect", targetOSType, "")
	runCLIArgs := BuildStageCLIArgs(fw.Params, params, stage, targetOSType, extraCLIArgs)

	globalEnv := renderEnvMap(spec.Env, params, retryTargets, branch)
	setupEnv := renderEnvMap(spec.Setup.Env, params, retryTargets, branch)
	collectEnv := renderEnvMap(spec.Commands.Collect.Env, params, retryTargets, branch)
	runEnv := renderEnvMap(primarySet.Env, params, retryTargets, branch)
	teardownEnv := renderEnvMap(spec.Teardown.Env, params, retryTargets, branch)

	if collectCLIArgs != "" {
		if collectEnv == nil {
			collectEnv = map[string]string{}
		}
		collectEnv["TESTX_CLI_ARGS"] = collectCLIArgs
	}
	if runCLIArgs != "" {
		if runEnv == nil {
			runEnv = map[string]string{}
		}
		runEnv["TESTX_CLI_ARGS"] = runCLIArgs
	}

	workdir := strings.TrimSpace(spec.Workdir)
	if workdir == "" {
		workdir = "."
	}
	grace := spec.GracefulCancelTimeout
	if grace <= 0 {
		grace = 15
	}
	batchMode := strings.TrimSpace(spec.BatchMode)
	if batchMode == "" {
		if fw.Capabilities.CaseQueueDistributed {
			batchMode = "agent_loop"
		} else {
			batchMode = "oneshot"
		}
	}

	return ResolvedCommands{
		Shell:                 baseShell,
		SetupShell:            setupShell,
		CollectShell:          collectShell,
		RunShell:              runShell,
		TeardownShell:         teardownShell,
		Workdir:               workdir,
		Env:                   globalEnv,
		SetupEnv:              setupEnv,
		CollectEnv:            collectEnv,
		RunEnv:                runEnv,
		TeardownEnv:           teardownEnv,
		GracefulCancelTimeout: grace,
		BatchMode:             batchMode,
		BatchConfig:           spec.BatchConfig,
		SetupCommand:          renderCommandTemplate(rawSetup, params, retryTargets, branch),
		CollectCommand:        renderStageCommandTemplate(rawCollect, collectCLIArgs, params, retryTargets, branch),
		RunCommand:            renderStageCommandTemplate(rawRun, runCLIArgs, params, retryTargets, branch),
		TeardownCommand:       renderCommandTemplate(rawTeardown, params, retryTargets, branch),
		CollectCLIArgs:        collectCLIArgs,
		RunCLIArgs:            runCLIArgs,
	}, nil
}

// BuildStageCLIArgs 按框架参数定义（适用阶段与排序）及任务 params 拼装目标 OS 安全的命令行参数串。
func BuildStageCLIArgs(
	fwParams []domain.ParamSpec,
	values map[string]any,
	stage string,
	targetOSType string,
	extraCLIArgs string,
) string {
	if stage == "aggregate" {
		return ""
	}
	isCollect := stage == "collect"
	sorted := normalizeFrameworkParams(fwParams)
	parts := make([]string, 0, len(sorted)+1)

	for _, p := range sorted {
		if isCollect {
			if p.ApplyStage != "collect" && p.ApplyStage != "both" {
				continue
			}
		} else {
			if p.ApplyStage != "" && p.ApplyStage != "run" && p.ApplyStage != "both" {
				continue
			}
		}
		if values == nil {
			continue
		}
		rawVal, exists := values[p.Key]
		if !exists || rawVal == nil {
			continue
		}
		switch p.FieldType {
		case "boolean":
			if toBoolValue(rawVal) {
				parts = append(parts, p.Key)
			}
		case "multi_select":
			for _, item := range toStringSlice(rawVal) {
				if item == "" {
					continue
				}
				parts = append(parts, p.Key+" "+quoteShellArg(item, targetOSType))
			}
		default:
			if items := toStringSliceIfArray(rawVal); len(items) > 0 {
				for _, item := range items {
					parts = append(parts, p.Key+" "+quoteShellArg(item, targetOSType))
				}
				continue
			}
			strVal := strings.TrimSpace(fmt.Sprint(rawVal))
			if strVal == "" {
				continue
			}
			parts = append(parts, p.Key+" "+quoteShellArg(strVal, targetOSType))
		}
	}

	if !isCollect {
		if extra := strings.TrimSpace(extraCLIArgs); extra != "" {
			parts = append(parts, extra)
		}
	}
	return strings.Join(parts, " ")
}

func toBoolValue(v any) bool {
	switch val := v.(type) {
	case bool:
		return val
	case string:
		lower := strings.TrimSpace(strings.ToLower(val))
		return lower == "true" || lower == "1" || lower == "yes" || lower == "on"
	case int:
		return val != 0
	case float64:
		return val != 0
	default:
		return false
	}
}

func toStringSlice(v any) []string {
	switch arr := v.(type) {
	case []string:
		out := make([]string, 0, len(arr))
		for _, item := range arr {
			if s := strings.TrimSpace(item); s != "" {
				out = append(out, s)
			}
		}
		return out
	case []any:
		out := make([]string, 0, len(arr))
		for _, item := range arr {
			if item == nil {
				continue
			}
			if s := strings.TrimSpace(fmt.Sprint(item)); s != "" {
				out = append(out, s)
			}
		}
		return out
	case string:
		if s := strings.TrimSpace(arr); s != "" {
			return []string{s}
		}
		return nil
	default:
		return nil
	}
}

func toStringSliceIfArray(v any) []string {
	switch v.(type) {
	case []string, []any:
		return toStringSlice(v)
	default:
		return nil
	}
}

func quoteShellArg(val, targetOSType string) string {
	needsQuote := false
	for _, r := range val {
		if r <= ' ' || strings.ContainsRune(`"'\`+"`"+`&|<>;$()*?%!^=,`, r) {
			needsQuote = true
			break
		}
	}
	if !needsQuote {
		return val
	}
	if strings.HasPrefix(strings.ToLower(strings.TrimSpace(targetOSType)), "win") {
		escaped := strings.ReplaceAll(val, `"`, `\"`)
		return `"` + escaped + `"`
	}
	escaped := strings.ReplaceAll(val, `'`, `'\''`)
	return `'` + escaped + `'`
}

// renderStageCommandTemplate 渲染阶段命令模板：
// 1. 显式包含 {{cli_args}} 时原地替换（支持多行脚本精确指定命令行位置）；
// 2. 单行命令且未包含 {{cli_args}} 或 {{params.*}} 时，若 cliArgs 非空自动追加至末尾。
func renderStageCommandTemplate(tpl, cliArgs string, params map[string]any, retryTargets []domain.RetryTarget, branch string) string {
	trimmedRaw := strings.TrimSpace(tpl)
	if trimmedRaw == "" {
		return ""
	}
	hasExplicitCLI := false
	hasExplicitParam := false
	rendered := templatePlaceholderPattern.ReplaceAllStringFunc(trimmedRaw, func(match string) string {
		sub := templatePlaceholderPattern.FindStringSubmatch(match)
		if len(sub) < 2 {
			return ""
		}
		key := sub[1]
		switch {
		case key == "cli_args":
			hasExplicitCLI = true
			return cliArgs
		case key == "project_branch":
			return strings.TrimSpace(branch)
		case key == "retry_targets":
			parts := make([]string, 0, len(retryTargets))
			for _, t := range retryTargets {
				if v := strings.TrimSpace(t.CaseKey); v != "" {
					parts = append(parts, v)
				}
			}
			return strings.Join(parts, " ")
		case strings.HasPrefix(key, "params."):
			hasExplicitParam = true
			paramKey := strings.TrimPrefix(key, "params.")
			if params == nil {
				return ""
			}
			val, ok := params[paramKey]
			if !ok || val == nil {
				return ""
			}
			return fmt.Sprint(val)
		default:
			return ""
		}
	})

	// 清理每行末尾因空占位符残留的多余空格，保留多行结构
	lines := strings.Split(rendered, "\n")
	for i := range lines {
		lines[i] = strings.TrimRight(lines[i], " \t")
	}
	finalCmd := strings.TrimSpace(strings.Join(lines, "\n"))

	isMultiline := strings.Contains(finalCmd, "\n")
	if cliArgs != "" && !hasExplicitCLI && !hasExplicitParam && !isMultiline {
		finalCmd = finalCmd + " " + cliArgs
	}
	return finalCmd
}

func renderEnvMap(src map[string]string, params map[string]any, retryTargets []domain.RetryTarget, branch string) map[string]string {
	if len(src) == 0 {
		return nil
	}
	out := make(map[string]string, len(src))
	for k, v := range src {
		k = strings.TrimSpace(k)
		if k == "" {
			continue
		}
		out[k] = renderCommandTemplate(v, params, retryTargets, branch)
	}
	return out
}

// renderCommandTemplate 渲染 {{params.<key>}}、{{retry_targets}}、{{project_branch}} 占位符。
func renderCommandTemplate(tpl string, params map[string]any, retryTargets []domain.RetryTarget, branch string) string {
	if strings.TrimSpace(tpl) == "" {
		return ""
	}
	rendered := templatePlaceholderPattern.ReplaceAllStringFunc(tpl, func(match string) string {
		sub := templatePlaceholderPattern.FindStringSubmatch(match)
		if len(sub) < 2 {
			return ""
		}
		key := sub[1]
		switch {
		case key == "project_branch":
			return strings.TrimSpace(branch)
		case key == "retry_targets":
			parts := make([]string, 0, len(retryTargets))
			for _, t := range retryTargets {
				if v := strings.TrimSpace(t.CaseKey); v != "" {
					parts = append(parts, v)
				}
			}
			return strings.Join(parts, " ")
		case strings.HasPrefix(key, "params."):
			paramKey := strings.TrimPrefix(key, "params.")
			if params == nil {
				return ""
			}
			val, ok := params[paramKey]
			if !ok || val == nil {
				return ""
			}
			return fmt.Sprint(val)
		default:
			return ""
		}
	})
	return strings.TrimSpace(rendered)
}
