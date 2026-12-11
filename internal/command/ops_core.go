package command

import (
	"context"
	"fmt"
	"net/http"
	"slices"
	"sort"
	"strings"
	"time"

	"testx/internal/domain"
	"testx/internal/service"
)

var (
	shellModeOptions     = []Option{Opt("auto", "自动（按机器系统）"), Opt("cmd", "CMD (Windows)"), Opt("powershell", "PowerShell"), Opt("bash", "Bash (Linux)"), Opt("sh", "sh (POSIX)")}
	scheduleTypeOptions  = []Option{Opt("none", "手动触发"), Opt("interval", "固定间隔（分钟）"), Opt("cron", "Cron 表达式（5 段）")}
	failureStatusOptions = []Option{Opt("pending", "待处理"), Opt("in_progress", "排查中"), Opt("resolved", "已解决"), Opt("ignored", "已忽略")}
	failureCatOptions    = []Option{Opt("product_bug", "产品缺陷"), Opt("test_script", "脚本问题"), Opt("environment", "测试环境"), Opt("flaky", "偶发不稳定"), Opt("infra", "平台/基础设施"), Opt("other", "其他")}
)

// --- 新建任务 & 任务模板共享的运行配置字段 ---

func buildRunConfigFields(ctx context.Context, deps Deps, values, defaults map[string]any) ([]FormField, *domain.Project, *domain.Framework, []string, error) {
	if deps.Bridge == nil {
		return nil, nil, nil, nil, NewError(500, "未初始化执行桥接服务")
	}
	preset := func(k string, fb any) any {
		if v := GetPath(defaults, k); v != nil {
			return v
		}
		return fb
	}

	projects, err := deps.Bridge.ListProjects(ctx)
	if err != nil {
		return nil, nil, nil, nil, WrapError(500, "查询项目列表失败", err)
	}
	projOpts := make([]Option, 0, len(projects))
	var selectedProj *domain.Project
	pickedPID := orStr(strVal(values, "project_id"), strVal(defaults, "project_id"))
	for i := range projects {
		p := projects[i]
		projOpts = append(projOpts, Opt(p.ID, p.Name))
		if p.ID == pickedPID || (pickedPID != "" && strings.EqualFold(p.Name, pickedPID)) {
			cp := p
			selectedProj = &cp
		}
	}

	var selectedFW *domain.Framework
	if selectedProj != nil && deps.Frameworks != nil {
		if fw, err := deps.Frameworks.Get(ctx, selectedProj.FrameworkName); err == nil {
			selectedFW = &fw
		}
	}

	machines, _ := deps.Bridge.ListMachines(ctx)
	eligible := filterEligibleMachines(machines, selectedProj)
	pickedOS := strSliceVal(values, "target_os_types")
	if len(pickedOS) == 0 {
		pickedOS = strSliceVal(defaults, "target_os_types")
	}
	osOpts := collectOSOptions(eligible, strSliceVal(defaults, "target_os_types"))
	machineOpts := collectMachineOptions(eligible, pickedOS, strVal(defaults, "preferred_machine_code"))

	canDist := selectedProj == nil || (selectedProj.SupportDistributed && (selectedFW == nil || selectedFW.Capabilities.SupportsDistributed()))
	pMax, pDesc := 200.0, "1 表示单机执行；>1 表示平台原生用例队列分布式并发执行"
	if !canDist {
		pMax, pDesc = 1, "该项目或所绑定框架未开启分布式能力，固定以并行数 1 执行"
	}
	defPar := intVal(defaults, "parallelism", 1)
	if !canDist || defPar < 1 {
		defPar = 1
	}

	var notices []string
	if selectedProj != nil && selectedFW != nil && !selectedFW.IsActive {
		notices = append(notices, fmt.Sprintf("项目绑定的框架 %s 当前处于停用状态", selectedFW.DisplayName))
	}

	withDeps := func(f FormField, d ...string) FormField { f.DependsOn = d; return f }
	fields := []FormField{
		fChoice("project_id", "项目", WidgetSelect, "基础信息", true, GetPath(defaults, "project_id"), projOpts, "选择项目后自动沿用该项目绑定的测试框架与动态参数"),
		withDeps(fChoice("target_os_types", "目标系统", WidgetMultiselect, "运行环境", false, GetPath(defaults, "target_os_types"), osOpts, "可选，限制仅在所选操作系统的机器上调度执行"), "project_id"),
		withDeps(fNum("parallelism", "并行数", "运行环境", true, defPar, true, FloatPtr(1), FloatPtr(pMax), pDesc), "project_id"),
		withDeps(fChoice("preferred_machine_code", "指定执行机（可选）", WidgetSelect, "运行环境", false, GetPath(defaults, "preferred_machine_code"), machineOpts, "留空则从匹配的空闲机器中自动调度"), "project_id", "target_os_types"),
		withDeps(fText("branch", "代码分支", "运行环境", false, GetPath(defaults, "branch"), 255, "留空使用仓库默认分支"), "project_id"),
		fNum("timeout_seconds", "超时秒数（0 为不限）", "运行环境", false, preset("timeout_seconds", 3600), true, FloatPtr(0), FloatPtr(604800), ""),
		fNum("priority", "优先级", "运行环境", false, preset("priority", 1), true, FloatPtr(1), FloatPtr(10), ""),
		fChoice("setup_shell", "前置脚本 Shell", WidgetSelect, "任务钩子", false, preset("setup_shell", "auto"), shellModeOptions, "任务级前置准备脚本使用的命令行模式"),
		fArea("setup_script", "任务前执行脚本", "任务钩子", false, GetPath(defaults, "setup_script"), 10000, "平台级前置准备脚本（支持多行），在工作目录内由 PZAgent 执行"),
	}
	if selectedFW != nil && len(selectedFW.Params) > 0 {
		fields = append(fields, frameworkParamFormFields(selectedFW.Params, defaults)...)
	}
	return append(fields,
		fText("extra_cli_args", "附加 CLI 参数", "框架参数", false, GetPath(defaults, "extra_cli_args"), 2000, "透传追加到框架命令末尾的原始命令行参数"),
		fChoice("teardown_shell", "后置脚本 Shell", WidgetSelect, "任务钩子", false, preset("teardown_shell", "auto"), shellModeOptions, "任务级后置清理脚本使用的命令行模式"),
		fArea("teardown_script", "任务后执行脚本", "任务钩子", false, GetPath(defaults, "teardown_script"), 10000, "任务进入终态后无论成功/失败/取消均执行一次的清理脚本"),
	), selectedProj, selectedFW, notices, nil
}

