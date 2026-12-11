package command

import (
	"context"
	"fmt"
	"net/http"
	"strings"
	"time"

	"testx/internal/domain"
	"testx/internal/service"
)

func templateCommands(deps Deps) []Command {
	if deps.Templates == nil {
		return nil
	}
	return []Command{
		&createTemplateCmd{deps: deps},
		&updateTemplateCmd{deps: deps},
		&deleteTemplateCmd{deps: deps},
		&runTemplateCmd{deps: deps},
	}
}

var scheduleTypeOptions = []Option{
	Opt("none", "手动触发"),
	Opt("interval", "固定间隔（分钟）"),
	Opt("cron", "Cron 表达式（5 段）"),
}

func templateScheduleFields(tpl *domain.TaskTemplate) []FormField {
	stDefault := "none"
	var intervalDefault any
	var cronDefault any
	enabledDefault := false
	if tpl != nil {
		if strings.TrimSpace(tpl.ScheduleType) != "" {
			stDefault = tpl.ScheduleType
		}
		if tpl.IntervalMinutes > 0 {
			intervalDefault = tpl.IntervalMinutes
		}
		if strings.TrimSpace(tpl.CronExpr) != "" {
			cronDefault = tpl.CronExpr
		}
		enabledDefault = tpl.CronEnabled
	}
	return []FormField{
		{
			Key:     "schedule_type",
			Label:   "触发方式",
			Widget:  WidgetRadio,
			Section: "定时调度",
			Default: stDefault,
			Options: scheduleTypeOptions,
		},
		{
			Key:         "interval_minutes",
			Label:       "间隔分钟",
			Widget:      WidgetNumber,
			Required:    true,
			Section:     "定时调度",
			Default:     intervalDefault,
			VisibleWhen: map[string]any{"schedule_type": "interval"},
			Rules:       FieldRules{Integer: true, Min: FloatPtr(1), Max: FloatPtr(525600)},
		},
		{
			Key:         "cron_expr",
			Label:       "Cron 表达式",
			Widget:      WidgetInput,
			Required:    true,
			Section:     "定时调度",
			Default:     cronDefault,
			VisibleWhen: map[string]any{"schedule_type": "cron"},
			Rules:       FieldRules{MaxLength: IntPtr(100)},
			Description: "标准 5 段格式，例如 0 2 * * * 表示每天凌晨 2 点",
		},
		{
			Key:         "cron_enabled",
			Label:       "启用定时触发",
			Widget:      WidgetSwitch,
			Section:     "定时调度",
			Default:     enabledDefault,
			VisibleWhen: map[string]any{"schedule_type": []any{"interval", "cron"}},
		},
	}
}

func checkTemplateSchedule(values map[string]any) map[string]string {
	st := strings.ToLower(strVal(values, "schedule_type"))
	if st == "cron" {
		expr := strVal(values, "cron_expr")
		if expr != "" {
			if _, err := service.MatchCron5(expr, time.Now()); err != nil {
				return map[string]string{"cron_expr": "Cron 表达式无效：" + err.Error()}
			}
		}
	}
	return nil
}

func templateToDefaults(tpl domain.TaskTemplate) map[string]any {
	m := map[string]any{
		"name":                   tpl.Name,
		"description":            tpl.Description,
		"project_id":             tpl.ProjectID,
		"branch":                 tpl.Branch,
		"parallelism":            tpl.Parallelism,
		"preferred_machine_code": tpl.PreferredMachineCode,
		"target_os_types":        tpl.TargetOSTypes,
		"timeout_seconds":        tpl.TimeoutSeconds,
		"extra_cli_args":         tpl.ExtraCLIArgs,
		"setup_script":           tpl.SetupScript,
		"setup_shell":            tpl.SetupShell,
		"teardown_script":        tpl.TeardownScript,
		"teardown_shell":         tpl.TeardownShell,
		"schedule_type":          tpl.ScheduleType,
		"cron_expr":              tpl.CronExpr,
		"interval_minutes":       tpl.IntervalMinutes,
		"cron_enabled":           tpl.CronEnabled,
	}
	if len(tpl.Params) > 0 {
		m["params"] = deepCopyMap(tpl.Params)
	}
	return m
}

