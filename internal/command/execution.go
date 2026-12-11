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

func executionCommands(deps Deps) []Command {
	cmds := []Command{
		&createExecutionCmd{deps: deps},
		&cancelExecutionCmd{deps: deps},
		&retryExecutionCmd{deps: deps},
		&deleteExecutionCmd{deps: deps},
	}
	if deps.Analytics != nil {
		cmds = append(cmds, &handleFailureCmd{deps: deps})
	}
	return cmds
}

func taskTargetInfo(task domain.Task) TargetInfo {
	return TargetInfo{
		Items: []SummaryItem{
			{Label: "任务", Value: task.Name},
			{Label: "任务 ID", Value: task.ID},
			{Label: "框架", Value: task.FrameworkName},
			{Label: "当前状态", Value: task.Status},
		},
		Refs: map[string]any{
			"task_id":   task.ID,
			"task_path": "/test/execution/" + task.ID,
		},
	}
}

func taskIDField() FormField {
	return FormField{
		Key:      "task_id",
		Label:    "任务 ID",
		Widget:   WidgetInput,
		Required: true,
		Readonly: true,
		Rules:    FieldRules{MaxLength: IntPtr(100)},
	}
}

// --- execution.create ---

type createExecutionCmd struct {
	BaseCommand
	deps Deps
}

func (c *createExecutionCmd) Meta() Meta {
	return Meta{
		ID:          "execution.create",
		Domain:      "execution",
		Label:       "新建测试任务",
		Summary:     "按项目、目标系统、并行数、代码分支、任务前后脚本和框架动态参数创建并派发测试任务",
		Keywords:    []string{"执行", "运行", "跑", "测试", "新建任务", "创建任务", "run", "execute"},
		Mode:        ModeWrite,
		Danger:      false,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodPost, Path: "/api/v1/tasks"},
		FormTitle:   "新建测试任务",
		SubmitLabel: "提交任务",
	}
}

func (c *createExecutionCmd) Fields(ctx context.Context, _ CommandContext, values map[string]any) ([]FormField, error) {
	runFields, proj, _, _, err := buildRunConfigFields(ctx, c.deps, values, nil)
	if err != nil {
		return nil, err
	}
	var nameDefault any
	if proj != nil {
		nameDefault = fmt.Sprintf("%s - %s", proj.Name, time.Now().Format("2006-01-02 15:04"))
	}
	head := []FormField{
		{
			Key:      "name",
			Label:    "任务名称",
			Widget:   WidgetInput,
			Required: true,
			Default:  nameDefault,
			Section:  "基础信息",
			Rules:    FieldRules{MinLength: IntPtr(1), MaxLength: IntPtr(200)},
		},
		{
			Key:     "description",
			Label:   "任务描述",
			Widget:  WidgetTextarea,
			Section: "基础信息",
			Rules:   FieldRules{MaxLength: IntPtr(2000)},
		},
	}
	return append(head, runFields...), nil
}

func (c *createExecutionCmd) TargetInfo(ctx context.Context, _ CommandContext, values map[string]any) (TargetInfo, error) {
	_, proj, fw, notices, err := buildRunConfigFields(ctx, c.deps, values, nil)
	if err != nil {
		return TargetInfo{}, err
	}
	return TargetInfo{
		Items:   projectFrameworkSummary(proj, fw),
		Notices: notices,
	}, nil
}

func (c *createExecutionCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	fe := make(map[string]string)
	if strVal(payload, "name") == "" {
		fe["name"] = "请填写任务名称"
	}
	if strVal(payload, "project_id") == "" {
		fe["project_id"] = "请选择项目"
	}
	if len(fe) > 0 {
		return NewFieldError(http.StatusUnprocessableEntity, "参数校验未通过", fe)
	}
	return nil
}

