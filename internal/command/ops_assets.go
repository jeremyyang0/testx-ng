package command

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"math"
	"net/http"
	"strings"
	"time"

	"testx/internal/domain"
	"testx/internal/service"
)

const (
	machineExecDefaultTimeout = 60
	machineExecMaxTimeout     = 120
	machineExecMaxOutputRunes = 20000
)

var (
	projectTypeOptions     = []Option{Opt("web", "Web UI"), Opt("api", "API 接口"), Opt("desktop", "桌面客户端"), Opt("mobile", "移动端"), Opt("performance", "性能测试"), Opt("other", "其他")}
	paramFieldTypeOptions  = []Option{Opt("string", "文本"), Opt("int", "整数"), Opt("float", "浮点数"), Opt("boolean", "开关"), Opt("select", "单选下拉"), Opt("multi_select", "多选")}
	paramApplyStageOptions = []Option{Opt("run", "执行阶段 (run)"), Opt("collect", "收集阶段 (collect)"), Opt("both", "收集 + 执行 (both)")}
)

// --- 项目管理命令 ---

func projectBaseFields(ctx context.Context, deps Deps, ex *domain.Project) ([]FormField, error) {
	var fwOpts, machOpts []Option
	defFW := ""
	if deps.Frameworks != nil {
		fws, err := deps.Frameworks.List(ctx)
		if err != nil {
			return nil, WrapError(http.StatusInternalServerError, "查询框架列表失败", err)
		}
		for _, fw := range fws {
			if fw.IsActive || (ex != nil && strings.EqualFold(fw.Name, ex.FrameworkName)) {
				lbl := fw.DisplayName
				if !fw.IsActive {
					lbl += "（已停用）"
				}
				fwOpts = append(fwOpts, Opt(fw.Name, lbl))
				if defFW == "" && fw.IsActive {
					defFW = fw.Name
				}
			}
		}
	}
	if deps.Bridge != nil {
		if ms, err := deps.Bridge.ListMachines(ctx); err == nil {
			machOpts = collectMachineOptions(ms, nil, "")
		}
	}
	var nameDef, descDef, repoDef, typesDef, machDef any
	distDef, failDef, covDef := false, true, 0.0
	if ex != nil {
		defFW = orStr(ex.FrameworkName, defFW)
		nameDef, descDef, repoDef, typesDef, machDef = ex.Name, ex.Description, ex.Repository, ex.ProjectTypes, ex.MachineCodes
		distDef, failDef, covDef = ex.SupportDistributed, ex.RequireFailureHandling, ex.AutomationCoverage
	}
	return []FormField{
		fText("name", "项目名称", "基础信息", true, nameDef, 120, ""),
		fArea("description", "项目描述", "基础信息", false, descDef, 2000, ""),
		fText("repository", "代码仓库地址", "基础信息", false, repoDef, 500, "支持 HTTP/HTTPS/SSH Git 仓库地址，留空则不自动同步仓库"),
		fChoice("project_types", "项目类型", WidgetMultiselect, "基础信息", false, typesDef, projectTypeOptions, ""),
		fChoice("framework_name", "测试框架", WidgetSelect, "基础信息", true, defFW, fwOpts, "项目强绑定的测试框架，新建任务与任务模板自动沿用"),
		fChoice("machine_codes", "绑定测试机池（可选）", WidgetMultiselect, "运行设置", false, machDef, machOpts, "留空表示可使用资源池中的任意在线机器"),
		fSwitch("support_distributed", "支持分布式运行", "运行设置", distDef, ""),
		fSwitch("require_failure_handling", "任务失败后需要登记失败原因", "运行设置", failDef, ""),
		fNum("automation_coverage", "自动化覆盖率 (%)", "运行设置", false, covDef, false, FloatPtr(0), FloatPtr(100), ""),
	}, nil
}

func projectTargetInfo(p domain.Project) TargetInfo {
	return TargetInfo{
		Items: []SummaryItem{{Label: "项目", Value: p.Name}, {Label: "项目 ID", Value: p.ID}, {Label: "测试框架", Value: p.FrameworkName}},
		Refs:  map[string]any{"project_id": p.ID, "project_path": "/project/management"},
	}
}

