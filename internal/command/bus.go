// Package command 实现平台统一业务命令总线（CommandBus）、动态表单规格与权威校验引擎。
package command

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strings"

	"testx/internal/domain"
	"testx/internal/service"
	"testx/internal/store"
)

type Mode string
type Source string

const (
	ModeRead  Mode   = "read"
	ModeWrite Mode   = "write"
	SourceWeb Source = "web"
	SourceAPI Source = "api"
	SourceAI  Source = "ai"
	SourceMCP Source = "mcp"
	SourceCLI Source = "cli"
)

type Permission struct {
	Method string `json:"method"`
	Path   string `json:"path"`
}

func (p Permission) Key() string {
	return strings.ToUpper(strings.TrimSpace(p.Method)) + " " + strings.TrimSpace(p.Path)
}

var (
	DomainLabels = map[string]string{
		"execution": "测试执行", "template": "任务模板", "project": "项目管理",
		"framework": "测试框架", "machine": "测试机器", "analytics": "质量度量",
	}
	// ForbiddenPermissionPrefixes 禁止暴露给 AI/MCP 命令总线的系统管理与凭据敏感前缀。
	ForbiddenPermissionPrefixes = []string{"/api/v1/rbac/", "/api/v1/auth/", "/api/v1/git-credentials", "/api/v1/webhooks", "/api/v1/system/hci-clusters"}
)

func IsForbiddenPermissionPath(path string) bool {
	p := strings.TrimSpace(path)
	for _, prefix := range ForbiddenPermissionPrefixes {
		if strings.HasPrefix(p, prefix) {
			return true
		}
	}
	return false
}

type Meta struct {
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
	ReadSchema  map[string]any `json:"-"`
}

func (m Meta) normalized() Meta {
	m.DomainLabel = orStr(m.DomainLabel, orStr(DomainLabels[m.Domain], m.Domain))
	return m
}

type CommandContext struct {
	User             *domain.User
	Source           Source
	AuthEnabled      bool
	GuestReadEnabled bool
}

func (c CommandContext) OperatorName() string {
	if c.User != nil {
		return orStr(strings.TrimSpace(c.User.DisplayName), strings.TrimSpace(c.User.Username))
	}
	return orStr(string(c.Source), "system")
}

type CommandError struct {
	Message     string            `json:"message"`
	StatusCode  int               `json:"status_code"`
	FieldErrors map[string]string `json:"field_errors,omitempty"`
	Cause       error             `json:"-"`
}

func (e *CommandError) Error() string {
	if e == nil {
		return ""
	}
	if e.Message != "" {
		return e.Message
	}
	if e.Cause != nil {
		return e.Cause.Error()
	}
	return fmt.Sprintf("command error (%d)", e.StatusCode)
}
func (e *CommandError) Unwrap() error { return e.Cause }
func NewError(status int, message string) *CommandError {
	return WrapError(status, message, nil)
}
func NewFieldError(status int, message string, fe map[string]string) *CommandError {
	if status <= 0 {
		status = http.StatusUnprocessableEntity
	}
	return &CommandError{StatusCode: status, Message: message, FieldErrors: fe}
}
func WrapError(status int, message string, cause error) *CommandError {
	if status <= 0 {
		status = http.StatusBadRequest
	}
	if message == "" && cause != nil {
		message = cause.Error()
	}
	return &CommandError{StatusCode: status, Message: message, Cause: cause}
}

type SummaryItem struct {
	Label string `json:"label"`
	Value any    `json:"value"`
}
type TargetInfo struct {
	Items   []SummaryItem  `json:"items,omitempty"`
	Refs    map[string]any `json:"refs,omitempty"`
	Notices []string       `json:"notices,omitempty"`
}
type CommandResult struct {
	Data    any            `json:"data,omitempty"`
	Message string         `json:"message"`
	Summary map[string]any `json:"summary,omitempty"`
}