func frameworkParamFormFields(params []domain.ParamSpec, defaults map[string]any) []FormField {
	sorted := append([]domain.ParamSpec(nil), params...)
	sort.SliceStable(sorted, func(i, j int) bool {
		if sorted[i].SortOrder != sorted[j].SortOrder {
			return sorted[i].SortOrder < sorted[j].SortOrder
		}
		return sorted[i].Key < sorted[j].Key
	})
	out := make([]FormField, 0, len(sorted))
	for _, p := range sorted {
		key, def := "params."+p.Key, p.DefaultValue
		if saved := GetPath(defaults, key); saved != nil {
			def = saved
		}
		opts := make([]Option, 0, len(p.Options))
		for _, ro := range p.Options {
			if m, ok := ro.(map[string]any); ok {
				opts = append(opts, Opt(m["value"], strVal(m, "label")))
			} else {
				opts = append(opts, Opt(ro, fmt.Sprint(ro)))
			}
		}
		f := FormField{Key: key, Label: p.Label, Widget: WidgetInput, Required: p.Required, DependsOn: []string{"project_id"}, Default: def, Description: p.Description, Section: "框架参数"}
		switch p.FieldType {
		case "int":
			f.Widget, f.Rules = WidgetNumber, FieldRules{Integer: true}
		case "float":
			f.Widget = WidgetNumber
		case "boolean":
			f.Widget = WidgetSwitch
			if f.Default == nil {
				f.Default = false
			}
		case "select":
			f.Widget, f.Options = PickChoiceWidget(opts), opts
		case "multi_select":
			f.Widget, f.Options = WidgetMultiselect, opts
		default:
			if len(opts) > 0 {
				f.Widget, f.Options = WidgetSelect, opts
			}
		}
		out = append(out, f)
	}
	return out
}

