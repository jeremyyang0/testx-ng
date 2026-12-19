use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use utoipa::ToSchema;

use crate::command::{or_str, parse_bool_string, value_to_string, JsonMap, SummaryItem, TargetInfo};
use crate::serde_helpers::is_false;

pub const WIDGET_INPUT: &str = "input";
pub const WIDGET_TEXTAREA: &str = "textarea";
pub const WIDGET_NUMBER: &str = "number";
pub const WIDGET_SELECT: &str = "select";
pub const WIDGET_RADIO: &str = "radio";
pub const WIDGET_MULTISELECT: &str = "multiselect";
pub const WIDGET_SWITCH: &str = "switch";
pub const RADIO_MAX_OPTIONS: usize = 4;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct OptionItem {
    pub value: Value,
    pub label: String,
}

pub fn opt(value: impl Into<Value>, label: &str) -> OptionItem {
    let val = value.into();
    let lbl = label.trim();
    let label = if lbl.is_empty() {
        value_to_string(&val)
    } else {
        lbl.to_string()
    };
    OptionItem { value: val, label }
}

pub fn pick_choice_widget(options: &[OptionItem]) -> &'static str {
    if options.len() <= RADIO_MAX_OPTIONS {
        WIDGET_RADIO
    } else {
        WIDGET_SELECT
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct FieldRules {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<i32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pattern: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pattern_message: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub integer: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_items: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_items: Option<i32>,
}

impl FieldRules {
    pub fn is_empty(&self) -> bool {
        self.min_length.is_none()
            && self.max_length.is_none()
            && self.pattern.is_empty()
            && self.pattern_message.is_empty()
            && !self.integer
            && self.min.is_none()
            && self.max.is_none()
            && self.min_items.is_none()
            && self.max_items.is_none()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct FormField {
    pub key: String,
    pub label: String,
    pub widget: String,
    pub required: bool,
    #[serde(default, skip_serializing_if = "JsonMap::is_empty")]
    #[schema(value_type = Object)]
    pub required_when: JsonMap,
    #[serde(default, skip_serializing_if = "JsonMap::is_empty")]
    #[schema(value_type = Object)]
    pub visible_when: JsonMap,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<OptionItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub section: String,
    #[serde(default, skip_serializing_if = "FieldRules::is_empty")]
    pub rules: FieldRules,
    pub readonly: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct BatchDiff {
    pub key: String,
    pub label: String,
    pub before: String,
    pub after: String,
    pub changed: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct BatchItemSpec {
    pub item_id: String,
    pub index: usize,
    pub key_label: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    pub selected: bool,
    #[serde(default)]
    #[schema(value_type = Object)]
    pub target_values: JsonMap,
    #[serde(default)]
    #[schema(value_type = Object)]
    pub original_values: JsonMap,
    #[serde(default)]
    pub original_display: BTreeMap<String, String>,
    #[serde(default)]
    #[schema(value_type = Object)]
    pub values: JsonMap,
    #[serde(default)]
    #[schema(value_type = Object)]
    pub overrides: JsonMap,
    #[serde(default)]
    pub diffs: Vec<BatchDiff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precheck_error: Option<String>,
    #[serde(default)]
    pub field_errors: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct BatchFormSpec {
    pub command_id: String,
    pub command_label: String,
    pub batch_mode: String,
    #[serde(default)]
    #[schema(value_type = Object)]
    pub common_values: JsonMap,
    #[serde(default)]
    pub active_patch_keys: Vec<String>,
    #[serde(default)]
    pub editable_keys: Vec<String>,
    #[serde(default)]
    pub patch_fields: Vec<FormField>,
    #[serde(default)]
    pub items: Vec<BatchItemSpec>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct PlanStepSpec {
    pub step_id: String,
    pub order: usize,
    pub command_id: String,
    pub command_label: String,
    pub danger: bool,
    pub selected: bool,
    pub key_label: String,
    pub target_label: String,
    #[serde(default)]
    pub target_subtitle: String,
    #[serde(default)]
    #[schema(value_type = Object)]
    pub target_values: JsonMap,
    #[serde(default)]
    pub fields: Vec<FormField>,
    #[serde(default)]
    pub touched_keys: Vec<String>,
    #[serde(default)]
    #[schema(value_type = Object)]
    pub original_values: JsonMap,
    #[serde(default)]
    pub original_display: BTreeMap<String, String>,
    #[serde(default)]
    #[schema(value_type = Object)]
    pub values: JsonMap,
    #[serde(default)]
    pub diffs: Vec<BatchDiff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precheck_error: Option<String>,
    #[serde(default)]
    pub field_errors: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct PlanFormSpec {
    #[serde(default)]
    pub steps: Vec<PlanStepSpec>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct FormSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    pub title: String,
    pub submit_label: String,
    pub danger: bool,
    pub fields: Vec<FormField>,
    #[schema(value_type = Object)]
    pub values: JsonMap,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cleared: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<SummaryItem>,
    #[serde(default, skip_serializing_if = "JsonMap::is_empty")]
    #[schema(value_type = Object)]
    pub refs: JsonMap,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub summary_items: Vec<SummaryItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<BatchFormSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<PlanFormSpec>,
}

pub(crate) fn f_readonly(k: &str, l: &str) -> FormField {
    FormField {
        key: k.to_string(),
        label: l.to_string(),
        widget: WIDGET_INPUT.to_string(),
        required: true,
        readonly: true,
        rules: FieldRules {
            max_length: Some(100),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub(crate) fn f_text(
    k: &str,
    l: &str,
    sec: &str,
    req: bool,
    def: Option<Value>,
    max_len: i32,
    desc: &str,
) -> FormField {
    let mut rules = FieldRules::default();
    if req {
        rules.min_length = Some(1);
    }
    if max_len > 0 {
        rules.max_length = Some(max_len);
    }
    FormField {
        key: k.to_string(),
        label: l.to_string(),
        widget: WIDGET_INPUT.to_string(),
        required: req,
        section: sec.to_string(),
        default: def,
        description: desc.to_string(),
        rules,
        ..Default::default()
    }
}

pub(crate) fn f_area(
    k: &str,
    l: &str,
    sec: &str,
    req: bool,
    def: Option<Value>,
    max_len: i32,
    desc: &str,
) -> FormField {
    let mut f = f_text(k, l, sec, req, def, max_len, desc);
    f.widget = WIDGET_TEXTAREA.to_string();
    f
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn f_num(
    k: &str,
    l: &str,
    sec: &str,
    req: bool,
    def: Option<Value>,
    integer: bool,
    min: Option<f64>,
    max: Option<f64>,
    desc: &str,
) -> FormField {
    FormField {
        key: k.to_string(),
        label: l.to_string(),
        widget: WIDGET_NUMBER.to_string(),
        required: req,
        section: sec.to_string(),
        default: def,
        description: desc.to_string(),
        rules: FieldRules {
            integer,
            min,
            max,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn f_choice(
    k: &str,
    l: &str,
    w: &str,
    sec: &str,
    req: bool,
    def: Option<Value>,
    opts: Vec<OptionItem>,
    desc: &str,
) -> FormField {
    FormField {
        key: k.to_string(),
        label: l.to_string(),
        widget: w.to_string(),
        required: req,
        section: sec.to_string(),
        default: def,
        options: opts,
        description: desc.to_string(),
        ..Default::default()
    }
}

pub(crate) fn f_switch(k: &str, l: &str, sec: &str, def: bool, desc: &str) -> FormField {
    FormField {
        key: k.to_string(),
        label: l.to_string(),
        widget: WIDGET_SWITCH.to_string(),
        section: sec.to_string(),
        default: Some(Value::Bool(def)),
        description: desc.to_string(),
        ..Default::default()
    }
}

fn is_option_widget(w: &str) -> bool {
    matches!(w, WIDGET_SELECT | WIDGET_RADIO | WIDGET_MULTISELECT)
}

fn split_field_path(key: &str) -> Vec<&str> {
    if let Some(rest) = key.strip_prefix("params.") {
        if !rest.is_empty() {
            return vec!["params", rest];
        }
    }
    key.split('.').collect()
}

pub fn has_path(values: &JsonMap, key: &str) -> bool {
    let parts = split_field_path(key);
    let mut cur_map = values;
    for (i, part) in parts.iter().enumerate() {
        let Some(val) = cur_map.get(*part) else {
            return false;
        };
        if i + 1 == parts.len() {
            return true;
        }
        let Some(next) = val.as_object() else {
            return false;
        };
        cur_map = next;
    }
    false
}

pub fn get_path_raw<'a>(values: &'a JsonMap, key: &str) -> Option<&'a Value> {
    let parts = split_field_path(key);
    let mut cur_map = values;
    for (i, part) in parts.iter().enumerate() {
        let val = cur_map.get(*part)?;
        if i + 1 == parts.len() {
            return Some(val);
        }
        cur_map = val.as_object()?;
    }
    None
}

pub fn format_field_value(field: &FormField, value: Option<&Value>) -> String {
    let Some(val) = value else {
        return "（空）".to_string();
    };
    match val {
        Value::Null => return "（空）".to_string(),
        Value::String(s) if s.trim().is_empty() => return "（空）".to_string(),
        Value::Array(arr) if arr.is_empty() => return "（空）".to_string(),
        _ => {}
    }
    if field.widget == WIDGET_SWITCH {
        let b = match val {
            Value::Bool(b) => *b,
            other => parse_bool_string(other).unwrap_or(false),
        };
        return if b { "是" } else { "否" }.to_string();
    }
    let labels: HashMap<String, String> = field
        .options
        .iter()
        .map(|o| (value_to_string(&o.value), o.label.clone()))
        .collect();
    if let Value::Array(arr) = val {
        return arr
            .iter()
            .map(|e| {
                let k = value_to_string(e);
                labels.get(&k).cloned().unwrap_or(k)
            })
            .collect::<Vec<_>>()
            .join("、");
    }
    let k = value_to_string(val);
    labels.get(&k).cloned().unwrap_or(k)
}

pub fn get_path<'a>(values: &'a JsonMap, key: &str) -> Option<&'a Value> {
    let parts = split_field_path(key);
    let mut cur_map = values;
    for (i, part) in parts.iter().enumerate() {
        let val = cur_map.get(*part)?;
        if i + 1 == parts.len() {
            return if val.is_null() { None } else { Some(val) };
        }
        cur_map = val.as_object()?;
    }
    None
}

pub fn set_path(values: &mut JsonMap, key: &str, value: Value) {
    let parts = split_field_path(key);
    if parts.is_empty() {
        return;
    }
    let mut cur = values;
    for part in &parts[..parts.len() - 1] {
        let entry = cur
            .entry((*part).to_string())
            .or_insert_with(|| Value::Object(JsonMap::new()));
        if !entry.is_object() {
            *entry = Value::Object(JsonMap::new());
        }
        cur = entry.as_object_mut().unwrap();
    }
    cur.insert(parts[parts.len() - 1].to_string(), value);
}

pub fn expand_paths(values: &JsonMap) -> JsonMap {
    let mut res = JsonMap::new();
    for (k, v) in values {
        let val = match v {
            Value::Object(nested) if k != "params" => Value::Object(expand_paths(nested)),
            other => other.clone(),
        };
        if let Value::Object(nm) = val {
            if let Some(existing_obj) = get_path_mut(&mut res, k).and_then(Value::as_object_mut) {
                for (sk, sv) in nm {
                    existing_obj.insert(sk, sv);
                }
                continue;
            }
            set_path(&mut res, k, Value::Object(nm));
        } else {
            set_path(&mut res, k, val);
        }
    }
    res
}

fn get_path_mut<'a>(values: &'a mut JsonMap, key: &str) -> Option<&'a mut Value> {
    let parts = split_field_path(key);
    let mut cur = values;
    for (i, part) in parts.iter().enumerate() {
        if i + 1 == parts.len() {
            return cur.get_mut(*part);
        }
        cur = cur.get_mut(*part)?.as_object_mut()?;
    }
    None
}

pub fn is_blank(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.trim().is_empty(),
        Some(Value::Array(arr)) => arr.is_empty(),
        _ => false,
    }
}

fn is_effective_blank(w: &str, val: Option<&Value>) -> bool {
    let is_bool = matches!(val, Some(Value::Bool(_)));
    is_blank(val) && !(w == WIDGET_SWITCH && is_bool)
}

pub fn parse_number(v: &Value) -> Option<f64> {
    match v {
        Value::Null | Value::Bool(_) | Value::Object(_) | Value::Array(_) => None,
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            trimmed.parse::<f64>().ok().filter(|f| f.is_finite())
        }
    }
}

fn equal_scalar(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None | Some(Value::Null), None | Some(Value::Null)) => true,
        (None | Some(Value::Null), _) | (_, None | Some(Value::Null)) => false,
        (Some(Value::Bool(ba)), Some(Value::Bool(bb))) => ba == bb,
        (Some(Value::Bool(_)), _) | (_, Some(Value::Bool(_))) => false,
        (Some(va), Some(vb)) => {
            if !va.is_string() && !vb.is_string() {
                if let (Some(na), Some(nb)) = (parse_number(va), parse_number(vb)) {
                    return na == nb;
                }
            }
            value_to_string(va) == value_to_string(vb)
        }
    }
}

fn has_option(opts: &[OptionItem], val: &Value) -> bool {
    opts.iter().any(|o| equal_scalar(Some(&o.value), Some(val)))
}

fn matches_condition(cond: &JsonMap, values: &JsonMap) -> bool {
    for (key, exp) in cond {
        let actual = get_path(values, key);
        if let Value::Array(list) = exp {
            if !list.iter().any(|c| equal_scalar(actual, Some(c))) {
                return false;
            }
        } else if !equal_scalar(actual, Some(exp)) {
            return false;
        }
    }
    true
}

pub fn is_visible(item: &FormField, values: &JsonMap) -> bool {
    matches_condition(&item.visible_when, values)
}

pub fn is_required(item: &FormField, values: &JsonMap) -> bool {
    is_visible(item, values)
        && (item.required
            || (!item.required_when.is_empty() && matches_condition(&item.required_when, values)))
}

pub fn coerce_choice(item: &FormField, value: Value) -> Value {
    if !is_option_widget(&item.widget) || value.is_null() {
        return value;
    }
    if item.widget == WIDGET_MULTISELECT {
        if let Value::Array(list) = value {
            let single = FormField {
                key: item.key.clone(),
                label: item.label.clone(),
                widget: WIDGET_SELECT.to_string(),
                options: item.options.clone(),
                ..Default::default()
            };
            return Value::Array(
                list.into_iter()
                    .map(|e| coerce_choice(&single, e))
                    .collect(),
            );
        }
        return value;
    }
    if value.is_object() || value.is_array() {
        return value;
    }
    let text = value_to_string(&value).trim().to_string();
    let mut by_val = Vec::new();
    let mut by_lbl = Vec::new();
    for opt in &item.options {
        if equal_scalar(Some(&opt.value), Some(&value)) {
            return opt.value.clone();
        }
        if value_to_string(&opt.value).trim() == text {
            by_val.push(opt.value.clone());
        }
        if opt.label.trim().eq_ignore_ascii_case(&text) {
            by_lbl.push(opt.value.clone());
        }
    }
    if by_val.len() == 1 {
        return by_val.remove(0);
    }
    if by_val.is_empty() && by_lbl.len() == 1 {
        return by_lbl.remove(0);
    }
    value
}

fn check_one_field(item: &FormField, value: &Value) -> String {
    let r = &item.rules;
    match item.widget.as_str() {
        WIDGET_INPUT | WIDGET_TEXTAREA => {
            let Some(s) = value.as_str() else {
                return "必须是文本".to_string();
            };
            let t = s.trim();
            let n = t.chars().count() as i32;
            if let Some(min_l) = r.min_length {
                if n < min_l {
                    return format!("长度不能少于 {min_l} 个字符");
                }
            }
            if let Some(max_l) = r.max_length {
                if n > max_l {
                    return format!("长度不能超过 {max_l} 个字符");
                }
            }
            if !r.pattern.is_empty() {
                if let Ok(re) = Regex::new(&format!("^(?:{})$", r.pattern)) {
                    if !re.is_match(t) {
                        return or_str(&r.pattern_message, "格式不正确").to_string();
                    }
                }
            }
        }
        WIDGET_NUMBER => {
            let Some(num) = parse_number(value) else {
                return "请输入有效数字".to_string();
            };
            if r.integer && num.trunc() != num {
                return "必须是整数".to_string();
            }
            if let Some(min_v) = r.min {
                if num < min_v {
                    return format!("不能小于 {}", format_num(min_v));
                }
            }
            if let Some(max_v) = r.max {
                if num > max_v {
                    return format!("不能大于 {}", format_num(max_v));
                }
            }
        }
        WIDGET_SWITCH => {
            if !value.is_boolean() {
                return "必须是开或关".to_string();
            }
        }
        WIDGET_SELECT | WIDGET_RADIO => {
            if value.is_object() || value.is_array() {
                return "只能选择一项".to_string();
            }
            if !has_option(&item.options, value) {
                return "所选项不在可选范围内".to_string();
            }
        }
        WIDGET_MULTISELECT => {
            let Some(list) = value.as_array() else {
                return "必须是多选列表".to_string();
            };
            let mut seen = HashSet::with_capacity(list.len());
            for e in list {
                let k = format!("{e:?}");
                if !seen.insert(k) {
                    return "存在重复选项".to_string();
                }
                if !has_option(&item.options, e) {
                    return "所选项不在可选范围内".to_string();
                }
            }
            if let Some(min_i) = r.min_items {
                if (list.len() as i32) < min_i {
                    return format!("至少选择 {min_i} 项");
                }
            }
            if let Some(max_i) = r.max_items {
                if (list.len() as i32) > max_i {
                    return format!("最多选择 {max_i} 项");
                }
            }
        }
        _ => {}
    }
    String::new()
}

fn format_num(v: f64) -> String {
    if v.trunc() == v {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

pub fn validate_form(fields: &[FormField], values: &JsonMap) -> BTreeMap<String, String> {
    let mut errs = BTreeMap::new();
    for it in fields {
        if it.readonly || !is_visible(it, values) {
            continue;
        }
        let val = get_path(values, &it.key);
        if is_effective_blank(&it.widget, val) {
            if is_required(it, values) {
                let prefix = if matches!(
                    it.widget.as_str(),
                    WIDGET_INPUT | WIDGET_TEXTAREA | WIDGET_NUMBER
                ) {
                    "请填写"
                } else {
                    "请选择"
                };
                errs.insert(it.key.clone(), format!("{prefix}{}", it.label));
            }
            continue;
        }
        if let Some(v) = val {
            let msg = check_one_field(it, v);
            if !msg.is_empty() {
                errs.insert(it.key.clone(), msg);
            }
        }
    }
    errs
}

fn prepare_form_values(
    fields: &[FormField],
    values: &JsonMap,
    prune_invalid: bool,
) -> (JsonMap, Vec<String>) {
    let mut merged = if prune_invalid {
        JsonMap::new()
    } else {
        values.clone()
    };
    let mut cleared = Vec::new();
    for it in fields {
        let mut val = if prune_invalid {
            get_path(values, &it.key).cloned()
        } else {
            get_path(&merged, &it.key).cloned()
        };
        if is_option_widget(&it.widget) {
            if let Some(v) = val {
                val = Some(coerce_choice(it, v));
            }
        } else if it.widget == WIDGET_SWITCH {
            if let Some(ref v) = val {
                if let Some(b) = parse_bool_string(v) {
                    val = Some(Value::Bool(b));
                }
            }
        }

        let is_empty_with_def = prune_invalid
            && val
                .as_ref()
                .is_some_and(|v| value_to_string(v).is_empty())
            && it
                .default
                .as_ref()
                .is_some_and(|d| !value_to_string(d).is_empty());

        if val.is_none() || is_empty_with_def {
            val = it.default.clone();
        } else if prune_invalid && is_option_widget(&it.widget) && !is_blank(val.as_ref()) {
            if it.widget == WIDGET_MULTISELECT {
                if let Some(Value::Array(list)) = val.clone() {
                    let orig_len = list.len();
                    let kept: Vec<Value> = list
                        .into_iter()
                        .filter(|e| has_option(&it.options, e))
                        .collect();
                    if kept.len() != orig_len {
                        cleared.push(it.key.clone());
                    }
                    val = Some(Value::Array(kept));
                }
            } else if let Some(ref v) = val {
                if !has_option(&it.options, v) {
                    cleared.push(it.key.clone());
                    val = it.default.clone();
                }
            }
        }
        if let Some(v) = val {
            if !v.is_null() {
                set_path(&mut merged, &it.key, v);
            }
        }
    }
    (merged, cleared)
}

pub fn fill_defaults(fields: &[FormField], values: &JsonMap) -> JsonMap {
    prepare_form_values(fields, values, false).0
}

pub fn initial_values(fields: &[FormField], values: &JsonMap) -> (JsonMap, Vec<String>) {
    prepare_form_values(fields, values, true)
}

pub fn clean_values(fields: &[FormField], values: &JsonMap) -> JsonMap {
    let mut cleaned = JsonMap::new();
    for it in fields {
        let val = get_path(values, &it.key);
        if !is_visible(it, values) || is_effective_blank(&it.widget, val) {
            continue;
        }
        let Some(mut v) = val.cloned() else {
            continue;
        };
        if let Value::String(s) = v {
            v = Value::String(s.trim().to_string());
        }
        if it.widget == WIDGET_NUMBER {
            if let Some(num) = parse_number(&v) {
                if it.rules.integer && num.trunc() == num {
                    v = json!(num as i64);
                } else {
                    v = json!(num);
                }
            }
        }
        set_path(&mut cleaned, &it.key, v);
    }
    cleaned
}

pub fn unknown_keys(fields: &[FormField], values: &JsonMap) -> Vec<String> {
    let known: HashSet<&str> = fields.iter().map(|f| f.key.as_str()).collect();
    let mut found = Vec::new();
    walk_unknown("", values, fields, &known, &mut found);
    found
}

fn walk_unknown(
    prefix: &str,
    node: &JsonMap,
    fields: &[FormField],
    known: &HashSet<&str>,
    found: &mut Vec<String>,
) {
    let mut keys: Vec<&String> = node.keys().collect();
    keys.sort();
    for k in keys {
        let path = format!("{prefix}{k}");
        if known.contains(path.as_str()) {
            continue;
        }
        if let Some(Value::Object(sub)) = node.get(k) {
            let cp = format!("{path}.");
            if fields.iter().any(|f| f.key.starts_with(&cp)) {
                walk_unknown(&cp, sub, fields, known, found);
                continue;
            }
        }
        found.push(path);
    }
}

pub fn build_spec(
    title: &str,
    submit_label: &str,
    danger: bool,
    fields: Vec<FormField>,
    values: &JsonMap,
    target: TargetInfo,
) -> FormSpec {
    let (merged, cleared) = initial_values(&fields, values);
    let unknown = unknown_keys(&fields, values);
    let summary_items = build_summary_items(&fields, &merged);
    FormSpec {
        mode: Some("single".to_string()),
        title: title.to_string(),
        submit_label: submit_label.to_string(),
        danger,
        fields,
        values: merged,
        cleared,
        unknown,
        items: target.items,
        refs: target.refs,
        notices: target.notices,
        summary_items,
        batch: None,
        plan: None,
    }
}

pub fn build_summary_items(fields: &[FormField], values: &JsonMap) -> Vec<SummaryItem> {
    let mut rows = Vec::with_capacity(fields.len());
    for it in fields {
        let val = get_path(values, &it.key);
        if !is_visible(it, values) || is_effective_blank(&it.widget, val) {
            continue;
        }
        let Some(v) = val else {
            continue;
        };
        let labels: HashMap<String, String> = it
            .options
            .iter()
            .map(|o| (value_to_string(&o.value), o.label.clone()))
            .collect();
        let lbl = |x: &Value| -> String {
            let key = value_to_string(x);
            labels.get(&key).cloned().unwrap_or(key)
        };
        let text = match v {
            Value::Array(list) => list.iter().map(lbl).collect::<Vec<_>>().join("、"),
            Value::Bool(b) => {
                if *b {
                    "是".to_string()
                } else {
                    "否".to_string()
                }
            }
            other => lbl(other),
        };
        rows.push(SummaryItem {
            label: it.label.clone(),
            value: Value::String(text),
        });
    }
    rows
}

pub fn build_input_json_schema(fields: &[FormField]) -> Value {
    let mut props = JsonMap::new();
    let mut params_props = JsonMap::new();
    let mut req: Vec<Value> = Vec::new();
    let mut params_req: Vec<Value> = Vec::new();

    for f in fields {
        let s = field_to_json_schema(f);
        let must = f.required && f.visible_when.is_empty();
        if let Some(pkey) = f.key.strip_prefix("params.") {
            if !pkey.is_empty() {
                params_props.insert(pkey.to_string(), s);
                if must {
                    params_req.push(Value::String(pkey.to_string()));
                }
                continue;
            }
        }
        props.insert(f.key.clone(), s);
        if must {
            req.push(Value::String(f.key.clone()));
        }
    }
    if !params_props.is_empty() {
        let mut ps = JsonMap::new();
        ps.insert("type".to_string(), Value::String("object".to_string()));
        ps.insert(
            "description".to_string(),
            Value::String("项目绑定测试框架的动态参数键值".to_string()),
        );
        ps.insert("properties".to_string(), Value::Object(params_props));
        if !params_req.is_empty() {
            ps.insert("required".to_string(), Value::Array(params_req));
        }
        props.insert("params".to_string(), Value::Object(ps));
    }
    let mut out = JsonMap::new();
    out.insert("type".to_string(), Value::String("object".to_string()));
    out.insert("properties".to_string(), Value::Object(props));
    if !req.is_empty() {
        out.insert("required".to_string(), Value::Array(req));
    }
    Value::Object(out)
}

fn field_to_json_schema(f: &FormField) -> Value {
    let mut desc = f.label.clone();
    if !f.description.trim().is_empty() {
        desc.push('：');
        desc.push_str(f.description.trim());
    }
    let mut s = JsonMap::new();
    s.insert("description".to_string(), Value::String(desc));
    s.insert("type".to_string(), Value::String("string".to_string()));
    if let Some(ref def) = f.default {
        if !def.is_null() {
            s.insert("default".to_string(), def.clone());
        }
    }
    match f.widget.as_str() {
        WIDGET_INPUT | WIDGET_TEXTAREA => {
            if let Some(v) = f.rules.min_length {
                s.insert("minLength".to_string(), json!(v));
            }
            if let Some(v) = f.rules.max_length {
                s.insert("maxLength".to_string(), json!(v));
            }
            if !f.rules.pattern.is_empty() {
                s.insert(
                    "pattern".to_string(),
                    Value::String(f.rules.pattern.clone()),
                );
            }
        }
        WIDGET_NUMBER => {
            s.insert(
                "type".to_string(),
                Value::String(if f.rules.integer { "integer" } else { "number" }.to_string()),
            );
            if let Some(v) = f.rules.min {
                s.insert("minimum".to_string(), json!(v));
            }
            if let Some(v) = f.rules.max {
                s.insert("maximum".to_string(), json!(v));
            }
        }
        WIDGET_SWITCH => {
            s.insert("type".to_string(), Value::String("boolean".to_string()));
        }
        WIDGET_SELECT | WIDGET_RADIO => {
            if !f.options.is_empty() {
                s.insert(
                    "enum".to_string(),
                    Value::Array(f.options.iter().map(|o| o.value.clone()).collect()),
                );
            }
        }
        WIDGET_MULTISELECT => {
            let mut item = JsonMap::new();
            item.insert("type".to_string(), Value::String("string".to_string()));
            if !f.options.is_empty() {
                item.insert(
                    "enum".to_string(),
                    Value::Array(f.options.iter().map(|o| o.value.clone()).collect()),
                );
            }
            s.insert("type".to_string(), Value::String("array".to_string()));
            s.insert("items".to_string(), Value::Object(item));
            if let Some(v) = f.rules.min_items {
                s.insert("minItems".to_string(), json!(v));
            }
            if let Some(v) = f.rules.max_items {
                s.insert("maxItems".to_string(), json!(v));
            }
        }
        _ => {}
    }
    Value::Object(s)
}