func payloadToTemplate(id string, payload map[string]any) domain.TaskTemplate {
	st := strings.ToLower(strVal(payload, "schedule_type"))
	cronExpr := strVal(payload, "cron_expr")
	interval := intVal(payload, "interval_minutes", 0)
	cronEnabled := boolVal(payload, "cron_enabled", false)
	if st == "none" {
		cronExpr = ""
		interval = 0
		cronEnabled = false
	}
	return domain.TaskTemplate{
		ID:                   id,
		Name:                 strVal(payload, "name"),
		Description:          rawStrVal(payload, "description"),
		ProjectID:            strVal(payload, "project_id"),
		Branch:               strVal(payload, "branch"),
		Parallelism:          intVal(payload, "parallelism", 1),
		PreferredMachineCode: strVal(payload, "preferred_machine_code"),
		TargetOSTypes:        strSliceVal(payload, "target_os_types"),
		RequireScreen:        boolVal(payload, "require_screen", false),
		TimeoutSeconds:       intVal(payload, "timeout_seconds", 3600),
		Params:               anyMapVal(payload, "params"),
		ExtraCLIArgs:         strVal(payload, "extra_cli_args"),
		SetupScript:          rawStrVal(payload, "setup_script"),
		SetupShell:           strVal(payload, "setup_shell"),
		SetupEnv:             strMapVal(payload, "setup_env"),
		TeardownScript:       rawStrVal(payload, "teardown_script"),
		TeardownShell:        strVal(payload, "teardown_shell"),
		TeardownEnv:          strMapVal(payload, "teardown_env"),
		ScheduleType:         st,
		CronExpr:             cronExpr,
		IntervalMinutes:      interval,
		CronEnabled:          cronEnabled,
	}
}

func templateTargetInfo(tpl domain.TaskTemplate) TargetInfo {
	sched := "手动触发"
	switch tpl.ScheduleType {
	case "interval":
		sched = fmt.Sprintf("固定间隔（每 %d 分钟）", tpl.IntervalMinutes)
	case "cron":
		sched = fmt.Sprintf("Cron（%s）", tpl.CronExpr)
	}
	if tpl.CronEnabled {
		sched += "，已启用"
	}
	return TargetInfo{
		Items: []SummaryItem{
			{Label: "模板", Value: tpl.Name},
			{Label: "模板 ID", Value: tpl.ID},
			{Label: "项目 ID", Value: tpl.ProjectID},
			{Label: "触发方式", Value: sched},
		},
		Refs: map[string]any{
			"template_id":   tpl.ID,
			"template_path": "/test/templates",
		},
	}
}

func templateIDField() FormField {
	return FormField{
		Key:      "template_id",
		Label:    "模板 ID",
		Widget:   WidgetInput,
		Required: true,
		Readonly: true,
	}
}

// --- template.create ---

type createTemplateCmd struct {
	BaseCommand
	deps Deps
}

func (c *createTemplateCmd) Meta() Meta {
	return Meta{
		ID:          "template.create",
		Domain:      "template",
		Label:       "新建任务模板",
		Summary:     "将一套测试执行配置保存为可复用模板，支持固定间隔或 5 段 Cron 定时自动触发",
		Keywords:    []string{"模板", "定时", "计划", "周期", "新建模板", "创建模板", "schedule", "template"},
		Mode:        ModeWrite,
		Danger:      false,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodPost, Path: "/api/v1/templates"},
		FormTitle:   "新建任务模板",
		SubmitLabel: "保存模板",
	}
}

