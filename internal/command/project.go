package command

import (
	"context"
	"fmt"
	"net/http"
	"strings"

	"testx/internal/domain"
)

func projectCommands(deps Deps) []Command {
	return []Command{
		&createProjectCmd{deps: deps},
		&updateProjectCmd{deps: deps},
		&deleteProjectCmd{deps: deps},
	}
}

var projectTypeOptions = []Option{
	Opt("web", "Web UI"),
	Opt("api", "API 接口"),
	Opt("desktop", "桌面客户端"),
	Opt("mobile", "移动端"),
	Opt("performance", "性能测试"),
	Opt("other", "其他"),
}

func projectBaseFields(ctx context.Context, deps Deps, existing *domain.Project) ([]FormField, error) {
	var fwOpts []Option
	defaultFW := ""
	if deps.Frameworks != nil {
		fws, err := deps.Frameworks.List(ctx)
		if err != nil {
			return nil, WrapError(http.StatusInternalServerError, "查询框架列表失败", err)
		}
		for _, fw := range fws {
			if fw.IsActive || (existing != nil && strings.EqualFold(fw.Name, existing.FrameworkName)) {
				lbl := fw.DisplayName
				if !fw.IsActive {
					lbl += "（已停用）"
				}
				fwOpts = append(fwOpts, Opt(fw.Name, lbl))
				if defaultFW == "" && fw.IsActive {
					defaultFW = fw.Name
				}
			}
		}
	}
	if existing != nil && existing.FrameworkName != "" {
		defaultFW = existing.FrameworkName
	}

	var machineOpts []Option
	if deps.Bridge != nil {
		if machines, err := deps.Bridge.ListMachines(ctx); err == nil {
			machineOpts = collectMachineOptions(machines, nil, "")
		}
	}

	var nameDef, descDef, repoDef, typesDef, machinesDef any
	supportDistDef := false
	reqFailureDef := true
	coverageDef := 0.0
	if existing != nil {
		nameDef = existing.Name
		descDef = existing.Description
		repoDef = existing.Repository
		typesDef = existing.ProjectTypes
		machinesDef = existing.MachineCodes
		supportDistDef = existing.SupportDistributed
		reqFailureDef = existing.RequireFailureHandling
		coverageDef = existing.AutomationCoverage
	}

	return []FormField{
		{
			Key:      "name",
			Label:    "项目名称",
			Widget:   WidgetInput,
			Required: true,
			Default:  nameDef,
			Section:  "基础信息",
			Rules:    FieldRules{MinLength: IntPtr(1), MaxLength: IntPtr(120)},
		},
		{
			Key:     "description",
			Label:   "项目描述",
			Widget:  WidgetTextarea,
			Default: descDef,
			Section: "基础信息",
			Rules:   FieldRules{MaxLength: IntPtr(2000)},
		},
		{
			Key:         "repository",
			Label:       "代码仓库地址",
			Widget:      WidgetInput,
			Default:     repoDef,
			Section:     "基础信息",
			Rules:       FieldRules{MaxLength: IntPtr(500)},
			Description: "支持 HTTP/HTTPS/SSH Git 仓库地址，留空则不自动同步仓库",
		},
		{
			Key:     "project_types",
			Label:   "项目类型",
			Widget:  WidgetMultiselect,
			Options: projectTypeOptions,
			Default: typesDef,
			Section: "基础信息",
		},
		{
			Key:         "framework_name",
			Label:       "测试框架",
			Widget:      WidgetSelect,
			Required:    true,
			Options:     fwOpts,
			Default:     defaultFW,
			Section:     "基础信息",
			Description: "项目强绑定的测试框架，新建任务与任务模板自动沿用",
		},
		{
			Key:         "machine_codes",
			Label:       "绑定测试机池（可选）",
			Widget:      WidgetMultiselect,
			Options:     machineOpts,
			Default:     machinesDef,
			Section:     "运行设置",
			Description: "留空表示可使用资源池中的任意在线机器",
		},
		{
			Key:     "support_distributed",
			Label:   "支持分布式运行",
			Widget:  WidgetSwitch,
			Default: supportDistDef,
			Section: "运行设置",
		},
		{
			Key:     "require_failure_handling",
			Label:   "任务失败后需要登记失败原因",
			Widget:  WidgetSwitch,
			Default: reqFailureDef,
			Section: "运行设置",
		},
		{
			Key:     "automation_coverage",
			Label:   "自动化覆盖率 (%)",
			Widget:  WidgetNumber,
			Default: coverageDef,
			Section: "运行设置",
			Rules:   FieldRules{Min: FloatPtr(0), Max: FloatPtr(100)},
		},
	}, nil
}

