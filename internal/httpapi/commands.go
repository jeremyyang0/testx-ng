package httpapi

import (
	"context"
	"errors"
	"net/http"
	"strings"

	"github.com/danielgtaylor/huma/v2"

	"testx/internal/command"
	"testx/internal/service"
)

// fieldErrorsStatusError 扩展 Huma 标准错误结构，在保留 RFC-9457 字段的同时透出 field_errors 映射。
type fieldErrorsStatusError struct {
	huma.ErrorModel
	FieldErrors map[string]string `json:"field_errors,omitempty"`
}

func (e *fieldErrorsStatusError) GetStatus() int {
	return e.Status
}

func (e *fieldErrorsStatusError) Error() string {
	return e.Detail
}

func webCommandContext(ctx context.Context, auth *service.AuthService) command.CommandContext {
	return buildCommandContext(ctx, auth, command.SourceWeb)
}

func apiCommandContext(ctx context.Context, auth *service.AuthService, rawSource string) command.CommandContext {
	src := command.SourceAPI
	switch strings.ToLower(strings.TrimSpace(rawSource)) {
	case "ai":
		src = command.SourceAI
	case "mcp":
		src = command.SourceMCP
	case "cli":
		src = command.SourceCLI
	}
	return buildCommandContext(ctx, auth, src)
}

func buildCommandContext(ctx context.Context, auth *service.AuthService, src command.Source) command.CommandContext {
	authEnabled := auth != nil && auth.Enabled()
	guestRead := auth != nil && auth.GuestReadEnabled()
	return command.CommandContext{
		User:             CurrentUserFromContext(ctx),
		Source:           src,
		AuthEnabled:      authEnabled,
		GuestReadEnabled: guestRead,
	}
}

func commandErrorToHuma(err error) error {
	if err == nil {
		return nil
	}
	var ce *command.CommandError
	if !errors.As(err, &ce) {
		return huma.Error500InternalServerError(err.Error(), err)
	}
	status := ce.StatusCode
	if status <= 0 {
		status = http.StatusBadRequest
	}
	if len(ce.FieldErrors) > 0 {
		errDetails := make([]*huma.ErrorDetail, 0, len(ce.FieldErrors))
		for k, msg := range ce.FieldErrors {
			errDetails = append(errDetails, &huma.ErrorDetail{
				Message:  msg,
				Location: "body." + k,
			})
		}
		return &fieldErrorsStatusError{
			ErrorModel: huma.ErrorModel{
				Title:  http.StatusText(status),
				Status: status,
				Detail: ce.Message,
				Errors: errDetails,
			},
			FieldErrors: ce.FieldErrors,
		}
	}
	switch status {
	case http.StatusUnauthorized:
		return huma.Error401Unauthorized(ce.Message, ce.Cause)
	case http.StatusForbidden:
		return huma.Error403Forbidden(ce.Message, ce.Cause)
	case http.StatusNotFound:
		return huma.Error404NotFound(ce.Message, ce.Cause)
	case http.StatusConflict:
		return huma.Error409Conflict(ce.Message, ce.Cause)
	case http.StatusUnprocessableEntity:
		return huma.Error422UnprocessableEntity(ce.Message, ce.Cause)
	case http.StatusBadGateway:
		return huma.Error502BadGateway(ce.Message, ce.Cause)
	case http.StatusInternalServerError:
		return huma.Error500InternalServerError(ce.Message, ce.Cause)
	default:
		return huma.Error400BadRequest(ce.Message, ce.Cause)
	}
}

// --- CommandBus HTTP / AI / MCP 统一发现、动态表单草稿与执行接口 ---

type listCommandsInput struct {
	Domain        string `query:"domain" required:"false" doc:"按业务域过滤（execution/template/project/framework/machine/analytics）"`
	Mode          string `query:"mode" required:"false" enum:",read,write" doc:"按读写模式过滤"`
	Keyword       string `query:"keyword" required:"false" doc:"按 ID、名称、摘要或关键词过滤"`
	IncludeSchema bool   `query:"include_schema" required:"false" default:"false" doc:"是否一并计算并返回各命令 JSON Schema"`
	Source        string `header:"X-Command-Source" required:"false" doc:"可选调用来源标识（api/ai/mcp/cli）"`
}

