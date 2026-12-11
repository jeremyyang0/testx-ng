package command

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"strings"
	"time"

	"testx/internal/domain"
)

const (
	machineExecDefaultTimeout = 60
	machineExecMaxTimeout     = 120
	machineExecMaxOutputRunes = 20000
)

func machineCommands(deps Deps) []Command {
	return []Command{
		&machineMaintenanceCmd{deps: deps},
		&machineExecCmd{deps: deps},
	}
}

func resolveMachineAgentURL(m domain.Machine) (string, error) {
	if strings.TrimSpace(m.AdvertiseHost) == "" || m.APIPort <= 0 {
		return "", NewError(http.StatusBadGateway, "目标机器未上报有效 PZAgent 控制面地址")
	}
	return fmt.Sprintf("http://%s:%d", strings.TrimSpace(m.AdvertiseHost), m.APIPort), nil
}

func machineTargetInfo(m domain.Machine) TargetInfo {
	return TargetInfo{
		Items: []SummaryItem{
			{Label: "机器码", Value: m.MachineCode},
			{Label: "主机名", Value: m.Hostname},
			{Label: "操作系统", Value: m.OSType},
			{Label: "在线状态", Value: m.AgentStatus},
			{Label: "执行状态", Value: m.ExecutionStatus},
		},
		Refs: map[string]any{
			"machine_code": m.MachineCode,
			"machine_path": "/test/machines",
		},
	}
}

func defaultShellForOS(osType string) string {
	lower := strings.ToLower(strings.TrimSpace(osType))
	if strings.HasPrefix(lower, "win") {
		return "cmd"
	}
	if lower != "" {
		return "bash"
	}
	return "auto"
}

func shellOptionsForOS(osType string) []Option {
	lower := strings.ToLower(strings.TrimSpace(osType))
	if strings.HasPrefix(lower, "win") {
		return []Option{
			Opt("cmd", "CMD"),
			Opt("powershell", "PowerShell"),
			Opt("auto", "自动"),
		}
	}
	if lower != "" {
		return []Option{
			Opt("bash", "Bash"),
			Opt("sh", "sh"),
			Opt("powershell", "PowerShell (pwsh)"),
			Opt("auto", "自动"),
		}
	}
	return shellModeOptions
}

// --- machine.maintenance ---

type machineMaintenanceCmd struct {
	BaseCommand
	deps Deps
}

func (c *machineMaintenanceCmd) Meta() Meta {
	return Meta{
		ID:          "machine.maintenance",
		Domain:      "machine",
		Label:       "切换机器维护模式",
		Summary:     "开启或关闭测试机维护模式（维护期间停止向该机器派发新任务）",
		Keywords:    []string{"维护", "机器维护", "暂停调度", "maintenance"},
		Mode:        ModeWrite,
		Danger:      false,
		Batchable:   true,
		Permission:  Permission{Method: http.MethodPost, Path: "/api/v1/machines/{machine_code}/maintenance"},
		FormTitle:   "切换机器维护模式",
		SubmitLabel: "保存状态",
	}
}

func (c *machineMaintenanceCmd) Fields(ctx context.Context, _ CommandContext, values map[string]any) ([]FormField, error) {
	enabledDefault := true
	if code := strVal(values, "machine_code"); code != "" && c.deps.Bridge != nil {
		if m, err := c.deps.Bridge.GetMachine(ctx, code); err == nil {
			enabledDefault = m.ExecutionStatus != "maintenance"
		}
	}
	return []FormField{
		{Key: "machine_code", Label: "机器码", Widget: WidgetInput, Required: true, Readonly: true},
		{Key: "enabled", Label: "开启维护模式", Widget: WidgetSwitch, Default: enabledDefault, Section: "运维控制"},
		{Key: "reason", Label: "维护原因（可选）", Widget: WidgetInput, Section: "运维控制", Rules: FieldRules{MaxLength: IntPtr(300)}},
	}, nil
}