func (c *createTemplateCmd) Fields(ctx context.Context, _ CommandContext, values map[string]any) ([]FormField, error) {
	runFields, _, _, _, err := buildRunConfigFields(ctx, c.deps, values, nil)
	if err != nil {
		return nil, err
	}
	head := []FormField{
		{
			Key:      "name",
			Label:    "模板名称",
			Widget:   WidgetInput,
			Required: true,
			Section:  "基础信息",
			Rules:    FieldRules{MinLength: IntPtr(1), MaxLength: IntPtr(150)},
		},
		{
			Key:     "description",
			Label:   "模板描述",
			Widget:  WidgetTextarea,
			Section: "基础信息",
			Rules:   FieldRules{MaxLength: IntPtr(500)},
		},
	}
	out := append(head, runFields...)
	out = append(out, templateScheduleFields(nil)...)
	return out, nil
}

func (c *createTemplateCmd) TargetInfo(ctx context.Context, _ CommandContext, values map[string]any) (TargetInfo, error) {
	_, proj, fw, notices, err := buildRunConfigFields(ctx, c.deps, values, nil)
	if err != nil {
		return TargetInfo{}, err
	}
	return TargetInfo{
		Items:   projectFrameworkSummary(proj, fw),
		Notices: notices,
	}, nil
}

func (c *createTemplateCmd) Check(_ context.Context, _ CommandContext, values map[string]any) (map[string]string, error) {
	return checkTemplateSchedule(values), nil
}

func (c *createTemplateCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	fe := checkTemplateSchedule(payload)
	if fe == nil {
		fe = make(map[string]string)
	}
	if strVal(payload, "name") == "" {
		fe["name"] = "请填写模板名称"
	}
	if strVal(payload, "project_id") == "" {
		fe["project_id"] = "请选择项目"
	}
	if len(fe) > 0 {
		return NewFieldError(http.StatusUnprocessableEntity, "模板配置校验未通过", fe)
	}
	return nil
}

func (c *createTemplateCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	tpl, err := c.deps.Templates.Create(ctx, payloadToTemplate("", payload))
	if err != nil {
		return CommandResult{}, mapServiceError(err, "所属项目不存在", "模板名称已存在")
	}
	return CommandResult{
		Data:    tpl,
		Message: "任务模板创建成功",
		Summary: map[string]any{"template_id": tpl.ID, "template_path": "/test/templates"},
	}, nil
}

// --- template.update ---

type updateTemplateCmd struct {
	BaseCommand
	deps Deps
}

func (c *updateTemplateCmd) Meta() Meta {
	return Meta{
		ID:          "template.update",
		Domain:      "template",
		Label:       "编辑任务模板",
		Summary:     "更新任务模板的运行配置、框架参数或定时触发策略",
		Keywords:    []string{"编辑模板", "修改模板", "更新模板", "定时开关", "update template"},
		Mode:        ModeWrite,
		Danger:      false,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodPut, Path: "/api/v1/templates/{id}"},
		FormTitle:   "编辑任务模板",
		SubmitLabel: "保存修改",
	}
}

func (c *updateTemplateCmd) Fields(ctx context.Context, _ CommandContext, values map[string]any) ([]FormField, error) {
	var existing *domain.TaskTemplate
	var defaults map[string]any
	if id := strVal(values, "template_id"); id != "" {
		tpl, err := c.deps.Templates.Get(ctx, id)
		if err != nil {
			return nil, mapServiceError(err, "模板不存在", "")
		}
		existing = &tpl
		defaults = templateToDefaults(tpl)
	}
	runFields, _, _, _, err := buildRunConfigFields(ctx, c.deps, values, defaults)
	if err != nil {
		return nil, err
	}
	var nameDefault, descDefault any
	if existing != nil {
		nameDefault = existing.Name
		descDefault = existing.Description
	}
	head := []FormField{
		templateIDField(),
		{
			Key:      "name",
			Label:    "模板名称",
			Widget:   WidgetInput,
			Required: true,
			Default:  nameDefault,
			Section:  "基础信息",
			Rules:    FieldRules{MinLength: IntPtr(1), MaxLength: IntPtr(150)},
		},
		{
			Key:     "description",
			Label:   "模板描述",
			Widget:  WidgetTextarea,
			Default: descDefault,
			Section: "基础信息",
			Rules:   FieldRules{MaxLength: IntPtr(500)},
		},
	}
	out := append(head, runFields...)
	out = append(out, templateScheduleFields(existing)...)
	return out, nil
}