type Command interface {
	Meta() Meta
	Fields(context.Context, CommandContext, map[string]any) ([]FormField, error)
	Precheck(context.Context, CommandContext, map[string]any) error
	TargetInfo(context.Context, CommandContext, map[string]any) (TargetInfo, error)
	Check(context.Context, CommandContext, map[string]any) (map[string]string, error)
	FromForm(context.Context, CommandContext, map[string]any) (map[string]any, error)
	Validate(context.Context, CommandContext, map[string]any) error
	Execute(context.Context, CommandContext, map[string]any) (CommandResult, error)
}

type BaseCommand struct{}

func (BaseCommand) Fields(context.Context, CommandContext, map[string]any) ([]FormField, error) {
	return nil, nil
}
func (BaseCommand) Precheck(context.Context, CommandContext, map[string]any) error { return nil }
func (BaseCommand) TargetInfo(context.Context, CommandContext, map[string]any) (TargetInfo, error) {
	return TargetInfo{}, nil
}
func (BaseCommand) Check(context.Context, CommandContext, map[string]any) (map[string]string, error) {
	return nil, nil
}
func (BaseCommand) FromForm(_ context.Context, _ CommandContext, v map[string]any) (map[string]any, error) {
	return v, nil
}
func (BaseCommand) Validate(context.Context, CommandContext, map[string]any) error { return nil }

type Spec struct {
	Info       Meta
	FieldsFn   func(context.Context, CommandContext, map[string]any) ([]FormField, error)
	PrecheckFn func(context.Context, CommandContext, map[string]any) error
	TargetFn   func(context.Context, CommandContext, map[string]any) (TargetInfo, error)
	CheckFn    func(context.Context, CommandContext, map[string]any) (map[string]string, error)
	FromFormFn func(context.Context, CommandContext, map[string]any) (map[string]any, error)
	ValidateFn func(context.Context, CommandContext, map[string]any) error
	ExecuteFn  func(context.Context, CommandContext, map[string]any) (CommandResult, error)
}

func (s *Spec) Meta() Meta { return s.Info }
func (s *Spec) Fields(ctx context.Context, c CommandContext, v map[string]any) ([]FormField, error) {
	if s.FieldsFn != nil {
		return s.FieldsFn(ctx, c, v)
	}
	return nil, nil
}
func (s *Spec) Precheck(ctx context.Context, c CommandContext, v map[string]any) error {
	if s.PrecheckFn != nil {
		return s.PrecheckFn(ctx, c, v)
	}
	return nil
}
func (s *Spec) TargetInfo(ctx context.Context, c CommandContext, v map[string]any) (TargetInfo, error) {
	if s.TargetFn != nil {
		return s.TargetFn(ctx, c, v)
	}
	return TargetInfo{}, nil
}
func (s *Spec) Check(ctx context.Context, c CommandContext, v map[string]any) (map[string]string, error) {
	if s.CheckFn != nil {
		return s.CheckFn(ctx, c, v)
	}
	return nil, nil
}
func (s *Spec) FromForm(ctx context.Context, c CommandContext, v map[string]any) (map[string]any, error) {
	if s.FromFormFn != nil {
		return s.FromFormFn(ctx, c, v)
	}
	return v, nil
}
func (s *Spec) Validate(ctx context.Context, c CommandContext, p map[string]any) error {
	if s.ValidateFn != nil {
		return s.ValidateFn(ctx, c, p)
	}
	return nil
}
func (s *Spec) Execute(ctx context.Context, c CommandContext, p map[string]any) (CommandResult, error) {
	return s.ExecuteFn(ctx, c, p)
}

type CatalogItem struct {
	Meta
	InputSchema map[string]any `json:"input_schema,omitempty"`
}
type MCPToolAnnotations struct {
	Title           string `json:"title,omitempty"`
	ReadOnlyHint    bool   `json:"readOnlyHint"`
	DestructiveHint bool   `json:"destructiveHint"`
	IdempotentHint  bool   `json:"idempotentHint"`
	OpenWorldHint   bool   `json:"openWorldHint"`
}
type MCPToolDefinition struct {
	Name        string             `json:"name"`
	CommandID   string             `json:"command_id"`
	Description string             `json:"description"`
	InputSchema map[string]any     `json:"inputSchema"`
	Annotations MCPToolAnnotations `json:"annotations"`
}

