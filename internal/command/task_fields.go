package command

import (
	"context"
	"fmt"
	"sort"
	"strings"

	"testx/internal/domain"
)

var shellModeOptions = []Option{
	Opt("auto", "自动（按机器系统）"),
	Opt("cmd", "CMD (Windows)"),
	Opt("powershell", "PowerShell"),
	Opt("bash", "Bash (Linux)"),
	Opt("sh", "sh (POSIX)"),
}

// buildRunConfigFields 生成新建任务与任务模板共用的运行配置表单字段（含项目绑定框架的动态参数）。
func buildRunConfigFields(
	ctx context.Context,
	deps Deps,
	values map[string]any,
	defaults map[string]any,
) ([]FormField, *domain.Project, *domain.Framework, []string, error) {
	if deps.Bridge == nil {
		return nil, nil, nil, nil, NewError(500, "未初始化执行桥接服务")
	}

	pick := func(key string) any {
		if v := GetPath(values, key); v != nil {
			return v
		}
		return GetPath(defaults, key)
	}
	preset := func(key string, fallback any) any {
		if v := GetPath(defaults, key); v != nil {
			return v
		}
		return fallback
	}

	projects, err := deps.Bridge.ListProjects(ctx)
	if err != nil {
		return nil, nil, nil, nil, WrapError(500, "查询项目列表失败", err)
	}
	projectOpts := make([]Option, 0, len(projects))
	var selectedProj *domain.Project
	pickedProjectID := strings.TrimSpace(fmt.Sprint(pick("project_id")))
	if pickedProjectID == "<nil>" {
		pickedProjectID = ""
	}
	for i := range projects {
		p := projects[i]
		projectOpts = append(projectOpts, Opt(p.ID, p.Name))
		if p.ID == pickedProjectID || (pickedProjectID != "" && strings.EqualFold(p.Name, pickedProjectID)) {
			cp := p
			selectedProj = &cp
		}
	}

	var selectedFW *domain.Framework
	if selectedProj != nil && deps.Frameworks != nil {
		if fw, fwErr := deps.Frameworks.Get(ctx, selectedProj.FrameworkName); fwErr == nil {
			selectedFW = &fw
		}
	}

	machines, _ := deps.Bridge.ListMachines(ctx)
	eligibleMachines := filterEligibleMachines(machines, selectedProj)
	osOpts := collectOSOptions(eligibleMachines, strSliceVal(defaults, "target_os_types"))

	pickedOS := strSliceVal(values, "target_os_types")
	if len(pickedOS) == 0 {
		pickedOS = strSliceVal(defaults, "target_os_types")
	}
	machineOpts := collectMachineOptions(eligibleMachines, pickedOS, strVal(defaults, "preferred_machine_code"))

	canDistributed := true
	if selectedProj != nil {
		canDistributed = selectedProj.SupportDistributed && (selectedFW == nil || selectedFW.Capabilities.SupportsDistributed())
	}
	parallelismMax := 200.0
	parallelismDesc := "1 表示单机执行；>1 表示平台原生用例队列分布式并发执行"
	if !canDistributed {
		parallelismMax = 1
		parallelismDesc = "该项目或所绑定框架未开启分布式能力，固定以并行数 1 执行"
	}
	defaultParallelism := intVal(defaults, "parallelism", 1)
	if !canDistributed || defaultParallelism < 1 {
		defaultParallelism = 1
	}

	var notices []string
	if selectedProj != nil && selectedFW != nil && !selectedFW.IsActive {
		notices = append(notices, fmt.Sprintf("项目绑定的框架 %s 当前处于停用状态", selectedFW.DisplayName))
	}

	fields := []FormField{
		{
			Key:         "project_id",
			Label:       "项目",
			Widget:      WidgetSelect,
			Required:    true,
			Section:     "基础信息",
			Default:     GetPath(defaults, "project_id"),
			Options:     projectOpts,
			Description: "选择项目后自动沿用该项目绑定的测试框架与动态参数",
		},
		{
			Key:         "target_os_types",
			Label:       "目标系统",
			Widget:      WidgetMultiselect,
			Required:    false,
			Section:     "运行环境",
			Default:     GetPath(defaults, "target_os_types"),
			Options:     osOpts,
			DependsOn:   []string{"project_id"},
			Description: "可选，限制仅在所选操作系统的机器上调度执行",
		},
		{
			Key:         "parallelism",
			Label:       "并行数",
			Widget:      WidgetNumber,
			Required:    true,
			Section:     "运行环境",
			Default:     defaultParallelism,
			DependsOn:   []string{"project_id"},
			Description: parallelismDesc,
			Rules:       FieldRules{Integer: true, Min: FloatPtr(1), Max: FloatPtr(parallelismMax)},
		},
		{
			Key:         "preferred_machine_code",
			Label:       "指定执行机（可选）",
			Widget:      WidgetSelect,
			Section:     "运行环境",
			Default:     GetPath(defaults, "preferred_machine_code"),
			Options:     machineOpts,
			DependsOn:   []string{"project_id", "target_os_types"},
			Description: "留空则从匹配的空闲机器中自动调度",
		},
		{
			Key:         "branch",
			Label:       "代码分支",
			Widget:      WidgetInput,
			Section:     "运行环境",
			Default:     GetPath(defaults, "branch"),
			DependsOn:   []string{"project_id"},
			Rules:       FieldRules{MaxLength: IntPtr(255)},
			Description: "留空使用仓库默认分支",
		},
		{
			Key:     "timeout_seconds",
			Label:   "超时秒数（0 为不限）",
			Widget:  WidgetNumber,
			Section: "运行环境",
			Default: preset("timeout_seconds", 3600),
			Rules:   FieldRules{Integer: true, Min: FloatPtr(0), Max: FloatPtr(604800)},
		},
		{
			Key:     "priority",
			Label:   "优先级",
			Widget:  WidgetNumber,
			Section: "运行环境",
			Default: preset("priority", 1),
			Rules:   FieldRules{Integer: true, Min: FloatPtr(1), Max: FloatPtr(10)},
		},
		{
			Key:         "setup_shell",
			Label:       "前置脚本 Shell",
			Widget:      WidgetSelect,
			Section:     "任务钩子",
			Default:     preset("setup_shell", "auto"),
			Options:     shellModeOptions,
			Description: "任务级前置准备脚本使用的命令行模式",
		},
		{
			Key:         "setup_script",
			Label:       "任务前执行脚本",
			Widget:      WidgetTextarea,
			Section:     "任务钩子",
			Default:     GetPath(defaults, "setup_script"),
			Rules:       FieldRules{MaxLength: IntPtr(10000)},
			Description: "平台级前置准备脚本（支持多行），在工作目录内由 PZAgent 执行",
		},
	}

	// 动态拼接项目绑定测试框架的 ParamSpec 参数字段
	if selectedFW != nil && len(selectedFW.Params) > 0 {
		fwParamFields := frameworkParamFormFields(selectedFW.Params, defaults)
		fields = append(fields, fwParamFields...)
	}

	fields = append(fields,
		FormField{
			Key:         "extra_cli_args",
			Label:       "附加 CLI 参数",
			Widget:      WidgetInput,
			Section:     "框架参数",
			Default:     GetPath(defaults, "extra_cli_args"),
			Rules:       FieldRules{MaxLength: IntPtr(2000)},
			Description: "透传追加到框架命令末尾的原始命令行参数",
		},
		FormField{
			Key:         "teardown_shell",
			Label:       "后置脚本 Shell",
			Widget:      WidgetSelect,
			Section:     "任务钩子",
			Default:     preset("teardown_shell", "auto"),
			Options:     shellModeOptions,
			Description: "任务级后置清理脚本使用的命令行模式",
		},
		FormField{
			Key:         "teardown_script",
			Label:       "任务后执行脚本",
			Widget:      WidgetTextarea,
			Section:     "任务钩子",
			Default:     GetPath(defaults, "teardown_script"),
			Rules:       FieldRules{MaxLength: IntPtr(10000)},
			Description: "任务进入终态后无论成功/失败/取消均执行一次的清理脚本",
		},
	)

	return fields, selectedProj, selectedFW, notices, nil
}

