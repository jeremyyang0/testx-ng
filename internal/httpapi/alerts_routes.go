package httpapi

import (
	"context"
	"errors"
	"net/http"

	"github.com/danielgtaylor/huma/v2"

	"testx/internal/domain"
	"testx/internal/service"
	"testx/internal/store"
)

type alertsListInput struct {
	Status string `query:"status" default:""`
	Source string `query:"source" default:""`
	Limit  int    `query:"limit" default:"50" minimum:"1" maximum:"200"`
}

type alertsListOutput struct {
	Body struct {
		Items     []domain.SystemAlert `json:"items"`
		OpenCount int                  `json:"open_count"`
	}
}

type alertsUnreadCountOutput struct {
	Body struct {
		OpenCount int `json:"open_count"`
	}
}

type alertIDInput struct {
	ID string `path:"id" minLength:"1"`
}

type alertDetailOutput struct {
	Body domain.SystemAlert
}

type alertResolveBatchInput struct {
	Body struct {
		IDs []string `json:"ids,omitempty" required:"false"`
	}
}

type alertResolveBatchOutput struct {
	Body struct {
		Resolved int `json:"resolved"`
	}
}

func registerAlertRoutes(api huma.API, alerts *service.AlertService) {
	if alerts == nil {
		return
	}

	huma.Register(api, huma.Operation{
		OperationID: "list-system-alerts",
		Method:      http.MethodGet,
		Path:        "/api/v1/alerts",
		Summary:     "查询站内系统告警列表",
		Tags:        []string{"Alerts"},
	}, func(ctx context.Context, in *alertsListInput) (*alertsListOutput, error) {
		items, err := alerts.List(ctx, in.Status, in.Source, in.Limit)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询系统告警失败", err)
		}
		openCount, _ := alerts.CountOpen(ctx)
		out := &alertsListOutput{}
		out.Body.Items = items
		out.Body.OpenCount = openCount
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "count-open-system-alerts",
		Method:      http.MethodGet,
		Path:        "/api/v1/alerts/unread-count",
		Summary:     "获取未处理系统告警数量",
		Tags:        []string{"Alerts"},
	}, func(ctx context.Context, _ *struct{}) (*alertsUnreadCountOutput, error) {
		count, err := alerts.CountOpen(ctx)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询告警计数失败", err)
		}
		out := &alertsUnreadCountOutput{}
		out.Body.OpenCount = count
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "resolve-system-alert",
		Method:      http.MethodPost,
		Path:        "/api/v1/alerts/{id}/resolve",
		Summary:     "将单条系统告警标记为已处理",
		Tags:        []string{"Alerts"},
	}, func(ctx context.Context, in *alertIDInput) (*alertDetailOutput, error) {
		resolvedBy := currentUserID(ctx)
		if u := CurrentUserFromContext(ctx); u != nil {
			resolvedBy = u.Username
		}
		a, err := alerts.Resolve(ctx, in.ID, resolvedBy)
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("告警不存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return &alertDetailOutput{Body: a}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "resolve-system-alerts-batch",
		Method:      http.MethodPost,
		Path:        "/api/v1/alerts/resolve-batch",
		Summary:     "批量或全部将未处理告警标记为已处理",
		Tags:        []string{"Alerts"},
	}, func(ctx context.Context, in *alertResolveBatchInput) (*alertResolveBatchOutput, error) {
		resolvedBy := currentUserID(ctx)
		if u := CurrentUserFromContext(ctx); u != nil {
			resolvedBy = u.Username
		}
		n, err := alerts.ResolveBatch(ctx, in.Body.IDs, resolvedBy)
		if err != nil {
			return nil, huma.Error500InternalServerError("批量处理告警失败", err)
		}
		out := &alertResolveBatchOutput{}
		out.Body.Resolved = n
		return out, nil
	})
}
