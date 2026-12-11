package command

import (
	"encoding/json"
	"fmt"
	"math"
	"regexp"
	"sort"
	"strconv"
	"strings"
)

// Widget 定义结构化表单控件类型（控件类型由后端参数契约决定，调用方/模型不可篡改）。
type Widget string

const (
	WidgetInput       Widget = "input"
	WidgetTextarea    Widget = "textarea"
	WidgetNumber      Widget = "number"
	WidgetSelect      Widget = "select"
	WidgetRadio       Widget = "radio"
	WidgetMultiselect Widget = "multiselect"
	WidgetSwitch      Widget = "switch"
)

// RadioMaxOptions 单选项不超过该数量时优先渲染为单选按钮，否则使用下拉框。
const RadioMaxOptions = 4

// Option 表示下拉/单选/多选控件的单个候选项。
type Option struct {
	Value any    `json:"value"`
	Label string `json:"label"`
}

// Opt 快捷构造候选项；label 为空时使用 value 的文本表示。
func Opt(value any, label string) Option {
	if strings.TrimSpace(label) == "" {
		label = fmt.Sprint(value)
	}
	return Option{Value: value, Label: label}
}

// PickChoiceWidget 根据选项数量自动选择 radio 或 select 控件。
func PickChoiceWidget(options []Option) Widget {
	if len(options) <= RadioMaxOptions {
		return WidgetRadio
	}
	return WidgetSelect
}

// FieldRules 描述字段级权威校验规则（后端校验与前端/AI Schema 共用同一套定义）。
type FieldRules struct {
	MinLength      *int     `json:"min_length,omitempty"`
	MaxLength      *int     `json:"max_length,omitempty"`
	Pattern        string   `json:"pattern,omitempty"`
	PatternMessage string   `json:"pattern_message,omitempty"`
	Integer        bool     `json:"integer,omitempty"`
	Min            *float64 `json:"min,omitempty"`
	Max            *float64 `json:"max,omitempty"`
	MinItems       *int     `json:"min_items,omitempty"`
	MaxItems       *int     `json:"max_items,omitempty"`
}

// IntPtr 返回 int 指针辅助函数。
func IntPtr(v int) *int { return &v }

// FloatPtr 返回 float64 指针辅助函数。
func FloatPtr(v float64) *float64 { return &v }

// FormField 定义单个结构化表单字段，对齐老版 TestX 协议并支持动态依赖与条件显隐。
type FormField struct {
	Key          string         `json:"key"`
	Label        string         `json:"label"`
	Widget       Widget         `json:"widget"`
	Required     bool           `json:"required"`
	RequiredWhen map[string]any `json:"required_when,omitempty"`
	VisibleWhen  map[string]any `json:"visible_when,omitempty"`
	Options      []Option       `json:"options,omitempty"`
	DependsOn    []string       `json:"depends_on,omitempty"`
	Default      any            `json:"default,omitempty"`
	Description  string         `json:"description,omitempty"`
	Section      string         `json:"section,omitempty"`
	Rules        FieldRules     `json:"rules,omitempty"`
	Readonly     bool           `json:"readonly"`
}

// FormSpec 是 draft 接口返回的完整动态表单规格。
type FormSpec struct {
	Title        string         `json:"title"`
	SubmitLabel  string         `json:"submit_label"`
	Danger       bool           `json:"danger"`
	Fields       []FormField    `json:"fields"`
	Values       map[string]any `json:"values"`
	Cleared      []string       `json:"cleared,omitempty"`
	Unknown      []string       `json:"unknown,omitempty"`
	Items        []SummaryItem  `json:"items,omitempty"`
	Refs         map[string]any `json:"refs,omitempty"`
	Notices      []string       `json:"notices,omitempty"`
	SummaryItems []SummaryItem  `json:"summary_items,omitempty"`
}

func isOptionWidget(w Widget) bool {
	return w == WidgetSelect || w == WidgetRadio || w == WidgetMultiselect
}

// splitFieldPath 拆分字段路径；对 "params.<param_key>" 保留完整参数键（兼容带点号或连字符的 CLI 标志）。
func splitFieldPath(key string) []string {
	if strings.HasPrefix(key, "params.") && len(key) > len("params.") {
		return []string{"params", key[len("params."):]}
	}
	return strings.Split(key, ".")
}

