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

type createFrameworkInput struct {
	Body struct {
		Name          string                       `json:"name" minLength:"1" maxLength:"100" doc:"框架唯一标识"`
		DisplayName   string                       `json:"display_name" minLength:"1" maxLength:"150" doc:"展示名称"`
		Description   string                       `json:"description,omitempty" doc:"框架说明"`
		IsActive      bool                         `json:"is_active" required:"false" default:"true" doc:"是否启用"`
		Capabilities  domain.FrameworkCapabilities `json:"capabilities" required:"false" doc:"框架可选增强能力清单"`
		ExecutionSpec domain.ExecutionSpec         `json:"execution_spec" doc:"去语言化分 OS 执行配方"`
		RetryConfig   domain.RetryConfig           `json:"retry_config,omitempty" required:"false" doc:"选中重跑参数清理与映射规则"`
		Params        []domain.ParamSpec           `json:"params,omitempty" required:"false" doc:"框架动态表单参数 Schema"`
	}
}

type frameworkNameInput struct {
	Name string `path:"name" minLength:"1" doc:"框架标识"`
}

type updateFrameworkInput struct {
	Name string `path:"name" minLength:"1" doc:"框架标识"`
	Body struct {
		DisplayName   string                       `json:"display_name" minLength:"1" maxLength:"150"`
		Description   string                       `json:"description,omitempty"`
		IsActive      bool                         `json:"is_active" required:"false"`
		Capabilities  domain.FrameworkCapabilities `json:"capabilities" required:"false"`
		ExecutionSpec domain.ExecutionSpec         `json:"execution_spec"`
		RetryConfig   domain.RetryConfig           `json:"retry_config,omitempty" required:"false"`
		Params        []domain.ParamSpec           `json:"params,omitempty" required:"false"`
	}
}

type frameworkOutput struct {
	Body domain.Framework
}

type frameworkListOutput struct {
	Body struct {
		Items []domain.Framework `json:"items"`
	}
}