func (c *machineMaintenanceCmd) Precheck(ctx context.Context, _ CommandContext, values map[string]any) error {
	code := strVal(values, "machine_code")
	if code == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请指定机器码", map[string]string{"machine_code": "请填写机器码"})
	}
	if _, err := c.deps.Bridge.GetMachine(ctx, code); err != nil {
		return mapServiceError(err, "机器不存在", "")
	}
	return nil
}

func (c *machineMaintenanceCmd) TargetInfo(ctx context.Context, _ CommandContext, values map[string]any) (TargetInfo, error) {
	code := strVal(values, "machine_code")
	if code == "" {
		return TargetInfo{}, nil
	}
	m, err := c.deps.Bridge.GetMachine(ctx, code)
	if err != nil {
		return TargetInfo{}, mapServiceError(err, "机器不存在", "")
	}
	return machineTargetInfo(m), nil
}

func (c *machineMaintenanceCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	if strVal(payload, "machine_code") == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "缺少机器码", map[string]string{"machine_code": "请填写机器码"})
	}
	return nil
}

func (c *machineMaintenanceCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	code := strVal(payload, "machine_code")
	m, err := c.deps.Bridge.GetMachine(ctx, code)
	if err != nil {
		return CommandResult{}, mapServiceError(err, "机器不存在", "")
	}
	agentBase, err := resolveMachineAgentURL(m)
	if err != nil {
		return CommandResult{}, err
	}
	enabled := boolVal(payload, "enabled", true)
	reason := strVal(payload, "reason")

	bodyBytes, _ := json.Marshal(map[string]any{"enabled": enabled, "reason": reason})
	client := c.deps.HTTPClient
	if client == nil {
		client = &http.Client{Timeout: 15 * time.Second}
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, agentBase+"/api/v1/agent/maintenance", bytes.NewReader(bodyBytes))
	if err != nil {
		return CommandResult{}, WrapError(http.StatusBadGateway, "构造 PZAgent 请求失败", err)
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := client.Do(req)
	if err != nil {
		return CommandResult{}, WrapError(http.StatusBadGateway, "连接 PZAgent 失败: "+err.Error(), err)
	}
	defer resp.Body.Close()
	respBody, _ := io.ReadAll(io.LimitReader(resp.Body, 64*1024))
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		return CommandResult{}, NewError(http.StatusBadGateway, fmt.Sprintf("PZAgent 维护模式切换失败 (HTTP %d): %s", resp.StatusCode, strings.TrimSpace(string(respBody))))
	}
	execStatus := "idle"
	if enabled {
		execStatus = "maintenance"
	}
	_ = c.deps.Bridge.UpdateMachineStatus(ctx, code, execStatus)

	msg := "已退出维护模式"
	if enabled {
		msg = "已开启维护模式"
	}
	return CommandResult{
		Data:    map[string]any{"machine_code": code, "maintenance": enabled, "execution_status": execStatus},
		Message: msg,
		Summary: map[string]any{"machine_code": code, "maintenance": enabled},
	}, nil
}

// --- machine.exec ---

type machineExecCmd struct {
	BaseCommand
	deps Deps
}

func (c *machineExecCmd) Meta() Meta {
	return Meta{
		ID:          "machine.exec",
		Domain:      "machine",
		Label:       "在测试机执行远程命令",
		Summary:     "通过 PZAgent 在目标测试机同步执行 Shell 命令并返回截断后的输出与退出码（适合排查与 AI 审批执行）",
		Keywords:    []string{"执行命令", "终端", "shell", "cmd", "powershell", "bash", "远程调试", "exec"},
		Mode:        ModeWrite,
		Danger:      true,
		Batchable:   false,
		Permission:  Permission{Method: http.MethodPost, Path: "/api/v1/machines/{machine_code}/debug/commands"},
		FormTitle:   "在测试机执行远程命令",
		SubmitLabel: "确认执行",
	}
}

