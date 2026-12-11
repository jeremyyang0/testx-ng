package command_test

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strconv"
	"strings"
	"testing"

	"testx/internal/command"
	"testx/internal/domain"
	"testx/internal/service"
	"testx/internal/store/memory"
)

type fakeAdminCmd struct {
	command.BaseCommand
	id   string
	path string
}

func (f *fakeAdminCmd) Meta() command.Meta {
	return command.Meta{
		ID:         f.id,
		Domain:     "system",
		Label:      "Forbidden Admin Op",
		Mode:       command.ModeWrite,
		Permission: command.Permission{Method: http.MethodPost, Path: f.path},
	}
}

func (f *fakeAdminCmd) Execute(context.Context, command.CommandContext, map[string]any) (command.CommandResult, error) {
	return command.CommandResult{Message: "ok"}, nil
}

func TestRegistrySecurityAndUniquenessInvariants(t *testing.T) {
	repo := memory.New()
	tokens := service.NewTokenService(repo)
	fwSvc := service.NewFrameworkService(repo)
	bridgeSvc := service.NewBridgeService(repo, tokens)
	tplSvc := service.NewTemplateService(repo, bridgeSvc, nil)
	anaSvc := service.NewAnalyticsService(repo)
	rbacSvc, err := service.NewRBACService(repo)
	if err != nil {
		t.Fatalf("NewRBACService failed: %v", err)
	}

	bus, err := command.NewRegistry(command.Deps{
		Frameworks: fwSvc,
		Bridge:     bridgeSvc,
		Templates:  tplSvc,
		Analytics:  anaSvc,
		RBAC:       rbacSvc,
	})
	if err != nil {
		t.Fatalf("NewRegistry failed: %v", err)
	}
	if len(bus.All()) < 25 {
		t.Fatalf("expected >= 25 registered commands, got %d", len(bus.All()))
	}
	for _, cmd := range bus.All() {
		meta := cmd.Meta()
		if command.IsForbiddenPermissionPath(meta.Permission.Path) {
			t.Fatalf("command %s exposes forbidden permission path %s", meta.ID, meta.Permission.Path)
		}
	}

	// 验证系统敏感前缀强制拒绝注册
	for _, forbiddenPath := range []string{
		"/api/v1/rbac/users",
		"/api/v1/auth/login",
		"/api/v1/git-credentials",
		"/api/v1/webhooks",
	} {
		if _, err := command.NewBus(nil, &fakeAdminCmd{id: "bad.cmd", path: forbiddenPath}); err == nil {
			t.Fatalf("expected NewBus to reject forbidden path %s", forbiddenPath)
		}
	}

	// 验证重复命令 ID 拒绝注册
	if _, err := command.NewBus(
		nil,
		&fakeAdminCmd{id: "dup.cmd", path: "/api/v1/tasks"},
		&fakeAdminCmd{id: "dup.cmd", path: "/api/v1/projects"},
	); err == nil {
		t.Fatalf("expected NewBus to reject duplicate command ID")
	}
}

func TestFormEnginePathsValidationCoercionAndSchema(t *testing.T) {
	// 1. ExpandPaths 必须完整保留 params.* 下的 CLI 标志（含连字符与点号）
	expanded := command.ExpandPaths(map[string]any{
		"name":             "nightly",
		"params.-m":        "smoke",
		"params.--retries": 2,
		"params.env.tier":  "staging",
	})
	if got := command.GetPath(expanded, "params.-m"); got != "smoke" {
		t.Fatalf("expected params.-m=smoke, got %v", got)
	}
	if got := command.GetPath(expanded, "params.env.tier"); got != "staging" {
		t.Fatalf("expected params.env.tier=staging, got %v", got)
	}

	fields := []command.FormField{
		{
			Key:      "project_id",
			Label:    "项目",
			Widget:   command.WidgetSelect,
			Required: true,
			Options: []command.Option{
				command.Opt("proj-uuid-1", "核心接口项目"),
				command.Opt("proj-uuid-2", "桌面客户端项目"),
			},
		},
		{
			Key:      "schedule_type",
			Label:    "触发方式",
			Widget:   command.WidgetRadio,
			Default:  "none",
			Options:  []command.Option{command.Opt("none", "手动"), command.Opt("cron", "Cron"), command.Opt("interval", "间隔")},
		},
		{
			Key:         "cron_expr",
			Label:       "Cron",
			Widget:      command.WidgetInput,
			Required:    true,
			VisibleWhen: map[string]any{"schedule_type": "cron"},
		},
		{
			Key:      "params.-m",
			Label:    "用例标记",
			Widget:   command.WidgetInput,
			Required: false,
		},
		{
			Key:      "params.--retries",
			Label:    "重试次数",
			Widget:   command.WidgetNumber,
			Required: true,
			Rules:    command.FieldRules{Integer: true, Min: command.FloatPtr(0), Max: command.FloatPtr(5)},
		},
		{
			Key:      "params.env.tier",
			Label:    "环境层级",
			Widget:   command.WidgetSelect,
			Options:  []command.Option{command.Opt("staging", "预发"), command.Opt("prod", "生产")},
		},
	}

	// 2. UnknownKeys 对 params.env.tier 不误报，对非法字段准确拦截
	if unknown := command.UnknownKeys(fields, expanded); len(unknown) != 1 || unknown[0] != "name" {
		t.Fatalf("unexpected unknown keys: %v", unknown)
	}

	// 3. CoerceChoice 按项目展示名唯一匹配自动归一化为 UUID；隐藏字段 cron_expr 在 schedule_type=none 时不校验
	rawSubmit := command.ExpandPaths(map[string]any{
		"project_id":       "核心接口项目",
		"schedule_type":    "none",
		"params.--retries": "3",
		"params.env.tier":  "预发",
	})
	filled := command.FillDefaults(fields, rawSubmit)
	if got := command.GetPath(filled, "project_id"); got != "proj-uuid-1" {
		t.Fatalf("expected project_id coerced to proj-uuid-1, got %v", got)
	}
	if errs := command.ValidateForm(fields, filled); len(errs) != 0 {
		t.Fatalf("expected zero validation errors, got %v", errs)
	}
	cleaned := command.CleanValues(fields, filled)
	if got := command.GetPath(cleaned, "params.--retries"); got != 3 {
		t.Fatalf("expected integer 3, got %T %v", got, got)
	}
	if got := command.GetPath(cleaned, "params.env.tier"); got != "staging" {
		t.Fatalf("expected staging, got %v", got)
	}

	// 4. 条件显隐触发必填校验（schedule_type=cron 时 cron_expr 必填）
	cronMissing := command.FillDefaults(fields, map[string]any{
		"project_id":       "proj-uuid-1",
		"schedule_type":    "cron",
		"params.--retries": 99, // 超出上限 5
	})
	errs := command.ValidateForm(fields, cronMissing)
	if errs["cron_expr"] == "" || errs["params.--retries"] == "" {
		t.Fatalf("expected cron_expr & params.--retries errors, got %v", errs)
	}

	// 5. BuildInputJSONSchema 自动嵌套 params 对象
	schema := command.BuildInputJSONSchema(fields)
	props, ok := schema["properties"].(map[string]any)
	if !ok {
		t.Fatalf("missing properties in schema: %v", schema)
	}
	paramsSchema, ok := props["params"].(map[string]any)
	if !ok {
		t.Fatalf("expected nested params schema, got %v", props)
	}
	paramsProps := paramsSchema["properties"].(map[string]any)
	if _, ok := paramsProps["-m"]; !ok {
		t.Fatalf("expected -m inside params.properties, got %v", paramsProps)
	}
}