func registerFrameworkRoutes(api huma.API, svc *service.FrameworkService, bus *command.Bus, auth *service.AuthService) {
	huma.Register(api, huma.Operation{
		OperationID:   "create-framework",
		Method:        http.MethodPost,
		Path:          "/api/v1/frameworks",
		Summary:       "注册测试框架（含能力声明、分 OS 执行配方与参数 Schema）",
		Tags:          []string{"Frameworks"},
		DefaultStatus: http.StatusCreated,
	}, func(ctx context.Context, in *createFrameworkInput) (*frameworkOutput, error) {
		res, err := bus.Run(ctx, "framework.create", map[string]any{
			"name":           in.Body.Name,
			"display_name":   in.Body.DisplayName,
			"description":    in.Body.Description,
			"is_active":      in.Body.IsActive,
			"capabilities":   in.Body.Capabilities,
			"execution_spec": in.Body.ExecutionSpec,
			"retry_config":   in.Body.RetryConfig,
			"params":         in.Body.Params,
		}, webCommandContext(ctx, auth))
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		return &frameworkOutput{Body: res.Data.(domain.Framework)}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-frameworks",
		Method:      http.MethodGet,
		Path:        "/api/v1/frameworks",
		Summary:     "查询已注册的测试框架列表",
		Tags:        []string{"Frameworks"},
	}, func(ctx context.Context, _ *struct{}) (*frameworkListOutput, error) {
		items, err := svc.List(ctx)
		if err != nil {
			return nil, huma.Error500InternalServerError("查询框架失败", err)
		}
		out := &frameworkListOutput{}
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "get-framework",
		Method:      http.MethodGet,
		Path:        "/api/v1/frameworks/{name}",
		Summary:     "查询单个测试框架详情",
		Tags:        []string{"Frameworks"},
	}, func(ctx context.Context, in *frameworkNameInput) (*frameworkOutput, error) {
		fw, err := svc.Get(ctx, in.Name)
		if err != nil {
			if errors.Is(err, store.ErrNotFound) {
				return nil, huma.Error404NotFound("框架不存在", err)
			}
			return nil, huma.Error500InternalServerError("查询框架失败", err)
		}
		return &frameworkOutput{Body: fw}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "update-framework",
		Method:      http.MethodPut,
		Path:        "/api/v1/frameworks/{name}",
		Summary:     "更新测试框架配置",
		Tags:        []string{"Frameworks"},
	}, func(ctx context.Context, in *updateFrameworkInput) (*frameworkOutput, error) {
		res, err := bus.Run(ctx, "framework.update", map[string]any{
			"name":           in.Name,
			"display_name":   in.Body.DisplayName,
			"description":    in.Body.Description,
			"is_active":      in.Body.IsActive,
			"capabilities":   in.Body.Capabilities,
			"execution_spec": in.Body.ExecutionSpec,
			"retry_config":   in.Body.RetryConfig,
			"params":         in.Body.Params,
		}, webCommandContext(ctx, auth))
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		return &frameworkOutput{Body: res.Data.(domain.Framework)}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID:   "delete-framework",
		Method:        http.MethodDelete,
		Path:          "/api/v1/frameworks/{name}",
		Summary:       "删除测试框架",
		Tags:          []string{"Frameworks"},
		DefaultStatus: http.StatusNoContent,
	}, func(ctx context.Context, in *frameworkNameInput) (*struct{}, error) {
		if _, err := bus.Run(ctx, "framework.delete", map[string]any{
			"name": in.Name,
		}, webCommandContext(ctx, auth)); err != nil {
			return nil, commandErrorToHuma(err)
		}
		return nil, nil
	})

	// --- 框架动态参数独立维护接口（参考老版本 TestX） ---
	type createFrameworkParamInput struct {
		Name string           `path:"name" minLength:"1"`
		Body domain.ParamSpec `json:"body"`
	}
	type updateFrameworkParamInput struct {
		Name string           `path:"name" minLength:"1"`
		Key  string           `path:"key" minLength:"1"`
		Body domain.ParamSpec `json:"body"`
	}
	type deleteFrameworkParamInput struct {
		Name string `path:"name" minLength:"1"`
		Key  string `path:"key" minLength:"1"`
	}

	huma.Register(api, huma.Operation{
		OperationID:   "create-framework-param",
		Method:        http.MethodPost,
		Path:          "/api/v1/frameworks/{name}/params",
		Summary:       "为测试框架新增参数定义",
		Tags:          []string{"Frameworks"},
		DefaultStatus: http.StatusCreated,
	}, func(ctx context.Context, in *createFrameworkParamInput) (*frameworkOutput, error) {
		res, err := bus.Run(ctx, "framework.param_create", map[string]any{
			"framework_name": in.Name,
			"param":          in.Body,
		}, webCommandContext(ctx, auth))
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		return &frameworkOutput{Body: res.Data.(domain.Framework)}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "update-framework-param",
		Method:      http.MethodPut,
		Path:        "/api/v1/frameworks/{name}/params/{key}",
		Summary:     "更新测试框架的指定参数定义",
		Tags:        []string{"Frameworks"},
	}, func(ctx context.Context, in *updateFrameworkParamInput) (*frameworkOutput, error) {
		res, err := bus.Run(ctx, "framework.param_update", map[string]any{
			"framework_name": in.Name,
			"key":            in.Key,
			"param":          in.Body,
		}, webCommandContext(ctx, auth))
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		return &frameworkOutput{Body: res.Data.(domain.Framework)}, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "delete-framework-param",
		Method:      http.MethodDelete,
		Path:        "/api/v1/frameworks/{name}/params/{key}",
		Summary:     "删除测试框架的指定参数定义",
		Tags:        []string{"Frameworks"},
	}, func(ctx context.Context, in *deleteFrameworkParamInput) (*frameworkOutput, error) {
		res, err := bus.Run(ctx, "framework.param_delete", map[string]any{
			"framework_name": in.Name,
			"key":            in.Key,
		}, webCommandContext(ctx, auth))
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		return &frameworkOutput{Body: res.Data.(domain.Framework)}, nil
	})
}
