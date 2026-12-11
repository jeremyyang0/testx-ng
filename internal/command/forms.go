package command

import (
	"fmt"
	"maps"
	"math"
	"regexp"
	"slices"
	"strconv"
	"strings"
)

type Widget string

const (
	WidgetInput       Widget = "input"
	WidgetTextarea    Widget = "textarea"
	WidgetNumber      Widget = "number"
	WidgetSelect      Widget = "select"
	WidgetRadio       Widget = "radio"
	WidgetMultiselect Widget = "multiselect"
	WidgetSwitch      Widget = "switch"
	RadioMaxOptions          = 4
)

type Option struct {
	Value any    `json:"value"`
	Label string `json:"label"`
}

func Opt(value any, label string) Option {
	return Option{Value: value, Label: orStr(strings.TrimSpace(label), fmt.Sprint(value))}
}

func PickChoiceWidget(options []Option) Widget {
	if len(options) <= RadioMaxOptions {
		return WidgetRadio
	}
	return WidgetSelect
}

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

func IntPtr(v int) *int           { return &v }
func FloatPtr(v float64) *float64 { return &v }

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

func fReadonly(k, l string) FormField {
	return FormField{Key: k, Label: l, Widget: WidgetInput, Required: true, Readonly: true, Rules: FieldRules{MaxLength: IntPtr(100)}}
}
func fText(k, l, sec string, req bool, def any, maxLen int, desc string) FormField {
	f := FormField{Key: k, Label: l, Widget: WidgetInput, Required: req, Section: sec, Default: def, Description: desc}
	if req {
		f.Rules.MinLength = IntPtr(1)
	}
	if maxLen > 0 {
		f.Rules.MaxLength = IntPtr(maxLen)
	}
	return f
}
func fArea(k, l, sec string, req bool, def any, maxLen int, desc string) FormField {
	f := fText(k, l, sec, req, def, maxLen, desc)
	f.Widget = WidgetTextarea
	return f
}
func fNum(k, l, sec string, req bool, def any, integer bool, min, max *float64, desc string) FormField {
	return FormField{Key: k, Label: l, Widget: WidgetNumber, Required: req, Section: sec, Default: def, Description: desc, Rules: FieldRules{Integer: integer, Min: min, Max: max}}
}
func fChoice(k, l string, w Widget, sec string, req bool, def any, opts []Option, desc string) FormField {
	return FormField{Key: k, Label: l, Widget: w, Required: req, Section: sec, Default: def, Options: opts, Description: desc}
}
func fSwitch(k, l, sec string, def bool, desc string) FormField {
	return FormField{Key: k, Label: l, Widget: WidgetSwitch, Section: sec, Default: def, Description: desc}
}

func isOptionWidget(w Widget) bool {
	return w == WidgetSelect || w == WidgetRadio || w == WidgetMultiselect
}

func splitFieldPath(key string) []string {
	if strings.HasPrefix(key, "params.") && len(key) > 7 {
		return []string{"params", key[7:]}
	}
	return strings.Split(key, ".")
}

func GetPath(values map[string]any, key string) any {
	var cur any = values
	for _, p := range splitFieldPath(key) {
		m, ok := cur.(map[string]any)
		if !ok {
			return nil
		}
		cur = m[p]
	}
	return cur
}

func SetPath(values map[string]any, key string, value any) {
	if values == nil {
		return
	}
	parts, cur := splitFieldPath(key), values
	for _, p := range parts[:len(parts)-1] {
		next, ok := cur[p].(map[string]any)
		if !ok {
			next = map[string]any{}
			cur[p] = next
		}
		cur = next
	}
	cur[parts[len(parts)-1]] = value
}

func ExpandPaths(values map[string]any) map[string]any {
	res := make(map[string]any, len(values))
	for k, v := range values {
		val := deepCopyAny(v)
		if nested, ok := v.(map[string]any); ok && k != "params" {
			val = ExpandPaths(nested)
		}
		if nm, ok := val.(map[string]any); ok {
			if ex, ok2 := GetPath(res, k).(map[string]any); ok2 {
				for sk, sv := range nm {
					ex[sk] = sv
				}
				continue
			}
		}
		SetPath(res, k, val)
	}
	return res
}

func deepCopyMap(src map[string]any) map[string]any {
	if src == nil {
		return nil
	}
	return deepCopyAny(src).(map[string]any)
}
func deepCopyAny(v any) any {
	switch x := v.(type) {
	case map[string]any:
		out := make(map[string]any, len(x))
		for k, val := range x {
			out[k] = deepCopyAny(val)
		}
		return out
	case []any:
		out := make([]any, len(x))
		for i := range x {
			out[i] = deepCopyAny(x[i])
		}
		return out
	case []string:
		return append([]string(nil), x...)
	}
	return v
}
func IsBlank(value any) bool {
	switch v := value.(type) {
	case nil:
		return true
	case string:
		return strings.TrimSpace(v) == ""
	case []any:
		return len(v) == 0
	case []string:
		return len(v) == 0
	}
	return false
}
func isEffectiveBlank(w Widget, val any) bool {
	_, isBool := val.(bool)
	return IsBlank(val) && !(w == WidgetSwitch && isBool)
}