func projectTargetInfo(proj domain.Project) TargetInfo {
	return TargetInfo{
		Items: []SummaryItem{
			{Label: "项目", Value: proj.Name},
			{Label: "项目 ID", Value: proj.ID},
			{Label: "测试框架", Value: proj.FrameworkName},
		},
		Refs: map[string]any{
			"project_id":   proj.ID,
			"project_path": "/project/management",
		},
	}
}

func payloadToProject(id string, payload map[string]any) (domain.Project, error) {
	reqFailure := true
	if hasKey(payload, "require_failure_handling") {
		reqFailure = boolVal(payload, "require_failure_handling", true)
	}
	var specOverride domain.ExecutionSpec
	if rawSpec, ok := payload["execution_spec_override"]; ok && rawSpec != nil {
		if err := decodeMapField(rawSpec, &specOverride); err != nil {
			return domain.Project{}, NewFieldError(http.StatusUnprocessableEntity, "项目执行配方覆写格式错误", map[string]string{
				"execution_spec_override": err.Error(),
			})
		}
	}
	return domain.Project{
		ID:                     id,
		Name:                   strVal(payload, "name"),
		Description:            rawStrVal(payload, "description"),
		Repository:             strVal(payload, "repository"),
		ProjectTypes:           strSliceVal(payload, "project_types"),
		FrameworkName:          strVal(payload, "framework_name"),
		SupportDistributed:     boolVal(payload, "support_distributed", false),
		RequireFailureHandling: reqFailure,
		AutomationCoverage:     floatVal(payload, "automation_coverage", 0),
		ExecutionSpecOverride:  specOverride,
		MachineCodes:           strSliceVal(payload, "machine_codes"),
		GitCredentialID:        strVal(payload, "git_credential_id"),
	}, nil
}

func checkDuplicateProjectName(ctx context.Context, deps Deps, name, excludeID string) string {
	trimmed := strings.TrimSpace(name)
	if trimmed == "" || deps.Bridge == nil {
		return ""
	}
	projects, err := deps.Bridge.ListProjects(ctx)
	if err != nil {
		return ""
	}
	for _, p := range projects {
		if p.ID != excludeID && strings.EqualFold(strings.TrimSpace(p.Name), trimmed) {
			return "项目名称已存在"
		}
	}
	return ""
}

// --- project.create ---

type createProjectCmd struct {
	BaseCommand
	deps Deps
}

func (c *createProjectCmd) Meta() Meta {
	return Meta{
		ID:          "project.create",
		Domain:      "project",
		Label:       "新建项目",
		Summary:     "创建自动化测试项目，绑定测试框架、代码仓库、测试机池与分布式设置",
		Keywords:    []string{"项目", "新建项目", "创建项目", "project"},
		Mode:        ModeWrite,
		Danger:      false,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodPost, Path: "/api/v1/projects"},
		FormTitle:   "新建项目",
		SubmitLabel: "创建项目",
	}
}

func (c *createProjectCmd) Fields(ctx context.Context, _ CommandContext, _ map[string]any) ([]FormField, error) {
	return projectBaseFields(ctx, c.deps, nil)
}

