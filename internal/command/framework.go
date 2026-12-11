package command

import (
	"context"
	"fmt"
	"net/http"
	"strings"

	"testx/internal/domain"
)

func frameworkCommands(deps Deps) []Command {
	if deps.Frameworks == nil {
		return nil
	}
	return []Command{
		&createFrameworkCmd{deps: deps},
		&updateFrameworkCmd{deps: deps},
		&deleteFrameworkCmd{deps: deps},
		&createFrameworkParamCmd{deps: deps},
		&updateFrameworkParamCmd{deps: deps},
		&deleteFrameworkParamCmd{deps: deps},
	}
}

var paramFieldTypeOptions = []Option{
	Opt("string", "文本"),
	Opt("int", "整数"),
	Opt("float", "浮点数"),
	Opt("boolean", "开关"),
	Opt("select", "单选下拉"),
	Opt("multi_select", "多选"),
}

var paramApplyStageOptions = []Option{
	Opt("run", "执行阶段 (run)"),
	Opt("collect", "收集阶段 (collect)"),
	Opt("both", "收集 + 执行 (both)"),
}

func frameworkTargetInfo(fw domain.Framework) TargetInfo {
	return TargetInfo{
		Items: []SummaryItem{
			{Label: "框架名称", Value: fw.DisplayName},
			{Label: "框架标识", Value: fw.Name},
			{Label: "参数数量", Value: len(fw.Params)},
		},
		Refs: map[string]any{
			"framework_name": fw.Name,
			"framework_path": "/test/framework",
		},
	}
}

func payloadToFramework(nameOverride string, payload map[string]any) (domain.Framework, error) {
	fw := domain.Framework{
		Name:        strVal(payload, "name"),
		DisplayName: strVal(payload, "display_name"),
		Description: rawStrVal(payload, "description"),
		IsActive:    boolVal(payload, "is_active", true),
	}
	if strings.TrimSpace(nameOverride) != "" {
		fw.Name = strings.TrimSpace(nameOverride)
	}
	if rawCaps, ok := payload["capabilities"]; ok && rawCaps != nil {
		if err := decodeMapField(rawCaps, &fw.Capabilities); err != nil {
			return domain.Framework{}, NewFieldError(http.StatusUnprocessableEntity, "能力声明格式不合法", map[string]string{"capabilities": err.Error()})
		}
	}
	if rawSpec, ok := payload["execution_spec"]; ok && rawSpec != nil {
		if err := decodeMapField(rawSpec, &fw.ExecutionSpec); err != nil {
			return domain.Framework{}, NewFieldError(http.StatusUnprocessableEntity, "执行配方格式不合法", map[string]string{"execution_spec": err.Error()})
		}
	} else {
		// 兼容表单扁平字段快捷创建/更新框架
		if runCmd := rawStrVal(payload, "run_command"); strings.TrimSpace(runCmd) != "" {
			fw.ExecutionSpec.Commands.Run.Default = runCmd
		}
		if collectCmd := rawStrVal(payload, "collect_command"); strings.TrimSpace(collectCmd) != "" {
			fw.ExecutionSpec.Commands.Collect.Default = collectCmd
		}
		if shell := strVal(payload, "shell"); shell != "" {
			fw.ExecutionSpec.Shell = shell
		}
	}
	if rawRetry, ok := payload["retry_config"]; ok && rawRetry != nil {
		if err := decodeMapField(rawRetry, &fw.RetryConfig); err != nil {
			return domain.Framework{}, NewFieldError(http.StatusUnprocessableEntity, "重跑配置格式不合法", map[string]string{"retry_config": err.Error()})
		}
	}
	if rawParams, ok := payload["params"]; ok && rawParams != nil {
		if err := decodeMapField(rawParams, &fw.Params); err != nil {
			return domain.Framework{}, NewFieldError(http.StatusUnprocessableEntity, "参数列表格式不合法", map[string]string{"params": err.Error()})
		}
	}
	return fw, nil
}