func parseNumber(v any) (float64, bool) {
	switch x := v.(type) {
	case nil, bool, map[string]any, []any, []string:
		return 0, false
	case float64:
		return x, !math.IsNaN(x) && !math.IsInf(x, 0)
	case int:
		return float64(x), true
	default:
		s := strings.TrimSpace(fmt.Sprint(x))
		f, err := strconv.ParseFloat(s, 64)
		return f, s != "" && err == nil && !math.IsNaN(f) && !math.IsInf(f, 0)
	}
}

func equalScalar(a, b any) bool {
	if a == nil || b == nil {
		return a == nil && b == nil
	}
	if ba, ok := a.(bool); ok {
		bb, ok2 := b.(bool)
		return ok2 && ba == bb
	}
	_, sa := a.(string)
	_, sb := b.(string)
	if !sa && !sb {
		if na, ok := parseNumber(a); ok {
			if nb, ok2 := parseNumber(b); ok2 {
				return na == nb
			}
		}
	}
	return fmt.Sprint(a) == fmt.Sprint(b)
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
	}
	return nil, false
}

func hasOption(opts []Option, val any) bool {
	return slices.ContainsFunc(opts, func(o Option) bool { return equalScalar(o.Value, val) })
}

func matchesCondition(cond, values map[string]any) bool {
	for key, exp := range cond {
		actual := GetPath(values, key)
		if list, ok := toAnySlice(exp); ok {
			if !slices.ContainsFunc(list, func(c any) bool { return equalScalar(actual, c) }) {
				return false
			}
		} else if !equalScalar(actual, exp) {
			return false
		}
	}
	return true
}

func IsVisible(item FormField, values map[string]any) bool {
	return matchesCondition(item.VisibleWhen, values)
}
func IsRequired(item FormField, values map[string]any) bool {
	return IsVisible(item, values) && (item.Required || (len(item.RequiredWhen) > 0 && matchesCondition(item.RequiredWhen, values)))
}

func CoerceChoice(item FormField, value any) any {
	if !isOptionWidget(item.Widget) || value == nil {
		return value
	}
	if item.Widget == WidgetMultiselect {
		if list, ok := toAnySlice(value); ok {
			single := FormField{Key: item.Key, Label: item.Label, Widget: WidgetSelect, Options: item.Options}
			out := make([]any, len(list))
			for i, e := range list {
				out[i] = CoerceChoice(single, e)
			}
			return out
		}
		return value
	}
	switch value.(type) {
	case map[string]any, []any, []string:
		return value
	}
	text := strings.TrimSpace(fmt.Sprint(value))
	var byVal, byLbl []any
	for _, opt := range item.Options {
		if equalScalar(opt.Value, value) {
			return opt.Value
		}
		if strings.TrimSpace(fmt.Sprint(opt.Value)) == text {
			byVal = append(byVal, opt.Value)
		}
		if strings.EqualFold(strings.TrimSpace(opt.Label), text) {
			byLbl = append(byLbl, opt.Value)
		}
	}
	if len(byVal) == 1 {
		return byVal[0]
	}
	if len(byVal) == 0 && len(byLbl) == 1 {
		return byLbl[0]
	}
	return value
}