func (c *createProjectCmd) Check(ctx context.Context, _ CommandContext, values map[string]any) (map[string]string, error) {
	fe := make(map[string]string)
	if msg := checkDuplicateProjectName(ctx, c.deps, strVal(values, "name"), ""); msg != "" {
		fe["name"] = msg
	}
	return fe, nil
}

func (c *createProjectCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	fe := make(map[string]string)
	if strVal(payload, "name") == "" {
		fe["name"] = "请填写项目名称"
	}
	if strVal(payload, "framework_name") == "" {
		fe["framework_name"] = "请选择测试框架"
	}
	if len(fe) > 0 {
		return NewFieldError(http.StatusUnprocessableEntity, "项目参数校验未通过", fe)
	}
	return nil
}

func (c *createProjectCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	proj, err := payloadToProject("", payload)
	if err != nil {
		return CommandResult{}, err
	}
	created, err := c.deps.Bridge.CreateProject(ctx, proj)
	if err != nil {
		return CommandResult{}, mapServiceError(err, "关联框架不存在", "项目名称已存在")
	}
	return CommandResult{
		Data:    created,
		Message: "项目创建成功",
		Summary: map[string]any{"project_id": created.ID, "project_path": "/project/management"},
	}, nil
}

// --- project.update ---

type updateProjectCmd struct {
	BaseCommand
	deps Deps
}

func (c *updateProjectCmd) Meta() Meta {
	return Meta{
		ID:          "project.update",
		Domain:      "project",
		Label:       "编辑项目",
		Summary:     "修改项目名称、代码仓库、绑定的测试框架、机器池及分布式设置",
		Keywords:    []string{"编辑项目", "修改项目", "更新项目", "改仓库", "切换框架"},
		Mode:        ModeWrite,
		Danger:      false,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodPut, Path: "/api/v1/projects/{id}"},
		FormTitle:   "编辑项目",
		SubmitLabel: "保存修改",
	}
}

func (c *updateProjectCmd) Fields(ctx context.Context, _ CommandContext, values map[string]any) ([]FormField, error) {
	var existing *domain.Project
	if id := strVal(values, "project_id"); id != "" {
		proj, err := c.deps.Bridge.GetProject(ctx, id)
		if err != nil {
			return nil, mapServiceError(err, "项目不存在", "")
		}
		existing = &proj
	}
	base, err := projectBaseFields(ctx, c.deps, existing)
	if err != nil {
		return nil, err
	}
	return append([]FormField{{
		Key:      "project_id",
		Label:    "项目 ID",
		Widget:   WidgetInput,
		Required: true,
		Readonly: true,
	}}, base...), nil
}

func (c *updateProjectCmd) Precheck(ctx context.Context, _ CommandContext, values map[string]any) error {
	id := strVal(values, "project_id")
	if id == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请指定项目 ID", map[string]string{"project_id": "请填写项目 ID"})
	}
	if _, err := c.deps.Bridge.GetProject(ctx, id); err != nil {
		return mapServiceError(err, "项目不存在", "")
	}
	return nil
}

func (c *updateProjectCmd) TargetInfo(ctx context.Context, _ CommandContext, values map[string]any) (TargetInfo, error) {
	id := strVal(values, "project_id")
	if id == "" {
		return TargetInfo{}, nil
	}
	proj, err := c.deps.Bridge.GetProject(ctx, id)
	if err != nil {
		return TargetInfo{}, mapServiceError(err, "项目不存在", "")
	}
	info := projectTargetInfo(proj)
	nextFW := strVal(values, "framework_name")
	if nextFW != "" && !strings.EqualFold(nextFW, proj.FrameworkName) {
		info.Notices = append(info.Notices, fmt.Sprintf("切换测试框架（%s -> %s）不影响历史任务，后续新建任务将按新框架执行。", proj.FrameworkName, nextFW))
	}
	return info, nil
}