// --- framework.create ---

type createFrameworkCmd struct {
	BaseCommand
	deps Deps
}

func (c *createFrameworkCmd) Meta() Meta {
	return Meta{
		ID:          "framework.create",
		Domain:      "framework",
		Label:       "注册测试框架",
		Summary:     "在平台中心注册一个新的测试框架（含能力声明、跨 OS 执行配方与参数定义）",
		Keywords:    []string{"框架", "注册框架", "新建框架", "framework"},
		Mode:        ModeWrite,
		Danger:      false,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodPost, Path: "/api/v1/frameworks"},
		FormTitle:   "注册测试框架",
		SubmitLabel: "注册框架",
	}
}

func (c *createFrameworkCmd) Fields(_ context.Context, _ CommandContext, _ map[string]any) ([]FormField, error) {
	return []FormField{
		{
			Key:      "name",
			Label:    "框架标识",
			Widget:   WidgetInput,
			Required: true,
			Section:  "基础信息",
			Rules:    FieldRules{MinLength: IntPtr(1), MaxLength: IntPtr(100), Pattern: `[A-Za-z0-9_.-]+`, PatternMessage: "仅支持字母、数字、下划线、点或连字符"},
		},
		{
			Key:      "display_name",
			Label:    "展示名称",
			Widget:   WidgetInput,
			Required: true,
			Section:  "基础信息",
			Rules:    FieldRules{MinLength: IntPtr(1), MaxLength: IntPtr(150)},
		},
		{
			Key:     "description",
			Label:   "框架描述",
			Widget:  WidgetTextarea,
			Section: "基础信息",
			Rules:   FieldRules{MaxLength: IntPtr(2000)},
		},
		{
			Key:     "is_active",
			Label:   "启用",
			Widget:  WidgetSwitch,
			Default: true,
			Section: "基础信息",
		},
		{
			Key:     "shell",
			Label:   "默认命令行模式",
			Widget:  WidgetSelect,
			Default: "auto",
			Options: shellModeOptions,
			Section: "执行配方",
		},
		{
			Key:      "run_command",
			Label:    "执行命令模板",
			Widget:   WidgetTextarea,
			Required: true,
			Section:  "执行配方",
			Rules:    FieldRules{MinLength: IntPtr(1), MaxLength: IntPtr(4000)},
		},
		{
			Key:     "collect_command",
			Label:   "收集命令模板（可选）",
			Widget:  WidgetTextarea,
			Section: "执行配方",
			Rules:   FieldRules{MaxLength: IntPtr(4000)},
		},
	}, nil
}

func (c *createFrameworkCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	fe := make(map[string]string)
	if strVal(payload, "name") == "" {
		fe["name"] = "请填写框架标识"
	}
	if strVal(payload, "display_name") == "" {
		fe["display_name"] = "请填写展示名称"
	}
	if len(fe) > 0 {
		return NewFieldError(http.StatusUnprocessableEntity, "框架参数校验未通过", fe)
	}
	return nil
}

func (c *createFrameworkCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	fw, err := payloadToFramework("", payload)
	if err != nil {
		return CommandResult{}, err
	}
	created, err := c.deps.Frameworks.Register(ctx, fw)
	if err != nil {
		return CommandResult{}, mapServiceError(err, "框架不存在", "框架标识已存在")
	}
	return CommandResult{
		Data:    created,
		Message: "测试框架注册成功",
		Summary: map[string]any{"framework_name": created.Name, "framework_path": "/test/framework"},
	}, nil
}

// --- framework.update ---

type updateFrameworkCmd struct {
	BaseCommand
	deps Deps
}

func (c *updateFrameworkCmd) Meta() Meta {
	return Meta{
		ID:          "framework.update",
		Domain:      "framework",
		Label:       "更新测试框架",
		Summary:     "更新已注册测试框架的基础信息、能力声明、执行配方或参数定义",
		Keywords:    []string{"更新框架", "编辑框架", "修改框架", "update framework"},
		Mode:        ModeWrite,
		Danger:      false,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodPut, Path: "/api/v1/frameworks/{name}"},
		FormTitle:   "编辑测试框架",
		SubmitLabel: "保存修改",
	}
}

