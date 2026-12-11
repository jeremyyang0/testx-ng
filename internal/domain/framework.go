package domain

import (
	"errors"
	"fmt"
	"regexp"
	"strings"
	"time"
)

var paramKeyPattern = regexp.MustCompile(`^(-{1,2})?[A-Za-z0-9_][A-Za-z0-9_.-]*$`)

// FrameworkCapabilities 定义测试框架在平台注册时声明的可选增强能力（对齐 OpenAPI v1.1.0）。
type FrameworkCapabilities struct {
	CaseResults          bool `json:"case_results" required:"false" doc:"支持用例级明细上报，驱动用例计数条与结果表"`
	CaseRetry            bool `json:"case_retry" required:"false" doc:"支持选中用例/失败用例重跑（依赖 case_results）"`
	ReportLink           bool `json:"report_link" required:"false" doc:"支持外部测试报告 URL，驱动详情页测试报告外链"`
	CaseQueueDistributed bool `json:"case_queue_distributed" required:"false" doc:"支持平台原生 xrun 用例队列分布式、动态抢占与热扩容（依赖 case_results）"`
	ShardArtifacts       bool `json:"shard_artifacts" required:"false" doc:"支持多机分片产物上传（如 Allure 结果包）与后置聚合"`
	CustomCoordinator    bool `json:"custom_coordinator" required:"false" doc:"预留扩展：支持非用例队列型的自定义 Master/Worker 协调分布式"`
}

// SupportsDistributed 判断框架是否支持任意一种分布式编排能力。
func (c FrameworkCapabilities) SupportsDistributed() bool {
	return c.CaseQueueDistributed || c.CustomCoordinator
}

// Validate 校验能力间的依赖合法性。
func (c FrameworkCapabilities) Validate() error {
	if c.CaseRetry && !c.CaseResults {
		return errors.New("开启 case_retry 能力前必须开启 case_results")
	}
	if c.CaseQueueDistributed && !c.CaseResults {
		return errors.New("开启 case_queue_distributed 能力前必须开启 case_results")
	}
	return nil
}

// NormalizeShell 规范化命令行模式（空值回落 auto，仅允许 auto/cmd/powershell/bash/sh）。
func NormalizeShell(raw string) string {
	switch strings.ToLower(strings.TrimSpace(raw)) {
	case "cmd":
		return "cmd"
	case "powershell", "pwsh":
		return "powershell"
	case "bash":
		return "bash"
	case "sh":
		return "sh"
	case "auto":
		return "auto"
	default:
		return ""
	}
}

// OSCommandSet 支持按操作系统分支配置命令（default / windows / linux）、各自命令行模式与该阶段专属环境变量。
type OSCommandSet struct {
	Default      string            `json:"default,omitempty" doc:"跨平台默认命令"`
	Windows      string            `json:"windows,omitempty" doc:"Windows 专属命令"`
	Linux        string            `json:"linux,omitempty" doc:"Linux/麒麟/统信 专属命令"`
	DefaultShell string            `json:"default_shell,omitempty" doc:"默认命令使用的 Shell（auto/cmd/powershell/bash/sh）"`
	WindowsShell string            `json:"windows_shell,omitempty" doc:"Windows 专属命令使用的 Shell（cmd/powershell）"`
	LinuxShell   string            `json:"linux_shell,omitempty" doc:"Linux 专属命令使用的 Shell（bash/sh/powershell）"`
	Env          map[string]string `json:"env,omitempty" required:"false" doc:"该阶段专属环境变量（覆盖全局 env，支持 {{params.*}} 渲染）"`
}

// Resolve 根据目标机器 os_type 解析命令，按「OS 专属 -> default」回退。
func (s OSCommandSet) Resolve(osType string) string {
	cmd, _ := s.ResolveWithShell(osType, "auto")
	return cmd
}