type listCommandsOutput struct {
	Body struct {
		Domains map[string]string     `json:"domains"`
		Items   []command.CatalogItem `json:"items"`
	}
}

type mcpToolsInput struct {
	Source string `header:"X-Command-Source" required:"false" doc:"可选调用来源标识（mcp/ai）"`
}

type mcpToolsOutput struct {
	Body struct {
		Tools []command.MCPToolDefinition `json:"tools"`
	}
}

type getCommandInput struct {
	CommandID string `path:"command_id" minLength:"1" doc:"命令 ID（如 execution.create）"`
	Source    string `header:"X-Command-Source" required:"false"`
}

type getCommandOutput struct {
	Body struct {
		Command command.CatalogItem `json:"command"`
		Spec    *command.FormSpec   `json:"spec,omitempty"`
	}
}

type draftCommandInput struct {
	CommandID string `path:"command_id" minLength:"1" doc:"命令 ID"`
	Source    string `header:"X-Command-Source" required:"false"`
	Body      struct {
		Values   map[string]any `json:"values,omitempty" required:"false" doc:"当前草稿表单值（支持 params.<key> 点号路径或嵌套对象）"`
		Precheck *bool          `json:"precheck,omitempty" required:"false" doc:"是否执行未知字段拦截与目标对象前置检查，默认 true"`
	}
}

type draftCommandOutput struct {
	Body struct {
		CommandID string            `json:"command_id"`
		Valid     bool              `json:"valid"`
		Spec      command.FormSpec  `json:"spec"`
		Errors    map[string]string `json:"errors,omitempty"`
	}
}

type submitCommandFormInput struct {
	CommandID string `path:"command_id" minLength:"1" doc:"命令 ID"`
	Source    string `header:"X-Command-Source" required:"false"`
	Body      struct {
		Values map[string]any `json:"values,omitempty" required:"false" doc:"待提交的表单键值"`
	}
}

type submitCommandFormOutput struct {
	Body struct {
		OK        bool           `json:"ok"`
		CommandID string         `json:"command_id"`
		Message   string         `json:"message"`
		Data      any            `json:"data,omitempty"`
		Summary   map[string]any `json:"summary,omitempty"`
		Cleaned   map[string]any `json:"cleaned,omitempty"`
	}
}

type executeCommandInput struct {
	CommandID string `path:"command_id" minLength:"1" doc:"命令 ID"`
	Source    string `header:"X-Command-Source" required:"false"`
	Body      struct {
		Payload map[string]any `json:"payload,omitempty" required:"false" doc:"结构化命令入参（适用于只读命令或已完成表单审批的写命令）"`
	}
}

type executeCommandOutput struct {
	Body struct {
		OK        bool           `json:"ok"`
		CommandID string         `json:"command_id"`
		Message   string         `json:"message"`
		Data      any            `json:"data,omitempty"`
		Summary   map[string]any `json:"summary,omitempty"`
	}
}