func (c *updateFrameworkCmd) Fields(ctx context.Context, _ CommandContext, values map[string]any) ([]FormField, error) {
	var existing *domain.Framework
	if name := strVal(values, "name"); name != "" {
		fw, err := c.deps.Frameworks.Get(ctx, name)
		if err != nil {
			return nil, mapServiceError(err, "框架不存在", "")
		}
		existing = &fw
	}
	var dispDef, descDef, runDef, collectDef any
	activeDef := true
	shellDef := "auto"
	if existing != nil {
		dispDef = existing.DisplayName
		descDef = existing.Description
		activeDef = existing.IsActive
		if existing.ExecutionSpec.Shell != "" {
			shellDef = existing.ExecutionSpec.Shell
		}
		runDef = existing.ExecutionSpec.Commands.Run.Default
		collectDef = existing.ExecutionSpec.Commands.Collect.Default
	}
	return []FormField{
		{
			Key:      "name",
			Label:    "框架标识",
			Widget:   WidgetInput,
			Required: true,
			Readonly: true,
		},
		{
			Key:      "display_name",
			Label:    "展示名称",
			Widget:   WidgetInput,
			Required: true,
			Default:  dispDef,
			Section:  "基础信息",
			Rules:    FieldRules{MinLength: IntPtr(1), MaxLength: IntPtr(150)},
		},
		{
			Key:     "description",
			Label:   "框架描述",
			Widget:  WidgetTextarea,
			Default: descDef,
			Section: "基础信息",
			Rules:   FieldRules{MaxLength: IntPtr(2000)},
		},
		{
			Key:     "is_active",
			Label:   "启用",
			Widget:  WidgetSwitch,
			Default: activeDef,
			Section: "基础信息",
		},
		{
			Key:     "shell",
			Label:   "默认命令行模式",
			Widget:  WidgetSelect,
			Default: shellDef,
			Options: shellModeOptions,
			Section: "执行配方",
		},
		{
			Key:      "run_command",
			Label:    "执行命令模板",
			Widget:   WidgetTextarea,
			Required: true,
			Default:  runDef,
			Section:  "执行配方",
			Rules:    FieldRules{MinLength: IntPtr(1), MaxLength: IntPtr(4000)},
		},
		{
			Key:     "collect_command",
			Label:   "收集命令模板（可选）",
			Widget:  WidgetTextarea,
			Default: collectDef,
			Section: "执行配方",
			Rules:   FieldRules{MaxLength: IntPtr(4000)},
		},
	}, nil
}

func (c *updateFrameworkCmd) Precheck(ctx context.Context, _ CommandContext, values map[string]any) error {
	name := strVal(values, "name")
	if name == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请指定框架标识", map[string]string{"name": "请填写框架标识"})
	}
	if _, err := c.deps.Frameworks.Get(ctx, name); err != nil {
		return mapServiceError(err, "框架不存在", "")
	}
	return nil
}

func (c *updateFrameworkCmd) TargetInfo(ctx context.Context, _ CommandContext, values map[string]any) (TargetInfo, error) {
	name := strVal(values, "name")
	if name == "" {
		return TargetInfo{}, nil
	}
	fw, err := c.deps.Frameworks.Get(ctx, name)
	if err != nil {
		return TargetInfo{}, mapServiceError(err, "框架不存在", "")
	}
	return frameworkTargetInfo(fw), nil
}