func filterEligibleMachines(machines []domain.Machine, proj *domain.Project) []domain.Machine {
	if proj == nil || len(proj.MachineCodes) == 0 {
		return machines
	}
	var out []domain.Machine
	for _, m := range machines {
		if slices.Contains(proj.MachineCodes, m.MachineCode) {
			out = append(out, m)
		}
	}
	return out
}

func collectOSOptions(machines []domain.Machine, saved []string) []Option {
	seen, opts := map[string]struct{}{}, []Option(nil)
	add := func(v, lbl string) {
		if _, ok := seen[v]; !ok && v != "" {
			seen[v], opts = struct{}{}, append(opts, Opt(v, lbl))
		}
	}
	for _, m := range machines {
		add(strings.TrimSpace(m.OSType), strings.TrimSpace(m.OSType))
	}
	for _, s := range saved {
		add(s, s+"（历史配置）")
	}
	if len(opts) == 0 {
		return []Option{Opt("windows", "windows"), Opt("linux", "linux")}
	}
	return opts
}

func collectMachineOptions(machines []domain.Machine, targetOS []string, savedCode string) []Option {
	osSet := make(map[string]struct{}, len(targetOS))
	for _, o := range targetOS {
		osSet[strings.ToLower(strings.TrimSpace(o))] = struct{}{}
	}
	seen, opts := map[string]struct{}{}, make([]Option, 0, len(machines))
	for _, m := range machines {
		if len(osSet) > 0 {
			if _, ok := osSet[strings.ToLower(strings.TrimSpace(m.OSType))]; !ok {
				continue
			}
		}
		lbl := fmt.Sprintf("%s (%s / %s)", m.MachineCode, m.OSType, m.AgentStatus)
		if h := strings.TrimSpace(m.Hostname); h != "" && h != m.MachineCode {
			lbl = fmt.Sprintf("%s (%s / %s / %s)", h, m.MachineCode, m.OSType, m.AgentStatus)
		}
		seen[m.MachineCode], opts = struct{}{}, append(opts, Opt(m.MachineCode, lbl))
	}
	if savedCode != "" {
		if _, ok := seen[savedCode]; !ok {
			opts = append(opts, Opt(savedCode, savedCode+"（历史配置）"))
		}
	}
	return opts
}

func runConfigTarget(deps Deps) func(context.Context, CommandContext, map[string]any) (TargetInfo, error) {
	return func(ctx context.Context, _ CommandContext, v map[string]any) (TargetInfo, error) {
		_, proj, fw, notices, err := buildRunConfigFields(ctx, deps, v, nil)
		if err != nil || proj == nil {
			return TargetInfo{Notices: notices}, err
		}
		fwName := proj.FrameworkName
		if fw != nil {
			fwName = orStr(strings.TrimSpace(fw.DisplayName), fwName)
		}
		return TargetInfo{Items: []SummaryItem{{Label: "项目", Value: proj.Name}, {Label: "测试框架", Value: fwName + "（由项目决定）"}}, Notices: notices}, nil
	}
}

// --- 测试执行命令 ---

func taskTargetInfo(t domain.Task) TargetInfo {
	return TargetInfo{
		Items: []SummaryItem{{Label: "任务", Value: t.Name}, {Label: "任务 ID", Value: t.ID}, {Label: "框架", Value: t.FrameworkName}, {Label: "当前状态", Value: t.Status}},
		Refs:  map[string]any{"task_id": t.ID, "task_path": "/test/execution/" + t.ID},
	}
}

