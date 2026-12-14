package command

import (
	"context"
	"maps"
	"net/http"
	"slices"
	"strings"
)

const (
	readMaxPageSize = 50
	readMaxLogChars = 8000
	readMaxErrRunes = 300
)

func readCmd(id, dom, label, summary, path string, kw []string, props map[string]any, req []string, fn func(context.Context, map[string]any) (any, error)) Command {
	if props == nil {
		props = map[string]any{}
	}
	schema := map[string]any{"type": "object", "properties": props}
	if len(req) > 0 {
		schema["required"] = req
	}
	return &Spec{
		Info: Meta{ID: id, Domain: dom, Label: label, Summary: summary, Keywords: kw, Mode: ModeRead, Batchable: true, Permission: Permission{http.MethodGet, path}, ReadSchema: schema},
		ValidateFn: func(_ context.Context, _ CommandContext, p map[string]any) error {
			var pairs []string
			for _, k := range req {
				pairs = append(pairs, k, "请填写 "+k)
			}
			return requireFields(p, "缺少必填查询参数", pairs...)
		},
		ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
			data, err := fn(ctx, p)
			return CommandResult{Data: data, Message: "OK"}, err
		},
	}
}

func listCmd[T any](id, dom, label, summary, path string, kw []string, fetch func(context.Context) ([]T, error)) Command {
	return readCmd(id, dom, label, summary, path, kw, nil, nil, func(ctx context.Context, _ map[string]any) (any, error) {
		items, err := fetch(ctx)
		if err != nil {
			return nil, WrapError(http.StatusInternalServerError, label+"失败", err)
		}
		return map[string]any{"items": items}, nil
	})
}