type Deps struct {
	Frameworks *service.FrameworkService
	Bridge     *service.BridgeService
	Templates  *service.TemplateService
	Analytics  *service.AnalyticsService
	RBAC       *service.RBACService
	HCI        *service.HCIService
	HTTPClient *http.Client
}

type Bus struct {
	rbac  *service.RBACService
	order []string
	byID  map[string]Command
}

func NewRegistry(deps Deps) (*Bus, error) {
	var cmds []Command
	if deps.Bridge != nil {
		cmds = append(cmds, executionCommands(deps)...)
		cmds = append(cmds, projectCommands(deps)...)
		cmds = append(cmds, machineCommands(deps)...)
	}
	if deps.Templates != nil {
		cmds = append(cmds, templateCommands(deps)...)
	}
	if deps.Frameworks != nil {
		cmds = append(cmds, frameworkCommands(deps)...)
	}
	return NewBus(deps.RBAC, append(cmds, readCommands(deps)...)...)
}

func NewBus(rbac *service.RBACService, cmds ...Command) (*Bus, error) {
	b := &Bus{rbac: rbac, order: make([]string, 0, len(cmds)), byID: make(map[string]Command, len(cmds))}
	for _, cmd := range cmds {
		if cmd == nil {
			continue
		}
		m := cmd.Meta()
		id := strings.TrimSpace(m.ID)
		switch {
		case id == "":
			return nil, fmt.Errorf("命令缺少有效 ID")
		case b.byID[id] != nil:
			return nil, fmt.Errorf("命令 ID 重复: %s", id)
		case strings.TrimSpace(m.Permission.Method) == "" || strings.TrimSpace(m.Permission.Path) == "":
			return nil, fmt.Errorf("命令 %s 缺少受控权限声明", id)
		case IsForbiddenPermissionPath(m.Permission.Path):
			return nil, fmt.Errorf("命令 %s 试图绑定禁止暴露的系统管理权限路径: %s", id, m.Permission.Path)
		}
		b.order, b.byID[id] = append(b.order, id), cmd
	}
	return b, nil
}

func (b *Bus) Get(id string) (Command, bool) {
	cmd, ok := b.byID[strings.TrimSpace(id)]
	return cmd, ok
}
func (b *Bus) All() []Command {
	out := make([]Command, 0, len(b.order))
	for _, id := range b.order {
		out = append(out, b.byID[id])
	}
	return out
}

func (b *Bus) authorizer(ctx context.Context, cctx CommandContext) (func(Command) (bool, int, string), error) {
	if b.rbac == nil {
		return func(Command) (bool, int, string) { return true, http.StatusOK, "" }, nil
	}
	if cctx.User != nil {
		u, err := b.rbac.GetActiveUser(ctx, cctx.User.ID)
		if err != nil {
			return nil, NewError(http.StatusUnauthorized, "用户不存在、已禁用或登录态已失效")
		}
		return func(cmd Command) (bool, int, string) {
			p := cmd.Meta().Permission
			ok, err := b.rbac.EnforceAPI(u, p.Method, p.Path)
			if err != nil {
				return false, http.StatusInternalServerError, "权限策略校验失败"
			}
			if !ok {
				return false, http.StatusForbidden, "当前用户没有该操作权限: " + p.Key()
			}
			return true, http.StatusOK, ""
		}, nil
	}
	return func(cmd Command) (bool, int, string) {
		m := cmd.Meta()
		if !cctx.AuthEnabled || (cctx.GuestReadEnabled && m.Mode == ModeRead && b.rbac.IsGuestReadAllowed(m.Permission.Method, m.Permission.Path)) {
			return true, http.StatusOK, ""
		}
		return false, http.StatusUnauthorized, "未登录或登录态已过期，请先登录"
	}, nil
}

func (b *Bus) Authorized(ctx context.Context, cctx CommandContext) ([]Command, error) {
	allow, err := b.authorizer(ctx, cctx)
	if err != nil {
		return nil, err
	}
	out := make([]Command, 0, len(b.order))
	for _, cmd := range b.All() {
		if ok, status, msg := allow(cmd); status == http.StatusInternalServerError {
			return nil, NewError(status, msg)
		} else if ok {
			out = append(out, cmd)
		}
	}
	return out, nil
}