func executionCommands(deps Deps) []Command {
	taskSummary := func(t domain.Task, _ map[string]any) TargetInfo { return taskTargetInfo(t) }
	reqTaskID := func(_ context.Context, _ CommandContext, p map[string]any) error {
		return requireFields(p, "缺少任务 ID", "task_id", "请填写任务 ID")
	}
	taskRes := func(t domain.Task, msg string) CommandResult {
		return CommandResult{Data: t, Message: msg, Summary: map[string]any{"task_id": t.ID, "task_path": "/test/execution/" + t.ID}}
	}

	cmds := []Command{
		&Spec{
			Info: Meta{
				ID: "execution.create", Domain: "execution", Label: "新建测试任务",
				Summary:  "按项目、目标系统、并行数、代码分支、任务前后脚本和框架动态参数创建并派发测试任务",
				Keywords: []string{"执行", "运行", "跑", "测试", "新建任务", "创建任务", "run", "execute"},
				Mode:     ModeWrite, Batchable: true, Permission: Permission{http.MethodPost, "/api/v1/tasks"},
				FormTitle: "新建测试任务", SubmitLabel: "提交任务",
			},
			FieldsFn: func(ctx context.Context, _ CommandContext, v map[string]any) ([]FormField, error) {
				runFields, proj, _, _, err := buildRunConfigFields(ctx, deps, v, nil)
				if err != nil {
					return nil, err
				}
				var nameDef any
				if proj != nil {
					nameDef = fmt.Sprintf("%s - %s", proj.Name, time.Now().Format("2006-01-02 15:04"))
				}
				return append([]FormField{fText("name", "任务名称", "基础信息", true, nameDef, 200, ""), fArea("description", "任务描述", "基础信息", false, nil, 2000, "")}, runFields...), nil
			},
			TargetFn: runConfigTarget(deps),
			ValidateFn: func(_ context.Context, _ CommandContext, p map[string]any) error {
				return requireFields(p, "参数校验未通过", "name", "请填写任务名称", "project_id", "请选择项目")
			},
			ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
				in := service.CreateTaskInput{Parallelism: 1, TimeoutSeconds: 3600, Priority: 1}
				if err := decodeJSONInto(p, &in); err != nil {
					return CommandResult{}, WrapError(http.StatusBadRequest, "任务参数格式错误", err)
				}
				task, err := deps.Bridge.CreateTask(ctx, in)
				if err != nil {
					return CommandResult{}, mapServiceError(err, "项目或框架不存在", "")
				}
				return taskRes(task, "测试执行任务创建成功"), nil
			},
		},
		&Spec{
			Info: Meta{
				ID: "execution.cancel", Domain: "execution", Label: "取消测试任务",
				Summary: "取消尚未结束的测试执行任务并吊销全部 run_token", Keywords: []string{"取消", "停止", "终止", "cancel", "stop"},
				Mode: ModeWrite, Batchable: true, Permission: Permission{http.MethodPost, "/api/v1/tasks/{task_id}/cancel"},
				FormTitle: "取消测试任务", SubmitLabel: "确认取消",
			},
			FieldsFn: func(context.Context, CommandContext, map[string]any) ([]FormField, error) {
				return []FormField{fReadonly("task_id", "任务 ID"), fArea("reason", "取消原因", "操作说明", false, nil, 500, "")}, nil
			},
			PrecheckFn: entityPrecheck("task_id", "任务 ID", "任务不存在", deps.Bridge.GetTask, func(t domain.Task) error {
				if domain.IsTerminalTaskStatus(t.Status) {
					return NewError(http.StatusBadRequest, fmt.Sprintf("任务当前状态为 %s，已结束无法取消", t.Status))
				}
				return nil
			}),
			TargetFn: entityTarget("task_id", "任务不存在", deps.Bridge.GetTask, taskSummary), ValidateFn: reqTaskID,
			ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
				t, err := deps.Bridge.CancelTask(ctx, strVal(p, "task_id"), strVal(p, "reason"))
				if err != nil {
					return CommandResult{}, mapServiceError(err, "任务不存在", "")
				}
				return taskRes(t, "任务已取消"), nil
			},
		},
		&Spec{
			Info: Meta{
				ID: "execution.retry", Domain: "execution", Label: "重跑失败或选中用例",
				Summary: "基于框架 case_retry 能力创建重跑任务；未指定 case_keys 时默认重跑全部失败/错误用例", Keywords: []string{"重跑", "重试", "失败重跑", "retry", "rerun"},
				Mode: ModeWrite, Permission: Permission{http.MethodPost, "/api/v1/tasks/{task_id}/retry"},
				FormTitle: "重跑用例", SubmitLabel: "发起重跑",
			},
			FieldsFn: func(ctx context.Context, _ CommandContext, v map[string]any) ([]FormField, error) {
				var opts []Option
				if cases, err := deps.Bridge.ListCasesByTask(ctx, strVal(v, "task_id")); err == nil {
					for _, cs := range cases {
						if len(opts) >= 300 {
							break
						}
						lbl := cs.CaseKey
						if cs.Status != "" {
							lbl = fmt.Sprintf("[%s] %s", cs.Status, cs.CaseKey)
						}
						opts = append(opts, Opt(cs.CaseKey, lbl))
					}
				}
				return []FormField{fReadonly("task_id", "任务 ID"), fChoice("case_keys", "待重跑用例（留空重跑全部失败/错误用例）", WidgetMultiselect, "重跑范围", false, nil, opts, "留空时自动提取源任务全部 failed / error 用例")}, nil
			},
			PrecheckFn: entityPrecheck("task_id", "任务 ID", "源任务不存在", deps.Bridge.GetTask, func(t domain.Task) error {
				if !t.FrameworkSnapshot.Capabilities.CaseRetry {
					return NewError(http.StatusForbidden, "当前任务绑定的测试框架未启用 case_retry 能力")
				}
				return nil
			}),
			TargetFn: entityTarget("task_id", "源任务不存在", deps.Bridge.GetTask, func(t domain.Task, _ map[string]any) TargetInfo {
				info := taskTargetInfo(t)
				info.Items = append(info.Items, SummaryItem{Label: "失败 / 错误用例数", Value: fmt.Sprintf("%d 失败 / %d 错误", t.FailedCases, t.ErrorCases)})
				return info
			}),
			ValidateFn: reqTaskID,
			ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
				t, err := deps.Bridge.RetryCases(ctx, strVal(p, "task_id"), strSliceVal(p, "case_keys"))
				if err != nil {
					return CommandResult{}, mapServiceError(err, "源任务不存在", "")
				}
				return taskRes(t, "重跑任务已创建"), nil
			},
		},
		deleteCmd(
			Meta{
				ID: "execution.delete", Domain: "execution", Label: "删除测试任务",
				Summary: "永久删除已结束的测试执行任务及其用例、日志等关联明细", Keywords: []string{"删除任务", "清理任务", "delete task"},
				Mode: ModeWrite, Danger: true, Batchable: true, Permission: Permission{http.MethodDelete, "/api/v1/tasks/{task_id}"},
				FormTitle: "删除测试任务", SubmitLabel: "确认删除",
			},
			"task_id", "任务 ID", "任务不存在", "删除后该任务及其用例明细与日志不可恢复。", "测试任务已删除",
			deps.Bridge.GetTask,
			func(t domain.Task) error {
				if !domain.IsTerminalTaskStatus(t.Status) {
					return NewError(http.StatusBadRequest, "进行中的任务请先取消后再删除")
				}
				return nil
			},
			taskTargetInfo, deps.Bridge.DeleteTask, "task_id",
		),
	}

	if deps.Analytics != nil {
		cmds = append(cmds, &Spec{
			Info: Meta{
				ID: "execution.failure_handle", Domain: "execution", Label: "登记任务失败分析",
				Summary: "为失败或异常任务填写处理状态、失败分类、责任人、根因与缺陷链接", Keywords: []string{"失败分析", "归因", "失败处理", "triage", "failure"},
				Mode: ModeWrite, Batchable: true, Permission: Permission{http.MethodPut, "/api/v1/tasks/{id}/failure-analysis"},
				FormTitle: "登记失败原因分析", SubmitLabel: "保存归因",
			},
			FieldsFn: func(ctx context.Context, _ CommandContext, v map[string]any) ([]FormField, error) {
				fa, _ := deps.Analytics.GetFailureAnalysis(ctx, strVal(v, "task_id"))
				return []FormField{
					fReadonly("task_id", "任务 ID"),
					fChoice("status", "处理状态", WidgetRadio, "失败归因", true, orStr(fa.Status, "resolved"), failureStatusOptions, ""),
					fChoice("category", "失败原因类别", WidgetSelect, "失败归因", true, orStr(fa.Category, "product_bug"), failureCatOptions, ""),
					fText("owner", "责任人", "失败归因", false, nilIfEmpty(fa.Owner), 100, ""),
					fArea("root_cause", "根因分析", "失败归因", true, nilIfEmpty(fa.RootCause), 2000, ""),
					fArea("resolution", "处理方案/结论", "失败归因", false, nilIfEmpty(fa.Resolution), 2000, ""),
					fText("issue_url", "关联缺陷链接", "失败归因", false, nilIfEmpty(fa.IssueURL), 500, ""),
				}, nil
			},
			PrecheckFn: entityPrecheck("task_id", "任务 ID", "任务不存在", deps.Bridge.GetTask, nil),
			TargetFn:   entityTarget("task_id", "任务不存在", deps.Bridge.GetTask, taskSummary), ValidateFn: reqTaskID,
			ExecuteFn: func(ctx context.Context, cctx CommandContext, p map[string]any) (CommandResult, error) {
				var in domain.FailureAnalysis
				_ = decodeJSONInto(p, &in)
				in.RootCause, in.Resolution = strings.TrimSpace(in.RootCause), strings.TrimSpace(in.Resolution)
				in.UpdatedBy = orStr(strings.TrimSpace(in.UpdatedBy), cctx.OperatorName())
				fa, err := deps.Analytics.SaveFailureAnalysis(ctx, in)
				if err != nil {
					return CommandResult{}, mapServiceError(err, "任务不存在", "")
				}
				return CommandResult{Data: fa, Message: "失败分析已保存", Summary: map[string]any{"task_id": fa.TaskID, "status": fa.Status, "category": fa.Category}}, nil
			},
		})
	}
	return cmds
}