func (c *updateFrameworkCmd) FromForm(ctx context.Context, _ CommandContext, values map[string]any) (map[string]any, error) {
	// 表单简化更新时保留已有 capabilities / params / retry_config / OS 命令覆写，不误覆盖
	name := strVal(values, "name")
	existing, err := c.deps.Frameworks.Get(ctx, name)
	if err != nil {
		return nil, mapServiceError(err, "框架不存在", "")
	}
	spec := existing.ExecutionSpec
	if sh := strVal(values, "shell"); sh != "" {
		spec.Shell = sh
	}
	if rc := rawStrVal(values, "run_command"); strings.TrimSpace(rc) != "" {
		spec.Commands.Run.Default = rc
	}
	spec.Commands.Collect.Default = rawStrVal(values, "collect_command")
	return map[string]any{
		"name":           existing.Name,
		"display_name":   strVal(values, "display_name"),
		"description":    rawStrVal(values, "description"),
		"is_active":      boolVal(values, "is_active", existing.IsActive),
		"capabilities":   existing.Capabilities,
		"execution_spec": spec,
		"retry_config":   existing.RetryConfig,
		"params":         existing.Params,
	}, nil
}

func (c *updateFrameworkCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	fe := make(map[string]string)
	if strVal(payload, "name") == "" {
		fe["name"] = "请填写框架标识"
	}
	if strVal(payload, "display_name") == "" {
		fe["display_name"] = "请填写展示名称"
	}
	if len(fe) > 0 {
		return NewFieldError(http.StatusUnprocessableEntity, "框架参数校验未通过", fe)
	}
	return nil
}

func (c *updateFrameworkCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	fw, err := payloadToFramework(strVal(payload, "name"), payload)
	if err != nil {
		return CommandResult{}, err
	}
	updated, err := c.deps.Frameworks.Update(ctx, fw)
	if err != nil {
		return CommandResult{}, mapServiceError(err, "框架不存在", "")
	}
	return CommandResult{
		Data:    updated,
		Message: "测试框架已更新",
		Summary: map[string]any{"framework_name": updated.Name, "framework_path": "/test/framework"},
	}, nil
}

// --- framework.delete ---

type deleteFrameworkCmd struct {
	BaseCommand
	deps Deps
}

func (c *deleteFrameworkCmd) Meta() Meta {
	return Meta{
		ID:          "framework.delete",
		Domain:      "framework",
		Label:       "删除测试框架",
		Summary:     "从平台删除指定测试框架配置",
		Keywords:    []string{"删除框架", "delete framework"},
		Mode:        ModeWrite,
		Danger:      true,
		Batchable:   false,
		Permission:  Permission{Method: http.MethodDelete, Path: "/api/v1/frameworks/{name}"},
		FormTitle:   "删除测试框架",
		SubmitLabel: "确认删除",
	}
}

func (c *deleteFrameworkCmd) Fields(_ context.Context, _ CommandContext, _ map[string]any) ([]FormField, error) {
	return []FormField{{
		Key:      "name",
		Label:    "框架标识",
		Widget:   WidgetInput,
		Required: true,
		Readonly: true,
	}}, nil
}

func (c *deleteFrameworkCmd) Precheck(ctx context.Context, _ CommandContext, values map[string]any) error {
	name := strVal(values, "name")
	if name == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请指定框架标识", map[string]string{"name": "请填写框架标识"})
	}
	if _, err := c.deps.Frameworks.Get(ctx, name); err != nil {
		return mapServiceError(err, "框架不存在", "")
	}
	return nil
}

func (c *deleteFrameworkCmd) TargetInfo(ctx context.Context, _ CommandContext, values map[string]any) (TargetInfo, error) {
	name := strVal(values, "name")
	if name == "" {
		return TargetInfo{}, nil
	}
	fw, err := c.deps.Frameworks.Get(ctx, name)
	if err != nil {
		return TargetInfo{}, mapServiceError(err, "框架不存在", "")
	}
	info := frameworkTargetInfo(fw)
	info.Notices = []string{"删除框架后，若仍有项目绑定该框架将无法创建新任务。"}
	return info, nil
}

func (c *deleteFrameworkCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	if strVal(payload, "name") == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "缺少框架标识", map[string]string{"name": "请填写框架标识"})
	}
	return nil
}