func frameworkParamFormFields(params []domain.ParamSpec, defaults map[string]any) []FormField {
	sorted := make([]domain.ParamSpec, len(params))
	copy(sorted, params)
	sort.SliceStable(sorted, func(i, j int) bool {
		if sorted[i].SortOrder != sorted[j].SortOrder {
			return sorted[i].SortOrder < sorted[j].SortOrder
		}
		return sorted[i].Key < sorted[j].Key
	})

	out := make([]FormField, 0, len(sorted))
	for _, p := range sorted {
		key := "params." + p.Key
		f := FormField{
			Key:         key,
			Label:       p.Label,
			Required:    p.Required,
			DependsOn:   []string{"project_id"},
			Default:     p.DefaultValue,
			Description: p.Description,
			Section:     "框架参数",
		}
		if saved := GetPath(defaults, key); saved != nil {
			f.Default = saved
		}

		opts := make([]Option, 0, len(p.Options))
		for _, rawOpt := range p.Options {
			if m, ok := rawOpt.(map[string]any); ok {
				v := m["value"]
				lbl := fmt.Sprint(m["label"])
				if lbl == "<nil>" || strings.TrimSpace(lbl) == "" {
					lbl = fmt.Sprint(v)
				}
				opts = append(opts, Opt(v, lbl))
			} else {
				opts = append(opts, Opt(rawOpt, fmt.Sprint(rawOpt)))
			}
		}

		switch p.FieldType {
		case "int":
			f.Widget = WidgetNumber
			f.Rules = FieldRules{Integer: true}
		case "float":
			f.Widget = WidgetNumber
		case "boolean":
			f.Widget = WidgetSwitch
			if f.Default == nil {
				f.Default = false
			}
		case "select":
			f.Options = opts
			f.Widget = PickChoiceWidget(opts)
		case "multi_select":
			f.Options = opts
			f.Widget = WidgetMultiselect
		default:
			if len(opts) > 0 {
				f.Options = opts
				f.Widget = WidgetSelect
			} else {
				f.Widget = WidgetInput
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
	allowed := make(map[string]struct{}, len(proj.MachineCodes))
	for _, c := range proj.MachineCodes {
		allowed[c] = struct{}{}
	}
	out := make([]domain.Machine, 0, len(machines))
	for _, m := range machines {
		if _, ok := allowed[m.MachineCode]; ok {
			out = append(out, m)
		}
	}
	return out
}

func collectOSOptions(machines []domain.Machine, saved []string) []Option {
	seen := make(map[string]struct{})
	var opts []Option
	for _, m := range machines {
		osName := strings.TrimSpace(m.OSType)
		if osName == "" {
			continue
		}
		if _, ok := seen[osName]; ok {
			continue
		}
		seen[osName] = struct{}{}
		opts = append(opts, Opt(osName, osName))
	}
	for _, s := range saved {
		if _, ok := seen[s]; !ok {
			seen[s] = struct{}{}
			opts = append(opts, Opt(s, s+"（历史配置）"))
		}
	}
	if len(opts) == 0 {
		opts = []Option{
			Opt("windows", "windows"),
			Opt("linux", "linux"),
		}
	}
	return opts
}

func collectMachineOptions(machines []domain.Machine, targetOS []string, savedCode string) []Option {
	osSet := make(map[string]struct{}, len(targetOS))
	for _, o := range targetOS {
		osSet[strings.ToLower(strings.TrimSpace(o))] = struct{}{}
	}
	seen := make(map[string]struct{})
	opts := make([]Option, 0, len(machines))
	for _, m := range machines {
		if len(osSet) > 0 {
			if _, ok := osSet[strings.ToLower(strings.TrimSpace(m.OSType))]; !ok {
				continue
			}
		}
		label := m.MachineCode
		if strings.TrimSpace(m.Hostname) != "" && m.Hostname != m.MachineCode {
			label = fmt.Sprintf("%s (%s / %s / %s)", m.Hostname, m.MachineCode, m.OSType, m.AgentStatus)
		} else {
			label = fmt.Sprintf("%s (%s / %s)", m.MachineCode, m.OSType, m.AgentStatus)
		}
		seen[m.MachineCode] = struct{}{}
		opts = append(opts, Opt(m.MachineCode, label))
	}
	if savedCode != "" {
		if _, ok := seen[savedCode]; !ok {
			opts = append(opts, Opt(savedCode, savedCode+"（历史配置）"))
		}
	}
	return opts
}

// projectFrameworkSummary 生成确认卡片顶部展示的项目绑定框架摘要。
func projectFrameworkSummary(proj *domain.Project, fw *domain.Framework) []SummaryItem {
	if proj == nil {
		return nil
	}
	fwName := proj.FrameworkName
	if fw != nil && strings.TrimSpace(fw.DisplayName) != "" {
		fwName = fw.DisplayName
	}
	return []SummaryItem{
		{Label: "项目", Value: proj.Name},
		{Label: "测试框架", Value: fwName + "（由项目决定）"},
	}
}