// --- 任务模板命令 ---

func templateScheduleFields(tpl *domain.TaskTemplate) []FormField {
	stDef, enDef := "none", false
	var intDef, cronDef any
	if tpl != nil {
		stDef, enDef, cronDef = orStr(strings.TrimSpace(tpl.ScheduleType), "none"), tpl.CronEnabled, nilIfEmpty(tpl.CronExpr)
		if tpl.IntervalMinutes > 0 {
			intDef = tpl.IntervalMinutes
		}
	}
	intF := fNum("interval_minutes", "间隔分钟", "定时调度", true, intDef, true, FloatPtr(1), FloatPtr(525600), "")
	intF.VisibleWhen = map[string]any{"schedule_type": "interval"}
	cronF := fText("cron_expr", "Cron 表达式", "定时调度", true, cronDef, 100, "标准 5 段格式，例如 0 2 * * * 表示每天凌晨 2 点")
	cronF.VisibleWhen = map[string]any{"schedule_type": "cron"}
	enF := fSwitch("cron_enabled", "启用定时触发", "定时调度", enDef, "")
	enF.VisibleWhen = map[string]any{"schedule_type": []any{"interval", "cron"}}
	return []FormField{fChoice("schedule_type", "触发方式", WidgetRadio, "定时调度", false, stDef, scheduleTypeOptions, ""), intF, cronF, enF}
}