func readCommands(deps Deps) []Command {
	var cmds []Command
	if deps.Bridge != nil {
		cmds = append(cmds,
			readCmd("execution.list", "execution", "查询测试任务列表", "按项目、状态或关键词检索最近的测试执行任务", "/api/v1/tasks",
				[]string{"任务列表", "最近任务", "测试记录", "tasks"},
				map[string]any{"project_id": map[string]any{"type": "string"}, "status": map[string]any{"type": "string"}, "keyword": map[string]any{"type": "string"}, "limit": map[string]any{"type": "integer", "minimum": 1, "maximum": 50, "default": 20}}, nil,
				func(ctx context.Context, p map[string]any) (any, error) {
					items, err := deps.Bridge.ListTasks(ctx)
					if err != nil {
						return nil, WrapError(http.StatusInternalServerError, "查询任务列表失败", err)
					}
					pf, sf, kw := strVal(p, "project_id"), strings.ToLower(strVal(p, "status")), strings.ToLower(strVal(p, "keyword"))
					limit := clampInt(intVal(p, "limit", 20), 1, readMaxPageSize, 20)
					filtered, total := make([]map[string]any, 0, limit), 0
					for _, t := range items {
						if (pf != "" && t.ProjectID != pf) || (sf != "" && strings.ToLower(t.Status) != sf) || (kw != "" && !strings.Contains(strings.ToLower(t.Name+" "+t.ID), kw)) {
							continue
						}
						total++
						if len(filtered) < limit {
							filtered = append(filtered, map[string]any{
								"id": t.ID, "name": t.Name, "project_id": t.ProjectID, "framework_name": t.FrameworkName,
								"status": t.Status, "result": t.Result, "progress": t.Progress,
								"total_cases": t.TotalCases, "passed_cases": t.PassedCases, "failed_cases": t.FailedCases, "error_cases": t.ErrorCases,
								"result_url": t.ResultURL, "created_at": t.CreatedAt, "completed_at": t.CompletedAt,
							})
						}
					}
					return map[string]any{"total": total, "items": filtered}, nil
				},
			),
			readCmd("execution.get", "execution", "查看任务详情", "获取单个测试任务的完整状态、统计计数、框架能力快照和报告链接", "/api/v1/tasks/{task_id}",
				[]string{"任务详情", "查看任务", "task detail"},
				map[string]any{"task_id": map[string]any{"type": "string"}}, []string{"task_id"},
				func(ctx context.Context, p map[string]any) (any, error) {
					t, err := deps.Bridge.GetTask(ctx, strVal(p, "task_id"))
					return t, mapServiceError(err, "任务不存在", "")
				},
			),
			readCmd("execution.cases", "execution", "查看任务用例明细", "列出某个任务的用例执行结果与失败报错，支持按状态和 NodeID 过滤与分页", "/api/v1/tasks/{task_id}/cases",
				[]string{"用例", "失败用例", "报错", "失败原因", "nodeid", "case"},
				map[string]any{"task_id": map[string]any{"type": "string"}, "status": map[string]any{"type": "string"}, "case_key": map[string]any{"type": "string"}, "page": map[string]any{"type": "integer", "minimum": 1, "default": 1}, "page_size": map[string]any{"type": "integer", "minimum": 1, "maximum": 50, "default": 20}}, []string{"task_id"},
				func(ctx context.Context, p map[string]any) (any, error) {
					tid := strVal(p, "task_id")
					if _, err := deps.Bridge.GetTask(ctx, tid); err != nil {
						return nil, mapServiceError(err, "任务不存在", "")
					}
					cases, err := deps.Bridge.ListCasesByTask(ctx, tid)
					if err != nil {
						return nil, WrapError(http.StatusInternalServerError, "查询用例明细失败", err)
					}
					sf, kf := strings.ToLower(strVal(p, "status")), strings.ToLower(orStr(strVal(p, "case_key"), strVal(p, "nodeid")))
					page, ps := clampInt(intVal(p, "page", 1), 1, 10000, 1), clampInt(intVal(p, "page_size", 20), 1, readMaxPageSize, 20)
					var matched []map[string]any
					for _, cs := range cases {
						if (sf != "" && strings.ToLower(cs.Status) != sf) || (kf != "" && !strings.Contains(strings.ToLower(cs.CaseKey), kf)) {
							continue
						}
						matched = append(matched, map[string]any{
							"case_id": cs.CaseID, "case_key": cs.CaseKey, "display_name": cs.DisplayName, "status": cs.Status,
							"machine_code": cs.MachineCode, "execution_time": cs.ExecutionTime, "error_type": cs.ErrorType,
							"error_message": clipText(cs.ErrorMessage, readMaxErrRunes),
						})
					}
					start := min((page-1)*ps, len(matched))
					return map[string]any{"task_id": tid, "total": len(matched), "page": page, "page_size": ps, "items": matched[start:min(start+ps, len(matched))]}, nil
				},
			),
			readCmd("execution.logs", "execution", "查看任务机器日志", "读取任务在某台机器上最近的输出日志（自动裁剪长度，便于快速定位失败原因）", "/api/v1/tasks/{task_id}/logs",
				[]string{"日志", "输出", "log", "排查"},
				map[string]any{"task_id": map[string]any{"type": "string"}, "machine_code": map[string]any{"type": "string"}, "max_chars": map[string]any{"type": "integer", "minimum": 500, "maximum": 20000, "default": 8000}}, []string{"task_id"},
				func(ctx context.Context, p map[string]any) (any, error) {
					tid := strVal(p, "task_id")
					if _, err := deps.Bridge.GetTask(ctx, tid); err != nil {
						return nil, mapServiceError(err, "任务不存在", "")
					}
					batches, err := deps.Bridge.ListLogsByTask(ctx, tid)
					if err != nil {
						return nil, WrapError(http.StatusInternalServerError, "查询任务日志失败", err)
					}
					cf, maxChars := strVal(p, "machine_code"), clampInt(intVal(p, "max_chars", readMaxLogChars), 500, 20000, readMaxLogChars)
					mset := map[string]struct{}{}
					var buf strings.Builder
					for _, b := range batches {
						if b.MachineCode != "" {
							mset[b.MachineCode] = struct{}{}
						}
						if cf == "" || b.MachineCode == cf {
							for _, it := range b.Items {
								buf.WriteString(it.Content)
							}
						}
					}
					machines := slices.Sorted(maps.Keys(mset))
					text, truncated := buf.String(), false
					if runes := []rune(text); len(runes) > maxChars {
						text, truncated = "…（已省略前部日志）…\n"+string(runes[len(runes)-maxChars:]), true
					}
					return map[string]any{"task_id": tid, "machine_code": cf, "machines": machines, "truncated": truncated, "content": text}, nil
				},
			),
			listCmd("project.list", "project", "查询项目列表", "列出所有自动化测试项目及其绑定的测试框架和代码仓库", "/api/v1/projects", []string{"项目列表", "projects"}, deps.Bridge.ListProjects),
			listCmd("machine.list", "machine", "查询测试机池列表", "列出已注册测试机的在线状态、执行状态、超融合电源状态、OS 类型与资源占用", "/api/v1/machines", []string{"机器列表", "测试机", "资源池", "machines"}, deps.Bridge.ListMachines),
			readCmd("machine.get", "machine", "查看测试机详情", "查看单台测试机的三维度状态、MAC、资源趋势、所属项目及超融合绑定详情", "/api/v1/machines/{machine_code}",
				[]string{"机器详情", "查看机器", "machine detail"},
				map[string]any{"machine_code": map[string]any{"type": "string"}}, []string{"machine_code"},
				func(ctx context.Context, p map[string]any) (any, error) {
					m, err := deps.Bridge.GetMachine(ctx, strVal(p, "machine_code"))
					if err != nil {
						return nil, mapServiceError(err, "机器不存在", "")
					}
					enriched, _ := deps.Bridge.EnrichMachine(ctx, "", m)
					return enriched, nil
				},
			),
		)
	}
	if deps.Frameworks != nil {
		cmds = append(cmds, listCmd("framework.list", "framework", "查询测试框架列表", "列出平台已注册测试框架及其能力清单与动态参数定义", "/api/v1/frameworks", []string{"框架列表", "frameworks"}, deps.Frameworks.List))
	}
	if deps.Templates != nil {
		cmds = append(cmds,
			listCmd("template.list", "template", "查询任务模板列表", "列出平台已配置的可复用任务模板与定时状态", "/api/v1/templates", []string{"模板列表", "定时任务列表", "templates"}, deps.Templates.List),
			readCmd("template.get", "template", "查看任务模板详情", "查询单个任务模板的完整参数、前后脚本与定时策略", "/api/v1/templates/{id}", []string{"模板详情", "查看模板", "template detail"},
				map[string]any{"template_id": map[string]any{"type": "string"}}, []string{"template_id"},
				func(ctx context.Context, p map[string]any) (any, error) {
					tpl, err := deps.Templates.Get(ctx, strVal(p, "template_id"))
					return tpl, mapServiceError(err, "模板不存在", "")
				},
			),
		)
	}
	if deps.Analytics != nil {
		cmds = append(cmds,
			readCmd("analytics.overview", "analytics", "查询质量度量概览", "统计近 N 天测试通过率趋势、待处理失败任务数、框架分布及不稳定用例榜单", "/api/v1/analytics/overview",
				[]string{"统计", "趋势", "通过率", "不稳定用例", "flaky", "analytics"},
				map[string]any{"days": map[string]any{"type": "integer", "minimum": 1, "maximum": 90, "default": 14}, "project_id": map[string]any{"type": "string"}}, nil,
				func(ctx context.Context, p map[string]any) (any, error) {
					data, err := deps.Analytics.Overview(ctx, clampInt(intVal(p, "days", 14), 1, 90, 14), strVal(p, "project_id"))
					if err != nil {
						return nil, WrapError(http.StatusInternalServerError, "计算质量度量概览失败", err)
					}
					return data, nil
				},
			),
			readCmd("failure.list", "execution", "查询待处理失败任务清单", "列出待归因或历史失败任务及其当前分析状态", "/api/v1/failure-analyses",
				[]string{"失败列表", "待处理失败", "failures", "triage"},
				map[string]any{"status": map[string]any{"type": "string"}, "project_id": map[string]any{"type": "string"}}, nil,
				func(ctx context.Context, p map[string]any) (any, error) {
					items, err := deps.Analytics.ListFailureTriageItems(ctx, strVal(p, "status"), strVal(p, "project_id"))
					if err != nil {
						return nil, WrapError(http.StatusInternalServerError, "查询失败任务清单失败", err)
					}
					return map[string]any{"items": items}, nil
				},
			),
		)
	}
	return cmds
}
