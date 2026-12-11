package command

import (
	"context"
	"net/http"
	"strings"
)

const (
	readMaxPageSize = 50
	readMaxLogChars = 8000
	readMaxErrRunes = 300
)

func readCommands(deps Deps) []Command {
	var cmds []Command
	if deps.Bridge != nil {
		cmds = append(cmds,
			&listExecutionsCmd{deps: deps},
			&getExecutionCmd{deps: deps},
			&getExecutionCasesCmd{deps: deps},
			&getExecutionLogsCmd{deps: deps},
			&listProjectsCmd{deps: deps},
			&listMachinesCmd{deps: deps},
		)
	}
	if deps.Frameworks != nil {
		cmds = append(cmds, &listFrameworksCmd{deps: deps})
	}
	if deps.Templates != nil {
		cmds = append(cmds, &listTemplatesCmd{deps: deps}, &getTemplateCmd{deps: deps})
	}
	if deps.Analytics != nil {
		cmds = append(cmds, &analyticsOverviewCmd{deps: deps}, &listFailuresCmd{deps: deps})
	}
	return cmds
}

// --- execution.list ---

type listExecutionsCmd struct {
	BaseCommand
	deps Deps
}

func (c *listExecutionsCmd) Meta() Meta {
	return Meta{
		ID:         "execution.list",
		Domain:     "execution",
		Label:      "查询测试任务列表",
		Summary:    "按项目、状态或关键词检索最近的测试执行任务",
		Keywords:   []string{"任务列表", "最近任务", "测试记录", "tasks"},
		Mode:       ModeRead,
		Batchable:  true,
		Permission: Permission{Method: http.MethodGet, Path: "/api/v1/tasks"},
		ReadSchema: map[string]any{
			"type": "object",
			"properties": map[string]any{
				"project_id": map[string]any{"type": "string", "description": "可选：按项目 ID 过滤"},
				"status":     map[string]any{"type": "string", "description": "可选：按状态过滤（queued/running/completed/failed/cancelled）"},
				"keyword":    map[string]any{"type": "string", "description": "可选：按任务名称关键字过滤"},
				"limit":      map[string]any{"type": "integer", "minimum": 1, "maximum": 50, "default": 20, "description": "返回数量上限"},
			},
		},
	}
}

func (c *listExecutionsCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	items, err := c.deps.Bridge.ListTasks(ctx)
	if err != nil {
		return CommandResult{}, WrapError(http.StatusInternalServerError, "查询任务列表失败", err)
	}
	projectFilter := strVal(payload, "project_id")
	statusFilter := strings.ToLower(strVal(payload, "status"))
	kw := strings.ToLower(strVal(payload, "keyword"))
	limit := intVal(payload, "limit", 20)
	if limit < 1 {
		limit = 20
	}
	if limit > readMaxPageSize {
		limit = readMaxPageSize
	}

	filtered := make([]map[string]any, 0, limit)
	total := 0
	for _, t := range items {
		if projectFilter != "" && t.ProjectID != projectFilter {
			continue
		}
		if statusFilter != "" && strings.ToLower(t.Status) != statusFilter {
			continue
		}
		if kw != "" && !strings.Contains(strings.ToLower(t.Name), kw) && !strings.Contains(strings.ToLower(t.ID), kw) {
			continue
		}
		total++
		if len(filtered) < limit {
			filtered = append(filtered, map[string]any{
				"id":             t.ID,
				"name":           t.Name,
				"project_id":     t.ProjectID,
				"framework_name": t.FrameworkName,
				"status":         t.Status,
				"result":         t.Result,
				"progress":       t.Progress,
				"total_cases":    t.TotalCases,
				"passed_cases":   t.PassedCases,
				"failed_cases":   t.FailedCases,
				"error_cases":    t.ErrorCases,
				"result_url":     t.ResultURL,
				"created_at":     t.CreatedAt,
				"completed_at":   t.CompletedAt,
			})
		}
	}
	return CommandResult{
		Data:    map[string]any{"total": total, "items": filtered},
		Message: "OK",
	}, nil
}