func checkTemplateSchedule(v map[string]any) map[string]string {
	if strings.ToLower(strVal(v, "schedule_type")) == "cron" {
		if expr := strVal(v, "cron_expr"); expr != "" {
			if _, err := service.MatchCron5(expr, time.Now()); err != nil {
				return map[string]string{"cron_expr": "Cron 表达式无效：" + err.Error()}
			}
		}
	}
	return nil
}

func payloadToTemplate(id string, p map[string]any) domain.TaskTemplate {
	tpl := domain.TaskTemplate{Parallelism: 1, TimeoutSeconds: 3600}
	_ = decodeJSONInto(p, &tpl)
	tpl.ID, tpl.ScheduleType = id, strings.ToLower(strings.TrimSpace(tpl.ScheduleType))
	if tpl.ScheduleType == "none" {
		tpl.CronExpr, tpl.IntervalMinutes, tpl.CronEnabled = "", 0, false
	}
	return tpl
}

func templateTargetInfo(tpl domain.TaskTemplate) TargetInfo {
	sched := orStr(map[string]string{"interval": fmt.Sprintf("固定间隔（每 %d 分钟）", tpl.IntervalMinutes), "cron": fmt.Sprintf("Cron（%s）", tpl.CronExpr)}[tpl.ScheduleType], "手动触发")
	if tpl.CronEnabled {
		sched += "，已启用"
	}
	return TargetInfo{
		Items: []SummaryItem{{Label: "模板", Value: tpl.Name}, {Label: "模板 ID", Value: tpl.ID}, {Label: "项目 ID", Value: tpl.ProjectID}, {Label: "触发方式", Value: sched}},
		Refs:  map[string]any{"template_id": tpl.ID, "template_path": "/test/templates"},
	}
}

