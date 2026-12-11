package command

import (
	"context"
	"fmt"
	"net/http"
	"strings"

	"testx/internal/service"
)

// CatalogItem 返回给前端/AI/MCP 发现层的单个命令摘要。
type CatalogItem struct {
	ID          string         `json:"id"`
	Domain      string         `json:"domain"`
	DomainLabel string         `json:"domain_label"`
	Label       string         `json:"label"`
	Summary     string         `json:"summary"`
	Keywords    []string       `json:"keywords,omitempty"`
	Mode        Mode           `json:"mode"`
	Danger      bool           `json:"danger"`
	Batchable   bool           `json:"batchable"`
	Permission  Permission     `json:"permission"`
	FormTitle   string         `json:"form_title,omitempty"`
	SubmitLabel string         `json:"submit_label,omitempty"`
	InputSchema map[string]any `json:"input_schema,omitempty"`
}

// MCPToolAnnotations 对齐 Model Context Protocol ToolAnnotations 规范。
type MCPToolAnnotations struct {
	Title           string `json:"title,omitempty"`
	ReadOnlyHint    bool   `json:"readOnlyHint"`
	DestructiveHint bool   `json:"destructiveHint"`
	IdempotentHint  bool   `json:"idempotentHint"`
	OpenWorldHint   bool   `json:"openWorldHint"`
}

// MCPToolDefinition 可直接暴露给 MCP Server (tools/list) 的工具声明。
type MCPToolDefinition struct {
	Name        string             `json:"name"`
	CommandID   string             `json:"command_id"`
	Description string             `json:"description"`
	InputSchema map[string]any     `json:"inputSchema"`
	Annotations MCPToolAnnotations `json:"annotations"`
}

// Bus 是平台所有业务命令的唯一注册中心与执行总线。
type Bus struct {
	rbac  *service.RBACService
	order []string
	byID  map[string]Command
}

// NewBus 构造命令总线并强制校验命令唯一性、权限声明与系统敏感前缀隔离。
func NewBus(rbac *service.RBACService, cmds ...Command) (*Bus, error) {
	b := &Bus{
		rbac:  rbac,
		order: make([]string, 0, len(cmds)),
		byID:  make(map[string]Command, len(cmds)),
	}
	for _, cmd := range cmds {
		if cmd == nil {
			continue
		}
		meta := cmd.Meta()
		id := strings.TrimSpace(meta.ID)
		if id == "" {
			return nil, fmt.Errorf("命令缺少有效 ID")
		}
		if _, exists := b.byID[id]; exists {
			return nil, fmt.Errorf("命令 ID 重复: %s", id)
		}
		method := strings.ToUpper(strings.TrimSpace(meta.Permission.Method))
		path := strings.TrimSpace(meta.Permission.Path)
		if method == "" || path == "" {
			return nil, fmt.Errorf("命令 %s 缺少受控权限声明", id)
		}
		if IsForbiddenPermissionPath(path) {
			return nil, fmt.Errorf("命令 %s 试图绑定禁止暴露的系统管理权限路径: %s", id, path)
		}
		b.order = append(b.order, id)
		b.byID[id] = cmd
	}
	return b, nil
}

// Get 按 ID 查找已注册命令。
func (b *Bus) Get(commandID string) (Command, bool) {
	cmd, ok := b.byID[strings.TrimSpace(commandID)]
	return cmd, ok
}

// All 按注册顺序返回所有命令。
func (b *Bus) All() []Command {
	out := make([]Command, 0, len(b.order))
	for _, id := range b.order {
		out = append(out, b.byID[id])
	}
	return out
}