// --- execution.get ---

type getExecutionCmd struct {
	BaseCommand
	deps Deps
}

func (c *getExecutionCmd) Meta() Meta {
	return Meta{
		ID:         "execution.get",
		Domain:     "execution",
		Label:      "查看任务详情",
		Summary:    "获取单个测试任务的完整状态、统计计数、框架能力快照和报告链接",
		Keywords:   []string{"任务详情", "查看任务", "task detail"},
		Mode:       ModeRead,
		Batchable:  true,
		Permission: Permission{Method: http.MethodGet, Path: "/api/v1/tasks/{task_id}"},
		ReadSchema: map[string]any{
			"type": "object",
			"properties": map[string]any{
				"task_id": map[string]any{"type": "string", "description": "完整测试任务 ID"},
			},
			"required": []string{"task_id"},
		},
	}
}

func (c *getExecutionCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	if strVal(payload, "task_id") == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请提供 task_id", map[string]string{"task_id": "请填写任务 ID"})
	}
	return nil
}

func (c *getExecutionCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	task, err := c.deps.Bridge.GetTask(ctx, strVal(payload, "task_id"))
	if err != nil {
		return CommandResult{}, mapServiceError(err, "任务不存在", "")
	}
	return CommandResult{Data: task, Message: "OK"}, nil
}

// --- execution.cases ---

type getExecutionCasesCmd struct {
	BaseCommand
	deps Deps
}

func (c *getExecutionCasesCmd) Meta() Meta {
	return Meta{
		ID:         "execution.cases",
		Domain:     "execution",
		Label:      "查看任务用例明细",
		Summary:    "列出某个任务的用例执行结果与失败报错，支持按状态和 NodeID 过滤与分页",
		Keywords:   []string{"用例", "失败用例", "报错", "失败原因", "nodeid", "case"},
		Mode:       ModeRead,
		Batchable:  true,
		Permission: Permission{Method: http.MethodGet, Path: "/api/v1/tasks/{task_id}/cases"},
		ReadSchema: map[string]any{
			"type": "object",
			"properties": map[string]any{
				"task_id":   map[string]any{"type": "string", "description": "完整测试任务 ID"},
				"status":    map[string]any{"type": "string", "description": "可选：用例状态（failed/error/passed/skipped）"},
				"case_key":  map[string]any{"type": "string", "description": "可选：NodeID / case_key 关键字"},
				"page":      map[string]any{"type": "integer", "minimum": 1, "default": 1},
				"page_size": map[string]any{"type": "integer", "minimum": 1, "maximum": 50, "default": 20},
			},
			"required": []string{"task_id"},
		},
	}
}

func (c *getExecutionCasesCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	if strVal(payload, "task_id") == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请提供 task_id", map[string]string{"task_id": "请填写任务 ID"})
	}
	return nil
}

func (c *getExecutionCasesCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	taskID := strVal(payload, "task_id")
	if _, err := c.deps.Bridge.GetTask(ctx, taskID); err != nil {
		return CommandResult{}, mapServiceError(err, "任务不存在", "")
	}
	cases, err := c.deps.Bridge.ListCasesByTask(ctx, taskID)
	if err != nil {
		return CommandResult{}, WrapError(http.StatusInternalServerError, "查询用例明细失败", err)
	}
	statusFilter := strings.ToLower(strVal(payload, "status"))
	keyFilter := strings.ToLower(strVal(payload, "case_key"))
	if keyFilter == "" {
		keyFilter = strings.ToLower(strVal(payload, "nodeid"))
	}
	page := intVal(payload, "page", 1)
	if page < 1 {
		page = 1
	}
	pageSize := intVal(payload, "page_size", 20)
	if pageSize < 1 {
		pageSize = 20
	}
	if pageSize > readMaxPageSize {
		pageSize = readMaxPageSize
	}

	matched := make([]map[string]any, 0, len(cases))
	for _, cs := range cases {
		if statusFilter != "" && strings.ToLower(cs.Status) != statusFilter {
			continue
		}
		if keyFilter != "" && !strings.Contains(strings.ToLower(cs.CaseKey), keyFilter) {
			continue
		}
		matched = append(matched, map[string]any{
			"case_id":        cs.CaseID,
			"case_key":       cs.CaseKey,
			"display_name":   cs.DisplayName,
			"status":         cs.Status,
			"machine_code":   cs.MachineCode,
			"execution_time": cs.ExecutionTime,
			"error_type":     cs.ErrorType,
			"error_message":  clipText(cs.ErrorMessage, readMaxErrRunes),
		})
	}
	total := len(matched)
	start := (page - 1) * pageSize
	if start > total {
		start = total
	}
	end := start + pageSize
	if end > total {
		end = total
	}
	return CommandResult{
		Data: map[string]any{
			"task_id":   taskID,
			"total":     total,
			"page":      page,
			"page_size": pageSize,
			"items":     matched[start:end],
		},
		Message: "OK",
	}, nil
}