// GetPath 按字段路径读取嵌套 map 中的值。
func GetPath(values map[string]any, key string) any {
	if values == nil {
		return nil
	}
	parts := splitFieldPath(key)
	var cur any = values
	for _, part := range parts {
		m, ok := cur.(map[string]any)
		if !ok {
			return nil
		}
		v, exists := m[part]
		if !exists {
			return nil
		}
		cur = v
	}
	return cur
}

// SetPath 按字段路径写入嵌套 map。
func SetPath(values map[string]any, key string, value any) {
	if values == nil {
		return
	}
	parts := splitFieldPath(key)
	cur := values
	for _, part := range parts[:len(parts)-1] {
		next, ok := cur[part].(map[string]any)
		if !ok {
			next = make(map[string]any)
			cur[part] = next
		}
		cur = next
	}
	cur[parts[len(parts)-1]] = value
}

// ExpandPaths 将点号扁平键（如 "params.-m": "smoke"）安全展开为嵌套结构。
func ExpandPaths(values map[string]any) map[string]any {
	result := make(map[string]any)
	if len(values) == 0 {
		return result
	}
	for rawKey, rawVal := range values {
		val := rawVal
		if nested, ok := rawVal.(map[string]any); ok {
			if rawKey == "params" {
				// params 内部键直接保留原样（如 "-m"、"--job-start"、"a.b"），不再二次按点号拆分。
				val = deepCopyMap(nested)
			} else {
				val = ExpandPaths(nested)
			}
		} else {
			val = deepCopyAny(rawVal)
		}

		parts := splitFieldPath(rawKey)
		target := result
		for _, part := range parts[:len(parts)-1] {
			next, ok := target[part].(map[string]any)
			if !ok {
				next = make(map[string]any)
				target[part] = next
			}
			target = next
		}
		last := parts[len(parts)-1]
		if newMap, ok := val.(map[string]any); ok {
			if existing, ok2 := target[last].(map[string]any); ok2 {
				merged := deepCopyMap(existing)
				for k, v := range newMap {
					merged[k] = v
				}
				target[last] = merged
				continue
			}
		}
		target[last] = val
	}
	return result
}

func deepCopyMap(src map[string]any) map[string]any {
	if src == nil {
		return nil
	}
	out := make(map[string]any, len(src))
	for k, v := range src {
		out[k] = deepCopyAny(v)
	}
	return out
}

func deepCopyAny(v any) any {
	switch x := v.(type) {
	case map[string]any:
		return deepCopyMap(x)
	case []any:
		out := make([]any, len(x))
		for i := range x {
			out[i] = deepCopyAny(x[i])
		}
		return out
	case []string:
		out := make([]string, len(x))
		copy(out, x)
		return out
	default:
		return v
	}
}

// IsBlank 判断字段值是否为空（nil、空白字符串、空切片）。
func IsBlank(value any) bool {
	if value == nil {
		return true
	}
	switch v := value.(type) {
	case string:
		return strings.TrimSpace(v) == ""
	case []any:
		return len(v) == 0
	case []string:
		return len(v) == 0
	default:
		return false
	}
}

func equalScalar(a, b any) bool {
	if a == nil && b == nil {
		return true
	}
	if a == nil || b == nil {
		return false
	}
	if ba, ok := a.(bool); ok {
		bb, ok2 := b.(bool)
		return ok2 && ba == bb
	}
	if na, ok := parseNumberStrict(a); ok {
		if nb, ok2 := parseNumberStrict(b); ok2 {
			return na == nb
		}
	}
	sa, okA := a.(string)
	sb, okB := b.(string)
	if okA && okB {
		return sa == sb
	}
	return fmt.Sprint(a) == fmt.Sprint(b)
}

func parseNumberStrict(v any) (float64, bool) {
	switch x := v.(type) {
	case int:
		return float64(x), true
	case int32:
		return float64(x), true
	case int64:
		return float64(x), true
	case uint:
		return float64(x), true
	case float32:
		f := float64(x)
		return f, !math.IsNaN(f) && !math.IsInf(f, 0)
	case float64:
		return x, !math.IsNaN(x) && !math.IsInf(x, 0)
	case json.Number:
		f, err := x.Float64()
		return f, err == nil && !math.IsNaN(f) && !math.IsInf(f, 0)
	default:
		return 0, false
	}
}