func TestMachineExecCommandAgainstFakePZAgent(t *testing.T) {
	fakeAgent := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/api/v1/agent/debug/commands/stream" {
			http.NotFound(w, r)
			return
		}
		var req map[string]any
		_ = json.NewDecoder(r.Body).Decode(&req)
		w.Header().Set("Content-Type", "application/x-ndjson")
		w.WriteHeader(http.StatusOK)
		enc := json.NewEncoder(w)
		_ = enc.Encode(map[string]any{"type": "started", "execution_id": "exec-123"})
		_ = enc.Encode(map[string]any{"type": "stdout", "data": "shell=" + req["shell"].(string) + "\n"})
		_ = enc.Encode(map[string]any{"type": "stdout", "data": strings.Repeat("A", 25000)})
		_ = enc.Encode(map[string]any{"type": "exit", "return_code": 0})
		_ = enc.Encode(map[string]any{"type": "done", "timed_out": false, "killed": false})
	}))
	defer fakeAgent.Close()

	u, _ := url.Parse(fakeAgent.URL)
	port, _ := strconv.Atoi(u.Port())

	repo := memory.New()
	tokens := service.NewTokenService(repo)
	bridgeSvc := service.NewBridgeService(repo, tokens)
	_, err := bridgeSvc.RegisterMachine(context.Background(), domain.Machine{
		MachineCode:     "win-box-1",
		AgentInstanceID: "inst-1",
		Hostname:        "WIN-BOX-1",
		OSType:          "windows",
		AdvertiseHost:   u.Hostname(),
		APIPort:         port,
		AgentStatus:     "online",
		ExecutionStatus: "idle",
	})
	if err != nil {
		t.Fatalf("RegisterMachine failed: %v", err)
	}

	bus, err := command.NewRegistry(command.Deps{
		Bridge:     bridgeSvc,
		HTTPClient: fakeAgent.Client(),
	})
	if err != nil {
		t.Fatalf("NewRegistry failed: %v", err)
	}

	// Draft 自动按 Windows 机器生成默认 shell=cmd
	spec, fieldErrs, err := bus.Draft(context.Background(), "machine.exec", map[string]any{
		"machine_code": "win-box-1",
		"command":      "echo hello",
	}, command.CommandContext{Source: command.SourceAI}, true)
	if err != nil {
		t.Fatalf("Draft failed: %v", err)
	}
	if len(fieldErrs) != 0 {
		t.Fatalf("expected valid draft, got errors: %v", fieldErrs)
	}
	if spec.Values["shell"] != "cmd" {
		t.Fatalf("expected windows default shell=cmd, got %v", spec.Values["shell"])
	}

	// SubmitForm 执行并验证输出截断与返回码
	res, _, err := bus.SubmitForm(context.Background(), "machine.exec", map[string]any{
		"machine_code": "win-box-1",
		"shell":        "powershell",
		"command":      "Write-Host ok",
	}, command.CommandContext{Source: command.SourceAI})
	if err != nil {
		t.Fatalf("SubmitForm failed: %v", err)
	}
	data := res.Data.(map[string]any)
	if data["succeeded"] != true {
		t.Fatalf("expected succeeded=true, got %v", data)
	}
	if data["truncated"] != true {
		t.Fatalf("expected truncated=true for 25k output, got %v", data)
	}
	if !strings.Contains(data["output"].(string), "shell=powershell") {
		t.Fatalf("expected shell=powershell in output, got %.120s", data["output"])
	}

	// 不存在的命令返回 404 CommandError
	_, err = bus.Run(context.Background(), "nonexistent.cmd", nil, command.CommandContext{Source: command.SourceAI})
	var ce *command.CommandError
	if !errors.As(err, &ce) || ce.StatusCode != http.StatusNotFound {
		t.Fatalf("expected 404 CommandError, got %v", err)
	}
}