// --- execution.logs ---

type getExecutionLogsCmd struct {
	BaseCommand
	deps Deps
}

func (c *getExecutionLogsCmd) Meta() Meta {
	return Meta{
		ID:         "execution.logs",
		Domain:     "execution",
		Label:      "查看任务机器日志",
		Summary:    "读取任务在某台机器上最近的输出日志（自动裁剪长度，便于快速定位失败原因）",
		Keywords:   []string{"日志", "输出", "log", "排查"},
		Mode:       ModeRead,
		Batchable:  true,
		Permission: Permission{Method: http.MethodGet, Path: "/api/v1/tasks/{task_id}/logs"},
		ReadSchema: map[string]any{
			"type": "object",
			"properties": map[string]any{
				"task_id":      map[string]any{"type": "string", "description": "完整测试任务 ID"},
				"machine_code": map[string]any{"type": "string", "description": "可选：日志来源机器码"},
				"max_chars":    map[string]any{"type": "integer", "minimum": 500, "maximum": 20000, "default": 8000},
			},
			"required": []string{"task_id"},
		},
	}
}

func (c *getExecutionLogsCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	if strVal(payload, "task_id") == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请提供 task_id", map[string]string{"task_id": "请填写任务 ID"})
	}
	return nil
}

func (c *getExecutionLogsCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	taskID := strVal(payload, "task_id")
	if _, err := c.deps.Bridge.GetTask(ctx, taskID); err != nil {
		return CommandResult{}, mapServiceError(err, "任务不存在", "")
	}
	batches, err := c.deps.Bridge.ListLogsByTask(ctx, taskID)
	if err != nil {
		return CommandResult{}, WrapError(http.StatusInternalServerError, "查询任务日志失败", err)
	}
	codeFilter := strVal(payload, "machine_code")
	maxChars := intVal(payload, "max_chars", readMaxLogChars)
	if maxChars < 500 {
		maxChars = readMaxLogChars
	}
	if maxChars > 20000 {
		maxChars = 20000
	}

	machineSet := make(map[string]struct{})
	var buf strings.Builder
	for _, b := range batches {
		if b.MachineCode != "" {
			machineSet[b.MachineCode] = struct{}{}
		}
		if codeFilter != "" && b.MachineCode != codeFilter {
			continue
		}
		for _, item := range b.Items {
			buf.WriteString(item.Content)
		}
	}
	machines := make([]string, 0, len(machineSet))
	for mc := range machineSet {
		machines = append(machines, mc)
	}
	text := buf.String()
	truncated := false
	runes := []rune(text)
	if len(runes) > maxChars {
		text = "…（已省略前部日志）…\n" + string(runes[len(runes)-maxChars:])
		truncated = true
	}
	return CommandResult{
		Data: map[string]any{
			"task_id":      taskID,
			"machine_code": codeFilter,
			"machines":     machines,
			"truncated":    truncated,
			"content":      text,
		},
		Message: "OK",
	}, nil
}

// --- template.list / template.get ---

type listTemplatesCmd struct {
	BaseCommand
	deps Deps
}