func parseNumber(v any) (float64, bool) {
	if _, isBool := v.(bool); isBool {
		return 0, false
	}
	if n, ok := parseNumberStrict(v); ok {
		return n, true
	}
	if s, ok := v.(string); ok {
		s = strings.TrimSpace(s)
		if s == "" {
			return 0, false
		}
		f, err := strconv.ParseFloat(s, 64)
		if err != nil || math.IsNaN(f) || math.IsInf(f, 0) {
			return 0, false
		}
		return f, true
	}
	return 0, false
}

func toAnySlice(v any) ([]any, bool) {
	switch x := v.(type) {
	case []any:
		return x, true
	case []string:
		out := make([]any, len(x))
		for i, s := range x {
			out[i] = s
		}
		return out, true
	default:
		return nil, false
	}
}

func matchesCondition(cond map[string]any, values map[string]any) bool {
	if len(cond) == 0 {
		return true
	}
	for key, expected := range cond {
		actual := GetPath(values, key)
		if list, ok := toAnySlice(expected); ok {
			matched := false
			for _, candidate := range list {
				if equalScalar(actual, candidate) {
					matched = true
					break
				}
			}
			if !matched {
				return false
			}
		} else if !equalScalar(actual, expected) {
			return false
		}
	}
	return true
}

// IsVisible 判断字段在当前表单值下是否可见。
func IsVisible(item FormField, values map[string]any) bool {
	return matchesCondition(item.VisibleWhen, values)
}

// IsRequired 判断字段在当前表单值下是否必填。
func IsRequired(item FormField, values map[string]any) bool {
	if !IsVisible(item, values) {
		return false
	}
	if item.Required {
		return true
	}
	return len(item.RequiredWhen) > 0 && matchesCondition(item.RequiredWhen, values)
}

// CoerceChoice 将文本 ID 或唯一匹配的展示标签自动归一化为选项真实取值（面向 AI/MCP 容错）。
func CoerceChoice(item FormField, value any) any {
	if !isOptionWidget(item.Widget) || value == nil {
		return value
	}
	if _, isMap := value.(map[string]any); isMap {
		return value
	}
	if _, isSlice := toAnySlice(value); isSlice {
		return value
	}
	for _, opt := range item.Options {
		if equalScalar(opt.Value, value) {
			return opt.Value
		}
	}
	text := strings.TrimSpace(fmt.Sprint(value))
	var matches []any
	for _, opt := range item.Options {
		if strings.TrimSpace(fmt.Sprint(opt.Value)) == text {
			matches = append(matches, opt.Value)
		}
	}
	if len(matches) == 0 {
		lower := strings.ToLower(text)
		for _, opt := range item.Options {
			if strings.ToLower(strings.TrimSpace(opt.Label)) == lower {
				matches = append(matches, opt.Value)
			}
		}
	}
	if len(matches) == 1 {
		return matches[0]
	}
	return value
}

func checkOneField(item FormField, value any) string {
	rules := item.Rules
	switch item.Widget {
	case WidgetInput, WidgetTextarea:
		s, ok := value.(string)
		if !ok {
			return "必须是文本"
		}
		trimmed := strings.TrimSpace(s)
		runeLen := len([]rune(trimmed))
		if rules.MinLength != nil && runeLen < *rules.MinLength {
			return fmt.Sprintf("长度不能少于 %d 个字符", *rules.MinLength)
		}
		if rules.MaxLength != nil && runeLen > *rules.MaxLength {
			return fmt.Sprintf("长度不能超过 %d 个字符", *rules.MaxLength)
		}
		if rules.Pattern != "" {
			re, err := regexp.Compile("^(?:" + rules.Pattern + ")$")
			if err == nil && !re.MatchString(trimmed) {
				if rules.PatternMessage != "" {
					return rules.PatternMessage
				}
				return "格式不正确"
			}
		}
	case WidgetNumber:
		num, ok := parseNumber(value)
		if !ok {
			return "请输入有效数字"
		}
		if rules.Integer && math.Trunc(num) != num {
			return "必须是整数"
		}
		if rules.Min != nil && num < *rules.Min {
			return fmt.Sprintf("不能小于 %v", *rules.Min)
		}
		if rules.Max != nil && num > *rules.Max {
			return fmt.Sprintf("不能大于 %v", *rules.Max)
		}
	case WidgetSwitch:
		if _, ok := value.(bool); !ok {
			return "必须是开或关"
		}
	case WidgetSelect, WidgetRadio:
		if _, isMap := value.(map[string]any); isMap {
			return "只能选择一项"
		}
		if _, isSlice := toAnySlice(value); isSlice {
			return "只能选择一项"
		}
		matched := false
		for _, opt := range item.Options {
			if equalScalar(opt.Value, value) {
				matched = true
				break
			}
		}
		if !matched {
			return "所选项不在可选范围内"
		}
	case WidgetMultiselect:
		list, ok := toAnySlice(value)
		if !ok {
			return "必须是多选列表"
		}
		seen := make(map[string]struct{}, len(list))
		for _, entry := range list {
			k := fmt.Sprintf("%T:%v", entry, entry)
			if _, dup := seen[k]; dup {
				return "存在重复选项"
			}
			seen[k] = struct{}{}
			allowed := false
			for _, opt := range item.Options {
				if equalScalar(opt.Value, entry) {
					allowed = true
					break
				}
			}
			if !allowed {
				return "所选项不在可选范围内"
			}
		}
		if rules.MinItems != nil && len(list) < *rules.MinItems {
			return fmt.Sprintf("至少选择 %d 项", *rules.MinItems)
		}
		if rules.MaxItems != nil && len(list) > *rules.MaxItems {
			return fmt.Sprintf("最多选择 %d 项", *rules.MaxItems)
		}
	}
	return ""
}