func (c *createExecutionCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	if c.deps.Bridge == nil {
		return CommandResult{}, NewError(http.StatusInternalServerError, "执行桥接服务未初始化")
	}
	in := service.CreateTaskInput{
		Name:                 strVal(payload, "name"),
		Description:          rawStrVal(payload, "description"),
		ProjectID:            strVal(payload, "project_id"),
		Parallelism:          intVal(payload, "parallelism", 1),
		PreferredMachineCode: strVal(payload, "preferred_machine_code"),
		TargetOSTypes:        strSliceVal(payload, "target_os_types"),
		Branch:               strVal(payload, "branch"),
		Params:               anyMapVal(payload, "params"),
		ExtraCLIArgs:         strVal(payload, "extra_cli_args"),
		SetupScript:          rawStrVal(payload, "setup_script"),
		SetupShell:           strVal(payload, "setup_shell"),
		SetupEnv:             strMapVal(payload, "setup_env"),
		TeardownScript:       rawStrVal(payload, "teardown_script"),
		TeardownShell:        strVal(payload, "teardown_shell"),
		TeardownEnv:          strMapVal(payload, "teardown_env"),
		TimeoutSeconds:       intVal(payload, "timeout_seconds", 3600),
		Priority:             intVal(payload, "priority", 1),
	}
	task, err := c.deps.Bridge.CreateTask(ctx, in)
	if err != nil {
		return CommandResult{}, mapServiceError(err, "项目或框架不存在", "")
	}
	return CommandResult{
		Data:    task,
		Message: "测试执行任务创建成功",
		Summary: map[string]any{
			"task_id":   task.ID,
			"task_path": "/test/execution/" + task.ID,
		},
	}, nil
}

// --- execution.cancel ---

type cancelExecutionCmd struct {
	BaseCommand
	deps Deps
}

func (c *cancelExecutionCmd) Meta() Meta {
	return Meta{
		ID:          "execution.cancel",
		Domain:      "execution",
		Label:       "取消测试任务",
		Summary:     "取消尚未结束的测试执行任务并吊销全部 run_token",
		Keywords:    []string{"取消", "停止", "终止", "cancel", "stop"},
		Mode:        ModeWrite,
		Danger:      false,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodPost, Path: "/api/v1/tasks/{task_id}/cancel"},
		FormTitle:   "取消测试任务",
		SubmitLabel: "确认取消",
	}
}

func (c *cancelExecutionCmd) Fields(_ context.Context, _ CommandContext, _ map[string]any) ([]FormField, error) {
	return []FormField{
		taskIDField(),
		{
			Key:     "reason",
			Label:   "取消原因",
			Widget:  WidgetTextarea,
			Section: "操作说明",
			Rules:   FieldRules{MaxLength: IntPtr(500)},
		},
	}, nil
}

func (c *cancelExecutionCmd) Precheck(ctx context.Context, _ CommandContext, values map[string]any) error {
	taskID := strVal(values, "task_id")
	if taskID == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请指定任务 ID", map[string]string{"task_id": "请填写任务 ID"})
	}
	task, err := c.deps.Bridge.GetTask(ctx, taskID)
	if err != nil {
		return mapServiceError(err, "任务不存在", "")
	}
	if isTerminalTaskStatus(task.Status) {
		return NewError(http.StatusBadRequest, fmt.Sprintf("任务当前状态为 %s，已结束无法取消", task.Status))
	}
	return nil
}

func (c *cancelExecutionCmd) TargetInfo(ctx context.Context, _ CommandContext, values map[string]any) (TargetInfo, error) {
	taskID := strVal(values, "task_id")
	if taskID == "" {
		return TargetInfo{}, nil
	}
	task, err := c.deps.Bridge.GetTask(ctx, taskID)
	if err != nil {
		return TargetInfo{}, mapServiceError(err, "任务不存在", "")
	}
	return taskTargetInfo(task), nil
}

func (c *cancelExecutionCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	if strVal(payload, "task_id") == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "缺少任务 ID", map[string]string{"task_id": "请填写任务 ID"})
	}
	return nil
}

func (c *cancelExecutionCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	task, err := c.deps.Bridge.CancelTask(ctx, strVal(payload, "task_id"), strVal(payload, "reason"))
	if err != nil {
		return CommandResult{}, mapServiceError(err, "任务不存在", "")
	}
	return CommandResult{
		Data:    task,
		Message: "任务已取消",
		Summary: map[string]any{"task_id": task.ID, "task_path": "/test/execution/" + task.ID},
	}, nil
}

// --- execution.retry ---