func projectCommands(deps Deps) []Command {
	dupCheck := func(ctx context.Context, name, excludeID string) map[string]string {
		if t := strings.TrimSpace(name); t != "" {
			if list, err := deps.Bridge.ListProjects(ctx); err == nil {
				for _, p := range list {
					if p.ID != excludeID && strings.EqualFold(strings.TrimSpace(p.Name), t) {
						return map[string]string{"name": "项目名称已存在"}
					}
				}
			}
		}
		return nil
	}
	saveProject := func(ctx context.Context, id string, p map[string]any, isUpdate bool) (CommandResult, error) {
		proj := domain.Project{RequireFailureHandling: true}
		if err := decodeJSONInto(p, &proj); err != nil {
			return CommandResult{}, WrapError(http.StatusUnprocessableEntity, "项目参数格式错误", err)
		}
		proj.ID = id
		var (
			saved domain.Project
			err   error
		)
		if isUpdate {
			saved, err = deps.Bridge.UpdateProject(ctx, proj)
		} else {
			saved, err = deps.Bridge.CreateProject(ctx, proj)
		}
		if err != nil {
			return CommandResult{}, mapServiceError(err, map[bool]string{true: "项目不存在", false: "关联框架不存在"}[isUpdate], "项目名称已存在")
		}
		return CommandResult{Data: saved, Message: map[bool]string{true: "项目已更新", false: "项目创建成功"}[isUpdate], Summary: map[string]any{"project_id": saved.ID, "project_path": "/project/management"}}, nil
	}

	return []Command{
		&Spec{
			Info: Meta{
				ID: "project.create", Domain: "project", Label: "新建项目",
				Summary: "创建自动化测试项目，绑定测试框架、代码仓库、测试机池与分布式设置", Keywords: []string{"项目", "新建项目", "创建项目", "project"},
				Mode: ModeWrite, Batchable: true, Permission: Permission{http.MethodPost, "/api/v1/projects"}, FormTitle: "新建项目", SubmitLabel: "创建项目",
			},
			FieldsFn: func(ctx context.Context, _ CommandContext, _ map[string]any) ([]FormField, error) {
				return projectBaseFields(ctx, deps, nil)
			},
			CheckFn: func(ctx context.Context, _ CommandContext, v map[string]any) (map[string]string, error) {
				return dupCheck(ctx, strVal(v, "name"), ""), nil
			},
			ValidateFn: func(_ context.Context, _ CommandContext, p map[string]any) error {
				return requireFields(p, "项目参数校验未通过", "name", "请填写项目名称", "framework_name", "请选择测试框架")
			},
			ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
				return saveProject(ctx, "", p, false)
			},
		},
		&Spec{
			Info: Meta{
				ID: "project.update", Domain: "project", Label: "编辑项目",
				Summary: "修改项目名称、代码仓库、绑定的测试框架、机器池及分布式设置", Keywords: []string{"编辑项目", "修改项目", "更新项目", "改仓库", "切换框架"},
				Mode: ModeWrite, Batchable: true, Permission: Permission{http.MethodPut, "/api/v1/projects/{id}"}, FormTitle: "编辑项目", SubmitLabel: "保存修改",
			},
			FieldsFn: func(ctx context.Context, _ CommandContext, v map[string]any) ([]FormField, error) {
				var ex *domain.Project
				if id := strVal(v, "project_id"); id != "" {
					p, err := deps.Bridge.GetProject(ctx, id)
					if err != nil {
						return nil, mapServiceError(err, "项目不存在", "")
					}
					ex = &p
				}
				base, err := projectBaseFields(ctx, deps, ex)
				return append([]FormField{fReadonly("project_id", "项目 ID")}, base...), err
			},
			PrecheckFn: entityPrecheck("project_id", "项目 ID", "项目不存在", deps.Bridge.GetProject, nil),
			TargetFn: entityTarget("project_id", "项目不存在", deps.Bridge.GetProject, func(p domain.Project, v map[string]any) TargetInfo {
				info := projectTargetInfo(p)
				if nf := strVal(v, "framework_name"); nf != "" && !strings.EqualFold(nf, p.FrameworkName) {
					info.Notices = []string{fmt.Sprintf("切换测试框架（%s -> %s）不影响历史任务，后续新建任务将按新框架执行。", p.FrameworkName, nf)}
				}
				return info
			}),
			CheckFn: func(ctx context.Context, _ CommandContext, v map[string]any) (map[string]string, error) {
				return dupCheck(ctx, strVal(v, "name"), strVal(v, "project_id")), nil
			},
			ValidateFn: func(_ context.Context, _ CommandContext, p map[string]any) error {
				return requireFields(p, "项目参数校验未通过", "project_id", "请填写项目 ID", "name", "请填写项目名称", "framework_name", "请选择测试框架")
			},
			ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
				return saveProject(ctx, strVal(p, "project_id"), p, true)
			},
		},
		deleteCmd(
			Meta{
				ID: "project.delete", Domain: "project", Label: "删除项目",
				Summary: "永久删除项目（会级联清理关联数据，操作不可逆）", Keywords: []string{"删除项目", "delete project"},
				Mode: ModeWrite, Danger: true, Permission: Permission{http.MethodDelete, "/api/v1/projects/{id}"}, FormTitle: "删除项目", SubmitLabel: "确认删除",
			},
			"project_id", "项目 ID", "项目不存在", "删除项目属于高危不可逆操作，请确认该项目不再使用。", "项目已删除",
			deps.Bridge.GetProject, nil, projectTargetInfo, deps.Bridge.DeleteProject, "project_id",
		),
	}
}

// --- 测试框架与参数命令 ---

func frameworkTargetInfo(fw domain.Framework) TargetInfo {
	return TargetInfo{
		Items: []SummaryItem{{Label: "框架名称", Value: fw.DisplayName}, {Label: "框架标识", Value: fw.Name}, {Label: "参数数量", Value: len(fw.Params)}},
		Refs:  map[string]any{"framework_name": fw.Name, "framework_path": "/test/framework"},
	}
}

func frameworkFields(ex *domain.Framework) []FormField {
	var dispDef, descDef, runDef, colDef any
	activeDef, shellDef := true, "auto"
	nameF := fText("name", "框架标识", "基础信息", true, nil, 100, "")
	nameF.Rules.Pattern, nameF.Rules.PatternMessage = `[A-Za-z0-9_.-]+`, "仅支持字母、数字、下划线、点或连字符"
	if ex != nil {
		nameF = fReadonly("name", "框架标识")
		dispDef, descDef, activeDef, shellDef = ex.DisplayName, ex.Description, ex.IsActive, orStr(ex.ExecutionSpec.Shell, "auto")
		runDef, colDef = ex.ExecutionSpec.Commands.Run.Default, ex.ExecutionSpec.Commands.Collect.Default
	}
	return []FormField{
		nameF, fText("display_name", "展示名称", "基础信息", true, dispDef, 150, ""),
		fArea("description", "框架描述", "基础信息", false, descDef, 2000, ""), fSwitch("is_active", "启用", "基础信息", activeDef, ""),
		fChoice("shell", "默认命令行模式", WidgetSelect, "执行配方", false, shellDef, shellModeOptions, ""),
		fArea("run_command", "执行命令模板", "执行配方", true, runDef, 4000, ""), fArea("collect_command", "收集命令模板（可选）", "执行配方", false, colDef, 4000, ""),
	}
}

func parseParamDefaultText(raw, fieldType string) (any, string) {
	t := strings.TrimSpace(raw)
	if t == "" {
		return nil, ""
	}
	switch fieldType {
	case "int", "float":
		n, ok := parseNumber(t)
		if !ok || (fieldType == "int" && math.Trunc(n) != n) {
			return nil, map[string]string{"int": "整数参数的默认值必须是整数", "float": "浮点数参数的默认值必须是有效数字"}[fieldType]
		}
		if fieldType == "int" {
			return int(n), ""
		}
		return n, ""
	case "boolean":
		if b, ok := parseBoolString(t); ok {
			return b, ""
		}
		return nil, "开关参数的默认值请填写 true 或 false"
	case "multi_select":
		var out []any
		for _, p := range strings.Split(strings.ReplaceAll(t, "，", ","), ",") {
			if s := strings.TrimSpace(p); s != "" {
				out = append(out, s)
			}
		}
		return out, ""
	}
	return t, ""
}