func templateCommands(deps Deps) []Command {
	if deps.Templates == nil {
		return nil
	}
	tplSummary := func(t domain.TaskTemplate, _ map[string]any) TargetInfo { return templateTargetInfo(t) }
	checkFn := func(_ context.Context, _ CommandContext, v map[string]any) (map[string]string, error) {
		return checkTemplateSchedule(v), nil
	}
	validateTpl := func(needID bool) func(context.Context, CommandContext, map[string]any) error {
		return func(_ context.Context, _ CommandContext, p map[string]any) error {
			pairs := []string{"name", "请填写模板名称", "project_id", "请选择项目"}
			if needID {
				pairs = append([]string{"template_id", "请填写模板 ID"}, pairs...)
			}
			fe := checkTemplateSchedule(p)
			if err := requireFields(p, "模板配置校验未通过", pairs...); err != nil {
				for k, v := range err.(*CommandError).FieldErrors {
					if fe == nil {
						fe = map[string]string{}
					}
					fe[k] = v
				}
			}
			if len(fe) > 0 {
				return NewFieldError(http.StatusUnprocessableEntity, "模板配置校验未通过", fe)
			}
			return nil
		}
	}
	tplForm := func(ctx context.Context, v map[string]any, isUpdate bool) ([]FormField, error) {
		var ex *domain.TaskTemplate
		var defs map[string]any
		var head []FormField
		if isUpdate {
			if id := strVal(v, "template_id"); id != "" {
				tpl, err := deps.Templates.Get(ctx, id)
				if err != nil {
					return nil, mapServiceError(err, "模板不存在", "")
				}
				ex = &tpl
				_ = decodeJSONInto(tpl, &defs)
			}
			head = append(head, fReadonly("template_id", "模板 ID"))
		}
		runFields, _, _, _, err := buildRunConfigFields(ctx, deps, v, defs)
		if err != nil {
			return nil, err
		}
		var nameDef, descDef any
		if ex != nil {
			nameDef, descDef = ex.Name, ex.Description
		}
		head = append(head, fText("name", "模板名称", "基础信息", true, nameDef, 150, ""), fArea("description", "模板描述", "基础信息", false, descDef, 500, ""))
		return append(append(head, runFields...), templateScheduleFields(ex)...), nil
	}

	return []Command{
		&Spec{
			Info: Meta{
				ID: "template.create", Domain: "template", Label: "新建任务模板",
				Summary: "将一套测试执行配置保存为可复用模板，支持固定间隔或 5 段 Cron 定时自动触发", Keywords: []string{"模板", "定时", "计划", "周期", "新建模板", "创建模板", "schedule", "template"},
				Mode: ModeWrite, Batchable: true, Permission: Permission{http.MethodPost, "/api/v1/templates"},
				FormTitle: "新建任务模板", SubmitLabel: "保存模板",
			},
			FieldsFn: func(ctx context.Context, _ CommandContext, v map[string]any) ([]FormField, error) {
				return tplForm(ctx, v, false)
			},
			TargetFn: runConfigTarget(deps), CheckFn: checkFn, ValidateFn: validateTpl(false),
			ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
				tpl, err := deps.Templates.Create(ctx, payloadToTemplate("", p))
				if err != nil {
					return CommandResult{}, mapServiceError(err, "所属项目不存在", "模板名称已存在")
				}
				return CommandResult{Data: tpl, Message: "任务模板创建成功", Summary: map[string]any{"template_id": tpl.ID, "template_path": "/test/templates"}}, nil
			},
		},
		&Spec{
			Info: Meta{
				ID: "template.update", Domain: "template", Label: "编辑任务模板",
				Summary: "更新任务模板的运行配置、框架参数或定时触发策略", Keywords: []string{"编辑模板", "修改模板", "更新模板", "定时开关", "update template"},
				Mode: ModeWrite, Batchable: true, Permission: Permission{http.MethodPut, "/api/v1/templates/{id}"},
				FormTitle: "编辑任务模板", SubmitLabel: "保存修改",
			},
			FieldsFn: func(ctx context.Context, _ CommandContext, v map[string]any) ([]FormField, error) {
				return tplForm(ctx, v, true)
			},
			PrecheckFn: entityPrecheck("template_id", "模板 ID", "模板不存在", deps.Templates.Get, nil),
			TargetFn:   entityTarget("template_id", "模板不存在", deps.Templates.Get, tplSummary), CheckFn: checkFn, ValidateFn: validateTpl(true),
			ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
				tpl, err := deps.Templates.Update(ctx, payloadToTemplate(strVal(p, "template_id"), p))
				if err != nil {
					return CommandResult{}, mapServiceError(err, "模板不存在", "模板名称已存在")
				}
				return CommandResult{Data: tpl, Message: "任务模板已更新", Summary: map[string]any{"template_id": tpl.ID, "template_path": "/test/templates"}}, nil
			},
		},
		deleteCmd(
			Meta{
				ID: "template.delete", Domain: "template", Label: "删除任务模板",
				Summary: "永久删除指定任务模板（历史由其触发的任务记录仍会保留）", Keywords: []string{"删除模板", "delete template"},
				Mode: ModeWrite, Danger: true, Batchable: true, Permission: Permission{http.MethodDelete, "/api/v1/templates/{id}"},
				FormTitle: "删除任务模板", SubmitLabel: "确认删除",
			},
			"template_id", "模板 ID", "模板不存在", "删除模板后不可恢复，关联的定时计划也会停止。", "任务模板已删除",
			deps.Templates.Get, nil, templateTargetInfo, deps.Templates.Delete, "template_id",
		),
		&Spec{
			Info: Meta{
				ID: "template.run", Domain: "template", Label: "从模板立即执行任务",
				Summary: "按模板配置一键触发一次测试执行任务，可选自定义本次任务名称和描述", Keywords: []string{"运行模板", "触发模板", "执行模板", "run template"},
				Mode: ModeWrite, Batchable: true, Permission: Permission{http.MethodPost, "/api/v1/templates/{id}/run"},
				FormTitle: "运行任务模板", SubmitLabel: "立即执行",
			},
			FieldsFn: func(context.Context, CommandContext, map[string]any) ([]FormField, error) {
				return []FormField{
					fReadonly("template_id", "模板 ID"),
					fText("name", "本次任务名称（可选）", "执行覆盖", false, nil, 200, "留空自动按「模板名 (月-日 时:分)」命名"),
					fArea("description", "本次任务描述（可选）", "执行覆盖", false, nil, 2000, ""),
				}, nil
			},
			PrecheckFn: entityPrecheck("template_id", "模板 ID", "模板不存在", deps.Templates.Get, nil),
			TargetFn:   entityTarget("template_id", "模板不存在", deps.Templates.Get, tplSummary),
			ValidateFn: func(_ context.Context, _ CommandContext, p map[string]any) error {
				return requireFields(p, "缺少模板 ID", "template_id", "请填写模板 ID")
			},
			ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
				task, err := deps.Templates.RunTemplateWithOptions(ctx, strVal(p, "template_id"), strVal(p, "name"), rawStrVal(p, "description"))
				if err != nil {
					return CommandResult{}, mapServiceError(err, "模板不存在", "")
				}
				return CommandResult{Data: task, Message: "已从模板触发测试任务", Summary: map[string]any{"task_id": task.ID, "task_path": "/test/execution/" + task.ID}}, nil
			},
		},
	}
}