func (c *updateTemplateCmd) Precheck(ctx context.Context, _ CommandContext, values map[string]any) error {
	id := strVal(values, "template_id")
	if id == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请指定模板 ID", map[string]string{"template_id": "请填写模板 ID"})
	}
	if _, err := c.deps.Templates.Get(ctx, id); err != nil {
		return mapServiceError(err, "模板不存在", "")
	}
	return nil
}

func (c *updateTemplateCmd) TargetInfo(ctx context.Context, _ CommandContext, values map[string]any) (TargetInfo, error) {
	id := strVal(values, "template_id")
	if id == "" {
		return TargetInfo{}, nil
	}
	tpl, err := c.deps.Templates.Get(ctx, id)
	if err != nil {
		return TargetInfo{}, mapServiceError(err, "模板不存在", "")
	}
	return templateTargetInfo(tpl), nil
}

func (c *updateTemplateCmd) Check(_ context.Context, _ CommandContext, values map[string]any) (map[string]string, error) {
	return checkTemplateSchedule(values), nil
}

func (c *updateTemplateCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	fe := checkTemplateSchedule(payload)
	if fe == nil {
		fe = make(map[string]string)
	}
	if strVal(payload, "template_id") == "" {
		fe["template_id"] = "请填写模板 ID"
	}
	if strVal(payload, "name") == "" {
		fe["name"] = "请填写模板名称"
	}
	if strVal(payload, "project_id") == "" {
		fe["project_id"] = "请选择项目"
	}
	if len(fe) > 0 {
		return NewFieldError(http.StatusUnprocessableEntity, "模板配置校验未通过", fe)
	}
	return nil
}

func (c *updateTemplateCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	id := strVal(payload, "template_id")
	tpl, err := c.deps.Templates.Update(ctx, payloadToTemplate(id, payload))
	if err != nil {
		return CommandResult{}, mapServiceError(err, "模板不存在", "模板名称已存在")
	}
	return CommandResult{
		Data:    tpl,
		Message: "任务模板已更新",
		Summary: map[string]any{"template_id": tpl.ID, "template_path": "/test/templates"},
	}, nil
}

// --- template.delete ---

type deleteTemplateCmd struct {
	BaseCommand
	deps Deps
}

func (c *deleteTemplateCmd) Meta() Meta {
	return Meta{
		ID:          "template.delete",
		Domain:      "template",
		Label:       "删除任务模板",
		Summary:     "永久删除指定任务模板（历史由其触发的任务记录仍会保留）",
		Keywords:    []string{"删除模板", "delete template"},
		Mode:        ModeWrite,
		Danger:      true,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodDelete, Path: "/api/v1/templates/{id}"},
		FormTitle:   "删除任务模板",
		SubmitLabel: "确认删除",
	}
}

func (c *deleteTemplateCmd) Fields(_ context.Context, _ CommandContext, _ map[string]any) ([]FormField, error) {
	return []FormField{templateIDField()}, nil
}

func (c *deleteTemplateCmd) Precheck(ctx context.Context, _ CommandContext, values map[string]any) error {
	id := strVal(values, "template_id")
	if id == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请指定模板 ID", map[string]string{"template_id": "请填写模板 ID"})
	}
	if _, err := c.deps.Templates.Get(ctx, id); err != nil {
		return mapServiceError(err, "模板不存在", "")
	}
	return nil
}