// ValidateForm 校验完整表单，返回 {field_key: 中文错误提示}；隐藏与只读字段跳过校验。
func ValidateForm(fields []FormField, values map[string]any) map[string]string {
	errorsMap := make(map[string]string)
	for _, item := range fields {
		if item.Readonly || !IsVisible(item, values) {
			continue
		}
		val := GetPath(values, item.Key)
		_, isBool := val.(bool)
		blank := IsBlank(val) && !(item.Widget == WidgetSwitch && isBool)
		if blank {
			if IsRequired(item, values) {
				if item.Widget == WidgetInput || item.Widget == WidgetTextarea || item.Widget == WidgetNumber {
					errorsMap[item.Key] = "请填写" + item.Label
				} else {
					errorsMap[item.Key] = "请选择" + item.Label
				}
			}
			continue
		}
		if msg := checkOneField(item, val); msg != "" {
			errorsMap[item.Key] = msg
		}
	}
	return errorsMap
}

// FillDefaults 提交校验前补齐缺省值并对枚举选项做归一化；非法值保留交由 ValidateForm 报错。
func FillDefaults(fields []FormField, values map[string]any) map[string]any {
	merged := deepCopyMap(values)
	if merged == nil {
		merged = make(map[string]any)
	}
	for _, item := range fields {
		cur := GetPath(merged, item.Key)
		if cur == nil && item.Default != nil {
			SetPath(merged, item.Key, deepCopyAny(item.Default))
			continue
		}
		if isOptionWidget(item.Widget) && cur != nil {
			if item.Widget == WidgetMultiselect {
				if list, ok := toAnySlice(cur); ok {
					single := FormField{Key: item.Key, Label: item.Label, Widget: WidgetSelect, Options: item.Options}
					coerced := make([]any, len(list))
					for i, entry := range list {
						coerced[i] = CoerceChoice(single, entry)
					}
					SetPath(merged, item.Key, coerced)
				}
			} else {
				SetPath(merged, item.Key, CoerceChoice(item, cur))
			}
		}
		if item.Widget == WidgetSwitch && cur != nil {
			if s, ok := cur.(string); ok {
				switch strings.ToLower(strings.TrimSpace(s)) {
				case "true", "1", "yes", "是", "开":
					SetPath(merged, item.Key, true)
				case "false", "0", "no", "否", "关":
					SetPath(merged, item.Key, false)
				}
			}
		}
	}
	return merged
}

// CleanValues 清理隐藏字段与可选空值、裁剪文本空格并将数字文本转换为规范数值。
func CleanValues(fields []FormField, values map[string]any) map[string]any {
	cleaned := make(map[string]any)
	for _, item := range fields {
		if !IsVisible(item, values) {
			continue
		}
		val := GetPath(values, item.Key)
		_, isBool := val.(bool)
		if IsBlank(val) && !(item.Widget == WidgetSwitch && isBool) {
			continue
		}
		if s, ok := val.(string); ok {
			val = strings.TrimSpace(s)
		}
		if item.Widget == WidgetNumber {
			if num, ok := parseNumber(val); ok {
				if item.Rules.Integer && math.Trunc(num) == num {
					val = int(num)
				} else {
					val = num
				}
			}
		}
		SetPath(cleaned, item.Key, deepCopyAny(val))
	}
	return cleaned
}