func (c *updateProjectCmd) Check(ctx context.Context, _ CommandContext, values map[string]any) (map[string]string, error) {
	fe := make(map[string]string)
	if msg := checkDuplicateProjectName(ctx, c.deps, strVal(values, "name"), strVal(values, "project_id")); msg != "" {
		fe["name"] = msg
	}
	return fe, nil
}

func (c *updateProjectCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	fe := make(map[string]string)
	if strVal(payload, "project_id") == "" {
		fe["project_id"] = "请填写项目 ID"
	}
	if strVal(payload, "name") == "" {
		fe["name"] = "请填写项目名称"
	}
	if strVal(payload, "framework_name") == "" {
		fe["framework_name"] = "请选择测试框架"
	}
	if len(fe) > 0 {
		return NewFieldError(http.StatusUnprocessableEntity, "项目参数校验未通过", fe)
	}
	return nil
}

func (c *updateProjectCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	id := strVal(payload, "project_id")
	proj, err := payloadToProject(id, payload)
	if err != nil {
		return CommandResult{}, err
	}
	updated, err := c.deps.Bridge.UpdateProject(ctx, proj)
	if err != nil {
		return CommandResult{}, mapServiceError(err, "项目不存在", "项目名称已存在")
	}
	return CommandResult{
		Data:    updated,
		Message: "项目已更新",
		Summary: map[string]any{"project_id": updated.ID, "project_path": "/project/management"},
	}, nil
}

// --- project.delete ---

type deleteProjectCmd struct {
	BaseCommand
	deps Deps
}

func (c *deleteProjectCmd) Meta() Meta {
	return Meta{
		ID:          "project.delete",
		Domain:      "project",
		Label:       "删除项目",
		Summary:     "永久删除项目（会级联清理关联数据，操作不可逆）",
		Keywords:    []string{"删除项目", "delete project"},
		Mode:        ModeWrite,
		Danger:      true,
		Batchable:   false,
		Permission:  Permission{Method: http.MethodDelete, Path: "/api/v1/projects/{id}"},
		FormTitle:   "删除项目",
		SubmitLabel: "确认删除",
	}
}

func (c *deleteProjectCmd) Fields(_ context.Context, _ CommandContext, _ map[string]any) ([]FormField, error) {
	return []FormField{{
		Key:      "project_id",
		Label:    "项目 ID",
		Widget:   WidgetInput,
		Required: true,
		Readonly: true,
	}}, nil
}

func (c *deleteProjectCmd) Precheck(ctx context.Context, _ CommandContext, values map[string]any) error {
	id := strVal(values, "project_id")
	if id == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请指定项目 ID", map[string]string{"project_id": "请填写项目 ID"})
	}
	if _, err := c.deps.Bridge.GetProject(ctx, id); err != nil {
		return mapServiceError(err, "项目不存在", "")
	}
	return nil
}

func (c *deleteProjectCmd) TargetInfo(ctx context.Context, _ CommandContext, values map[string]any) (TargetInfo, error) {
	id := strVal(values, "project_id")
	if id == "" {
		return TargetInfo{}, nil
	}
	proj, err := c.deps.Bridge.GetProject(ctx, id)
	if err != nil {
		return TargetInfo{}, mapServiceError(err, "项目不存在", "")
	}
	info := projectTargetInfo(proj)
	info.Notices = []string{"删除项目属于高危不可逆操作，请确认该项目不再使用。"}
	return info, nil
}

func (c *deleteProjectCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	if strVal(payload, "project_id") == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "缺少项目 ID", map[string]string{"project_id": "请填写项目 ID"})
	}
	return nil
}

func (c *deleteProjectCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	id := strVal(payload, "project_id")
	if err := c.deps.Bridge.DeleteProject(ctx, id); err != nil {
		return CommandResult{}, mapServiceError(err, "项目不存在", "")
	}
	return CommandResult{
		Data:    map[string]any{"project_id": id, "deleted": true},
		Message: "项目已删除",
		Summary: map[string]any{"project_id": id},
	}, nil
}
