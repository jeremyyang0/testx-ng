package command

import (
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strconv"
	"strings"

	"testx/internal/service"
	"testx/internal/store"
)

// Deps 汇总构造命令总线所需的平台业务服务。
type Deps struct {
	Frameworks *service.FrameworkService
	Bridge     *service.BridgeService
	Templates  *service.TemplateService
	Analytics  *service.AnalyticsService
	RBAC       *service.RBACService
	HTTPClient *http.Client
}

func mapServiceError(err error, notFoundMsg, conflictMsg string) *CommandError {
	if err == nil {
		return nil
	}
	var ce *CommandError
	if errors.As(err, &ce) {
		return ce
	}
	if errors.Is(err, store.ErrNotFound) {
		if notFoundMsg == "" {
			notFoundMsg = "资源不存在"
		}
		return WrapError(http.StatusNotFound, notFoundMsg, err)
	}
	if errors.Is(err, store.ErrConflict) {
		if conflictMsg == "" {
			conflictMsg = "资源已存在或发生冲突"
		}
		return WrapError(http.StatusConflict, conflictMsg, err)
	}
	if errors.Is(err, service.ErrCapabilityDisabled) {
		return WrapError(http.StatusForbidden, err.Error(), err)
	}
	if errors.Is(err, service.ErrForbidden) {
		return WrapError(http.StatusForbidden, err.Error(), err)
	}
	return WrapError(http.StatusBadRequest, err.Error(), err)
}

func strVal(m map[string]any, key string) string {
	if m == nil {
		return ""
	}
	v, ok := m[key]
	if !ok || v == nil {
		return ""
	}
	if s, ok := v.(string); ok {
		return strings.TrimSpace(s)
	}
	return strings.TrimSpace(fmt.Sprint(v))
}

func rawStrVal(m map[string]any, key string) string {
	if m == nil {
		return ""
	}
	v, ok := m[key]
	if !ok || v == nil {
		return ""
	}
	if s, ok := v.(string); ok {
		return s
	}
	return fmt.Sprint(v)
}

func hasKey(m map[string]any, key string) bool {
	if m == nil {
		return false
	}
	_, ok := m[key]
	return ok
}

func intVal(m map[string]any, key string, fallback int) int {
	if m == nil {
		return fallback
	}
	v, ok := m[key]
	if !ok || v == nil {
		return fallback
	}
	if n, ok := parseNumber(v); ok {
		return int(n)
	}
	return fallback
}

func floatVal(m map[string]any, key string, fallback float64) float64 {
	if m == nil {
		return fallback
	}
	v, ok := m[key]
	if !ok || v == nil {
		return fallback
	}
	if n, ok := parseNumber(v); ok {
		return n
	}
	return fallback
}

func boolVal(m map[string]any, key string, fallback bool) bool {
	if m == nil {
		return fallback
	}
	v, ok := m[key]
	if !ok || v == nil {
		return fallback
	}
	if b, ok := v.(bool); ok {
		return b
	}
	if s, ok := v.(string); ok {
		switch strings.ToLower(strings.TrimSpace(s)) {
		case "true", "1", "yes", "是", "开":
			return true
		case "false", "0", "no", "否", "关":
			return false
		}
	}
	return fallback
}

func strSliceVal(m map[string]any, key string) []string {
	if m == nil {
		return nil
	}
	v, ok := m[key]
	if !ok || v == nil {
		return nil
	}
	switch x := v.(type) {
	case []string:
		out := make([]string, 0, len(x))
		for _, item := range x {
			if s := strings.TrimSpace(item); s != "" {
				out = append(out, s)
			}
		}
		return out
	case []any:
		out := make([]string, 0, len(x))
		for _, item := range x {
			if item == nil {
				continue
			}
			if s := strings.TrimSpace(fmt.Sprint(item)); s != "" {
				out = append(out, s)
			}
		}
		return out
	default:
		return nil
	}
}

func strMapVal(m map[string]any, key string) map[string]string {
	if m == nil {
		return nil
	}
	v, ok := m[key]
	if !ok || v == nil {
		return nil
	}
	switch x := v.(type) {
	case map[string]string:
		if len(x) == 0 {
			return nil
		}
		out := make(map[string]string, len(x))
		for k, val := range x {
			out[k] = val
		}
		return out
	case map[string]any:
		if len(x) == 0 {
			return nil
		}
		out := make(map[string]string, len(x))
		for k, val := range x {
			if val == nil {
				continue
			}
			out[k] = fmt.Sprint(val)
		}
		return out
	default:
		return nil
	}
}

func anyMapVal(m map[string]any, key string) map[string]any {
	if m == nil {
		return nil
	}
	v, ok := m[key]
	if !ok || v == nil {
		return nil
	}
	if x, ok := v.(map[string]any); ok {
		return deepCopyMap(x)
	}
	return nil
}

func decodeMapField(v any, dst any) error {
	if v == nil {
		return nil
	}
	raw, err := json.Marshal(v)
	if err != nil {
		return err
	}
	return json.Unmarshal(raw, dst)
}

func parseParamDefaultText(raw string, fieldType string) (any, string) {
	trimmed := strings.TrimSpace(raw)
	if trimmed == "" {
		return nil, ""
	}
	switch fieldType {
	case "int":
		n, err := strconv.ParseInt(trimmed, 10, 64)
		if err != nil {
			return nil, "整数参数的默认值必须是整数"
		}
		return int(n), ""
	case "float":
		n, err := strconv.ParseFloat(trimmed, 64)
		if err != nil {
			return nil, "浮点数参数的默认值必须是有效数字"
		}
		return n, ""
	case "boolean":
		switch strings.ToLower(trimmed) {
		case "true", "1", "yes", "是", "开":
			return true, ""
		case "false", "0", "no", "否", "关":
			return false, ""
		default:
			return nil, "开关参数的默认值请填写 true 或 false"
		}
	case "multi_select":
		normalized := strings.ReplaceAll(trimmed, "，", ",")
		parts := strings.Split(normalized, ",")
		out := make([]any, 0, len(parts))
		for _, p := range parts {
			if s := strings.TrimSpace(p); s != "" {
				out = append(out, s)
			}
		}
		return out, ""
	default:
		return trimmed, ""
	}
}

func parseOptionsLines(text string) []any {
	lines := strings.Split(strings.ReplaceAll(text, "\r\n", "\n"), "\n")
	seen := make(map[string]struct{}, len(lines))
	out := make([]any, 0, len(lines))
	for _, line := range lines {
		s := strings.TrimSpace(line)
		if s == "" {
			continue
		}
		if _, dup := seen[s]; dup {
			continue
		}
		seen[s] = struct{}{}
		out = append(out, s)
	}
	return out
}

func clipText(s string, maxRunes int) string {
	if maxRunes <= 0 {
		return s
	}
	runes := []rune(s)
	if len(runes) <= maxRunes {
		return s
	}
	return string(runes[:maxRunes]) + "…"
}

func isTerminalTaskStatus(status string) bool {
	switch strings.ToLower(strings.TrimSpace(status)) {
	case "completed", "failed", "cancelled", "timeout", "error":
		return true
	default:
		return false
	}
}