func (c *listTemplatesCmd) Meta() Meta {
	return Meta{
		ID:         "template.list",
		Domain:     "template",
		Label:      "查询任务模板列表",
		Summary:    "列出平台已配置的可复用任务模板与定时状态",
		Keywords:   []string{"模板列表", "定时任务列表", "templates"},
		Mode:       ModeRead,
		Batchable:  true,
		Permission: Permission{Method: http.MethodGet, Path: "/api/v1/templates"},
		ReadSchema: map[string]any{"type": "object", "properties": map[string]any{}},
	}
}

func (c *listTemplatesCmd) Execute(ctx context.Context, _ CommandContext, _ map[string]any) (CommandResult, error) {
	items, err := c.deps.Templates.List(ctx)
	if err != nil {
		return CommandResult{}, WrapError(http.StatusInternalServerError, "查询模板列表失败", err)
	}
	return CommandResult{Data: map[string]any{"items": items}, Message: "OK"}, nil
}

type getTemplateCmd struct {
	BaseCommand
	deps Deps
}

func (c *getTemplateCmd) Meta() Meta {
	return Meta{
		ID:         "template.get",
		Domain:     "template",
		Label:      "查看任务模板详情",
		Summary:    "查询单个任务模板的完整参数、前后脚本与定时策略",
		Keywords:   []string{"模板详情", "查看模板", "template detail"},
		Mode:       ModeRead,
		Batchable:  true,
		Permission: Permission{Method: http.MethodGet, Path: "/api/v1/templates/{id}"},
		ReadSchema: map[string]any{
			"type": "object",
			"properties": map[string]any{
				"template_id": map[string]any{"type": "string", "description": "任务模板 ID"},
			},
			"required": []string{"template_id"},
		},
	}
}

func (c *getTemplateCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	if strVal(payload, "template_id") == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请提供 template_id", map[string]string{"template_id": "请填写模板 ID"})
	}
	return nil
}

func (c *getTemplateCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	tpl, err := c.deps.Templates.Get(ctx, strVal(payload, "template_id"))
	if err != nil {
		return CommandResult{}, mapServiceError(err, "模板不存在", "")
	}
	return CommandResult{Data: tpl, Message: "OK"}, nil
}

// --- project.list / framework.list / machine.list ---

type listProjectsCmd struct {
	BaseCommand
	deps Deps
}

func (c *listProjectsCmd) Meta() Meta {
	return Meta{
		ID:         "project.list",
		Domain:     "project",
		Label:      "查询项目列表",
		Summary:    "列出所有自动化测试项目及其绑定的测试框架和代码仓库",
		Keywords:   []string{"项目列表", "projects"},
		Mode:       ModeRead,
		Batchable:  true,
		Permission: Permission{Method: http.MethodGet, Path: "/api/v1/projects"},
		ReadSchema: map[string]any{"type": "object", "properties": map[string]any{}},
	}
}

func (c *listProjectsCmd) Execute(ctx context.Context, _ CommandContext, _ map[string]any) (CommandResult, error) {
	items, err := c.deps.Bridge.ListProjects(ctx)
	if err != nil {
		return CommandResult{}, WrapError(http.StatusInternalServerError, "查询项目列表失败", err)
	}
	return CommandResult{Data: map[string]any{"items": items}, Message: "OK"}, nil
}

type listFrameworksCmd struct {
	BaseCommand
	deps Deps
}

func (c *listFrameworksCmd) Meta() Meta {
	return Meta{
		ID:         "framework.list",
		Domain:     "framework",
		Label:      "查询测试框架列表",
		Summary:    "列出平台已注册测试框架及其能力清单与动态参数定义",
		Keywords:   []string{"框架列表", "frameworks"},
		Mode:       ModeRead,
		Batchable:  true,
		Permission: Permission{Method: http.MethodGet, Path: "/api/v1/frameworks"},
		ReadSchema: map[string]any{"type": "object", "properties": map[string]any{}},
	}
}

