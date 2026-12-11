// Package command 实现平台统一业务命令总线（CommandBus）、动态表单规格与权威校验引擎。
//
// 所有核心业务操作（Web REST、AI Agent、MCP Server、CLI、批量审批卡片）共享同一套：
//   - 命令元数据与关键词检索
//   - 继承登录用户 Casbin RBAC 授权的实时鉴权（并强制隔离系统管理敏感前缀）
//   - 动态表单字段生成、条件显隐/条件必填、选项归一化与完整字段校验
//   - 业务规则校验与权威执行入口
package command

import (
	"context"
	"fmt"
	"net/http"
	"strings"

	"testx/internal/domain"
)

// Mode 标识命令是只读查询还是状态变更写操作。
type Mode string

const (
	ModeRead  Mode = "read"
	ModeWrite Mode = "write"
)

// Source 标识命令调用来源，用于鉴权与审计区分。
type Source string

const (
	SourceWeb Source = "web"
	SourceAPI Source = "api"
	SourceAI  Source = "ai"
	SourceMCP Source = "mcp"
	SourceCLI Source = "cli"
)

// Permission 声明命令对应的规范受控接口（Method + Path），与 Casbin RBAC 策略完全一致。
type Permission struct {
	Method string `json:"method"`
	Path   string `json:"path"`
}

// Key 返回形如 "POST /api/v1/tasks" 的规范权限键。
func (p Permission) Key() string {
	return strings.ToUpper(strings.TrimSpace(p.Method)) + " " + strings.TrimSpace(p.Path)
}

// DomainLabels 定义各业务域的中文展示名称。
var DomainLabels = map[string]string{
	"execution": "测试执行",
	"template":  "任务模板",
	"project":   "项目管理",
	"framework": "测试框架",
	"machine":   "测试机器",
	"analytics": "质量度量",
}

// ForbiddenPermissionPrefixes 禁止注册为命令总线能力的系统管理与敏感接口前缀。
// 对应老版 TestX 的 FORBIDDEN_PERMISSION_PREFIXES 安全边界：AI/MCP 永远不继承这些高危权限。
var ForbiddenPermissionPrefixes = []string{
	"/api/v1/rbac/",
	"/api/v1/auth/",
	"/api/v1/git-credentials",
	"/api/v1/webhooks",
}

// IsForbiddenPermissionPath 检查受控路径是否命中系统敏感隔离前缀。
func IsForbiddenPermissionPath(path string) bool {
	p := strings.TrimSpace(path)
	for _, prefix := range ForbiddenPermissionPrefixes {
		if strings.HasPrefix(p, prefix) {
			return true
		}
	}
	return false
}

// Meta 描述单个业务命令的静态元数据。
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
	// ReadSchema 可选：只读命令或无表单命令的静态 JSON Schema（用于 MCP/AI 工具声明）。
	ReadSchema map[string]any `json:"-"`
}

// CommandContext 携带当前命令执行的身份与来源上下文。
type CommandContext struct {
	User             *domain.User
	Source           Source
	AuthEnabled      bool
	GuestReadEnabled bool
}

// OperatorName 返回用于审计/落库的操作人标识。
func (c CommandContext) OperatorName() string {
	if c.User != nil {
		if strings.TrimSpace(c.User.DisplayName) != "" {
			return strings.TrimSpace(c.User.DisplayName)
		}
		if strings.TrimSpace(c.User.Username) != "" {
			return strings.TrimSpace(c.User.Username)
		}
	}
	if c.Source != "" {
		return string(c.Source)
	}
	return "system"
}

// CommandError 表示命令层结构化业务/校验/权限错误，可无损映射为 HTTP 或 MCP 错误。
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

func (e *CommandError) Unwrap() error {
	if e == nil {
		return nil
	}
	return e.Cause
}

// NewError 构造不带字段错误的业务异常。
func NewError(status int, message string) *CommandError {
	if status <= 0 {
		status = http.StatusBadRequest
	}
	return &CommandError{StatusCode: status, Message: message}
}

// NewFieldError 构造带单字段或逐字段错误映射的业务/校验异常。
func NewFieldError(status int, message string, fieldErrors map[string]string) *CommandError {
	if status <= 0 {
		status = http.StatusUnprocessableEntity
	}
	return &CommandError{
		StatusCode:  status,
		Message:     message,
		FieldErrors: fieldErrors,
	}
}

// WrapError 包装底层 error 为 CommandError。
func WrapError(status int, message string, cause error) *CommandError {
	if status <= 0 {
		status = http.StatusBadRequest
	}
	if message == "" && cause != nil {
		message = cause.Error()
	}
	return &CommandError{StatusCode: status, Message: message, Cause: cause}
}

// SummaryItem 表示表单顶部只读摘要或确认卡片中的键值行。
type SummaryItem struct {
	Label string `json:"label"`
	Value any    `json:"value"`
}

// TargetInfo 描述草稿/确认卡片顶部的只读上下文与提示信息。
type TargetInfo struct {
	Items   []SummaryItem  `json:"items,omitempty"`
	Refs    map[string]any `json:"refs,omitempty"`
	Notices []string       `json:"notices,omitempty"`
}

// CommandResult 表示命令执行的标准返回结构。
type CommandResult struct {
	Data    any            `json:"data,omitempty"`
	Message string         `json:"message"`
	Summary map[string]any `json:"summary,omitempty"`
}

// Command 是所有平台业务命令实现的统一接口。
type Command interface {
	Meta() Meta
	// Fields 按当前草稿值动态生成结构化表单字段（选项、联动、框架动态参数）。
	Fields(ctx context.Context, cctx CommandContext, values map[string]any) ([]FormField, error)
	// Precheck 生成草稿预览前检查目标对象前置状态（如任务是否已结束），失败直接返回错误。
	Precheck(ctx context.Context, cctx CommandContext, values map[string]any) error
	// TargetInfo 返回确认卡片顶部的只读摘要、关联引用与提示。
	TargetInfo(ctx context.Context, cctx CommandContext, values map[string]any) (TargetInfo, error)
	// Check 执行表单值的字段级业务校验（如 Cron 表达式、重名校验），返回 {field_key: error}。
	Check(ctx context.Context, cctx CommandContext, values map[string]any) (map[string]string, error)
	// FromForm 将校验清理后的表单值转换为 Execute 所需的规范入参。
	FromForm(ctx context.Context, cctx CommandContext, values map[string]any) (map[string]any, error)
	// Validate 在正式执行前对规范入参做跨字段与业务规则校验。
	Validate(ctx context.Context, cctx CommandContext, payload map[string]any) error
	// Execute 执行命令核心业务逻辑，不感知 HTTP 或会话传输细节。
	Execute(ctx context.Context, cctx CommandContext, payload map[string]any) (CommandResult, error)
}

// BaseCommand 为具体命令提供默认空实现，避免样板代码。
type BaseCommand struct{}

func (BaseCommand) Fields(context.Context, CommandContext, map[string]any) ([]FormField, error) {
	return nil, nil
}

func (BaseCommand) Precheck(context.Context, CommandContext, map[string]any) error {
	return nil
}

func (BaseCommand) TargetInfo(context.Context, CommandContext, map[string]any) (TargetInfo, error) {
	return TargetInfo{}, nil
}

func (BaseCommand) Check(context.Context, CommandContext, map[string]any) (map[string]string, error) {
	return nil, nil
}

func (BaseCommand) FromForm(_ context.Context, _ CommandContext, values map[string]any) (map[string]any, error) {
	return values, nil
}

func (BaseCommand) Validate(context.Context, CommandContext, map[string]any) error {
	return nil
}