// ResolveWithShell 根据目标机器 os_type 同时解析最终命令文本与对应 Shell 模式。
func (s OSCommandSet) ResolveWithShell(osType, fallbackShell string) (string, string) {
	fb := NormalizeShell(fallbackShell)
	if fb == "" {
		fb = "auto"
	}
	lower := strings.ToLower(strings.TrimSpace(osType))
	if strings.HasPrefix(lower, "win") {
		if cmd := strings.TrimSpace(s.Windows); cmd != "" {
			if sh := NormalizeShell(s.WindowsShell); sh != "" {
				return cmd, sh
			}
			if fb != "auto" {
				return cmd, fb
			}
			return cmd, "cmd"
		}
		if sh := NormalizeShell(s.DefaultShell); sh != "" {
			return strings.TrimSpace(s.Default), sh
		}
		return strings.TrimSpace(s.Default), fb
	}
	if cmd := strings.TrimSpace(s.Linux); cmd != "" {
		if sh := NormalizeShell(s.LinuxShell); sh != "" {
			return cmd, sh
		}
		if fb != "auto" {
			return cmd, fb
		}
		return cmd, "bash"
	}
	if sh := NormalizeShell(s.DefaultShell); sh != "" {
		return strings.TrimSpace(s.Default), sh
	}
	return strings.TrimSpace(s.Default), fb
}

// MergeWith 返回用 override 非空字段及环境变量覆写当前命令集后的副本。
func (s OSCommandSet) MergeWith(override OSCommandSet) OSCommandSet {
	out := s
	if strings.TrimSpace(override.Default) != "" {
		out.Default = override.Default
	}
	if strings.TrimSpace(override.Windows) != "" {
		out.Windows = override.Windows
	}
	if strings.TrimSpace(override.Linux) != "" {
		out.Linux = override.Linux
	}
	if sh := NormalizeShell(override.DefaultShell); sh != "" {
		out.DefaultShell = sh
	}
	if sh := NormalizeShell(override.WindowsShell); sh != "" {
		out.WindowsShell = sh
	}
	if sh := NormalizeShell(override.LinuxShell); sh != "" {
		out.LinuxShell = sh
	}
	if len(s.Env) > 0 || len(override.Env) > 0 {
		merged := make(map[string]string, len(s.Env)+len(override.Env))
		for k, v := range s.Env {
			merged[k] = v
		}
		for k, v := range override.Env {
			merged[k] = v
		}
		out.Env = merged
	}
	return out
}

// IsEmpty 判断是否未配置任何命令。
func (s OSCommandSet) IsEmpty() bool {
	return strings.TrimSpace(s.Default) == "" &&
		strings.TrimSpace(s.Windows) == "" &&
		strings.TrimSpace(s.Linux) == ""
}

// BatchWorkerConfig 定义平台原生 xrun 模式下 PZAgent 通用认领循环与三层看门狗的默认参数。
type BatchWorkerConfig struct {
	MaxBatchSize             int   `json:"max_batch_size,omitempty" doc:"单批最大认领用例数（默认 10）"`
	LeaseSeconds             int   `json:"lease_seconds,omitempty" doc:"单批租约超时秒数（默认 600）"`
	HeartbeatIntervalSeconds int   `json:"heartbeat_interval_seconds,omitempty" doc:"租约续期与看门狗检测间隔秒数（默认 30）"`
	ActiveCaseStallSeconds   int   `json:"active_case_stall_seconds,omitempty" doc:"单用例运行无进展看门狗上限秒数（0 表示不启用）"`
	BetweenCasesStallSeconds int   `json:"between_cases_stall_seconds,omitempty" doc:"用例切换卡死看门狗上限秒数（默认 180）"`
	BatchTimeoutSeconds      int   `json:"batch_timeout_seconds,omitempty" doc:"单批进程硬超时秒数（0 表示不单独限制）"`
	ContinueOnBatchFailure   *bool `json:"continue_on_batch_failure,omitempty" doc:"单批非 0 退出（如 pytest 失败退出码 1 或崩溃后）是否继续认领下一批，默认 true"`
	FatalExitCodes           []int `json:"fatal_exit_codes,omitempty" doc:"命中时中止循环的致命退出码列表（如 pytest 3/4）"`
	MaxCollectWaitSeconds    int   `json:"max_collect_wait_seconds,omitempty" doc:"t=0 等待收集阶段结束的最大秒数（默认 600）"`
}