func (c *deleteFrameworkCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	name := strVal(payload, "name")
	if err := c.deps.Frameworks.Delete(ctx, name); err != nil {
		return CommandResult{}, mapServiceError(err, "框架不存在", "")
	}
	return CommandResult{
		Data:    map[string]any{"name": name, "deleted": true},
		Message: "测试框架已删除",
		Summary: map[string]any{"framework_name": name},
	}, nil
}

// --- framework.param_create / update / delete ---

func paramFormFields(existing *domain.ParamSpec, includeKeyEditable bool) []FormField {
	var keyDef, labelDef, descDef, optsTextDef, defaultTextDef any
	ftDef := "string"
	stageDef := "run"
	reqDef := false
	clearDef := false
	sortDef := 0
	if existing != nil {
		keyDef = existing.Key
		labelDef = existing.Label
		descDef = existing.Description
		if existing.FieldType != "" {
			ftDef = existing.FieldType
		}
		if existing.ApplyStage != "" {
			stageDef = existing.ApplyStage
		}
		reqDef = existing.Required
		clearDef = existing.ClearOnRetry
		sortDef = existing.SortOrder
		if len(existing.Options) > 0 {
			lines := make([]string, 0, len(existing.Options))
			for _, o := range existing.Options {
				lines = append(lines, fmt.Sprint(o))
			}
			optsTextDef = strings.Join(lines, "\n")
		}
		if existing.DefaultValue != nil {
			defaultTextDef = fmt.Sprint(existing.DefaultValue)
		}
	}
	return []FormField{
		{
			Key:      "framework_name",
			Label:    "框架标识",
			Widget:   WidgetInput,
			Required: true,
			Readonly: true,
		},
		{
			Key:      "key",
			Label:    "参数键（如 -m、--job-start）",
			Widget:   WidgetInput,
			Required: true,
			Readonly: !includeKeyEditable,
			Default:  keyDef,
			Rules:    FieldRules{MinLength: IntPtr(1), MaxLength: IntPtr(100)},
		},
		{
			Key:      "label",
			Label:    "参数名",
			Widget:   WidgetInput,
			Required: true,
			Default:  labelDef,
			Rules:    FieldRules{MinLength: IntPtr(1), MaxLength: IntPtr(150)},
		},
		{
			Key:      "field_type",
			Label:    "参数类型",
			Widget:   WidgetSelect,
			Required: true,
			Options:  paramFieldTypeOptions,
			Default:  ftDef,
		},
		{
			Key:     "apply_stage",
			Label:   "适用阶段",
			Widget:  WidgetRadio,
			Options: paramApplyStageOptions,
			Default: stageDef,
		},
		{
			Key:     "required",
			Label:   "是否必填",
			Widget:  WidgetSwitch,
			Default: reqDef,
		},
		{
			Key:     "clear_on_retry",
			Label:   "重跑自动清理",
			Widget:  WidgetSwitch,
			Default: clearDef,
		},
		{
			Key:          "options_text",
			Label:        "候选项（每行一个）",
			Widget:       WidgetTextarea,
			RequiredWhen: map[string]any{"field_type": []any{"select", "multi_select"}},
			Default:      optsTextDef,
			Rules:        FieldRules{MaxLength: IntPtr(5000)},
		},
		{
			Key:         "default_text",
			Label:       "默认值",
			Widget:      WidgetInput,
			Default:     defaultTextDef,
			Rules:       FieldRules{MaxLength: IntPtr(1000)},
			Description: "整数填整数，开关填 true/false，多选用逗号分隔",
		},
		{
			Key:     "description",
			Label:   "参数描述",
			Widget:  WidgetTextarea,
			Default: descDef,
			Rules:   FieldRules{MaxLength: IntPtr(2000)},
		},
		{
			Key:     "sort_order",
			Label:   "排序",
			Widget:  WidgetNumber,
			Default: sortDef,
			Rules:   FieldRules{Integer: true, Min: FloatPtr(0), Max: FloatPtr(9999)},
		},
	}
}

