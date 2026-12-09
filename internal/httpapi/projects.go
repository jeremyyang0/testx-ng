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

type createProjectInput struct {
	Body struct {
		Name                  string               `json:"name" minLength:"1" maxLength:"120"`
		Description           string               `json:"description,omitempty"`
		Repository            string               `json:"repository,omitempty"`
		FrameworkName         string               `json:"framework_name" minLength:"1"`
		SupportDistributed    bool                 `json:"support_distributed" required:"false"`
		ExecutionSpecOverride domain.ExecutionSpec `json:"execution_spec_override,omitempty" required:"false"`
		MachineCodes          []string             `json:"machine_codes,omitempty" required:"false"`
	}
}

type projectIDInput struct {
	ID string `path:"id" minLength:"1"`
}

type projectOutput struct {
	Body domain.Project
}

type projectListOutput struct {
	Body struct {
		Items []domain.Project `json:"items"`
	}
}

func registerProjectRoutes(api huma.API, svc *service.BridgeService) {
	huma.Register(api, huma.Operation{
		OperationID:   "create-project",
		Method:        http.MethodPost,
		Path:          "/api/v1/projects",
		Summary:       "创建项目并绑定测试框架（支持项目级执行配方覆写）",
		Tags:          []string{"Projects"},
		DefaultStatus: http.StatusCreated,
	}, func(ctx context.Context, in *createProjectInput) (*projectOutput, error) {
		proj, err := svc.CreateProject(ctx, domain.Project{
			Name:                  in.Body.Name,
			Description:           in.Body.Description,
			Repository:            in.Body.Repository,
			FrameworkName:         in.Body.FrameworkName,
			SupportDistributed:    in.Body.SupportDistributed,
			ExecutionSpecOverride: in.Body.ExecutionSpecOverride,
			MachineCodes:          in.Body.MachineCodes,
		})
		if err != nil {
			if errors.Is(err, store.ErrConflict) {
				return nil, huma.Error409Conflict("项目名称已存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return &projectOutput{Body: proj}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-projects",
		Method:      http.MethodGet,
		Path:        "/api/v1/projects",
		Summary:     "查询项目列表",
		Tags:        []string{"Projects"},
	}, func(ctx context.Context, _ *struct{}) (*projectListOutput, error) {
		items, err := svc.ListProjects(ctx)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询项目失败", err)
		}
		out := &projectListOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "get-project",
		Method:      http.MethodGet,
		Path:        "/api/v1/projects/{id}",
		Summary:     "查询单个项目详情",
		Tags:        []string{"Projects"},
	}, func(ctx context.Context, in *projectIDInput) (*projectOutput, error) {
		proj, err := svc.GetProject(ctx, in.ID)
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("项目不存在", err)
			}
			return nil, huma.Error500InternalServerError("查询项目失败", err)
		}
		return &projectOutput{Body: proj}, nil
	})
}