type retryExecutionCmd struct {
	BaseCommand
	deps Deps
}

func (c *retryExecutionCmd) Meta() Meta {
	return Meta{
		ID:          "execution.retry",
		Domain:      "execution",
		Label:       "重跑失败或选中用例",
		Summary:     "基于框架 case_retry 能力创建重跑任务；未指定 case_keys 时默认重跑全部失败/错误用例",
		Keywords:    []string{"重跑", "重试", "失败重跑", "retry", "rerun"},
		Mode:        ModeWrite,
		Danger:      false,
		Batchable:   false,
		Permission:  Permission{Method: http.MethodPost, Path: "/api/v1/tasks/{task_id}/retry"},
		FormTitle:   "重跑用例",
		SubmitLabel: "发起重跑",
	}
}

func (c *retryExecutionCmd) Fields(ctx context.Context, _ CommandContext, values map[string]any) ([]FormField, error) {
	var caseOpts []Option
	if taskID := strVal(values, "task_id"); taskID != "" && c.deps.Bridge != nil {
		if cases, err := c.deps.Bridge.ListCasesByTask(ctx, taskID); err == nil {
			for _, cs := range cases {
				if len(caseOpts) >= 300 {
					break
				}
				lbl := cs.CaseKey
				if cs.Status != "" {
					lbl = fmt.Sprintf("[%s] %s", cs.Status, cs.CaseKey)
				}
				caseOpts = append(caseOpts, Opt(cs.CaseKey, lbl))
			}
		}
	}
	return []FormField{
		taskIDField(),
		{
			Key:         "case_keys",
			Label:       "待重跑用例（留空重跑全部失败/错误用例）",
			Widget:      WidgetMultiselect,
			Options:     caseOpts,
			Section:     "重跑范围",
			Description: "留空时自动提取源任务全部 failed / error 用例",
		},
	}, nil
}

func (c *retryExecutionCmd) Precheck(ctx context.Context, _ CommandContext, values map[string]any) error {
	taskID := strVal(values, "task_id")
	if taskID == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请指定任务 ID", map[string]string{"task_id": "请填写任务 ID"})
	}
	task, err := c.deps.Bridge.GetTask(ctx, taskID)
	if err != nil {
		return mapServiceError(err, "源任务不存在", "")
	}
	if !task.FrameworkSnapshot.Capabilities.CaseRetry {
		return NewError(http.StatusForbidden, "当前任务绑定的测试框架未启用 case_retry 能力")
	}
	return nil
}

func (c *retryExecutionCmd) TargetInfo(ctx context.Context, _ CommandContext, values map[string]any) (TargetInfo, error) {
	taskID := strVal(values, "task_id")
	if taskID == "" {
		return TargetInfo{}, nil
	}
	task, err := c.deps.Bridge.GetTask(ctx, taskID)
	if err != nil {
		return TargetInfo{}, mapServiceError(err, "源任务不存在", "")
	}
	info := taskTargetInfo(task)
	info.Items = append(info.Items, SummaryItem{
		Label: "失败 / 错误用例数",
		Value: fmt.Sprintf("%d 失败 / %d 错误", task.FailedCases, task.ErrorCases),
	})
	return info, nil
}

func (c *retryExecutionCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	if strVal(payload, "task_id") == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "缺少源任务 ID", map[string]string{"task_id": "请填写任务 ID"})
	}
	return nil
}

func (c *retryExecutionCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	task, err := c.deps.Bridge.RetryCases(ctx, strVal(payload, "task_id"), strSliceVal(payload, "case_keys"))
	if err != nil {
		return CommandResult{}, mapServiceError(err, "源任务不存在", "")
	}
	return CommandResult{
		Data:    task,
		Message: "重跑任务已创建",
		Summary: map[string]any{"task_id": task.ID, "task_path": "/test/execution/" + task.ID},
	}, nil
}

// --- execution.delete ---

type deleteExecutionCmd struct {
	BaseCommand
	deps Deps
}