func paramFromPayload(payload map[string]any) (domain.ParamSpec, error) {
	if rawParam, ok := payload["param"]; ok && rawParam != nil {
		var p domain.ParamSpec
		if err := decodeMapField(rawParam, &p); err != nil {
			return domain.ParamSpec{}, NewFieldError(http.StatusUnprocessableEntity, "参数结构不合法", map[string]string{"param": err.Error()})
		}
		return p, nil
	}
	ft := strVal(payload, "field_type")
	if ft == "" {
		ft = "string"
	}
	var opts []any
	if rawOpts, ok := payload["options"]; ok && rawOpts != nil {
		if slice, ok2 := toAnySlice(rawOpts); ok2 {
			opts = slice
		}
	} else if txt := rawStrVal(payload, "options_text"); strings.TrimSpace(txt) != "" {
		opts = parseOptionsLines(txt)
	}
	var defVal any
	if hasKey(payload, "default_value") {
		defVal = payload["default_value"]
	} else if txt := rawStrVal(payload, "default_text"); strings.TrimSpace(txt) != "" {
		parsed, errMsg := parseParamDefaultText(txt, ft)
		if errMsg != "" {
			return domain.ParamSpec{}, NewFieldError(http.StatusUnprocessableEntity, errMsg, map[string]string{"default_text": errMsg})
		}
		defVal = parsed
	}
	return domain.ParamSpec{
		Key:          strVal(payload, "key"),
		Label:        strVal(payload, "label"),
		FieldType:    ft,
		Required:     boolVal(payload, "required", false),
		ApplyStage:   strVal(payload, "apply_stage"),
		ClearOnRetry: boolVal(payload, "clear_on_retry", false),
		DefaultValue: defVal,
		Options:      opts,
		Description:  rawStrVal(payload, "description"),
		SortOrder:    intVal(payload, "sort_order", 0),
	}, nil
}

type createFrameworkParamCmd struct {
	BaseCommand
	deps Deps
}

func (c *createFrameworkParamCmd) Meta() Meta {
	return Meta{
		ID:          "framework.param_create",
		Domain:      "framework",
		Label:       "新增框架参数",
		Summary:     "为指定测试框架添加动态表单与 CLI 参数定义",
		Keywords:    []string{"框架参数", "新增参数", "framework param"},
		Mode:        ModeWrite,
		Danger:      false,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodPost, Path: "/api/v1/frameworks/{name}/params"},
		FormTitle:   "新增框架参数",
		SubmitLabel: "添加参数",
	}
}

func (c *createFrameworkParamCmd) Fields(_ context.Context, _ CommandContext, _ map[string]any) ([]FormField, error) {
	return paramFormFields(nil, true), nil
}

func (c *createFrameworkParamCmd) Precheck(ctx context.Context, _ CommandContext, values map[string]any) error {
	name := strVal(values, "framework_name")
	if name == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请指定框架标识", map[string]string{"framework_name": "请填写框架标识"})
	}
	if _, err := c.deps.Frameworks.Get(ctx, name); err != nil {
		return mapServiceError(err, "框架不存在", "")
	}
	return nil
}

func (c *createFrameworkParamCmd) Check(_ context.Context, _ CommandContext, values map[string]any) (map[string]string, error) {
	ft := strVal(values, "field_type")
	if _, msg := parseParamDefaultText(rawStrVal(values, "default_text"), ft); msg != "" {
		return map[string]string{"default_text": msg}, nil
	}
	return nil, nil
}

func (c *createFrameworkParamCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	fwName := strVal(payload, "framework_name")
	param, err := paramFromPayload(payload)
	if err != nil {
		return CommandResult{}, err
	}
	fw, err := c.deps.Frameworks.AddParam(ctx, fwName, param)
	if err != nil {
		return CommandResult{}, mapServiceError(err, "框架不存在", "参数键已存在")
	}
	return CommandResult{
		Data:    fw,
		Message: "框架参数已添加",
		Summary: map[string]any{"framework_name": fw.Name, "param_key": param.Key},
	}, nil
}