// UnknownKeys 检测草稿中不属于当前动态表单字段集的未知字段键（防止模型参数被静默丢弃）。
func UnknownKeys(fields []FormField, values map[string]any) []string {
	known := make(map[string]struct{}, len(fields))
	for _, f := range fields {
		known[f.Key] = struct{}{}
	}
	var found []string
	var walk func(prefix string, node map[string]any)
	walk = func(prefix string, node map[string]any) {
		keys := make([]string, 0, len(node))
		for k := range node {
			keys = append(keys, k)
		}
		sort.Strings(keys)
		for _, k := range keys {
			path := prefix + k
			if _, ok := known[path]; ok {
				continue
			}
			if sub, ok := node[k].(map[string]any); ok {
				hasChild := false
				childPrefix := path + "."
				for knownKey := range known {
					if strings.HasPrefix(knownKey, childPrefix) {
						hasChild = true
						break
					}
				}
				if hasChild {
					walk(childPrefix, sub)
					continue
				}
			}
			found = append(found, path)
		}
	}
	walk("", values)
	return found
}

// InitialValues 合并表单默认值；当已选值不在最新动态选项内时自动清空并记录 cleared 列表。
func InitialValues(fields []FormField, values map[string]any) (map[string]any, []string) {
	merged := make(map[string]any)
	var cleared []string
	for _, item := range fields {
		val := CoerceChoice(item, GetPath(values, item.Key))
		if item.Widget == WidgetMultiselect {
			if list, ok := toAnySlice(val); ok {
				single := FormField{Key: item.Key, Label: item.Label, Widget: WidgetSelect, Options: item.Options}
				coerced := make([]any, len(list))
				for i, entry := range list {
					coerced[i] = CoerceChoice(single, entry)
				}
				val = coerced
			}
		}
		if s, ok := val.(string); ok && s == "" && item.Default != nil && fmt.Sprint(item.Default) != "" {
			val = deepCopyAny(item.Default)
		} else if val == nil {
			val = deepCopyAny(item.Default)
		} else if isOptionWidget(item.Widget) && !IsBlank(val) {
			if item.Widget == WidgetMultiselect {
				if list, ok := toAnySlice(val); ok {
					kept := make([]any, 0, len(list))
					for _, entry := range list {
						allowed := false
						for _, opt := range item.Options {
							if equalScalar(opt.Value, entry) {
								allowed = true
								break
							}
						}
						if allowed {
							kept = append(kept, entry)
						}
					}
					if len(kept) != len(list) {
						cleared = append(cleared, item.Key)
					}
					val = kept
				}
			} else {
				allowed := false
				for _, opt := range item.Options {
					if equalScalar(opt.Value, val) {
						allowed = true
						break
					}
				}
				if !allowed {
					cleared = append(cleared, item.Key)
					val = deepCopyAny(item.Default)
				}
			}
		}
		if val != nil {
			SetPath(merged, item.Key, val)
		}
	}
	return merged, cleared
}

// BuildSpec 组装前端动态表单 / AI 审批卡片所需的完整规格。
func BuildSpec(
	title string,
	submitLabel string,
	danger bool,
	fields []FormField,
	values map[string]any,
	target TargetInfo,
) FormSpec {
	merged, cleared := InitialValues(fields, values)
	return FormSpec{
		Title:        title,
		SubmitLabel:  submitLabel,
		Danger:       danger,
		Fields:       fields,
		Values:       merged,
		Cleared:      cleared,
		Unknown:      UnknownKeys(fields, values),
		Items:        target.Items,
		Refs:         target.Refs,
		Notices:      target.Notices,
		SummaryItems: BuildSummaryItems(fields, merged),
	}
}