func (b *Bus) Require(ctx context.Context, commandID string, cctx CommandContext) (Command, error) {
	cmd, ok := b.Get(commandID)
	if !ok {
		return nil, NewError(http.StatusNotFound, "暂不支持该命令: "+strings.TrimSpace(commandID))
	}
	if cctx.Source != SourceWeb {
		allow, err := b.authorizer(ctx, cctx)
		if err != nil {
			return nil, err
		}
		if ok, status, msg := allow(cmd); !ok {
			return nil, NewError(status, msg)
		}
	}
	return cmd, nil
}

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

func (b *Bus) Fields(ctx context.Context, commandID string, values map[string]any, cctx CommandContext) (Command, []FormField, error) {
	cmd, err := b.Require(ctx, commandID, cctx)
	if err != nil {
		return nil, nil, err
	}
	fields, err := cmd.Fields(ctx, cctx, ExpandPaths(values))
	return cmd, fields, err
}

func (b *Bus) resolveForm(ctx context.Context, commandID string, values map[string]any, cctx CommandContext, unknownPrefix string) (Command, []FormField, map[string]any, error) {
	expanded := ExpandPaths(values)
	cmd, fields, err := b.Fields(ctx, commandID, expanded, cctx)
	if err != nil {
		return nil, nil, nil, err
	}
	if unknownPrefix != "" {
		if unknown := UnknownKeys(fields, expanded); len(unknown) > 0 {
			fe := make(map[string]string, len(unknown))
			for _, k := range unknown {
				fe[k] = "不支持的字段"
			}
			return nil, nil, nil, NewFieldError(http.StatusUnprocessableEntity, unknownPrefix+strings.Join(unknown, "、"), fe)
		}
	}
	return cmd, fields, expanded, nil
}

func (b *Bus) Draft(ctx context.Context, commandID string, values map[string]any, cctx CommandContext, precheck bool) (FormSpec, map[string]string, error) {
	prefix := map[bool]string{true: "草稿包含不支持的字段："}[precheck]
	cmd, fields, expanded, err := b.resolveForm(ctx, commandID, values, cctx, prefix)
	if err != nil {
		return FormSpec{}, nil, err
	}
	if precheck {
		if err := cmd.Precheck(ctx, cctx, expanded); err != nil {
			return FormSpec{}, nil, err
		}
	}
	target, err := cmd.TargetInfo(ctx, cctx, expanded)
	if err != nil {
		return FormSpec{}, nil, err
	}
	m := cmd.Meta()
	spec := BuildSpec(orStr(m.FormTitle, m.Label), orStr(m.SubmitLabel, "提交"), m.Danger, fields, expanded, target)
	errs := ValidateForm(fields, spec.Values)
	if len(errs) == 0 {
		errs, err = cmd.Check(ctx, cctx, spec.Values)
	}
	return spec, errs, err
}