// checkAccess 实时依据 Casbin RBAC 策略校验调用者是否拥有命令对应的底层业务 API 权限。
func (b *Bus) checkAccess(ctx context.Context, cmd Command, cctx CommandContext) (bool, int, string) {
	meta := cmd.Meta()
	if b.rbac == nil {
		return true, http.StatusOK, ""
	}
	if cctx.User != nil {
		activeUser, err := b.rbac.GetActiveUser(ctx, cctx.User.ID)
		if err != nil {
			return false, http.StatusUnauthorized, "用户不存在、已禁用或登录态已失效"
		}
		allowed, err := b.rbac.EnforceAPI(activeUser, meta.Permission.Method, meta.Permission.Path)
		if err != nil {
			return false, http.StatusInternalServerError, "权限策略校验失败"
		}
		if !allowed {
			return false, http.StatusForbidden, "当前用户没有该操作权限: " + meta.Permission.Key()
		}
		return true, http.StatusOK, ""
	}

	if !cctx.AuthEnabled {
		return true, http.StatusOK, ""
	}
	if cctx.GuestReadEnabled && meta.Mode == ModeRead && b.rbac.IsGuestReadAllowed(meta.Permission.Method, meta.Permission.Path) {
		return true, http.StatusOK, ""
	}
	return false, http.StatusUnauthorized, "未登录或登录态已过期，请先登录"
}

// Authorized 返回当前调用者有权可见并执行的全部命令列表（角色撤权实时生效）。
func (b *Bus) Authorized(ctx context.Context, cctx CommandContext) ([]Command, error) {
	cmds := b.All()
	if b.rbac == nil {
		return cmds, nil
	}

	// 已登录用户只读一次最新账号状态，再逐条匹配 Casbin 策略。
	if cctx.User != nil {
		activeUser, err := b.rbac.GetActiveUser(ctx, cctx.User.ID)
		if err != nil {
			return nil, NewError(http.StatusUnauthorized, "用户不存在、已禁用或登录态已失效")
		}
		out := make([]Command, 0, len(cmds))
		for _, cmd := range cmds {
			meta := cmd.Meta()
			allowed, err := b.rbac.EnforceAPI(activeUser, meta.Permission.Method, meta.Permission.Path)
			if err != nil {
				return nil, WrapError(http.StatusInternalServerError, "权限策略校验失败", err)
			}
			if allowed {
				out = append(out, cmd)
			}
		}
		return out, nil
	}

	if !cctx.AuthEnabled {
		return cmds, nil
	}
	if !cctx.GuestReadEnabled {
		return []Command{}, nil
	}
	out := make([]Command, 0)
	for _, cmd := range cmds {
		meta := cmd.Meta()
		if meta.Mode == ModeRead && b.rbac.IsGuestReadAllowed(meta.Permission.Method, meta.Permission.Path) {
			out = append(out, cmd)
		}
	}
	return out, nil
}

// Require 查找命令并校验权限；Web 专属路由层已完成鉴权时跳过重复查库，AI/MCP/API 命令入口强制实时鉴权。
func (b *Bus) Require(ctx context.Context, commandID string, cctx CommandContext) (Command, error) {
	cmd, ok := b.Get(commandID)
	if !ok {
		return nil, NewError(http.StatusNotFound, "暂不支持该命令: "+strings.TrimSpace(commandID))
	}
	if cctx.Source != SourceWeb {
		if allowed, status, msg := b.checkAccess(ctx, cmd, cctx); !allowed {
			return nil, NewError(status, msg)
		}
	}
	return cmd, nil
}

// Run 统一命令执行入口：鉴权 → 业务规则校验 → 执行。
func (b *Bus) Run(ctx context.Context, commandID string, payload map[string]any, cctx CommandContext) (CommandResult, error) {
	cmd, err := b.Require(ctx, commandID, cctx)
	if err != nil {
		return CommandResult{}, err
	}
	expanded := ExpandPaths(payload)
	if err := cmd.Validate(ctx, cctx, expanded); err != nil {
		return CommandResult{}, err
	}
	return cmd.Execute(ctx, cctx, expanded)
}

// Fields 按当前草稿值动态解析命令表单字段。
func (b *Bus) Fields(ctx context.Context, commandID string, values map[string]any, cctx CommandContext) (Command, []FormField, error) {
	cmd, err := b.Require(ctx, commandID, cctx)
	if err != nil {
		return nil, nil, err
	}
	fields, err := cmd.Fields(ctx, cctx, ExpandPaths(values))
	if err != nil {
		return nil, nil, err
	}
	return cmd, fields, nil
}