func registerCommandRoutes(api huma.API, bus *command.Bus, auth *service.AuthService) {
	if bus == nil {
		return
	}

	huma.Register(api, huma.Operation{
		OperationID: "list-commands",
		Method:      http.MethodGet,
		Path:        "/api/v1/commands",
		Summary:     "发现当前用户有权调用的统一业务命令目录（实时继承 Casbin RBAC 策略）",
		Tags:        []string{"Commands"},
	}, func(ctx context.Context, in *listCommandsInput) (*listCommandsOutput, error) {
		cctx := apiCommandContext(ctx, auth, in.Source)
		items, err := bus.Catalog(ctx, cctx, in.Domain, in.Mode, in.Keyword, in.IncludeSchema)
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		out := &listCommandsOutput{}
		out.Body.Domains = command.DomainLabels
		out.Body.Items = items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-mcp-tools",
		Method:      http.MethodGet,
		Path:        "/api/v1/commands/mcp-tools",
		Summary:     "将当前用户有权调用的命令导出为标准 MCP Tool 定义列表（供 AI/MCP Server 直接挂载）",
		Tags:        []string{"Commands"},
	}, func(ctx context.Context, in *mcpToolsInput) (*mcpToolsOutput, error) {
		src := in.Source
		if strings.TrimSpace(src) == "" {
			src = string(command.SourceMCP)
		}
		tools, err := bus.MCPTools(ctx, apiCommandContext(ctx, auth, src))
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		out := &mcpToolsOutput{}
		out.Body.Tools = tools
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "get-command",
		Method:      http.MethodGet,
		Path:        "/api/v1/commands/{command_id}",
		Summary:     "查询单个命令元数据、输入 JSON Schema 及初始动态表单规格",
		Tags:        []string{"Commands"},
	}, func(ctx context.Context, in *getCommandInput) (*getCommandOutput, error) {
		cctx := apiCommandContext(ctx, auth, in.Source)
		cmd, err := bus.Require(ctx, in.CommandID, cctx)
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		meta := cmd.Meta()
		item := command.CatalogItem{
			ID:          meta.ID,
			Domain:      meta.Domain,
			DomainLabel: command.DomainLabels[meta.Domain],
			Label:       meta.Label,
			Summary:     meta.Summary,
			Keywords:    meta.Keywords,
			Mode:        meta.Mode,
			Danger:      meta.Danger,
			Batchable:   meta.Batchable,
			Permission:  meta.Permission,
			FormTitle:   meta.FormTitle,
			SubmitLabel: meta.SubmitLabel,
		}
		out := &getCommandOutput{}
		if meta.Mode == command.ModeWrite {
			spec, _, err := bus.Draft(ctx, meta.ID, map[string]any{}, cctx, false)
			if err != nil {
				return nil, commandErrorToHuma(err)
			}
			item.InputSchema = command.BuildInputJSONSchema(spec.Fields)
			out.Body.Spec = &spec
		} else {
			item.InputSchema = meta.ReadSchema
		}
		out.Body.Command = item
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "draft-command-form",
		Method:      http.MethodPost,
		Path:        "/api/v1/commands/{command_id}/draft",
		Summary:     "生成或联动刷新命令的动态表单规格并执行草稿校验（含项目绑定框架动态参数）",
		Tags:        []string{"Commands"},
	}, func(ctx context.Context, in *draftCommandInput) (*draftCommandOutput, error) {
		cctx := apiCommandContext(ctx, auth, in.Source)
		precheck := true
		if in.Body.Precheck != nil {
			precheck = *in.Body.Precheck
		}
		spec, fieldErrors, err := bus.Draft(ctx, in.CommandID, in.Body.Values, cctx, precheck)
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		out := &draftCommandOutput{}
		out.Body.CommandID = in.CommandID
		out.Body.Valid = len(fieldErrors) == 0
		out.Body.Spec = spec
		out.Body.Errors = fieldErrors
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "submit-command-form",
		Method:      http.MethodPost,
		Path:        "/api/v1/commands/{command_id}/submit",
		Summary:     "校验并提交动态表单执行命令（AI 审批卡片与统一表单共用权威入口）",
		Tags:        []string{"Commands"},
	}, func(ctx context.Context, in *submitCommandFormInput) (*submitCommandFormOutput, error) {
		cctx := apiCommandContext(ctx, auth, in.Source)
		res, cleaned, err := bus.SubmitForm(ctx, in.CommandID, in.Body.Values, cctx)
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		out := &submitCommandFormOutput{}
		out.Body.OK = true
		out.Body.CommandID = in.CommandID
		out.Body.Message = res.Message
		out.Body.Data = res.Data
		out.Body.Summary = res.Summary
		out.Body.Cleaned = cleaned
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "execute-command",
		Method:      http.MethodPost,
		Path:        "/api/v1/commands/{command_id}/execute",
		Summary:     "直接以规范入参执行只读或写命令（面向 MCP Tool / 自动化集成）",
		Tags:        []string{"Commands"},
	}, func(ctx context.Context, in *executeCommandInput) (*executeCommandOutput, error) {
		cctx := apiCommandContext(ctx, auth, in.Source)
		res, err := bus.Run(ctx, in.CommandID, in.Body.Payload, cctx)
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		out := &executeCommandOutput{}
		out.Body.OK = true
		out.Body.CommandID = in.CommandID
		out.Body.Message = res.Message
		out.Body.Data = res.Data
		out.Body.Summary = res.Summary
		return out, nil
	})
}