// BuildSummaryItems 将已填表单值汇总为 [{label, value}]，供确认卡片直观展示。
func BuildSummaryItems(fields []FormField, values map[string]any) []SummaryItem {
	rows := make([]SummaryItem, 0, len(fields))
	for _, item := range fields {
		if !IsVisible(item, values) {
			continue
		}
		val := GetPath(values, item.Key)
		_, isBool := val.(bool)
		if IsBlank(val) && !(item.Widget == WidgetSwitch && isBool) {
			continue
		}
		labelMap := make(map[string]string, len(item.Options))
		for _, opt := range item.Options {
			labelMap[fmt.Sprint(opt.Value)] = opt.Label
		}
		var text string
		if list, ok := toAnySlice(val); ok {
			parts := make([]string, 0, len(list))
			for _, entry := range list {
				k := fmt.Sprint(entry)
				if lbl, ok2 := labelMap[k]; ok2 {
					parts = append(parts, lbl)
				} else {
					parts = append(parts, k)
				}
			}
			text = strings.Join(parts, "、")
		} else if b, ok := val.(bool); ok {
			if b {
				text = "是"
			} else {
				text = "否"
			}
		} else {
			k := fmt.Sprint(val)
			if lbl, ok2 := labelMap[k]; ok2 {
				text = lbl
			} else {
				text = k
			}
		}
		rows = append(rows, SummaryItem{Label: item.Label, Value: text})
	}
	return rows
}

// BuildInputJSONSchema 将动态表单字段自动投影为标准 JSON Schema（直接供 MCP tools/list 或 AI Function Calling 使用）。
func BuildInputJSONSchema(fields []FormField) map[string]any {
	props := make(map[string]any)
	required := make([]string, 0)
	paramsProps := make(map[string]any)
	paramsRequired := make([]string, 0)

	for _, f := range fields {
		fieldSchema := fieldToJSONSchema(f)
		if strings.HasPrefix(f.Key, "params.") && len(f.Key) > len("params.") {
			subKey := f.Key[len("params."):]
			paramsProps[subKey] = fieldSchema
			if f.Required && len(f.VisibleWhen) == 0 {
				paramsRequired = append(paramsRequired, subKey)
			}
			continue
		}
		props[f.Key] = fieldSchema
		if f.Required && len(f.VisibleWhen) == 0 {
			required = append(required, f.Key)
		}
	}

	if len(paramsProps) > 0 {
		pSchema := map[string]any{
			"type":        "object",
			"description": "项目绑定测试框架的动态参数键值",
			"properties":  paramsProps,
		}
		if len(paramsRequired) > 0 {
			pSchema["required"] = paramsRequired
		}
		props["params"] = pSchema
	}

	schema := map[string]any{
		"type":       "object",
		"properties": props,
	}
	if len(required) > 0 {
		schema["required"] = required
	}
	return schema
}

func fieldToJSONSchema(f FormField) map[string]any {
	s := make(map[string]any)
	desc := f.Label
	if strings.TrimSpace(f.Description) != "" {
		desc += "：" + strings.TrimSpace(f.Description)
	}
	s["description"] = desc
	if f.Default != nil {
		s["default"] = f.Default
	}

	switch f.Widget {
	case WidgetInput, WidgetTextarea:
		s["type"] = "string"
		if f.Rules.MinLength != nil {
			s["minLength"] = *f.Rules.MinLength
		}
		if f.Rules.MaxLength != nil {
			s["maxLength"] = *f.Rules.MaxLength
		}
		if f.Rules.Pattern != "" {
			s["pattern"] = f.Rules.Pattern
		}
	case WidgetNumber:
		if f.Rules.Integer {
			s["type"] = "integer"
		} else {
			s["type"] = "number"
		}
		if f.Rules.Min != nil {
			s["minimum"] = *f.Rules.Min
		}
		if f.Rules.Max != nil {
			s["maximum"] = *f.Rules.Max
		}
	case WidgetSwitch:
		s["type"] = "boolean"
	case WidgetSelect, WidgetRadio:
		s["type"] = "string"
		if len(f.Options) > 0 {
			enumVals := make([]any, 0, len(f.Options))
			for _, opt := range f.Options {
				enumVals = append(enumVals, opt.Value)
			}
			s["enum"] = enumVals
		}
	case WidgetMultiselect:
		s["type"] = "array"
		itemSchema := map[string]any{"type": "string"}
		if len(f.Options) > 0 {
			enumVals := make([]any, 0, len(f.Options))
			for _, opt := range f.Options {
				enumVals = append(enumVals, opt.Value)
			}
			itemSchema["enum"] = enumVals
		}
		s["items"] = itemSchema
		if f.Rules.MinItems != nil {
			s["minItems"] = *f.Rules.MinItems
		}
		if f.Rules.MaxItems != nil {
			s["maxItems"] = *f.Rules.MaxItems
		}
	default:
		s["type"] = "string"
	}
	return s
}