func (c *deleteTemplateCmd) TargetInfo(ctx context.Context, _ CommandContext, values map[string]any) (TargetInfo, error) {
	id := strVal(values, "template_id")
	if id == "" {
		return TargetInfo{}, nil
	}
	tpl, err := c.deps.Templates.Get(ctx, id)
	if err != nil {
		return TargetInfo{}, mapServiceError(err, "模板不存在", "")
	}
	info := templateTargetInfo(tpl)
	info.Notices = []string{"删除模板后不可恢复，关联的定时计划也会停止。"}
	return info, nil
}

func (c *deleteTemplateCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	if strVal(payload, "template_id") == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "缺少模板 ID", map[string]string{"template_id": "请填写模板 ID"})
	}
	return nil
}

func (c *deleteTemplateCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	id := strVal(payload, "template_id")
	if err := c.deps.Templates.Delete(ctx, id); err != nil {
		return CommandResult{}, mapServiceError(err, "模板不存在", "")
	}
	return CommandResult{
		Data:    map[string]any{"template_id": id, "deleted": true},
		Message: "任务模板已删除",
		Summary: map[string]any{"template_id": id},
	}, nil
}

// --- template.run ---

type runTemplateCmd struct {
	BaseCommand
	deps Deps
}

func (c *runTemplateCmd) Meta() Meta {
	return Meta{
		ID:          "template.run",
		Domain:      "template",
		Label:       "从模板立即执行任务",
		Summary:     "按模板配置一键触发一次测试执行任务，可选自定义本次任务名称和描述",
		Keywords:    []string{"运行模板", "触发模板", "执行模板", "run template"},
		Mode:        ModeWrite,
		Danger:      false,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodPost, Path: "/api/v1/templates/{id}/run"},
		FormTitle:   "运行任务模板",
		SubmitLabel: "立即执行",
	}
}

func (c *runTemplateCmd) Fields(_ context.Context, _ CommandContext, _ map[string]any) ([]FormField, error) {
	return []FormField{
		templateIDField(),
		{
			Key:         "name",
			Label:       "本次任务名称（可选）",
			Widget:      WidgetInput,
			Section:     "执行覆盖",
			Rules:       FieldRules{MaxLength: IntPtr(200)},
			Description: "留空自动按「模板名 (月-日 时:分)」命名",
		},
		{
			Key:     "description",
			Label:   "本次任务描述（可选）",
			Widget:  WidgetTextarea,
			Section: "执行覆盖",
			Rules:   FieldRules{MaxLength: IntPtr(2000)},
		},
	}, nil
}

func (c *runTemplateCmd) Precheck(ctx context.Context, _ CommandContext, values map[string]any) error {
	id := strVal(values, "template_id")
	if id == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请指定模板 ID", map[string]string{"template_id": "请填写模板 ID"})
	}
	if _, err := c.deps.Templates.Get(ctx, id); err != nil {
		return mapServiceError(err, "模板不存在", "")
	}
	return nil
}

func (c *runTemplateCmd) TargetInfo(ctx context.Context, _ CommandContext, values map[string]any) (TargetInfo, error) {
	id := strVal(values, "template_id")
	if id == "" {
		return TargetInfo{}, nil
	}
	tpl, err := c.deps.Templates.Get(ctx, id)
	if err != nil {
		return TargetInfo{}, mapServiceError(err, "模板不存在", "")
	}
	return templateTargetInfo(tpl), nil
}

func (c *runTemplateCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	if strVal(payload, "template_id") == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "缺少模板 ID", map[string]string{"template_id": "请填写模板 ID"})
	}
	return nil
}

func (c *runTemplateCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	task, err := c.deps.Templates.RunTemplateWithOptions(
		ctx,
		strVal(payload, "template_id"),
		strVal(payload, "name"),
		rawStrVal(payload, "description"),
	)
	if err != nil {
		return CommandResult{}, mapServiceError(err, "模板不存在", "")
	}
	return CommandResult{
		Data:    task,
		Message: "已从模板触发测试任务",
		Summary: map[string]any{"task_id": task.ID, "task_path": "/test/execution/" + task.ID},
	}, nil
}
