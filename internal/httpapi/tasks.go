package httpapi

import (
	"context"
	"errors"
	"fmt"
	"net/http"

	"github.com/danielgtaylor/huma/v2"
	"github.com/go-chi/chi/v5"

	"testx/internal/domain"
	"testx/internal/service"
	"testx/internal/store"
)

type createTaskInput struct {
	Body struct {
		Name                 string            `json:"name" minLength:"1" maxLength:"200"`
		Description          string            `json:"description,omitempty" required:"false"`
		ProjectID            string            `json:"project_id" minLength:"1"`
		Parallelism          int               `json:"parallelism" required:"false" minimum:"1" default:"1"`
		PreferredMachineCode string            `json:"preferred_machine_code,omitempty" required:"false"`
		TargetOSTypes        []string          `json:"target_os_types,omitempty" required:"false"`
		Branch               string            `json:"branch,omitempty" required:"false"`
		Params               map[string]any    `json:"params,omitempty" required:"false"`
		ExtraCLIArgs         string            `json:"extra_cli_args,omitempty" required:"false"`
		SetupScript          string            `json:"setup_script,omitempty" required:"false"`
		SetupShell           string            `json:"setup_shell,omitempty" required:"false"`
		SetupEnv             map[string]string `json:"setup_env,omitempty" required:"false"`
		TeardownScript       string            `json:"teardown_script,omitempty" required:"false"`
		TeardownShell        string            `json:"teardown_shell,omitempty" required:"false"`
		TeardownEnv          map[string]string `json:"teardown_env,omitempty" required:"false"`
		TimeoutSeconds       int               `json:"timeout_seconds" required:"false" minimum:"0" default:"3600"`
		Priority             int               `json:"priority" required:"false" minimum:"1" maximum:"10" default:"1"`
	}
}

type taskIDInput struct {
	TaskID string `path:"task_id" minLength:"1"`
}

type cancelTaskInput struct {
	TaskID string `path:"task_id" minLength:"1"`
	Body   struct {
		Reason string `json:"reason,omitempty"`
	}
}

type retryTaskInput struct {
	TaskID string `path:"task_id" minLength:"1"`
	Body   struct {
		CaseKeys []string `json:"case_keys,omitempty" doc:"待重跑用例 case_key 列表；为空时默认重跑全部失败/错误用例"`
	}
}

type taskOutput struct {
	Body domain.Task
}

type taskListOutput struct {
	Body struct {
		Items []domain.Task `json:"items"`
	}
}

type taskCasesOutput struct {
	Body struct {
		Items []domain.CaseResult `json:"items"`
	}
}

type taskAllocationsOutput struct {
	Body struct {
		Items []domain.Allocation `json:"items"`
	}
}

type taskLogsOutput struct {
	Body struct {
		Items []domain.LogBatch `json:"items"`
	}
}

type taskShardsInput struct {
	TaskID string `path:"task_id" minLength:"1"`
	Kind   string `query:"kind" doc:"可选产物类型过滤"`
}

type taskShardsOutput struct {
	Body struct {
		Items []domain.ShardMeta `json:"items"`
	}
}

