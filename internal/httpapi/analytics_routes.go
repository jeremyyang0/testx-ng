package httpapi

import (
	"context"
	"errors"
	"net/http"

	"github.com/danielgtaylor/huma/v2"

	"testx/internal/command"
	"testx/internal/domain"
	"testx/internal/service"
	"testx/internal/store"
)

type failureAnalysisGetInput struct {
	TaskID string `path:"id" minLength:"1"`
}

type failureAnalysisPutInput struct {
	TaskID string `path:"id" minLength:"1"`
	Body   struct {
		Status     string `json:"status" enum:"pending,in_progress,resolved,ignored"`
		Category   string `json:"category" enum:"product_bug,test_script,environment,flaky,infra,other"`
		Owner      string `json:"owner,omitempty"`
		RootCause  string `json:"root_cause,omitempty"`
		Resolution string `json:"resolution,omitempty"`
		IssueURL   string `json:"issue_url,omitempty"`
		UpdatedBy  string `json:"updated_by,omitempty"`
	}
}

type failureAnalysisOutput struct {
	Body domain.FailureAnalysis
}

type failureTriageListInput struct {
	Status    string `query:"status" required:"false"`
	ProjectID string `query:"project_id" required:"false"`
}

type failureTriageListOutput struct {
	Body struct {
		Items []domain.FailureTriageItem `json:"items"`
	}
}

type analyticsOverviewInput struct {
	Days      int    `query:"days" required:"false" default:"14" minimum:"1" maximum:"90"`
	ProjectID string `query:"project_id" required:"false"`
}

type analyticsOverviewOutput struct {
	Body domain.AnalyticsOverview
}

func registerAnalyticsAndTriageRoutes(api huma.API, svc *service.AnalyticsService, bus *command.Bus, auth *service.AuthService) {
	if svc == nil {
		return
	}

	huma.Register(api, huma.Operation{
		OperationID: "get-task-failure-analysis",
		Method:      http.MethodGet,
		Path:        "/api/v1/tasks/{id}/failure-analysis",
		Summary:     "查询任务失败归因与处理记录",
		Tags:        []string{"FailureAnalysis"},
	}, func(ctx context.Context, in *failureAnalysisGetInput) (*failureAnalysisOutput, error) {
		fa, err := svc.GetFailureAnalysis(ctx, in.TaskID)
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("任务不存在", err)
			}
			return nil, huma.Error500InternalServerError("查询失败分析失败", err)
		}
		return &failureAnalysisOutput{Body: fa}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "upsert-task-failure-analysis",
		Method:      http.MethodPut,
		Path:        "/api/v1/tasks/{id}/failure-analysis",
		Summary:     "保存或更新任务失败归因、责任人、根因与缺陷链接",
		Tags:        []string{"FailureAnalysis"},
	}, func(ctx context.Context, in *failureAnalysisPutInput) (*failureAnalysisOutput, error) {
		res, err := bus.Run(ctx, "execution.failure_handle", map[string]any{
			"task_id":    in.TaskID,
			"status":     in.Body.Status,
			"category":   in.Body.Category,
			"owner":      in.Body.Owner,
			"root_cause": in.Body.RootCause,
			"resolution": in.Body.Resolution,
			"issue_url":  in.Body.IssueURL,
			"updated_by": in.Body.UpdatedBy,
		}, webCommandContext(ctx, auth))
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		return &failureAnalysisOutput{Body: res.Data.(domain.FailureAnalysis)}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-failure-analyses",
		Method:      http.MethodGet,
		Path:        "/api/v1/failure-analyses",
		Summary:     "查询待处理及历史失败任务清单",
		Tags:        []string{"FailureAnalysis"},
	}, func(ctx context.Context, in *failureTriageListInput) (*failureTriageListOutput, error) {
		items, err := svc.ListFailureTriageItems(ctx, in.Status, in.ProjectID)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询失败任务列表失败", err)
		}
		out := &failureTriageListOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "get-analytics-overview",
		Method:      http.MethodGet,
		Path:        "/api/v1/analytics/overview",
		Summary:     "查询通过率趋势、待处理失败数、框架分布及不稳定用例榜单",
		Tags:        []string{"Analytics"},
	}, func(ctx context.Context, in *analyticsOverviewInput) (*analyticsOverviewOutput, error) {
		data, err := svc.Overview(ctx, in.Days, in.ProjectID)
		if err != nil {
			return nil, huma.Error500InternalServerError("计算质量度量趋势失败", err)
		}
		return &analyticsOverviewOutput{Body: data}, nil
	})
}
