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

type projectPayload struct {
	Name                   string               `json:"name" minLength:"1" maxLength:"120"`
	Description            string               `json:"description,omitempty"`
	Repository             string               `json:"repository,omitempty"`
	ProjectTypes           []string             `json:"project_types,omitempty" required:"false"`
	FrameworkName          string               `json:"framework_name" minLength:"1"`
	SupportDistributed     bool                 `json:"support_distributed" required:"false"`
	RequireFailureHandling *bool                `json:"require_failure_handling,omitempty" required:"false"`
	AutomationCoverage     float64              `json:"automation_coverage,omitempty" minimum:"0" maximum:"100" required:"false"`
	ExecutionSpecOverride  domain.ExecutionSpec `json:"execution_spec_override,omitempty" required:"false"`
	MachineCodes           []string             `json:"machine_codes,omitempty" required:"false"`
	GitCredentialID        string               `json:"git_credential_id,omitempty" required:"false"`
}

type createProjectInput struct {
	Body projectPayload
}

type updateProjectInput struct {
	ID   string `path:"id" minLength:"1"`
	Body projectPayload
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
		Summary:       "创建项目并绑定测试框架（支持项目级执行配方覆写、机器池与 Git 凭据绑定）",
		Tags:          []string{"Projects"},
		DefaultStatus: http.StatusCreated,
	}, func(ctx context.Context, in *createProjectInput) (*projectOutput, error) {
		requireFailure := true
		if in.Body.RequireFailureHandling != nil {
			requireFailure = *in.Body.RequireFailureHandling
		}
		proj, err := svc.CreateProject(ctx, domain.Project{
			Name:                   in.Body.Name,
			Description:            in.Body.Description,
			Repository:             in.Body.Repository,
			ProjectTypes:           in.Body.ProjectTypes,
			FrameworkName:          in.Body.FrameworkName,
			SupportDistributed:     in.Body.SupportDistributed,
			RequireFailureHandling: requireFailure,
			AutomationCoverage:     in.Body.AutomationCoverage,
			ExecutionSpecOverride:  in.Body.ExecutionSpecOverride,
			MachineCodes:           in.Body.MachineCodes,
			GitCredentialID:        in.Body.GitCredentialID,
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
		OperationID: "update-project",
		Method:      http.MethodPut,
		Path:        "/api/v1/projects/{id}",
		Summary:     "更新项目配置、绑定机器池、Git 凭据与执行配方覆写",
		Tags:        []string{"Projects"},
	}, func(ctx context.Context, in *updateProjectInput) (*projectOutput, error) {
		requireFailure := true
		if in.Body.RequireFailureHandling != nil {
			requireFailure = *in.Body.RequireFailureHandling
		}
		proj, err := svc.UpdateProject(ctx, domain.Project{
			ID:                     in.ID,
			Name:                   in.Body.Name,
			Description:            in.Body.Description,
			Repository:             in.Body.Repository,
			ProjectTypes:           in.Body.ProjectTypes,
			FrameworkName:          in.Body.FrameworkName,
			SupportDistributed:     in.Body.SupportDistributed,
			RequireFailureHandling: requireFailure,
			AutomationCoverage:     in.Body.AutomationCoverage,
			ExecutionSpecOverride:  in.Body.ExecutionSpecOverride,
			MachineCodes:           in.Body.MachineCodes,
			GitCredentialID:        in.Body.GitCredentialID,
		})
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("项目不存在", err)
			}
			if errors.Is(err, store.ErrConflict) {
				return nil, huma.Error409Conflict("项目名称已存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return &projectOutput{Body: proj}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "delete-project",
		Method:      http.MethodDelete,
		Path:        "/api/v1/projects/{id}",
		Summary:     "删除项目",
		Tags:        []string{"Projects"},
	}, func(ctx context.Context, in *projectIDInput) (*struct{}, error) {
		if err := svc.DeleteProject(ctx, in.ID); err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("项目不存在", err)
			}
			return nil, huma.Error400BadRequest(err.Error(), err)
		}
		return nil, nil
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