func (c *deleteExecutionCmd) Meta() Meta {
	return Meta{
		ID:          "execution.delete",
		Domain:      "execution",
		Label:       "删除测试任务",
		Summary:     "永久删除已结束的测试执行任务及其用例、日志等关联明细",
		Keywords:    []string{"删除任务", "清理任务", "delete task"},
		Mode:        ModeWrite,
		Danger:      true,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodDelete, Path: "/api/v1/tasks/{task_id}"},
		FormTitle:   "删除测试任务",
		SubmitLabel: "确认删除",
	}
}

func (c *deleteExecutionCmd) Fields(_ context.Context, _ CommandContext, _ map[string]any) ([]FormField, error) {
	return []FormField{taskIDField()}, nil
}

func (c *deleteExecutionCmd) Precheck(ctx context.Context, _ CommandContext, values map[string]any) error {
	taskID := strVal(values, "task_id")
	if taskID == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请指定任务 ID", map[string]string{"task_id": "请填写任务 ID"})
	}
	task, err := c.deps.Bridge.GetTask(ctx, taskID)
	if err != nil {
		return mapServiceError(err, "任务不存在", "")
	}
	if !isTerminalTaskStatus(task.Status) {
		return NewError(http.StatusBadRequest, "进行中的任务请先取消后再删除")
	}
	return nil
}

func (c *deleteExecutionCmd) TargetInfo(ctx context.Context, _ CommandContext, values map[string]any) (TargetInfo, error) {
	taskID := strVal(values, "task_id")
	if taskID == "" {
		return TargetInfo{}, nil
	}
	task, err := c.deps.Bridge.GetTask(ctx, taskID)
	if err != nil {
		return TargetInfo{}, mapServiceError(err, "任务不存在", "")
	}
	info := taskTargetInfo(task)
	info.Notices = []string{"删除后该任务及其用例明细与日志不可恢复。"}
	return info, nil
}

func (c *deleteExecutionCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	if strVal(payload, "task_id") == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "缺少任务 ID", map[string]string{"task_id": "请填写任务 ID"})
	}
	return nil
}

func (c *deleteExecutionCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	taskID := strVal(payload, "task_id")
	if err := c.deps.Bridge.DeleteTask(ctx, taskID); err != nil {
		return CommandResult{}, mapServiceError(err, "任务不存在", "")
	}
	return CommandResult{
		Data:    map[string]any{"task_id": taskID, "deleted": true},
		Message: "测试任务已删除",
		Summary: map[string]any{"task_id": taskID},
	}, nil
}

// --- execution.failure_handle ---

var failureStatusOptions = []Option{
	Opt("pending", "待处理"),
	Opt("in_progress", "排查中"),
	Opt("resolved", "已解决"),
	Opt("ignored", "已忽略"),
}

var failureCategoryOptions = []Option{
	Opt("product_bug", "产品缺陷"),
	Opt("test_script", "脚本问题"),
	Opt("environment", "测试环境"),
	Opt("flaky", "偶发不稳定"),
	Opt("infra", "平台/基础设施"),
	Opt("other", "其他"),
}

type handleFailureCmd struct {
	BaseCommand
	deps Deps
}

func (c *handleFailureCmd) Meta() Meta {
	return Meta{
		ID:          "execution.failure_handle",
		Domain:      "execution",
		Label:       "登记任务失败分析",
		Summary:     "为失败或异常任务填写处理状态、失败分类、责任人、根因与缺陷链接",
		Keywords:    []string{"失败分析", "归因", "失败处理", "triage", "failure"},
		Mode:        ModeWrite,
		Danger:      false,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodPut, Path: "/api/v1/tasks/{id}/failure-analysis"},
		FormTitle:   "登记失败原因分析",
		SubmitLabel: "保存归因",
	}
}

