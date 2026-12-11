package httpapi

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"strings"

	"github.com/danielgtaylor/huma/v2"

	"testx/internal/command"
	"testx/internal/service"
)

type fieldErrorsStatusError struct {
	huma.ErrorModel
	FieldErrors map[string]string `json:"field_errors,omitempty"`
}

func (e *fieldErrorsStatusError) GetStatus() int { return e.Status }
func (e *fieldErrorsStatusError) Error() string  { return e.Detail }

func webCommandContext(ctx context.Context, auth *service.AuthService) command.CommandContext {
	return buildCommandContext(ctx, auth, command.SourceWeb)
}

func apiCommandContext(ctx context.Context, auth *service.AuthService, rawSource string) command.CommandContext {
	src := map[string]command.Source{"ai": command.SourceAI, "mcp": command.SourceMCP, "cli": command.SourceCLI}[strings.ToLower(strings.TrimSpace(rawSource))]
	if src == "" {
		src = command.SourceAPI
	}
	return buildCommandContext(ctx, auth, src)
}

func buildCommandContext(ctx context.Context, auth *service.AuthService, src command.Source) command.CommandContext {
	return command.CommandContext{
		User: CurrentUserFromContext(ctx), Source: src,
		AuthEnabled: auth != nil && auth.Enabled(), GuestReadEnabled: auth != nil && auth.GuestReadEnabled(),
	}
}

func structToPayload(v any, extraKV ...any) map[string]any {
	out := map[string]any{}
	if v != nil {
		if raw, err := json.Marshal(v); err == nil {
			_ = json.Unmarshal(raw, &out)
		}
	}
	for i := 0; i+1 < len(extraKV); i += 2 {
		if k, ok := extraKV[i].(string); ok && k != "" {
			out[k] = extraKV[i+1]
		}
	}
	return out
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
		details := make([]*huma.ErrorDetail, 0, len(ce.FieldErrors))
		for k, msg := range ce.FieldErrors {
			details = append(details, &huma.ErrorDetail{Message: msg, Location: "body." + k})
		}
		return &fieldErrorsStatusError{
			ErrorModel:  huma.ErrorModel{Title: http.StatusText(status), Status: status, Detail: ce.Message, Errors: details},
			FieldErrors: ce.FieldErrors,
		}
	}
	if ce.Cause != nil {
		return huma.NewError(status, ce.Message, ce.Cause)
	}
	return huma.NewError(status, ce.Message)
}

type (
	// CmdRefIn 供所有 /{command_id} 接口复用的路径与来源头定义（需导出以便 Huma 反射解析）。
	CmdRefIn struct {
		CommandID string `path:"command_id" minLength:"1"`
		Source    string `header:"X-Command-Source" required:"false"`
	}
	cmdListOut struct {
		Body struct {
			Domains map[string]string     `json:"domains"`
			Items   []command.CatalogItem `json:"items"`
		}
	}
	cmdMCPOut struct {
		Body struct {
			Tools []command.MCPToolDefinition `json:"tools"`
		}
	}
	cmdDetailOut struct {
		Body struct {
			Command command.CatalogItem `json:"command"`
			Spec    *command.FormSpec   `json:"spec,omitempty"`
		}
	}
	cmdDraftOut struct {
		Body struct {
			CommandID string            `json:"command_id"`
			Valid     bool              `json:"valid"`
			Spec      command.FormSpec  `json:"spec"`
			Errors    map[string]string `json:"errors,omitempty"`
		}
	}
	cmdActionOut struct {
		Body struct {
			OK        bool           `json:"ok"`
			CommandID string         `json:"command_id"`
			Message   string         `json:"message"`
			Data      any            `json:"data,omitempty"`
			Summary   map[string]any `json:"summary,omitempty"`
			Cleaned   map[string]any `json:"cleaned,omitempty"`
		}
	}
)

func actionOut(cmdID string, res command.CommandResult, cleaned map[string]any) *cmdActionOut {
	out := &cmdActionOut{}
	out.Body.OK, out.Body.CommandID, out.Body.Message, out.Body.Data, out.Body.Summary, out.Body.Cleaned = true, cmdID, res.Message, res.Data, res.Summary, cleaned
	return out
}