func (c *machineExecCmd) Fields(ctx context.Context, _ CommandContext, values map[string]any) ([]FormField, error) {
	osType := ""
	if code := strVal(values, "machine_code"); code != "" && c.deps.Bridge != nil {
		if m, err := c.deps.Bridge.GetMachine(ctx, code); err == nil {
			osType = m.OSType
		}
	}
	return []FormField{
		{Key: "machine_code", Label: "机器码", Widget: WidgetInput, Required: true, Readonly: true},
		{
			Key:      "shell",
			Label:    "命令行模式",
			Widget:   WidgetSelect,
			Required: true,
			Default:  defaultShellForOS(osType),
			Options:  shellOptionsForOS(osType),
			Section:  "命令配置",
		},
		{
			Key:     "cwd",
			Label:   "工作目录（可选）",
			Widget:  WidgetInput,
			Section: "命令配置",
			Rules:   FieldRules{MaxLength: IntPtr(500)},
		},
		{
			Key:     "timeout_seconds",
			Label:   "超时秒数",
			Widget:  WidgetNumber,
			Default: machineExecDefaultTimeout,
			Section: "命令配置",
			Rules:   FieldRules{Integer: true, Min: FloatPtr(1), Max: FloatPtr(machineExecMaxTimeout)},
		},
		{
			Key:      "command",
			Label:    "执行命令 / 多行脚本",
			Widget:   WidgetTextarea,
			Required: true,
			Section:  "命令配置",
			Rules:    FieldRules{MinLength: IntPtr(1), MaxLength: IntPtr(10000)},
		},
	}, nil
}

func (c *machineExecCmd) Precheck(ctx context.Context, _ CommandContext, values map[string]any) error {
	code := strVal(values, "machine_code")
	if code == "" {
		return NewFieldError(http.StatusUnprocessableEntity, "请指定机器码", map[string]string{"machine_code": "请填写机器码"})
	}
	m, err := c.deps.Bridge.GetMachine(ctx, code)
	if err != nil {
		return mapServiceError(err, "机器不存在", "")
	}
	if _, err := resolveMachineAgentURL(m); err != nil {
		return err
	}
	return nil
}

func (c *machineExecCmd) TargetInfo(ctx context.Context, _ CommandContext, values map[string]any) (TargetInfo, error) {
	code := strVal(values, "machine_code")
	if code == "" {
		return TargetInfo{}, nil
	}
	m, err := c.deps.Bridge.GetMachine(ctx, code)
	if err != nil {
		return TargetInfo{}, mapServiceError(err, "机器不存在", "")
	}
	info := machineTargetInfo(m)
	info.Notices = []string{"将在目标测试机真实执行该命令，请确认脚本内容安全无误。"}
	return info, nil
}

func (c *machineExecCmd) Validate(_ context.Context, _ CommandContext, payload map[string]any) error {
	fe := make(map[string]string)
	if strVal(payload, "machine_code") == "" {
		fe["machine_code"] = "请填写机器码"
	}
	if strings.TrimSpace(rawStrVal(payload, "command")) == "" {
		fe["command"] = "请填写执行命令"
	}
	if len(fe) > 0 {
		return NewFieldError(http.StatusUnprocessableEntity, "远程命令参数不合法", fe)
	}
	return nil
}