func paramFormFields(ex *domain.ParamSpec, keyEditable bool) []FormField {
	var keyDef, lblDef, descDef, optsDef, defDef any
	ftDef, stageDef, reqDef, clrDef, sortDef := "string", "run", false, false, 0
	if ex != nil {
		keyDef, lblDef, descDef, ftDef, stageDef = ex.Key, ex.Label, ex.Description, orStr(ex.FieldType, "string"), orStr(ex.ApplyStage, "run")
		reqDef, clrDef, sortDef = ex.Required, ex.ClearOnRetry, ex.SortOrder
		if len(ex.Options) > 0 {
			lines := make([]string, len(ex.Options))
			for i, o := range ex.Options {
				lines[i] = fmt.Sprint(o)
			}
			optsDef = strings.Join(lines, "\n")
		}
		if ex.DefaultValue != nil {
			defDef = fmt.Sprint(ex.DefaultValue)
		}
	}
	keyF := fText("key", "参数键（如 -m、--job-start）", "", true, keyDef, 100, "")
	keyF.Readonly = !keyEditable
	optsF := fArea("options_text", "候选项（每行一个）", "", false, optsDef, 5000, "")
	optsF.RequiredWhen = map[string]any{"field_type": []any{"select", "multi_select"}}
	return []FormField{
		fReadonly("framework_name", "框架标识"), keyF, fText("label", "参数名", "", true, lblDef, 150, ""),
		fChoice("field_type", "参数类型", WidgetSelect, "", true, ftDef, paramFieldTypeOptions, ""),
		fChoice("apply_stage", "适用阶段", WidgetRadio, "", false, stageDef, paramApplyStageOptions, ""),
		fSwitch("required", "是否必填", "", reqDef, ""), fSwitch("clear_on_retry", "重跑自动清理", "", clrDef, ""), optsF,
		fText("default_text", "默认值", "", false, defDef, 1000, "整数填整数，开关填 true/false，多选用逗号分隔"),
		fArea("description", "参数描述", "", false, descDef, 2000, ""), fNum("sort_order", "排序", "", false, sortDef, true, FloatPtr(0), FloatPtr(9999), ""),
	}
}

func paramFromPayload(p map[string]any) (domain.ParamSpec, error) {
	if raw := p["param"]; raw != nil {
		var ps domain.ParamSpec
		if err := decodeJSONInto(raw, &ps); err != nil {
			return domain.ParamSpec{}, NewFieldError(http.StatusUnprocessableEntity, "参数结构不合法", map[string]string{"param": err.Error()})
		}
		return ps, nil
	}
	ps := domain.ParamSpec{FieldType: "string"}
	_ = decodeJSONInto(p, &ps)
	ps.FieldType = orStr(strings.TrimSpace(ps.FieldType), "string")
	if len(ps.Options) == 0 {
		seen := map[string]struct{}{}
		for _, line := range strings.Split(strings.ReplaceAll(rawStrVal(p, "options_text"), "\r\n", "\n"), "\n") {
			if s := strings.TrimSpace(line); s != "" {
				if _, dup := seen[s]; !dup {
					seen[s], ps.Options = struct{}{}, append(ps.Options, s)
				}
			}
		}
	}
	if _, hasDef := p["default_value"]; !hasDef {
		if parsed, msg := parseParamDefaultText(rawStrVal(p, "default_text"), ps.FieldType); msg != "" {
			return domain.ParamSpec{}, NewFieldError(http.StatusUnprocessableEntity, msg, map[string]string{"default_text": msg})
		} else {
			ps.DefaultValue = parsed
		}
	}
	return ps, nil
}