func checkOneField(item FormField, value any) string {
	r := item.Rules
	switch item.Widget {
	case WidgetInput, WidgetTextarea:
		s, ok := value.(string)
		if !ok {
			return "必须是文本"
		}
		t := strings.TrimSpace(s)
		if n := len([]rune(t)); r.MinLength != nil && n < *r.MinLength {
			return fmt.Sprintf("长度不能少于 %d 个字符", *r.MinLength)
		} else if r.MaxLength != nil && n > *r.MaxLength {
			return fmt.Sprintf("长度不能超过 %d 个字符", *r.MaxLength)
		}
		if r.Pattern != "" {
			if re, err := regexp.Compile("^(?:" + r.Pattern + ")$"); err == nil && !re.MatchString(t) {
				return orStr(r.PatternMessage, "格式不正确")
			}
		}
	case WidgetNumber:
		num, ok := parseNumber(value)
		switch {
		case !ok:
			return "请输入有效数字"
		case r.Integer && math.Trunc(num) != num:
			return "必须是整数"
		case r.Min != nil && num < *r.Min:
			return fmt.Sprintf("不能小于 %v", *r.Min)
		case r.Max != nil && num > *r.Max:
			return fmt.Sprintf("不能大于 %v", *r.Max)
		}
	case WidgetSwitch:
		if _, ok := value.(bool); !ok {
			return "必须是开或关"
		}
	case WidgetSelect, WidgetRadio:
		switch value.(type) {
		case map[string]any, []any, []string:
			return "只能选择一项"
		}
		if !hasOption(item.Options, value) {
			return "所选项不在可选范围内"
		}
	case WidgetMultiselect:
		list, ok := toAnySlice(value)
		if !ok {
			return "必须是多选列表"
		}
		seen := make(map[string]struct{}, len(list))
		for _, e := range list {
			k := fmt.Sprintf("%T:%v", e, e)
			if _, dup := seen[k]; dup {
				return "存在重复选项"
			}
			if seen[k] = struct{}{}; !hasOption(item.Options, e) {
				return "所选项不在可选范围内"
			}
		}
		if r.MinItems != nil && len(list) < *r.MinItems {
			return fmt.Sprintf("至少选择 %d 项", *r.MinItems)
		}
		if r.MaxItems != nil && len(list) > *r.MaxItems {
			return fmt.Sprintf("最多选择 %d 项", *r.MaxItems)
		}
	}
	return ""
}

func ValidateForm(fields []FormField, values map[string]any) map[string]string {
	errs := map[string]string{}
	for _, it := range fields {
		if it.Readonly || !IsVisible(it, values) {
			continue
		}
		val := GetPath(values, it.Key)
		if isEffectiveBlank(it.Widget, val) {
			if IsRequired(it, values) {
				prefix := "请选择"
				if it.Widget == WidgetInput || it.Widget == WidgetTextarea || it.Widget == WidgetNumber {
					prefix = "请填写"
				}
				errs[it.Key] = prefix + it.Label
			}
			continue
		}
		if msg := checkOneField(it, val); msg != "" {
			errs[it.Key] = msg
		}
	}
	return errs
}

func prepareFormValues(fields []FormField, values map[string]any, pruneInvalid bool) (map[string]any, []string) {
	merged := map[string]any{}
	if !pruneInvalid && values != nil {
		merged = deepCopyMap(values)
	}
	var cleared []string
	for _, it := range fields {
		val := GetPath(values, it.Key)
		if !pruneInvalid {
			val = GetPath(merged, it.Key)
		}
		if isOptionWidget(it.Widget) && val != nil {
			val = CoerceChoice(it, val)
		} else if it.Widget == WidgetSwitch {
			if b, ok := parseBoolString(val); ok {
				val = b
			}
		}
		if val == nil || (pruneInvalid && fmt.Sprint(val) == "" && it.Default != nil && fmt.Sprint(it.Default) != "") {
			val = deepCopyAny(it.Default)
		} else if pruneInvalid && isOptionWidget(it.Widget) && !IsBlank(val) {
			if list, ok := toAnySlice(val); it.Widget == WidgetMultiselect && ok {
				kept := make([]any, 0, len(list))
				for _, e := range list {
					if hasOption(it.Options, e) {
						kept = append(kept, e)
					}
				}
				if len(kept) != len(list) {
					cleared = append(cleared, it.Key)
				}
				val = kept
			} else if it.Widget != WidgetMultiselect && !hasOption(it.Options, val) {
				cleared, val = append(cleared, it.Key), deepCopyAny(it.Default)
			}
		}
		if val != nil {
			SetPath(merged, it.Key, val)
		}
	}
	return merged, cleared
}

func FillDefaults(fields []FormField, values map[string]any) map[string]any {
	merged, _ := prepareFormValues(fields, values, false)
	return merged
}

func InitialValues(fields []FormField, values map[string]any) (map[string]any, []string) {
	return prepareFormValues(fields, values, true)
}

func CleanValues(fields []FormField, values map[string]any) map[string]any {
	cleaned := map[string]any{}
	for _, it := range fields {
		val := GetPath(values, it.Key)
		if !IsVisible(it, values) || isEffectiveBlank(it.Widget, val) {
			continue
		}
		if s, ok := val.(string); ok {
			val = strings.TrimSpace(s)
		}
		if it.Widget == WidgetNumber {
			if num, ok := parseNumber(val); ok {
				if it.Rules.Integer && math.Trunc(num) == num {
					val = int(num)
				} else {
					val = num
				}
			}
		}
		SetPath(cleaned, it.Key, deepCopyAny(val))
	}
	return cleaned
}