func (c *machineExecCmd) Execute(ctx context.Context, _ CommandContext, payload map[string]any) (CommandResult, error) {
	code := strVal(payload, "machine_code")
	m, err := c.deps.Bridge.GetMachine(ctx, code)
	if err != nil {
		return CommandResult{}, mapServiceError(err, "机器不存在", "")
	}
	agentBase, err := resolveMachineAgentURL(m)
	if err != nil {
		return CommandResult{}, err
	}
	timeoutSecs := intVal(payload, "timeout_seconds", machineExecDefaultTimeout)
	if timeoutSecs < 1 {
		timeoutSecs = machineExecDefaultTimeout
	}
	if timeoutSecs > machineExecMaxTimeout {
		timeoutSecs = machineExecMaxTimeout
	}
	shell := domain.NormalizeShell(strVal(payload, "shell"))
	if shell == "" {
		shell = "auto"
	}
	reqBody := map[string]any{
		"command":         rawStrVal(payload, "command"),
		"timeout_seconds": timeoutSecs,
		"shell":           shell,
	}
	if cwd := strVal(payload, "cwd"); cwd != "" {
		reqBody["cwd"] = cwd
	}
	bodyBytes, _ := json.Marshal(reqBody)

	reqCtx, cancel := context.WithTimeout(ctx, time.Duration(timeoutSecs+15)*time.Second)
	defer cancel()
	client := c.deps.HTTPClient
	if client == nil {
		client = &http.Client{Timeout: 0}
	}
	req, err := http.NewRequestWithContext(reqCtx, http.MethodPost, agentBase+"/api/v1/agent/debug/commands/stream", bytes.NewReader(bodyBytes))
	if err != nil {
		return CommandResult{}, WrapError(http.StatusBadGateway, "构造 PZAgent 调试请求失败", err)
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := client.Do(req)
	if err != nil {
		return CommandResult{}, WrapError(http.StatusBadGateway, "连接目标 PZAgent 失败: "+err.Error(), err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		detail, _ := io.ReadAll(io.LimitReader(resp.Body, 2048))
		return CommandResult{}, NewError(http.StatusBadGateway, fmt.Sprintf("PZAgent 调试命令请求失败 (HTTP %d): %s", resp.StatusCode, strings.TrimSpace(string(detail))))
	}

	var (
		executionID string
		returnCode  *int
		timedOut    bool
		killed      bool
		errs        []string
		outBuf      strings.Builder
	)
	scanner := bufio.NewScanner(resp.Body)
	scanner.Buffer(make([]byte, 0, 64*1024), 1024*1024)
	for scanner.Scan() {
		line := strings.TrimSpace(scanner.Text())
		if line == "" {
			continue
		}
		var evt map[string]any
		if err := json.Unmarshal([]byte(line), &evt); err != nil {
			outBuf.WriteString(line)
			outBuf.WriteByte('\n')
			continue
		}
		switch strVal(evt, "type") {
		case "started":
			executionID = strVal(evt, "execution_id")
		case "stdout", "stderr":
			outBuf.WriteString(rawStrVal(evt, "data"))
		case "error":
			msg := strVal(evt, "message")
			if msg == "" {
				msg = "执行错误"
			}
			errs = append(errs, msg)
			outBuf.WriteString("\n" + msg + "\n")
		case "exit":
			if rc, ok := parseNumber(evt["return_code"]); ok {
				v := int(rc)
				returnCode = &v
			}
		case "done":
			timedOut = boolVal(evt, "timed_out", false)
			killed = boolVal(evt, "killed", false)
		}
	}

	output, truncated := truncateMiddle(outBuf.String(), machineExecMaxOutputRunes)
	succeeded := len(errs) == 0 && !timedOut && !killed && returnCode != nil && *returnCode == 0
	return CommandResult{
		Data: map[string]any{
			"machine_code": code,
			"execution_id": executionID,
			"succeeded":    succeeded,
			"return_code":  returnCode,
			"timed_out":    timedOut,
			"killed":       killed,
			"errors":       errs,
			"truncated":    truncated,
			"output":       output,
		},
		Message: fmt.Sprintf("远程命令执行完成（succeeded=%v）", succeeded),
		Summary: map[string]any{
			"machine_code": code,
			"succeeded":    succeeded,
			"return_code":  returnCode,
		},
	}, nil
}

func truncateMiddle(text string, limit int) (string, bool) {
	runes := []rune(text)
	if len(runes) <= limit {
		return text, false
	}
	half := limit / 2
	omitted := len(runes) - half*2
	return fmt.Sprintf("%s\n…（中间省略 %d 个字符）…\n%s", string(runes[:half]), omitted, string(runes[len(runes)-half:])), true
}