type updateFrameworkParamCmd struct {
	BaseCommand
	deps Deps
}

func (c *updateFrameworkParamCmd) Meta() Meta {
	return Meta{
		ID:          "framework.param_update",
		Domain:      "framework",
		Label:       "更新框架参数",
		Summary:     "修改指定测试框架的单个参数元数据",
		Keywords:    []string{"更新框架参数", "编辑参数"},
		Mode:        ModeWrite,
		Danger:      false,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodPut, Path: "/api/v1/frameworks/{name}/params/{key}"},
		FormTitle:   "编辑框架参数",
		SubmitLabel: "保存参数",
	}
}

func (c *updateFrameworkParamCmd) Fields(ctx context.Context, _ CommandContext, values map[string]any) ([]FormField, error) {
	var existing *domain.ParamSpec
	if fwName, key := strVal(values, "framework_name"), strVal(values, "key"); fwName != "" && key != "" {
		if fw, err := c.deps.Frameworks.Get(ctx, fwName); err == nil {
			for i := range fw.Params {
				if fw.Params[i].Key == key {
					cp := fw.Params[i]
					existing = &cp
					break
				}
			}
		}
	}
	return paramFormFields(existing, false), nil
}

func (c *updateFrameworkParamCmd) Check(_ context.Context, _ CommandContext, values map[string]any) (map[string]string, error) {
	ft := strVal(values, "field_type")
	if _, msg := parseParamDefaultText(rawStrVal(values, "default_text"), ft); msg != "" {
		return map[string]string{"default_text": msg}, nil
	}
	return nil, nil
}

func (c *updateFrameworkParamCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	fwName := strVal(payload, "framework_name")
	key := strVal(payload, "key")
	param, err := paramFromPayload(payload)
	if err != nil {
		return CommandResult{}, err
	}
	fw, err := c.deps.Frameworks.UpdateParam(ctx, fwName, key, param)
	if err != nil {
		return CommandResult{}, mapServiceError(err, "框架或参数不存在", "")
	}
	return CommandResult{
		Data:    fw,
		Message: "框架参数已更新",
		Summary: map[string]any{"framework_name": fw.Name, "param_key": key},
	}, nil
}

type deleteFrameworkParamCmd struct {
	BaseCommand
	deps Deps
}

func (c *deleteFrameworkParamCmd) Meta() Meta {
	return Meta{
		ID:          "framework.param_delete",
		Domain:      "framework",
		Label:       "删除框架参数",
		Summary:     "删除指定测试框架中的某个参数定义",
		Keywords:    []string{"删除框架参数", "移除参数"},
		Mode:        ModeWrite,
		Danger:      true,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodDelete, Path: "/api/v1/frameworks/{name}/params/{key}"},
		FormTitle:   "删除框架参数",
		SubmitLabel: "确认删除",
	}
}

func (c *deleteFrameworkParamCmd) Fields(_ context.Context, _ CommandContext, _ map[string]any) ([]FormField, error) {
	return []FormField{
		{Key: "framework_name", Label: "框架标识", Widget: WidgetInput, Required: true, Readonly: true},
		{Key: "key", Label: "参数键", Widget: WidgetInput, Required: true, Readonly: true},
	}, nil
}

func (c *deleteFrameworkParamCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	fwName := strVal(payload, "framework_name")
	key := strVal(payload, "key")
	fw, err := c.deps.Frameworks.DeleteParam(ctx, fwName, key)
	if err != nil {
		return CommandResult{}, mapServiceError(err, "框架或参数不存在", "")
	}
	return CommandResult{
		Data:    fw,
		Message: "框架参数已删除",
		Summary: map[string]any{"framework_name": fw.Name, "param_key": key},
	}, nil
}