// MergeWith 按覆写非空字段合并批次配置。
func (b BatchWorkerConfig) MergeWith(override BatchWorkerConfig) BatchWorkerConfig {
	out := b
	if override.MaxBatchSize > 0 {
		out.MaxBatchSize = override.MaxBatchSize
	}
	if override.LeaseSeconds > 0 {
		out.LeaseSeconds = override.LeaseSeconds
	}
	if override.HeartbeatIntervalSeconds > 0 {
		out.HeartbeatIntervalSeconds = override.HeartbeatIntervalSeconds
	}
	if override.ActiveCaseStallSeconds > 0 {
		out.ActiveCaseStallSeconds = override.ActiveCaseStallSeconds
	}
	if override.BetweenCasesStallSeconds > 0 {
		out.BetweenCasesStallSeconds = override.BetweenCasesStallSeconds
	}
	if override.BatchTimeoutSeconds > 0 {
		out.BatchTimeoutSeconds = override.BatchTimeoutSeconds
	}
	if override.ContinueOnBatchFailure != nil {
		v := *override.ContinueOnBatchFailure
		out.ContinueOnBatchFailure = &v
	}
	if len(override.FatalExitCodes) > 0 {
		out.FatalExitCodes = append([]int(nil), override.FatalExitCodes...)
	}
	if override.MaxCollectWaitSeconds > 0 {
		out.MaxCollectWaitSeconds = override.MaxCollectWaitSeconds
	}
	return out
}

// StageCommands 按流水线阶段声明跨 OS 启动命令（单机与平台原生 xrun 共用 run 命令）。
type StageCommands struct {
	Collect   OSCommandSet `json:"collect,omitempty" doc:"可选收集阶段命令（调用 cases:register 建立平台用例队列）"`
	Run       OSCommandSet `json:"run,omitempty" doc:"核心执行命令（单机直接执行；平台原生 xrun 按批次重复执行）"`
	Aggregate OSCommandSet `json:"aggregate,omitempty" doc:"可选后置聚合命令（合并多机 shard 产物并产出统一报告）"`
	// 仅当开启 custom_coordinator（非用例队列型自协调框架）时使用：
	Master OSCommandSet `json:"master,omitempty" doc:"自定义分布式 Master 启动命令（仅 custom_coordinator 使用）"`
	Worker OSCommandSet `json:"worker,omitempty" doc:"自定义分布式 Worker 启动命令（仅 custom_coordinator 使用）"`
}

// ExecutionSpec 定义去语言化的框架执行配方（平台配置、PZAgent 通用执行）。
type ExecutionSpec struct {
	Shell                 string            `json:"shell,omitempty" doc:"执行 Shell: auto/cmd/powershell/bash/sh"`
	Workdir               string            `json:"workdir,omitempty" doc:"相对项目根目录的工作目录"`
	Env                   map[string]string `json:"env,omitempty" doc:"附加环境变量"`
	GracefulCancelTimeout int               `json:"graceful_cancel_timeout,omitempty" doc:"取消优雅退出等待秒数"`
	BatchMode             string            `json:"batch_mode,omitempty" enum:",oneshot,agent_loop,framework_loop" doc:"分布式消费模式：默认 agent_loop（PZAgent 代跑认领循环），重型框架可选 framework_loop"`
	BatchConfig           BatchWorkerConfig `json:"batch_config,omitempty" doc:"平台原生 xrun 批次认领默认参数"`
	Setup                 OSCommandSet      `json:"setup,omitempty" doc:"可选任务级环境准备命令（每台机器执行 1 次，与框架会话钩子解耦）"`
	Teardown              OSCommandSet      `json:"teardown,omitempty" doc:"可选任务级后置清理命令（每台机器结束/取消后必跑 1 次，与框架会话钩子解耦）"`
	Commands              StageCommands     `json:"commands" doc:"按流水线阶段声明的启动命令配方"`
}

// MergeWith 按「项目级覆写 -> 框架默认值」合并执行配方。
func (e ExecutionSpec) MergeWith(override ExecutionSpec) ExecutionSpec {
	out := e
	if strings.TrimSpace(override.Shell) != "" {
		out.Shell = override.Shell
	}
	if strings.TrimSpace(override.Workdir) != "" {
		out.Workdir = override.Workdir
	}
	if override.GracefulCancelTimeout > 0 {
		out.GracefulCancelTimeout = override.GracefulCancelTimeout
	}
	if strings.TrimSpace(override.BatchMode) != "" {
		out.BatchMode = override.BatchMode
	}
	out.BatchConfig = e.BatchConfig.MergeWith(override.BatchConfig)
	if len(override.Env) > 0 {
		merged := make(map[string]string, len(e.Env)+len(override.Env))
		for k, v := range e.Env {
			merged[k] = v
		}
		for k, v := range override.Env {
			merged[k] = v
		}
		out.Env = merged
	}
	out.Setup = e.Setup.MergeWith(override.Setup)
	out.Teardown = e.Teardown.MergeWith(override.Teardown)
	out.Commands.Collect = e.Commands.Collect.MergeWith(override.Commands.Collect)
	out.Commands.Run = e.Commands.Run.MergeWith(override.Commands.Run)
	out.Commands.Aggregate = e.Commands.Aggregate.MergeWith(override.Commands.Aggregate)
	out.Commands.Master = e.Commands.Master.MergeWith(override.Commands.Master)
	out.Commands.Worker = e.Commands.Worker.MergeWith(override.Commands.Worker)
	return out
}