func registerTaskRoutes(r *chi.Mux, api huma.API, svc *service.BridgeService) {
	huma.Register(api, huma.Operation{
		OperationID:   "create-task",
		Method:        http.MethodPost,
		Path:          "/api/v1/tasks",
		Summary:       "创建测试执行任务（自动冻结框架能力快照）",
		Tags:          []string{"Tasks"},
		DefaultStatus: http.StatusCreated,
	}, func(ctx context.Context, in *createTaskInput) (*taskOutput, error) {
		task, err := svc.CreateTask(ctx, service.CreateTaskInput{
			Name:                 in.Body.Name,
			Description:          in.Body.Description,
			ProjectID:            in.Body.ProjectID,
			Parallelism:          in.Body.Parallelism,
			PreferredMachineCode: in.Body.PreferredMachineCode,
			TargetOSTypes:        in.Body.TargetOSTypes,
			Branch:               in.Body.Branch,
			Params:               in.Body.Params,
			ExtraCLIArgs:         in.Body.ExtraCLIArgs,
			SetupScript:          in.Body.SetupScript,
			SetupShell:           in.Body.SetupShell,
			SetupEnv:             in.Body.SetupEnv,
			TeardownScript:       in.Body.TeardownScript,
			TeardownShell:        in.Body.TeardownShell,
			TeardownEnv:          in.Body.TeardownEnv,
			TimeoutSeconds:       in.Body.TimeoutSeconds,
			Priority:             in.Body.Priority,
		})
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("项目或框架不存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return &taskOutput{Body: task}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-tasks",
		Method:      http.MethodGet,
		Path:        "/api/v1/tasks",
		Summary:     "查询测试执行任务列表",
		Tags:        []string{"Tasks"},
	}, func(ctx context.Context, _ *struct{}) (*taskListOutput, error) {
		items, err := svc.ListTasks(ctx)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询任务列表失败", err)
		}
		out := &taskListOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "get-task",
		Method:      http.MethodGet,
		Path:        "/api/v1/tasks/{task_id}",
		Summary:     "查询单个任务详情（携带冻结的 framework_snapshot.capabilities 供前端驱动展示）",
		Tags:        []string{"Tasks"},
	}, func(ctx context.Context, in *taskIDInput) (*taskOutput, error) {
		task, err := svc.GetTask(ctx, in.TaskID)
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("任务不存在", err)
			}
			return nil, huma.Error500InternalServerError("查询任务失败", err)
		}
		return &taskOutput{Body: task}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "delete-task",
		Method:      http.MethodDelete,
		Path:        "/api/v1/tasks/{task_id}",
		Summary:     "删除已结束的测试执行任务及其明细记录",
		Tags:        []string{"Tasks"},
	}, func(ctx context.Context, in *taskIDInput) (*struct{}, error) {
		if err := svc.DeleteTask(ctx, in.TaskID); err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("任务不存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return nil, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "cancel-task",
		Method:      http.MethodPost,
		Path:        "/api/v1/tasks/{task_id}/cancel",
		Summary:     "取消任务并立即吊销全部 run_token",
		Tags:        []string{"Tasks"},
	}, func(ctx context.Context, in *cancelTaskInput) (*taskOutput, error) {
		task, err := svc.CancelTask(ctx, in.TaskID, in.Body.Reason)
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("任务不存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return &taskOutput{Body: task}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID:   "retry-task-cases",
		Method:        http.MethodPost,
		Path:          "/api/v1/tasks/{task_id}/retry",
		Summary:       "通用选中用例/失败用例重跑（需框架启用 case_retry 能力）",
		Tags:          []string{"Tasks"},
		DefaultStatus: http.StatusCreated,
	}, func(ctx context.Context, in *retryTaskInput) (*taskOutput, error) {
		task, err := svc.RetryCases(ctx, in.TaskID, in.Body.CaseKeys)
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("源任务不存在", err)
			}
			if errors.Is(err, service.ErrCapabilityDisabled) {
				return nil, huma.Error403Forbidden(err.Error(), err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return &taskOutput{Body: task}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-task-cases",
		Method:      http.MethodGet,
		Path:        "/api/v1/tasks/{task_id}/cases",
		Summary:     "查询任务的用例执行明细列表",
		Tags:        []string{"Tasks"},
	}, func(ctx context.Context, in *taskIDInput) (*taskCasesOutput, error) {
		items, err := svc.ListCasesByTask(ctx, in.TaskID)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询用例列表失败", err)
		}
		out := &taskCasesOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-task-allocations",
		Method:      http.MethodGet,
		Path:        "/api/v1/tasks/{task_id}/allocations",
		Summary:     "查询任务的机器分配拓扑与批次数统计",
		Tags:        []string{"Tasks"},
	}, func(ctx context.Context, in *taskIDInput) (*taskAllocationsOutput, error) {
		items, err := svc.ListAllocationsByTask(ctx, in.TaskID)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询机器租约拓扑失败", err)
		}
		out := &taskAllocationsOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-task-logs",
		Method:      http.MethodGet,
		Path:        "/api/v1/tasks/{task_id}/logs",
		Summary:     "查询任务按机器上报的执行日志批次",
		Tags:        []string{"Tasks"},
	}, func(ctx context.Context, in *taskIDInput) (*taskLogsOutput, error) {
		items, err := svc.ListLogsByTask(ctx, in.TaskID)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询任务日志失败", err)
		}
		out := &taskLogsOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-task-shards",
		Method:      http.MethodGet,
		Path:        "/api/v1/tasks/{task_id}/shards",
		Summary:     "查询任务已上传的全部产物分片清单（管理端/聚合后读视图）",
		Tags:        []string{"Tasks"},
	}, func(ctx context.Context, in *taskShardsInput) (*taskShardsOutput, error) {
		items, err := svc.ListShardsByTask(ctx, in.TaskID, in.Kind)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询任务分片失败", err)
		}
		out := &taskShardsOutput{}
		out.Body.Items = items
		return out, nil
	})

	r.Get("/api/v1/tasks/{task_id}/shards/{shard_id}/download", func(w http.ResponseWriter, req *http.Request) {
		taskID := chi.URLParam(req, "task_id")
		shardID := chi.URLParam(req, "shard_id")
		meta, payload, err := svc.GetShardByTask(req.Context(), taskID, shardID)
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				http.Error(w, "分片不存在", http.StatusNotFound)
				return
			}
			http.Error(w, err.Error(), http.StatusInternalServerError)
			return
		}
		w.Header().Set("Content-Type", "application/octet-stream")
		w.Header().Set("Content-Disposition", fmt.Sprintf(`attachment; filename="%s"`, meta.ShardName))
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write(payload)
	})
}