// Draft 生成动态表单规格并返回当前未通过校验的逐字段错误映射。
// precheck=true 时，会对未知字段直接报错退回并校验目标对象前置状态。
func (b *Bus) Draft(
	ctx context.Context,
	commandID string,
	values map[string]any,
	cctx CommandContext,
	precheck bool,
) (FormSpec, map[string]string, error) {
	expanded := ExpandPaths(values)
	cmd, fields, err := b.Fields(ctx, commandID, expanded, cctx)
	if err != nil {
		return FormSpec{}, nil, err
	}
	if precheck {
		unknown := UnknownKeys(fields, expanded)
		if len(unknown) > 0 {
			fe := make(map[string]string, len(unknown))
			for _, k := range unknown {
				fe[k] = "不支持的字段"
			}
			return FormSpec{}, nil, NewFieldError(
				http.StatusUnprocessableEntity,
				"草稿包含不支持的字段："+strings.Join(unknown, "、"),
				fe,
			)
		}
		if err := cmd.Precheck(ctx, cctx, expanded); err != nil {
			return FormSpec{}, nil, err
		}
	}
	target, err := cmd.TargetInfo(ctx, cctx, expanded)
	if err != nil {
		return FormSpec{}, nil, err
	}
	meta := cmd.Meta()
	title := meta.FormTitle
	if title == "" {
		title = meta.Label
	}
	submitLabel := meta.SubmitLabel
	if submitLabel == "" {
		submitLabel = "提交"
	}
	spec := BuildSpec(title, submitLabel, meta.Danger, fields, expanded, target)
	fieldErrors := ValidateForm(fields, spec.Values)
	if len(fieldErrors) == 0 {
		extra, err := cmd.Check(ctx, cctx, spec.Values)
		if err != nil {
			return FormSpec{}, nil, err
		}
		if len(extra) > 0 {
			fieldErrors = extra
		}
	}
	return spec, fieldErrors, nil
}

// SubmitForm 按提交值重新生成动态字段做完整校验（必填、条件必填、范围、选项归属、业务 check），校验通过后执行。
func (b *Bus) SubmitForm(
	ctx context.Context,
	commandID string,
	values map[string]any,
	cctx CommandContext,
) (CommandResult, map[string]any, error) {
	expanded := ExpandPaths(values)
	cmd, fields, err := b.Fields(ctx, commandID, expanded, cctx)
	if err != nil {
		return CommandResult{}, nil, err
	}
	if unknown := UnknownKeys(fields, expanded); len(unknown) > 0 {
		fe := make(map[string]string, len(unknown))
		for _, k := range unknown {
			fe[k] = "不支持的字段"
		}
		return CommandResult{}, nil, NewFieldError(
			http.StatusUnprocessableEntity,
			"提交数据包含不支持的字段："+strings.Join(unknown, "、"),
			fe,
		)
	}
	merged := FillDefaults(fields, expanded)
	if fieldErrors := ValidateForm(fields, merged); len(fieldErrors) > 0 {
		return CommandResult{}, nil, NewFieldError(http.StatusUnprocessableEntity, "表单校验未通过，请修正标红的字段", fieldErrors)
	}
	cleaned := CleanValues(fields, merged)
	if extra, err := cmd.Check(ctx, cctx, cleaned); err != nil {
		return CommandResult{}, nil, err
	} else if len(extra) > 0 {
		return CommandResult{}, nil, NewFieldError(http.StatusUnprocessableEntity, "表单校验未通过，请修正标红的字段", extra)
	}
	payload, err := cmd.FromForm(ctx, cctx, cleaned)
	if err != nil {
		return CommandResult{}, nil, err
	}
	res, err := b.Run(ctx, commandID, payload, cctx)
	if err != nil {
		return CommandResult{}, nil, err
	}
	return res, cleaned, nil
}