func UnknownKeys(fields []FormField, values map[string]any) []string {
	known := make(map[string]struct{}, len(fields))
	for _, f := range fields {
		known[f.Key] = struct{}{}
	}
	var found []string
	var walk func(string, map[string]any)
	walk = func(prefix string, node map[string]any) {
		for _, k := range slices.Sorted(maps.Keys(node)) {
			path := prefix + k
			if _, ok := known[path]; ok {
				continue
			}
			if sub, ok := node[k].(map[string]any); ok {
				cp := path + "."
				if slices.ContainsFunc(fields, func(f FormField) bool { return strings.HasPrefix(f.Key, cp) }) {
					walk(cp, sub)
					continue
				}
			}
			found = append(found, path)
		}
	}
	walk("", values)
	return found
}

func BuildSpec(title, submitLabel string, danger bool, fields []FormField, values map[string]any, target TargetInfo) FormSpec {
	merged, cleared := InitialValues(fields, values)
	return FormSpec{
		Title: title, SubmitLabel: submitLabel, Danger: danger, Fields: fields,
		Values: merged, Cleared: cleared, Unknown: UnknownKeys(fields, values),
		Items: target.Items, Refs: target.Refs, Notices: target.Notices, SummaryItems: BuildSummaryItems(fields, merged),
	}
}

func BuildSummaryItems(fields []FormField, values map[string]any) []SummaryItem {
	rows := make([]SummaryItem, 0, len(fields))
	for _, it := range fields {
		val := GetPath(values, it.Key)
		if !IsVisible(it, values) || isEffectiveBlank(it.Widget, val) {
			continue
		}
		labels := make(map[string]string, len(it.Options))
		for _, o := range it.Options {
			labels[fmt.Sprint(o.Value)] = o.Label
		}
		lbl := func(v any) string { return orStr(labels[fmt.Sprint(v)], fmt.Sprint(v)) }
		text := lbl(val)
		if list, ok := toAnySlice(val); ok {
			parts := make([]string, len(list))
			for i, e := range list {
				parts[i] = lbl(e)
			}
			text = strings.Join(parts, "、")
		} else if b, ok := val.(bool); ok {
			text = map[bool]string{true: "是", false: "否"}[b]
		}
		rows = append(rows, SummaryItem{Label: it.Label, Value: text})
	}
	return rows
}

func setPtr[T any](m map[string]any, k string, p *T) {
	if p != nil {
		m[k] = *p
	}
}

func optionValues(opts []Option) []any {
	ev := make([]any, len(opts))
	for i, o := range opts {
		ev[i] = o.Value
	}
	return ev
}

func BuildInputJSONSchema(fields []FormField) map[string]any {
	props, paramsProps := map[string]any{}, map[string]any{}
	var req, paramsReq []string
	for _, f := range fields {
		s, must := fieldToJSONSchema(f), f.Required && len(f.VisibleWhen) == 0
		if strings.HasPrefix(f.Key, "params.") && len(f.Key) > 7 {
			paramsProps[f.Key[7:]] = s
			if must {
				paramsReq = append(paramsReq, f.Key[7:])
			}
			continue
		}
		props[f.Key] = s
		if must {
			req = append(req, f.Key)
		}
	}
	if len(paramsProps) > 0 {
		ps := map[string]any{"type": "object", "description": "项目绑定测试框架的动态参数键值", "properties": paramsProps}
		if len(paramsReq) > 0 {
			ps["required"] = paramsReq
		}
		props["params"] = ps
	}
	out := map[string]any{"type": "object", "properties": props}
	if len(req) > 0 {
		out["required"] = req
	}
	return out
}

func fieldToJSONSchema(f FormField) map[string]any {
	desc := f.Label
	if d := strings.TrimSpace(f.Description); d != "" {
		desc += "：" + d
	}
	s := map[string]any{"description": desc, "type": "string"}
	if f.Default != nil {
		s["default"] = f.Default
	}
	switch f.Widget {
	case WidgetInput, WidgetTextarea:
		setPtr(s, "minLength", f.Rules.MinLength)
		setPtr(s, "maxLength", f.Rules.MaxLength)
		if f.Rules.Pattern != "" {
			s["pattern"] = f.Rules.Pattern
		}
	case WidgetNumber:
		s["type"] = map[bool]string{true: "integer", false: "number"}[f.Rules.Integer]
		setPtr(s, "minimum", f.Rules.Min)
		setPtr(s, "maximum", f.Rules.Max)
	case WidgetSwitch:
		s["type"] = "boolean"
	case WidgetSelect, WidgetRadio:
		if len(f.Options) > 0 {
			s["enum"] = optionValues(f.Options)
		}
	case WidgetMultiselect:
		item := map[string]any{"type": "string"}
		if len(f.Options) > 0 {
			item["enum"] = optionValues(f.Options)
		}
		s["type"], s["items"] = "array", item
		setPtr(s, "minItems", f.Rules.MinItems)
		setPtr(s, "maxItems", f.Rules.MaxItems)
	}
	return s
}