func (c *listFrameworksCmd) Execute(ctx context.Context, _ CommandContext, _ map[string]any) (CommandResult, error) {
	items, err := c.deps.Frameworks.List(ctx)
	if err != nil {
		return CommandResult{}, WrapError(http.StatusInternalServerError, "查询框架列表失败", err)
	}
	return CommandResult{Data: map[string]any{"items": items}, Message: "OK"}, nil
}

type listMachinesCmd struct {
	BaseCommand
	deps Deps
}

func (c *listMachinesCmd) Meta() Meta {
	return Meta{
		ID:         "machine.list",
		Domain:     "machine",
		Label:      "查询测试机池列表",
		Summary:    "列出已注册测试机的在线状态、执行状态、OS 类型与资源占用",
		Keywords:   []string{"机器列表", "测试机", "资源池", "machines"},
		Mode:       ModeRead,
		Batchable:  true,
		Permission: Permission{Method: http.MethodGet, Path: "/api/v1/machines"},
		ReadSchema: map[string]any{"type": "object", "properties": map[string]any{}},
	}
}

func (c *listMachinesCmd) Execute(ctx context.Context, _ CommandContext, _ map[string]any) (CommandResult, error) {
	items, err := c.deps.Bridge.ListMachines(ctx)
	if err != nil {
		return CommandResult{}, WrapError(http.StatusInternalServerError, "查询机器列表失败", err)
	}
	return CommandResult{Data: map[string]any{"items": items}, Message: "OK"}, nil
}

// --- analytics.overview / failure.list ---

type analyticsOverviewCmd struct {
	BaseCommand
	deps Deps
}

func (c *analyticsOverviewCmd) Meta() Meta {
	return Meta{
		ID:         "analytics.overview",
		Domain:     "analytics",
		Label:      "查询质量度量概览",
		Summary:    "统计近 N 天测试通过率趋势、待处理失败任务数、框架分布及不稳定用例榜单",
		Keywords:   []string{"统计", "趋势", "通过率", "不稳定用例", "flaky", "analytics"},
		Mode:       ModeRead,
		Batchable:  true,
		Permission: Permission{Method: http.MethodGet, Path: "/api/v1/analytics/overview"},
		ReadSchema: map[string]any{
			"type": "object",
			"properties": map[string]any{
				"days":       map[string]any{"type": "integer", "minimum": 1, "maximum": 90, "default": 14},
				"project_id": map[string]any{"type": "string", "description": "可选：按项目 ID 过滤"},
			},
		},
	}
}

func (c *analyticsOverviewCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	days := intVal(payload, "days", 14)
	if days < 1 {
		days = 14
	}
	if days > 90 {
		days = 90
	}
	data, err := c.deps.Analytics.Overview(ctx, days, strVal(payload, "project_id"))
	if err != nil {
		return CommandResult{}, WrapError(http.StatusInternalServerError, "计算质量度量概览失败", err)
	}
	return CommandResult{Data: data, Message: "OK"}, nil
}

type listFailuresCmd struct {
	BaseCommand
	deps Deps
}

func (c *listFailuresCmd) Meta() Meta {
	return Meta{
		ID:         "failure.list",
		Domain:     "execution",
		Label:      "查询待处理失败任务清单",
		Summary:    "列出待归因或历史失败任务及其当前分析状态",
		Keywords:   []string{"失败列表", "待处理失败", "failures", "triage"},
		Mode:       ModeRead,
		Batchable:  true,
		Permission: Permission{Method: http.MethodGet, Path: "/api/v1/failure-analyses"},
		ReadSchema: map[string]any{
			"type": "object",
			"properties": map[string]any{
				"status":     map[string]any{"type": "string", "description": "可选：pending/in_progress/resolved/ignored"},
				"project_id": map[string]any{"type": "string", "description": "可选：按项目 ID 过滤"},
			},
		},
	}
}

func (c *listFailuresCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	items, err := c.deps.Analytics.ListFailureTriageItems(ctx, strVal(payload, "status"), strVal(payload, "project_id"))
	if err != nil {
		return CommandResult{}, WrapError(http.StatusInternalServerError, "查询失败任务清单失败", err)
	}
	return CommandResult{Data: map[string]any{"items": items}, Message: "OK"}, nil
}