// Catalog 返回当前调用者可见命令目录，支持按领域、读写模式、关键词过滤以及按需附带 JSON Schema。
func (b *Bus) Catalog(
	ctx context.Context,
	cctx CommandContext,
	domainFilter string,
	modeFilter string,
	keyword string,
	includeSchema bool,
) ([]CatalogItem, error) {
	cmds, err := b.Authorized(ctx, cctx)
	if err != nil {
		return nil, err
	}
	df := strings.ToLower(strings.TrimSpace(domainFilter))
	mf := strings.ToLower(strings.TrimSpace(modeFilter))
	kw := strings.ToLower(strings.TrimSpace(keyword))

	items := make([]CatalogItem, 0, len(cmds))
	for _, cmd := range cmds {
		meta := cmd.Meta()
		if df != "" && strings.ToLower(meta.Domain) != df {
			continue
		}
		if mf != "" && strings.ToLower(string(meta.Mode)) != mf {
			continue
		}
		if kw != "" && !matchesCommandKeyword(meta, kw) {
			continue
		}
		item := CatalogItem{
			ID:          meta.ID,
			Domain:      meta.Domain,
			DomainLabel: resolveDomainLabel(meta),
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
		if includeSchema {
			item.InputSchema = b.schemaForCommand(ctx, cmd, cctx)
		}
		items = append(items, item)
	}
	return items, nil
}

// MCPTools 将当前用户有权调用的命令投影为标准 MCP Tool 定义列表（工具名采用 testx_<domain>_<action>）。
func (b *Bus) MCPTools(ctx context.Context, cctx CommandContext) ([]MCPToolDefinition, error) {
	cmds, err := b.Authorized(ctx, cctx)
	if err != nil {
		return nil, err
	}
	tools := make([]MCPToolDefinition, 0, len(cmds))
	for _, cmd := range cmds {
		meta := cmd.Meta()
		desc := meta.Label
		if strings.TrimSpace(meta.Summary) != "" {
			desc += " - " + strings.TrimSpace(meta.Summary)
		}
		if meta.Danger {
			desc += " [高危不可逆操作，需人工二次确认]"
		}
		tools = append(tools, MCPToolDefinition{
			Name:        MCPToolName(meta.ID),
			CommandID:   meta.ID,
			Description: desc,
			InputSchema: b.schemaForCommand(ctx, cmd, cctx),
			Annotations: MCPToolAnnotations{
				Title:           meta.Label,
				ReadOnlyHint:    meta.Mode == ModeRead,
				DestructiveHint: meta.Danger,
				IdempotentHint:  meta.Mode == ModeRead,
				OpenWorldHint:   false,
			},
		})
	}
	return tools, nil
}

// MCPToolName 将命令 ID（如 "execution.create"）转换为符合 MCP/OpenAI 规范的工具名（"testx_execution_create"）。
func MCPToolName(commandID string) string {
	safe := strings.NewReplacer(".", "_", "-", "_", "/", "_").Replace(strings.TrimSpace(commandID))
	return "testx_" + safe
}

func (b *Bus) schemaForCommand(ctx context.Context, cmd Command, cctx CommandContext) map[string]any {
	meta := cmd.Meta()
	if len(meta.ReadSchema) > 0 {
		return deepCopyMap(meta.ReadSchema)
	}
	fields, err := cmd.Fields(ctx, cctx, map[string]any{})
	if err != nil || len(fields) == 0 {
		return map[string]any{"type": "object", "properties": map[string]any{}}
	}
	return BuildInputJSONSchema(fields)
}

func resolveDomainLabel(meta Meta) string {
	if strings.TrimSpace(meta.DomainLabel) != "" {
		return meta.DomainLabel
	}
	if lbl, ok := DomainLabels[meta.Domain]; ok {
		return lbl
	}
	return meta.Domain
}

func matchesCommandKeyword(meta Meta, kw string) bool {
	if strings.Contains(strings.ToLower(meta.ID), kw) ||
		strings.Contains(strings.ToLower(meta.Label), kw) ||
		strings.Contains(strings.ToLower(meta.Summary), kw) {
		return true
	}
	for _, k := range meta.Keywords {
		if strings.Contains(strings.ToLower(k), kw) {
			return true
		}
	}
	return false
}