func frameworkCommands(deps Deps) []Command {
	if deps.Frameworks == nil {
		return nil
	}
	saveFW := func(ctx context.Context, p map[string]any, isUpdate bool) (CommandResult, error) {
		fw := domain.Framework{IsActive: true}
		if err := decodeJSONInto(p, &fw); err != nil {
			return CommandResult{}, WrapError(http.StatusUnprocessableEntity, "框架配置格式不合法", err)
		}
		if p["execution_spec"] == nil {
			fw.ExecutionSpec.Commands.Run.Default = orStr(strings.TrimSpace(rawStrVal(p, "run_command")), fw.ExecutionSpec.Commands.Run.Default)
			fw.ExecutionSpec.Commands.Collect.Default = orStr(strings.TrimSpace(rawStrVal(p, "collect_command")), fw.ExecutionSpec.Commands.Collect.Default)
			fw.ExecutionSpec.Shell = orStr(strVal(p, "shell"), fw.ExecutionSpec.Shell)
		}
		var (
			saved domain.Framework
			err   error
		)
		if isUpdate {
			saved, err = deps.Frameworks.Update(ctx, fw)
		} else {
			saved, err = deps.Frameworks.Register(ctx, fw)
		}
		if err != nil {
			return CommandResult{}, mapServiceError(err, "框架不存在", "框架标识已存在")
		}
		return CommandResult{Data: saved, Message: map[bool]string{true: "测试框架已更新", false: "测试框架注册成功"}[isUpdate], Summary: map[string]any{"framework_name": saved.Name, "framework_path": "/test/framework"}}, nil
	}
	validateFW := func(_ context.Context, _ CommandContext, p map[string]any) error {
		return requireFields(p, "框架参数校验未通过", "name", "请填写框架标识", "display_name", "请填写展示名称")
	}
	checkParam := func(_ context.Context, _ CommandContext, v map[string]any) (map[string]string, error) {
		if _, msg := parseParamDefaultText(rawStrVal(v, "default_text"), strVal(v, "field_type")); msg != "" {
			return map[string]string{"default_text": msg}, nil
		}
		return nil, nil
	}
	paramMut := func(op, okMsg, notFound, conflict string) func(context.Context, CommandContext, map[string]any) (CommandResult, error) {
		return func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
			fwName, key := strVal(p, "framework_name"), strVal(p, "key")
			var (
				fw  domain.Framework
				err error
			)
			if op == "delete" {
				fw, err = deps.Frameworks.DeleteParam(ctx, fwName, key)
			} else {
				ps, perr := paramFromPayload(p)
				if perr != nil {
					return CommandResult{}, perr
				}
				key = orStr(key, ps.Key)
				if op == "create" {
					fw, err = deps.Frameworks.AddParam(ctx, fwName, ps)
				} else {
					fw, err = deps.Frameworks.UpdateParam(ctx, fwName, key, ps)
				}
			}
			if err != nil {
				return CommandResult{}, mapServiceError(err, notFound, conflict)
			}
			return CommandResult{Data: fw, Message: okMsg, Summary: map[string]any{"framework_name": fw.Name, "param_key": key}}, nil
		}
	}

	return []Command{
		&Spec{
			Info: Meta{
				ID: "framework.create", Domain: "framework", Label: "注册测试框架",
				Summary: "在平台中心注册一个新的测试框架（含能力声明、跨 OS 执行配方与参数定义）", Keywords: []string{"框架", "注册框架", "新建框架", "framework"},
				Mode: ModeWrite, Batchable: true, Permission: Permission{http.MethodPost, "/api/v1/frameworks"}, FormTitle: "注册测试框架", SubmitLabel: "注册框架",
			},
			FieldsFn: func(context.Context, CommandContext, map[string]any) ([]FormField, error) {
				return frameworkFields(nil), nil
			},
			ValidateFn: validateFW, ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
				return saveFW(ctx, p, false)
			},
		},
		&Spec{
			Info: Meta{
				ID: "framework.update", Domain: "framework", Label: "更新测试框架",
				Summary: "更新已注册测试框架的基础信息、能力声明、执行配方或参数定义", Keywords: []string{"更新框架", "编辑框架", "修改框架", "update framework"},
				Mode: ModeWrite, Batchable: true, Permission: Permission{http.MethodPut, "/api/v1/frameworks/{name}"}, FormTitle: "编辑测试框架", SubmitLabel: "保存修改",
			},
			FieldsFn: func(ctx context.Context, _ CommandContext, v map[string]any) ([]FormField, error) {
				if name := strVal(v, "name"); name != "" {
					fw, err := deps.Frameworks.Get(ctx, name)
					if err != nil {
						return nil, mapServiceError(err, "框架不存在", "")
					}
					return frameworkFields(&fw), nil
				}
				return frameworkFields(&domain.Framework{}), nil
			},
			PrecheckFn: entityPrecheck("name", "框架标识", "框架不存在", deps.Frameworks.Get, nil),
			TargetFn:   entityTarget("name", "框架不存在", deps.Frameworks.Get, func(fw domain.Framework, _ map[string]any) TargetInfo { return frameworkTargetInfo(fw) }),
			FromFormFn: func(ctx context.Context, _ CommandContext, v map[string]any) (map[string]any, error) {
				ex, err := deps.Frameworks.Get(ctx, strVal(v, "name"))
				if err != nil {
					return nil, mapServiceError(err, "框架不存在", "")
				}
				spec := ex.ExecutionSpec
				spec.Shell = orStr(strVal(v, "shell"), spec.Shell)
				spec.Commands.Run.Default = orStr(strings.TrimSpace(rawStrVal(v, "run_command")), spec.Commands.Run.Default)
				spec.Commands.Collect.Default = rawStrVal(v, "collect_command")
				return map[string]any{"name": ex.Name, "display_name": strVal(v, "display_name"), "description": rawStrVal(v, "description"), "is_active": boolVal(v, "is_active", ex.IsActive), "capabilities": ex.Capabilities, "execution_spec": spec, "retry_config": ex.RetryConfig, "params": ex.Params}, nil
			},
			ValidateFn: validateFW, ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
				return saveFW(ctx, p, true)
			},
		},
		deleteCmd(
			Meta{
				ID: "framework.delete", Domain: "framework", Label: "删除测试框架",
				Summary: "从平台删除指定测试框架配置", Keywords: []string{"删除框架", "delete framework"},
				Mode: ModeWrite, Danger: true, Permission: Permission{http.MethodDelete, "/api/v1/frameworks/{name}"}, FormTitle: "删除测试框架", SubmitLabel: "确认删除",
			},
			"name", "框架标识", "框架不存在", "删除框架后，若仍有项目绑定该框架将无法创建新任务。", "测试框架已删除",
			deps.Frameworks.Get, nil, frameworkTargetInfo, deps.Frameworks.Delete, "framework_name",
		),
		&Spec{
			Info: Meta{
				ID: "framework.param_create", Domain: "framework", Label: "新增框架参数",
				Summary: "为指定测试框架添加动态表单与 CLI 参数定义", Keywords: []string{"框架参数", "新增参数", "framework param"},
				Mode: ModeWrite, Batchable: true, Permission: Permission{http.MethodPost, "/api/v1/frameworks/{name}/params"}, FormTitle: "新增框架参数", SubmitLabel: "添加参数",
			},
			FieldsFn: func(context.Context, CommandContext, map[string]any) ([]FormField, error) {
				return paramFormFields(nil, true), nil
			},
			PrecheckFn: entityPrecheck("framework_name", "框架标识", "框架不存在", deps.Frameworks.Get, nil), CheckFn: checkParam,
			ExecuteFn: paramMut("create", "框架参数已添加", "框架不存在", "参数键已存在"),
		},
		&Spec{
			Info: Meta{
				ID: "framework.param_update", Domain: "framework", Label: "更新框架参数",
				Summary: "修改指定测试框架的单个参数元数据", Keywords: []string{"更新框架参数", "编辑参数"},
				Mode: ModeWrite, Batchable: true, Permission: Permission{http.MethodPut, "/api/v1/frameworks/{name}/params/{key}"}, FormTitle: "编辑框架参数", SubmitLabel: "保存参数",
			},
			FieldsFn: func(ctx context.Context, _ CommandContext, v map[string]any) ([]FormField, error) {
				var ex *domain.ParamSpec
				if fw, err := deps.Frameworks.Get(ctx, strVal(v, "framework_name")); err == nil {
					for i := range fw.Params {
						if fw.Params[i].Key == strVal(v, "key") {
							cp := fw.Params[i]
							ex = &cp
							break
						}
					}
				}
				return paramFormFields(ex, false), nil
			},
			CheckFn: checkParam, ExecuteFn: paramMut("update", "框架参数已更新", "框架或参数不存在", ""),
		},
		&Spec{
			Info: Meta{
				ID: "framework.param_delete", Domain: "framework", Label: "删除框架参数",
				Summary: "删除指定测试框架中的某个参数定义", Keywords: []string{"删除框架参数", "移除参数"},
				Mode: ModeWrite, Danger: true, Batchable: true, Permission: Permission{http.MethodDelete, "/api/v1/frameworks/{name}/params/{key}"}, FormTitle: "删除框架参数", SubmitLabel: "确认删除",
			},
			FieldsFn: func(context.Context, CommandContext, map[string]any) ([]FormField, error) {
				return []FormField{fReadonly("framework_name", "框架标识"), fReadonly("key", "参数键")}, nil
			},
			ExecuteFn: paramMut("delete", "框架参数已删除", "框架或参数不存在", ""),
		},
	}
}

