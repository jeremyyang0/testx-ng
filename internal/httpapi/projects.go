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

func registerProjectRoutes(api huma.API, svc *service.BridgeService, bus *command.Bus, auth *service.AuthService) {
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
		res, err := bus.Run(ctx, "project.create", map[string]any{
			"name":                     in.Body.Name,
			"description":              in.Body.Description,
			"repository":               in.Body.Repository,
			"project_types":            in.Body.ProjectTypes,
			"framework_name":           in.Body.FrameworkName,
			"support_distributed":      in.Body.SupportDistributed,
			"require_failure_handling": requireFailure,
			"automation_coverage":      in.Body.AutomationCoverage,
			"execution_spec_override":  in.Body.ExecutionSpecOverride,
			"machine_codes":            in.Body.MachineCodes,
			"git_credential_id":        in.Body.GitCredentialID,
		}, webCommandContext(ctx, auth))
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		return &projectOutput{Body: res.Data.(domain.Project)}, nil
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
		res, err := bus.Run(ctx, "project.update", map[string]any{
			"project_id":               in.ID,
			"name":                     in.Body.Name,
			"description":              in.Body.Description,
			"repository":               in.Body.Repository,
			"project_types":            in.Body.ProjectTypes,
			"framework_name":           in.Body.FrameworkName,
			"support_distributed":      in.Body.SupportDistributed,
			"require_failure_handling": requireFailure,
			"automation_coverage":      in.Body.AutomationCoverage,
			"execution_spec_override":  in.Body.ExecutionSpecOverride,
			"machine_codes":            in.Body.MachineCodes,
			"git_credential_id":        in.Body.GitCredentialID,
		}, webCommandContext(ctx, auth))
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		return &projectOutput{Body: res.Data.(domain.Project)}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "delete-project",
		Method:      http.MethodDelete,
		Path:        "/api/v1/projects/{id}",
		Summary:     "删除项目",
		Tags:        []string{"Projects"},
	}, func(ctx context.Context, in *projectIDInput) (*struct{}, error) {
		if _, err := bus.Run(ctx, "project.delete", map[string]any{
			"project_id": in.ID,
		}, webCommandContext(ctx, auth)); err != nil {
			return nil, commandErrorToHuma(err)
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