func registerCommandRoutes(api huma.API, bus *command.Bus, auth *service.AuthService) {
	if bus == nil {
		return
	}
	huma.Register(api, huma.Operation{
		OperationID: "list-commands", Method: http.MethodGet, Path: "/api/v1/commands",
		Summary: "发现当前用户有权调用的统一业务命令目录（实时继承 Casbin RBAC 策略）", Tags: []string{"Commands"},
	}, func(ctx context.Context, in *struct {
		Domain        string `query:"domain" required:"false"`
		Mode          string `query:"mode" required:"false" enum:",read,write"`
		Keyword       string `query:"keyword" required:"false"`
		IncludeSchema bool   `query:"include_schema" required:"false" default:"false"`
		Source        string `header:"X-Command-Source" required:"false"`
	}) (*cmdListOut, error) {
		items, err := bus.Catalog(ctx, apiCommandContext(ctx, auth, in.Source), in.Domain, in.Mode, in.Keyword, in.IncludeSchema)
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		out := &cmdListOut{}
		out.Body.Domains, out.Body.Items = command.DomainLabels, items
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "list-mcp-tools", Method: http.MethodGet, Path: "/api/v1/commands/mcp-tools",
		Summary: "将当前用户有权调用的命令导出为标准 MCP Tool 定义列表", Tags: []string{"Commands"},
	}, func(ctx context.Context, in *struct {
		Source string `header:"X-Command-Source" required:"false"`
	}) (*cmdMCPOut, error) {
		src := strings.TrimSpace(in.Source)
		if src == "" {
			src = string(command.SourceMCP)
		}
		tools, err := bus.MCPTools(ctx, apiCommandContext(ctx, auth, src))
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		out := &cmdMCPOut{}
		out.Body.Tools = tools
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "get-command", Method: http.MethodGet, Path: "/api/v1/commands/{command_id}",
		Summary: "查询单个命令元数据、输入 JSON Schema 及初始动态表单规格", Tags: []string{"Commands"},
	}, func(ctx context.Context, in *CmdRefIn) (*cmdDetailOut, error) {
		cctx := apiCommandContext(ctx, auth, in.Source)
		cmd, err := bus.Require(ctx, in.CommandID, cctx)
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		m := cmd.Meta()
		m.DomainLabel = command.DomainLabels[m.Domain]
		out := &cmdDetailOut{}
		out.Body.Command = command.CatalogItem{Meta: m, InputSchema: m.ReadSchema}
		if m.Mode == command.ModeWrite {
			spec, _, err := bus.Draft(ctx, m.ID, map[string]any{}, cctx, false)
			if err != nil {
				return nil, commandErrorToHuma(err)
			}
			out.Body.Command.InputSchema, out.Body.Spec = command.BuildInputJSONSchema(spec.Fields), &spec
		}
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "draft-command-form", Method: http.MethodPost, Path: "/api/v1/commands/{command_id}/draft",
		Summary: "生成或联动刷新命令的动态表单规格并执行草稿校验", Tags: []string{"Commands"},
	}, func(ctx context.Context, in *struct {
		CmdRefIn
		Body struct {
			Values   map[string]any `json:"values,omitempty" required:"false"`
			Precheck *bool          `json:"precheck,omitempty" required:"false"`
		}
	}) (*cmdDraftOut, error) {
		spec, errs, err := bus.Draft(ctx, in.CommandID, in.Body.Values, apiCommandContext(ctx, auth, in.Source), in.Body.Precheck == nil || *in.Body.Precheck)
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		out := &cmdDraftOut{}
		out.Body.CommandID, out.Body.Valid, out.Body.Spec, out.Body.Errors = in.CommandID, len(errs) == 0, spec, errs
		return out, nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "submit-command-form", Method: http.MethodPost, Path: "/api/v1/commands/{command_id}/submit",
		Summary: "校验并提交动态表单执行命令", Tags: []string{"Commands"},
	}, func(ctx context.Context, in *struct {
		CmdRefIn
		Body struct {
			Values map[string]any `json:"values,omitempty" required:"false"`
		}
	}) (*cmdActionOut, error) {
		res, cleaned, err := bus.SubmitForm(ctx, in.CommandID, in.Body.Values, apiCommandContext(ctx, auth, in.Source))
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		return actionOut(in.CommandID, res, cleaned), nil
	})

	huma.Register(api, huma.Operation{
		OperationID: "execute-command", Method: http.MethodPost, Path: "/api/v1/commands/{command_id}/execute",
		Summary: "直接以规范入参执行只读或写命令（面向 MCP Tool / 自动化集成）", Tags: []string{"Commands"},
	}, func(ctx context.Context, in *struct {
		CmdRefIn
		Body struct {
			Payload map[string]any `json:"payload,omitempty" required:"false"`
		}
	}) (*cmdActionOut, error) {
		res, err := bus.Run(ctx, in.CommandID, in.Body.Payload, apiCommandContext(ctx, auth, in.Source))
		if err != nil {
			return nil, commandErrorToHuma(err)
		}
		return actionOut(in.CommandID, res, nil), nil
	})
}