// RetryConfig 定义选中用例重跑时的通用参数调整规则（取代硬编码 MarkRunner 字段）。
type RetryConfig struct {
	ClearParams    []string       `json:"clear_params,omitempty" doc:"重跑时自动清空的冲突过滤参数键列表"`
	OverrideParams map[string]any `json:"override_params,omitempty" doc:"重跑时额外覆写的参数键值"`
	TargetParam    string         `json:"target_param,omitempty" doc:"可选：除标准 retry_targets 外额外回填的参数键"`
}

// ParamSpec 定义框架动态表单参数元数据（支持直接映射为真实 CLI 标志，如 -p、--job-start）。
type ParamSpec struct {
	Key          string `json:"key" minLength:"1" doc:"参数键（CLI 标志或参数名，如 -p、--job-start）"`
	Label        string `json:"label" minLength:"1" doc:"参数名（界面展示名称）"`
	FieldType    string `json:"field_type" enum:"string,int,float,boolean,select,multi_select" doc:"参数类型"`
	Required     bool   `json:"required" required:"false" doc:"是否必填"`
	ApplyStage   string `json:"apply_stage,omitempty" required:"false" enum:",collect,run,both" doc:"适用阶段：collect / run / both（默认 run）"`
	ClearOnRetry bool   `json:"clear_on_retry" required:"false" doc:"失败重跑时是否自动清理该参数"`
	DefaultValue any    `json:"default_value,omitempty" doc:"默认值"`
	Options      []any  `json:"options,omitempty" doc:"下拉或多选候选项"`
	Description  string `json:"description,omitempty" doc:"参数描述"`
	SortOrder    int    `json:"sort_order" required:"false" doc:"排序（越小越靠前）"`
}

// ValidateParamSpec 校验框架动态参数元数据格式与约束。
func ValidateParamSpec(p ParamSpec) error {
	key := strings.TrimSpace(p.Key)
	if !paramKeyPattern.MatchString(key) {
		return fmt.Errorf("参数键 %q 格式不合法（支持如 -p、--job-start 或常规标识符）", p.Key)
	}
	if strings.TrimSpace(p.Label) == "" {
		return fmt.Errorf("参数 %q 缺少参数名 label", key)
	}
	switch p.FieldType {
	case "string", "int", "float", "boolean", "select", "multi_select":
	default:
		return fmt.Errorf("参数 %q 的字段类型 %q 不受支持", key, p.FieldType)
	}
	switch strings.TrimSpace(p.ApplyStage) {
	case "", "collect", "run", "both":
	default:
		return fmt.Errorf("参数 %q 的适用阶段 %q 不受支持（仅支持 collect / run / both）", key, p.ApplyStage)
	}
	if (p.FieldType == "select" || p.FieldType == "multi_select") && len(p.Options) == 0 {
		return fmt.Errorf("下拉/多选参数 %q 必须配置 options 候选项", key)
	}
	return nil
}

// Framework 是平台中心化管理的测试框架实体。
type Framework struct {
	Name          string                `json:"name"`
	DisplayName   string                `json:"display_name"`
	Description   string                `json:"description,omitempty"`
	IsActive      bool                  `json:"is_active"`
	Capabilities  FrameworkCapabilities `json:"capabilities"`
	ExecutionSpec ExecutionSpec         `json:"execution_spec"`
	RetryConfig   RetryConfig           `json:"retry_config"`
	Params        []ParamSpec           `json:"params"`
	CreatedAt     time.Time             `json:"created_at"`
	UpdatedAt     time.Time             `json:"updated_at"`
}

// FrameworkSnapshot 冻结任务创建时刻的框架能力快照，避免历史任务展示漂移。
type FrameworkSnapshot struct {
	Name         string                `json:"name"`
	DisplayName  string                `json:"display_name"`
	Capabilities FrameworkCapabilities `json:"capabilities"`
}