func (c *handleFailureCmd) Fields(ctx context.Context, _ CommandContext, values map[string]any) ([]FormField, error) {
	var existing *domain.FailureAnalysis
	if taskID := strVal(values, "task_id"); taskID != "" && c.deps.Analytics != nil {
		if fa, err := c.deps.Analytics.GetFailureAnalysis(ctx, taskID); err == nil {
			existing = &fa
		}
	}
	statusDefault := "resolved"
	catDefault := "product_bug"
	var ownerDefault, rootDefault, resDefault, issueDefault any
	if existing != nil {
		if existing.Status != "" {
			statusDefault = existing.Status
		}
		if existing.Category != "" {
			catDefault = existing.Category
		}
		if existing.Owner != "" {
			ownerDefault = existing.Owner
		}
		if existing.RootCause != "" {
			rootDefault = existing.RootCause
		}
		if existing.Resolution != "" {
			resDefault = existing.Resolution
		}
		if existing.IssueURL != "" {
			issueDefault = existing.IssueURL
		}
	}
	return []FormField{
		taskIDField(),
		{
			Key:      "status",
			Label:    "处理状态",
			Widget:   WidgetRadio,
			Required: true,
			Default:  statusDefault,
			Options:  failureStatusOptions,
			Section:  "失败归因",
		},
		{
			Key:      "category",
			Label:    "失败原因类别",
			Widget:   WidgetSelect,
			Required: true,
			Default:  catDefault,
			Options:  failureCategoryOptions,
			Section:  "失败归因",
		},
		{
			Key:     "owner",
			Label:   "责任人",
			Widget:  WidgetInput,
			Default: ownerDefault,
			Section: "失败归因",
			Rules:   FieldRules{MaxLength: IntPtr(100)},
		},
		{
			Key:      "root_cause",
			Label:    "根因分析",
			Widget:   WidgetTextarea,
			Required: true,
			Default:  rootDefault,
			Section:  "失败归因",
			Rules:    FieldRules{MinLength: IntPtr(1), MaxLength: IntPtr(2000)},
		},
		{
			Key:     "resolution",
			Label:   "处理方案/结论",
			Widget:  WidgetTextarea,
			Default: resDefault,
			Section: "失败归因",
			Rules:   FieldRules{MaxLength: IntPtr(2000)},
		},
		{
			Key:     "issue_url",
			Label:   "关联缺陷链接",
			Widget:  WidgetInput,
			Default: issueDefault,
			Section: "失败归因",
			Rules:   FieldRules{MaxLength: IntPtr(500)},
		},
	}, nil
}

func (c *handleFailureCmd) Precheck(ctx context.Context, _ CommandContext, values map[string]any) error {
	taskID := strVal(values, "task_id")
	if taskID == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请指定任务 ID", map[string]string{"task_id": "请填写任务 ID"})
	}
	if _, err := c.deps.Bridge.GetTask(ctx, taskID); err != nil {
		return mapServiceError(err, "任务不存在", "")
	}
	return nil
}

func (c *handleFailureCmd) TargetInfo(ctx context.Context, _ CommandContext, values map[string]any) (TargetInfo, error) {
	taskID := strVal(values, "task_id")
	if taskID == "" {
		return TargetInfo{}, nil
	}
	task, err := c.deps.Bridge.GetTask(ctx, taskID)
	if err != nil {
		return TargetInfo{}, mapServiceError(err, "任务不存在", "")
	}
	return taskTargetInfo(task), nil
}

func (c *handleFailureCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	if strVal(payload, "task_id") == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "缺少任务 ID", map[string]string{"task_id": "请填写任务 ID"})
	}
	return nil
}

func (c *handleFailureCmd) Execute(ctx context.Context, cctx CommandContext, payload map[string]any) (CommandResult, error) {
	updatedBy := strVal(payload, "updated_by")
	if updatedBy == "" {
		updatedBy = cctx.OperatorName()
	}
	fa, err := c.deps.Analytics.SaveFailureAnalysis(ctx, domain.FailureAnalysis{
		TaskID:     strVal(payload, "task_id"),
		Status:     strVal(payload, "status"),
		Category:   strVal(payload, "category"),
		Owner:      strVal(payload, "owner"),
		RootCause:  strings.TrimSpace(rawStrVal(payload, "root_cause")),
		Resolution: strings.TrimSpace(rawStrVal(payload, "resolution")),
		IssueURL:   strVal(payload, "issue_url"),
		UpdatedBy:  updatedBy,
	})
	if err != nil {
		return CommandResult{}, mapServiceError(err, "任务不存在", "")
	}
	return CommandResult{
		Data:    fa,
		Message: "失败分析已保存",
		Summary: map[string]any{"task_id": fa.TaskID, "status": fa.Status, "category": fa.Category},
	}, nil
}
