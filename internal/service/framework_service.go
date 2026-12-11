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

	rawRun := primarySet.Resolve(targetOSType)
	if rawRun == "" {
		return ResolvedCommands{}, fmt.Errorf("框架 %s 未配置阶段 %s 在系统 %s 下的命令", fw.Name, stage, targetOSType)
	}

	rawSetup := spec.Setup.Resolve(targetOSType)
	rawTeardown := spec.Teardown.Resolve(targetOSType)
	rawCollect := spec.Commands.Collect.Resolve(targetOSType)

	globalEnv := renderEnvMap(spec.Env, params, retryTargets, branch)
	setupEnv := renderEnvMap(spec.Setup.Env, params, retryTargets, branch)
	collectEnv := renderEnvMap(spec.Commands.Collect.Env, params, retryTargets, branch)
	runEnv := renderEnvMap(primarySet.Env, params, retryTargets, branch)
	teardownEnv := renderEnvMap(spec.Teardown.Env, params, retryTargets, branch)

	shell := strings.TrimSpace(spec.Shell)
	if shell == "" {
		shell = "auto"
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
		Shell:                 shell,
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
		CollectCommand:        renderCommandTemplate(rawCollect, params, retryTargets, branch),
		RunCommand:            renderCommandTemplate(rawRun, params, retryTargets, branch),
		TeardownCommand:       renderCommandTemplate(rawTeardown, params, retryTargets, branch),
	}, nil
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