func (b *Bus) SubmitForm(ctx context.Context, commandID string, values map[string]any, cctx CommandContext) (CommandResult, map[string]any, error) {
	cmd, fields, expanded, err := b.resolveForm(ctx, commandID, values, cctx, "提交数据包含不支持的字段：")
	if err != nil {
		return CommandResult{}, nil, err
	}
	merged := FillDefaults(fields, expanded)
	if errs := ValidateForm(fields, merged); len(errs) > 0 {
		return CommandResult{}, nil, NewFieldError(http.StatusUnprocessableEntity, "表单校验未通过，请修正标红的字段", errs)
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
	return res, cleaned, err
}

func (b *Bus) Catalog(ctx context.Context, cctx CommandContext, domainFilter, modeFilter, keyword string, includeSchema bool) ([]CatalogItem, error) {
	cmds, err := b.Authorized(ctx, cctx)
	if err != nil {
		return nil, err
	}
	df, mf, kw := strings.ToLower(strings.TrimSpace(domainFilter)), strings.ToLower(strings.TrimSpace(modeFilter)), strings.ToLower(strings.TrimSpace(keyword))
	items := make([]CatalogItem, 0, len(cmds))
	for _, cmd := range cmds {
		m := cmd.Meta().normalized()
		if (df != "" && strings.ToLower(m.Domain) != df) || (mf != "" && strings.ToLower(string(m.Mode)) != mf) ||
			(kw != "" && !strings.Contains(strings.ToLower(m.ID+" "+m.Label+" "+m.Summary+" "+strings.Join(m.Keywords, " ")), kw)) {
			continue
		}
		item := CatalogItem{Meta: m}
		if includeSchema {
			item.InputSchema = b.schemaForCommand(ctx, cmd, cctx)
		}
		items = append(items, item)
	}
	return items, nil
}

func (b *Bus) MCPTools(ctx context.Context, cctx CommandContext) ([]MCPToolDefinition, error) {
	cmds, err := b.Authorized(ctx, cctx)
	if err != nil {
		return nil, err
	}
	tools := make([]MCPToolDefinition, 0, len(cmds))
	for _, cmd := range cmds {
		m := cmd.Meta()
		desc := m.Label
		if s := strings.TrimSpace(m.Summary); s != "" {
			desc += " - " + s
		}
		if m.Danger {
			desc += " [高危不可逆操作，需人工二次确认]"
		}
		tools = append(tools, MCPToolDefinition{
			Name: MCPToolName(m.ID), CommandID: m.ID, Description: desc, InputSchema: b.schemaForCommand(ctx, cmd, cctx),
			Annotations: MCPToolAnnotations{Title: m.Label, ReadOnlyHint: m.Mode == ModeRead, DestructiveHint: m.Danger, IdempotentHint: m.Mode == ModeRead},
		})
	}
	return tools, nil
}

func MCPToolName(id string) string {
	return "testx_" + strings.NewReplacer(".", "_", "-", "_", "/", "_").Replace(strings.TrimSpace(id))
}

func (b *Bus) schemaForCommand(ctx context.Context, cmd Command, cctx CommandContext) map[string]any {
	if m := cmd.Meta(); len(m.ReadSchema) > 0 {
		return deepCopyMap(m.ReadSchema)
	}
	if fields, err := cmd.Fields(ctx, cctx, map[string]any{}); err == nil && len(fields) > 0 {
		return BuildInputJSONSchema(fields)
	}
	return map[string]any{"type": "object", "properties": map[string]any{}}
}

// --- 公共错误映射、类型读取与通用实体命令构造器 ---

func mapServiceError(err error, notFoundMsg, conflictMsg string) error {
	if err == nil {
		return nil
	}
	var ce *CommandError
	if errors.As(err, &ce) {
		return ce
	}
	switch {
	case errors.Is(err, store.ErrNotFound):
		return WrapError(http.StatusNotFound, orStr(notFoundMsg, "资源不存在"), err)
	case errors.Is(err, store.ErrConflict):
		return WrapError(http.StatusConflict, orStr(conflictMsg, "资源已存在或发生冲突"), err)
	case errors.Is(err, service.ErrCapabilityDisabled), errors.Is(err, service.ErrForbidden):
		return WrapError(http.StatusForbidden, err.Error(), err)
	default:
		return WrapError(http.StatusBadRequest, err.Error(), err)
	}
}

func orStr(v, fb string) string {
	if v != "" {
		return v
	}
	return fb
}
func nilIfEmpty(s string) any {
	if strings.TrimSpace(s) == "" {
		return nil
	}
	return s
}
func rawStrVal(m map[string]any, key string) string {
	if m == nil || m[key] == nil {
		return ""
	}
	if s, ok := m[key].(string); ok {
		return s
	}
	return fmt.Sprint(m[key])
}
func strVal(m map[string]any, key string) string { return strings.TrimSpace(rawStrVal(m, key)) }
func parseBoolString(v any) (bool, bool) {
	s, ok := v.(string)
	if !ok {
		return false, false
	}
	res, hit := map[string]bool{"true": true, "1": true, "yes": true, "是": true, "开": true, "false": false, "0": false, "no": false, "否": false, "关": false}[strings.ToLower(strings.TrimSpace(s))]
	return res, hit
}
func boolVal(m map[string]any, key string, fb bool) bool {
	if b, ok := m[key].(bool); ok {
		return b
	}
	if b, ok := parseBoolString(m[key]); ok {
		return b
	}
	return fb
}
func intVal(m map[string]any, key string, fb int) int {
	if n, ok := parseNumber(m[key]); ok {
		return int(n)
	}
	return fb
}
func strSliceVal(m map[string]any, key string) []string {
	list, ok := toAnySlice(m[key])
	if !ok {
		return nil
	}
	out := make([]string, 0, len(list))
	for _, it := range list {
		if it != nil {
			if s := strings.TrimSpace(fmt.Sprint(it)); s != "" {
				out = append(out, s)
			}
		}
	}
	return out
}
func decodeJSONInto(v, dst any) error {
	if v == nil {
		return nil
	}
	raw, err := json.Marshal(v)
	if err != nil {
		return err
	}
	return json.Unmarshal(raw, dst)
}
func requireFields(payload map[string]any, msg string, pairs ...string) error {
	fe := map[string]string{}
	for i := 0; i+1 < len(pairs); i += 2 {
		if strVal(payload, pairs[i]) == "" {
			fe[pairs[i]] = pairs[i+1]
		}
	}
	if len(fe) > 0 {
		return NewFieldError(http.StatusUnprocessableEntity, msg, fe)
	}
	return nil
}
func clipText(s string, maxRunes int) string {
	if runes := []rune(s); maxRunes > 0 && len(runes) > maxRunes {
		return string(runes[:maxRunes]) + "…"
	}
	return s
}
func clampInt(v, minV, maxV, fb int) int {
	if v < minV {
		return fb
	}
	if v > maxV {
		return maxV
	}
	return v
}

func entityPrecheck[T any](idKey, idLabel, notFound string, load func(context.Context, string) (T, error), check func(T) error) func(context.Context, CommandContext, map[string]any) error {
	return func(ctx context.Context, _ CommandContext, v map[string]any) error {
		if err := requireFields(v, "请指定"+idLabel, idKey, "请填写"+idLabel); err != nil {
			return err
		}
		e, err := load(ctx, strVal(v, idKey))
		if err != nil {
			return mapServiceError(err, notFound, "")
		}
		if check != nil {
			return check(e)
		}
		return nil
	}
}

func entityTarget[T any](idKey, notFound string, load func(context.Context, string) (T, error), render func(T, map[string]any) TargetInfo) func(context.Context, CommandContext, map[string]any) (TargetInfo, error) {
	return func(ctx context.Context, _ CommandContext, v map[string]any) (TargetInfo, error) {
		id := strVal(v, idKey)
		if id == "" {
			return TargetInfo{}, nil
		}
		e, err := load(ctx, id)
		if err != nil {
			return TargetInfo{}, mapServiceError(err, notFound, "")
		}
		return render(e, v), nil
	}
}

func deleteCmd[T any](
	info Meta, idKey, idLabel, notFound, notice, okMsg string,
	load func(context.Context, string) (T, error), check func(T) error,
	render func(T) TargetInfo, del func(context.Context, string) error, summaryKey string,
) Command {
	return &Spec{
		Info: info,
		FieldsFn: func(context.Context, CommandContext, map[string]any) ([]FormField, error) {
			return []FormField{fReadonly(idKey, idLabel)}, nil
		},
		PrecheckFn: entityPrecheck(idKey, idLabel, notFound, load, check),
		TargetFn: entityTarget(idKey, notFound, load, func(e T, _ map[string]any) TargetInfo {
			ti := render(e)
			if notice != "" {
				ti.Notices = append(ti.Notices, notice)
			}
			return ti
		}),
		ValidateFn: func(_ context.Context, _ CommandContext, p map[string]any) error {
			return requireFields(p, "缺少"+idLabel, idKey, "请填写"+idLabel)
		},
		ExecuteFn: func(ctx context.Context, _ CommandContext, p map[string]any) (CommandResult, error) {
			id := strVal(p, idKey)
			if err := del(ctx, id); err != nil {
				return CommandResult{}, mapServiceError(err, notFound, "")
			}
			return CommandResult{Data: map[string]any{idKey: id, "deleted": true}, Message: okMsg, Summary: map[string]any{orStr(summaryKey, idKey): id}}, nil
		},
	}
}