// --- 测试机器运维与远程命令 ---

func checkAgentReady(m domain.Machine) error {
	if strings.TrimSpace(m.AdvertiseHost) == "" || m.APIPort <= 0 {
		return NewError(http.StatusBadGateway, "目标机器未上报有效 PZAgent 控制面地址")
	}
	return nil
}

func postPZAgent(ctx context.Context, deps Deps, code, path string, body any, timeout time.Duration) (*http.Response, error) {
	m, err := deps.Bridge.GetMachine(ctx, code)
	if err != nil {
		return nil, mapServiceError(err, "机器不存在", "")
	}
	if err := checkAgentReady(m); err != nil {
		return nil, err
	}
	raw, _ := json.Marshal(body)
	client := deps.HTTPClient
	if client == nil {
		client = &http.Client{Timeout: timeout}
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, fmt.Sprintf("http://%s:%d%s", strings.TrimSpace(m.AdvertiseHost), m.APIPort, path), bytes.NewReader(raw))
	if err != nil {
		return nil, WrapError(http.StatusBadGateway, "构造 PZAgent 请求失败", err)
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := client.Do(req)
	if err != nil {
		return nil, WrapError(http.StatusBadGateway, "连接目标 PZAgent 失败: "+err.Error(), err)
	}
	return resp, nil
}

func machineTargetInfo(m domain.Machine, notice string) TargetInfo {
	ti := TargetInfo{
		Items: []SummaryItem{{Label: "机器码", Value: m.MachineCode}, {Label: "主机名", Value: m.Hostname}, {Label: "操作系统", Value: m.OSType}, {Label: "在线状态", Value: m.AgentStatus}, {Label: "执行状态", Value: m.ExecutionStatus}},
		Refs:  map[string]any{"machine_code": m.MachineCode, "machine_path": "/test/machines"},
	}
	if notice != "" {
		ti.Notices = []string{notice}
	}
	return ti
}

func machineCommands(deps Deps) []Command {
	precheckAgent := entityPrecheck("machine_code", "机器码", "机器不存在", deps.Bridge.GetMachine, checkAgentReady)
	return []Command{
		&Spec{
			Info: Meta{
				ID: "machine.maintenance", Domain: "machine", Label: "切换机器维护模式",
				Summary: "开启或关闭测试机维护模式（维护期间停止向该机器派发新任务）", Keywords: []string{"维护", "机器维护", "暂停调度", "maintenance"},
				Mode: ModeWrite, Batchable: true, Permission: Permission{http.MethodPost, "/api/v1/machines/{machine_code}/maintenance"}, FormTitle: "切换机器维护模式", SubmitLabel: "保存状态",
			},
			FieldsFn: func(ctx context.Context, _ CommandContext, v map[string]any) ([]FormField, error) {
				enDef := true
				if m, err := deps.Bridge.GetMachine(ctx, strVal(v, "machine_code")); err == nil {
					enDef = m.ExecutionStatus != "maintenance"
				}
				return []FormField{fReadonly("machine_code", "机器码"), fSwitch("enabled", "开启维护模式", "运维控制", enDef, ""), fText("reason", "维护原因（可选）", "运维控制", false, nil, 300, "")}, nil
			},
			PrecheckFn: precheckAgent,
			TargetFn:   entityTarget("machine_code", "机器不存在", deps.Bridge.GetMachine, func(m domain.Machine, _ map[string]any) TargetInfo { return machineTargetInfo(m, "") }),
			ValidateFn: func(_ context.Context, _ CommandContext, p map[string]any) error {
				return requireFields(p, "缺少机器码", "machine_code", "请填写机器码")
			},
			ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
				code, enabled := strVal(p, "machine_code"), boolVal(p, "enabled", true)
				resp, err := postPZAgent(ctx, deps, code, "/api/v1/agent/maintenance", map[string]any{"enabled": enabled, "reason": strVal(p, "reason")}, 15*time.Second)
				if err != nil {
					return CommandResult{}, err
				}
				defer resp.Body.Close()
				if resp.StatusCode < 200 || resp.StatusCode >= 300 {
					rb, _ := io.ReadAll(io.LimitReader(resp.Body, 4096))
					return CommandResult{}, NewError(http.StatusBadGateway, fmt.Sprintf("PZAgent 维护模式切换失败 (HTTP %d): %s", resp.StatusCode, strings.TrimSpace(string(rb))))
				}
				status := map[bool]string{true: "maintenance", false: "idle"}[enabled]
				_ = deps.Bridge.UpdateMachineStatus(ctx, code, status)
				return CommandResult{Data: map[string]any{"machine_code": code, "maintenance": enabled, "execution_status": status}, Message: map[bool]string{true: "已开启维护模式", false: "已退出维护模式"}[enabled], Summary: map[string]any{"machine_code": code, "maintenance": enabled}}, nil
			},
		},
		&Spec{
			Info: Meta{
				ID: "machine.exec", Domain: "machine", Label: "在测试机执行远程命令",
				Summary: "通过 PZAgent 在目标测试机同步执行 Shell 命令并返回截断后的输出与退出码", Keywords: []string{"执行命令", "终端", "shell", "cmd", "powershell", "bash", "远程调试", "exec"},
				Mode: ModeWrite, Danger: true, Permission: Permission{http.MethodPost, "/api/v1/machines/{machine_code}/debug/commands"}, FormTitle: "在测试机执行远程命令", SubmitLabel: "确认执行",
			},
			FieldsFn: func(ctx context.Context, _ CommandContext, v map[string]any) ([]FormField, error) {
				defSh, shOpts := "auto", shellModeOptions
				if m, err := deps.Bridge.GetMachine(ctx, strVal(v, "machine_code")); err == nil {
					if lower := strings.ToLower(strings.TrimSpace(m.OSType)); strings.HasPrefix(lower, "win") {
						defSh, shOpts = "cmd", []Option{Opt("cmd", "CMD"), Opt("powershell", "PowerShell"), Opt("auto", "自动")}
					} else if lower != "" {
						defSh, shOpts = "bash", []Option{Opt("bash", "Bash"), Opt("sh", "sh"), Opt("powershell", "PowerShell (pwsh)"), Opt("auto", "自动")}
					}
				}
				return []FormField{
					fReadonly("machine_code", "机器码"), fChoice("shell", "命令行模式", WidgetSelect, "命令配置", true, defSh, shOpts, ""),
					fText("cwd", "工作目录（可选）", "命令配置", false, nil, 500, ""),
					fNum("timeout_seconds", "超时秒数", "命令配置", false, machineExecDefaultTimeout, true, FloatPtr(1), FloatPtr(machineExecMaxTimeout), ""),
					fArea("command", "执行命令 / 多行脚本", "命令配置", true, nil, 10000, ""),
				}, nil
			},
			PrecheckFn: precheckAgent,
			TargetFn: entityTarget("machine_code", "机器不存在", deps.Bridge.GetMachine, func(m domain.Machine, _ map[string]any) TargetInfo {
				return machineTargetInfo(m, "将在目标测试机真实执行该命令，请确认脚本内容安全无误。")
			}),
			ValidateFn: func(_ context.Context, _ CommandContext, p map[string]any) error {
				return requireFields(p, "远程命令参数不合法", "machine_code", "请填写机器码", "command", "请填写执行命令")
			},
			ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
				code := strVal(p, "machine_code")
				timeoutSecs := clampInt(intVal(p, "timeout_seconds", machineExecDefaultTimeout), 1, machineExecMaxTimeout, machineExecDefaultTimeout)
				reqBody := map[string]any{"command": rawStrVal(p, "command"), "timeout_seconds": timeoutSecs, "shell": orStr(domain.NormalizeShell(strVal(p, "shell")), "auto")}
				if cwd := strVal(p, "cwd"); cwd != "" {
					reqBody["cwd"] = cwd
				}
				reqCtx, cancel := context.WithTimeout(ctx, time.Duration(timeoutSecs+15)*time.Second)
				defer cancel()
				resp, err := postPZAgent(reqCtx, deps, code, "/api/v1/agent/debug/commands", reqBody, 0)
				if err != nil {
					return CommandResult{}, err
				}
				defer resp.Body.Close()
				if resp.StatusCode != http.StatusOK {
					detail, _ := io.ReadAll(io.LimitReader(resp.Body, 2048))
					return CommandResult{}, NewError(http.StatusBadGateway, fmt.Sprintf("PZAgent 调试命令请求失败 (HTTP %d): %s", resp.StatusCode, strings.TrimSpace(string(detail))))
				}
				var (
					execID           string
					rc               *int
					timedOut, killed bool
					errs             []string
					out              strings.Builder
				)
				sc := bufio.NewScanner(resp.Body)
				sc.Buffer(make([]byte, 0, 64*1024), 1024*1024)
				for sc.Scan() {
					line := strings.TrimSpace(sc.Text())
					if line == "" {
						continue
					}
					var evt map[string]any
					if json.Unmarshal([]byte(line), &evt) != nil {
						out.WriteString(line + "\n")
						continue
					}
					switch strVal(evt, "type") {
					case "started":
						execID = strVal(evt, "execution_id")
					case "stdout", "stderr":
						out.WriteString(rawStrVal(evt, "data"))
					case "error":
						msg := orStr(strVal(evt, "message"), "执行错误")
						errs = append(errs, msg)
						out.WriteString("\n" + msg + "\n")
					case "exit":
						if n, ok := parseNumber(evt["return_code"]); ok {
							v := int(n)
							rc = &v
						}
					case "done":
						timedOut, killed = boolVal(evt, "timed_out", false), boolVal(evt, "killed", false)
					}
				}
				text, truncated := out.String(), false
				if runes := []rune(text); len(runes) > machineExecMaxOutputRunes {
					half := machineExecMaxOutputRunes / 2
					text, truncated = fmt.Sprintf("%s\n…（中间省略 %d 个字符）…\n%s", string(runes[:half]), len(runes)-half*2, string(runes[len(runes)-half:])), true
				}
				ok := len(errs) == 0 && !timedOut && !killed && rc != nil && *rc == 0
				return CommandResult{
					Data:    map[string]any{"machine_code": code, "execution_id": execID, "succeeded": ok, "return_code": rc, "timed_out": timedOut, "killed": killed, "errors": errs, "truncated": truncated, "output": text},
					Message: fmt.Sprintf("远程命令执行完成（succeeded=%v）", ok), Summary: map[string]any{"machine_code": code, "succeeded": ok, "return_code": rc},
				}, nil
			},
		},
		&Spec{
			Info: Meta{
				ID: "machine.update", Domain: "machine", Label: "编辑测试机信息",
				Summary: "更新测试机展示名、备注及所属项目列表", Keywords: []string{"编辑机器", "机器名称", "机器备注", "machine update"},
				Mode: ModeWrite, Batchable: true, Permission: Permission{http.MethodPut, "/api/v1/machines/{machine_code}"}, FormTitle: "编辑测试机", SubmitLabel: "保存",
			},
			FieldsFn: func(ctx context.Context, _ CommandContext, v map[string]any) ([]FormField, error) {
				var curName, curDesc string
				if m, err := deps.Bridge.GetMachine(ctx, strVal(v, "machine_code")); err == nil {
					curName, curDesc = m.Name, m.Description
				}
				return []FormField{
					fReadonly("machine_code", "机器码"),
					fText("name", "展示名称", "基础信息", false, curName, 150, ""),
					fArea("description", "备注说明", "基础信息", false, curDesc, 1000, ""),
				}, nil
			},
			PrecheckFn: entityPrecheck("machine_code", "机器码", "机器不存在", deps.Bridge.GetMachine, nil),
			TargetFn:   entityTarget("machine_code", "机器不存在", deps.Bridge.GetMachine, func(m domain.Machine, _ map[string]any) TargetInfo { return machineTargetInfo(m, "") }),
			ValidateFn: func(_ context.Context, _ CommandContext, p map[string]any) error {
				return requireFields(p, "缺少机器码", "machine_code", "请填写机器码")
			},
			ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
				code := strVal(p, "machine_code")
				var in service.UpdateMachineInput
				if _, ok := p["name"]; ok {
					s := strVal(p, "name")
					in.Name = &s
				}
				if _, ok := p["description"]; ok {
					s := strVal(p, "description")
					in.Description = &s
				}
				if _, ok := p["project_ids"]; ok {
					pids := strSliceVal(p, "project_ids")
					in.ProjectIDs = &pids
				}
				updated, err := deps.Bridge.UpdateMachine(ctx, code, in)
				if err != nil {
					return CommandResult{}, mapServiceError(err, "机器不存在", "")
				}
				return CommandResult{Data: updated, Message: "测试机信息已更新", Summary: map[string]any{"machine_code": code, "name": updated.DisplayName()}}, nil
			},
		},
		deleteCmd(
			Meta{
				ID: "machine.delete", Domain: "machine", Label: "删除测试机记录",
				Summary: "删除已下线或废弃的测试机记录（有活跃任务时拒绝删除）", Keywords: []string{"删除机器", "移除测试机", "delete machine"},
				Mode: ModeWrite, Danger: true, Batchable: true, Permission: Permission{http.MethodDelete, "/api/v1/machines/{machine_code}"}, FormTitle: "确认删除测试机", SubmitLabel: "确认删除",
			},
			"machine_code", "机器码", "机器不存在", "删除后该机器记录及项目关联将被移除。", "测试机已删除",
			deps.Bridge.GetMachine, nil,
			func(m domain.Machine) TargetInfo { return machineTargetInfo(m, "") },
			deps.Bridge.DeleteMachine, "machine_code",
		),
		&Spec{
			Info: Meta{
				ID: "machine.hci_binding", Domain: "machine", Label: "配置机器超融合绑定",
				Summary: "为测试机绑定/解绑超融合集群、虚拟机 ID 与电源策略", Keywords: []string{"超融合绑定", "电源策略", "hci binding", "elastic", "always_on"},
				Mode: ModeWrite, Batchable: true, Permission: Permission{http.MethodPut, "/api/v1/machines/{machine_code}/hci-binding"}, FormTitle: "配置超融合绑定与电源策略", SubmitLabel: "保存绑定",
			},
			FieldsFn: func(ctx context.Context, _ CommandContext, v map[string]any) ([]FormField, error) {
				polOpts := []Option{
					Opt(domain.HCIPolicyElastic, "弹性调度 (elastic)"),
					Opt(domain.HCIPolicyAlwaysOn, "常驻保护 (always_on)"),
					Opt(domain.HCIPolicyManual, "仅手动控制 (manual)"),
					Opt(domain.HCIPolicyUnmanaged, "未托管 (unmanaged)"),
				}
				return []FormField{
					fReadonly("machine_code", "机器码"),
					fText("cluster_id", "超融合集群 ID（留空解绑）", "超融合配置", false, nil, 64, ""),
					fText("vm_id", "超融合虚拟机 ID（留空解绑）", "超融合配置", false, nil, 128, ""),
					fChoice("power_policy", "电源策略", WidgetSelect, "超融合配置", false, domain.HCIPolicyElastic, polOpts, ""),
				}, nil
			},
			PrecheckFn: entityPrecheck("machine_code", "机器码", "机器不存在", deps.Bridge.GetMachine, nil),
			TargetFn:   entityTarget("machine_code", "机器不存在", deps.Bridge.GetMachine, func(m domain.Machine, _ map[string]any) TargetInfo { return machineTargetInfo(m, "") }),
			ValidateFn: func(_ context.Context, _ CommandContext, p map[string]any) error {
				return requireFields(p, "缺少机器码", "machine_code", "请填写机器码")
			},
			ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
				if deps.HCI == nil {
					return CommandResult{}, NewError(http.StatusServiceUnavailable, "超融合服务未启用")
				}
				code := strVal(p, "machine_code")
				saved, err := deps.HCI.UpdateMachineHCIBinding(ctx, code, service.MachineHCIBindingInput{
					ClusterID:   strVal(p, "cluster_id"),
					VMID:        strVal(p, "vm_id"),
					VMName:      strVal(p, "vm_name"),
					PowerPolicy: strVal(p, "power_policy"),
					VCPU:        intVal(p, "vcpu", 0),
					MemoryMB:    intVal(p, "memory_mb", 0),
				})
				if err != nil {
					return CommandResult{}, mapServiceError(err, "机器不存在", "")
				}
				return CommandResult{Data: saved, Message: "超融合绑定已保存", Summary: map[string]any{"machine_code": code, "hci_vm_id": saved.HCIVMID, "hci_power_policy": saved.HCIPowerPolicy}}, nil
			},
		},
		&Spec{
			Info: Meta{
				ID: "machine.power_on", Domain: "machine", Label: "超融合虚拟机开机",
				Summary: "手动拉起已绑定超融合的测试机并清除历史开机退避", Keywords: []string{"开机", "唤醒", "power on", "启动虚拟机"},
				Mode: ModeWrite, Batchable: true, Permission: Permission{http.MethodPost, "/api/v1/machines/{machine_code}/power-on"}, FormTitle: "确认拉起虚拟机", SubmitLabel: "立即开机",
			},
			FieldsFn: func(context.Context, CommandContext, map[string]any) ([]FormField, error) {
				return []FormField{fReadonly("machine_code", "机器码"), fText("reason", "操作原因（可选）", "电源控制", false, nil, 300, "")}, nil
			},
			PrecheckFn: entityPrecheck("machine_code", "机器码", "机器不存在", deps.Bridge.GetMachine, nil),
			TargetFn:   entityTarget("machine_code", "机器不存在", deps.Bridge.GetMachine, func(m domain.Machine, _ map[string]any) TargetInfo { return machineTargetInfo(m, "") }),
			ValidateFn: func(_ context.Context, _ CommandContext, p map[string]any) error {
				return requireFields(p, "缺少机器码", "machine_code", "请填写机器码")
			},
			ExecuteFn: func(ctx context.Context, cc CommandContext, p map[string]any) (CommandResult, error) {
				if deps.HCI == nil {
					return CommandResult{}, NewError(http.StatusServiceUnavailable, "超融合服务未启用")
				}
				uid := ""
				if cc.User != nil {
					uid = cc.User.ID
				}
				op, err := deps.HCI.PowerOnMachine(ctx, strVal(p, "machine_code"), strVal(p, "reason"), uid)
				if err != nil {
					return CommandResult{}, mapServiceError(err, "机器不存在", "")
				}
				return CommandResult{Data: op, Message: "已发送开机指令", Summary: map[string]any{"machine_code": op.MachineCode, "operation_id": op.ID, "status": op.Status}}, nil
			},
		},
		&Spec{
			Info: Meta{
				ID: "machine.power_off", Domain: "machine", Label: "超融合虚拟机关机",
				Summary: "对已绑定超融合且无运行中任务的测试机执行优雅关机或强制断电", Keywords: []string{"关机", "断电", "power off", "shutdown"},
				Mode: ModeWrite, Danger: true, Batchable: true, Permission: Permission{http.MethodPost, "/api/v1/machines/{machine_code}/power-off"}, FormTitle: "确认关闭虚拟机", SubmitLabel: "确认关机",
			},
			FieldsFn: func(context.Context, CommandContext, map[string]any) ([]FormField, error) {
				return []FormField{
					fReadonly("machine_code", "机器码"),
					fSwitch("force", "强制断电（跳过 ACPI 优雅关机）", "电源控制", false, ""),
					fText("reason", "操作原因（可选）", "电源控制", false, nil, 300, ""),
				}, nil
			},
			PrecheckFn: entityPrecheck("machine_code", "机器码", "机器不存在", deps.Bridge.GetMachine, nil),
			TargetFn:   entityTarget("machine_code", "机器不存在", deps.Bridge.GetMachine, func(m domain.Machine, _ map[string]any) TargetInfo { return machineTargetInfo(m, "请确认该机无未保存的手动排障现场。") }),
			ValidateFn: func(_ context.Context, _ CommandContext, p map[string]any) error {
				return requireFields(p, "缺少机器码", "machine_code", "请填写机器码")
			},
			ExecuteFn: func(ctx context.Context, cc CommandContext, p map[string]any) (CommandResult, error) {
				if deps.HCI == nil {
					return CommandResult{}, NewError(http.StatusServiceUnavailable, "超融合服务未启用")
				}
				uid := ""
				if cc.User != nil {
					uid = cc.User.ID
				}
				op, err := deps.HCI.PowerOffMachine(ctx, strVal(p, "machine_code"), boolVal(p, "force", false), strVal(p, "reason"), uid)
				if err != nil {
					return CommandResult{}, mapServiceError(err, "机器不存在", "")
				}
				return CommandResult{Data: op, Message: "已发送关机指令", Summary: map[string]any{"machine_code": op.MachineCode, "operation_id": op.ID, "status": op.Status}}, nil
			},
		},
		&Spec{
			Info: Meta{
				ID: "machine.reboot", Domain: "machine", Label: "超融合虚拟机重启",
				Summary: "对已绑定超融合且无运行中任务的测试机执行优雅或强制重启", Keywords: []string{"重启", "reboot", "重启虚拟机"},
				Mode: ModeWrite, Danger: true, Batchable: true, Permission: Permission{http.MethodPost, "/api/v1/machines/{machine_code}/reboot"}, FormTitle: "确认重启虚拟机", SubmitLabel: "确认重启",
			},
			FieldsFn: func(context.Context, CommandContext, map[string]any) ([]FormField, error) {
				return []FormField{
					fReadonly("machine_code", "机器码"),
					fSwitch("force", "强制重启", "电源控制", false, ""),
					fText("reason", "操作原因（可选）", "电源控制", false, nil, 300, ""),
				}, nil
			},
			PrecheckFn: entityPrecheck("machine_code", "机器码", "机器不存在", deps.Bridge.GetMachine, nil),
			TargetFn:   entityTarget("machine_code", "机器不存在", deps.Bridge.GetMachine, func(m domain.Machine, _ map[string]any) TargetInfo { return machineTargetInfo(m, "") }),
			ValidateFn: func(_ context.Context, _ CommandContext, p map[string]any) error {
				return requireFields(p, "缺少机器码", "machine_code", "请填写机器码")
			},
			ExecuteFn: func(ctx context.Context, cc CommandContext, p map[string]any) (CommandResult, error) {
				if deps.HCI == nil {
					return CommandResult{}, NewError(http.StatusServiceUnavailable, "超融合服务未启用")
				}
				uid := ""
				if cc.User != nil {
					uid = cc.User.ID
				}
				op, err := deps.HCI.RebootMachine(ctx, strVal(p, "machine_code"), boolVal(p, "force", false), strVal(p, "reason"), uid)
				if err != nil {
					return CommandResult{}, mapServiceError(err, "机器不存在", "")
				}
				return CommandResult{Data: op, Message: "已发送重启指令", Summary: map[string]any{"machine_code": op.MachineCode, "operation_id": op.ID, "status": op.Status}}, nil
			},
		},
	}
}
