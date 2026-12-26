use regex::RegexBuilder;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

use crate::domain::AttachmentRecord;

use super::{clip_str, AttachmentService, GREP_REGEX_SIZE_LIMIT};

const JSON_ITEM_STRING_CLIP_CHARS: usize = 600;

#[derive(Debug, Clone, Deserialize)]
pub struct JsonQueryFilter {
    #[serde(default)]
    pub field: String,
    #[serde(default = "default_filter_op")]
    pub op: String,
    #[serde(default)]
    pub value: Value,
    #[serde(default)]
    pub case_insensitive: Option<bool>,
}

fn default_filter_op() -> String {
    "eq".to_string()
}

#[derive(Debug, Clone)]
pub struct JsonQueryOptions {
    pub path: Option<String>,
    pub filters: Vec<JsonQueryFilter>,
    pub fields: Vec<String>,
    pub group_by: Option<String>,
    pub sort_by: Option<String>,
    pub sort_desc: bool,
    pub offset: usize,
    pub limit: usize,
}

impl AttachmentService {
    /// 对 JSON 附件执行轻量结构化下钻、过滤、投影、排序与分组聚合（供 `query_attachment_json` 工具调用）。
    pub async fn query_json(
        &self,
        rec: &AttachmentRecord,
        opts: &JsonQueryOptions,
    ) -> Result<Value, String> {
        let text = self.load_text(rec).await?;
        let root: Value = serde_json::from_str(&text).map_err(|e| {
            format!("该附件不是合法 JSON（{e}），请改用 grep_attachment 按文本检索")
        })?;

        let raw_path = opts.path.as_deref().unwrap_or("").trim();
        let has_query_ops = !opts.filters.is_empty()
            || opts
                .group_by
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || !opts.fields.is_empty()
            || opts
                .sort_by
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());

        let (resolved_path, target) = if raw_path.is_empty() || raw_path == "." || raw_path == "$" {
            if has_query_ops && root.is_object() {
                if let Some((auto_path, arr_val)) = auto_resolve_primary_array(&root) {
                    (auto_path.to_string(), arr_val)
                } else {
                    ("$".to_string(), &root)
                }
            } else {
                ("$".to_string(), &root)
            }
        } else {
            let v = navigate_json_path(&root, raw_path)?;
            (raw_path.to_string(), v)
        };

        // 非数组目标：返回结构概要或字段投影
        let Some(arr) = target.as_array() else {
            if let (Some(obj), false) = (target.as_object(), opts.fields.is_empty()) {
                let mut proj = Map::new();
                for f in &opts.fields {
                    let key = f.trim();
                    if key.is_empty() {
                        continue;
                    }
                    if let Some(v) = get_dotted_value(&Value::Object(obj.clone()), key) {
                        proj.insert(
                            key.to_string(),
                            clip_json_strings(v, JSON_ITEM_STRING_CLIP_CHARS),
                        );
                    }
                }
                return Ok(json!({
                    "attachment_id": rec.id,
                    "filename": rec.filename,
                    "path": resolved_path,
                    "kind": "object",
                    "value": Value::Object(proj),
                }));
            }
            return Ok(json!({
                "attachment_id": rec.id,
                "filename": rec.filename,
                "path": resolved_path,
                "summary": summarize_json_node(target),
            }));
        };

        let total_before_filter = arr.len();
        let available_fields = collect_sample_object_keys(arr, 12);

        // 预编译过滤器（提前校验正则合法性）
        let compiled_filters = compile_json_filters(&opts.filters)?;

        let mut matched: Vec<&Value> = arr
            .iter()
            .filter(|item| compiled_filters.iter().all(|f| f.matches(item)))
            .collect();
        let matched_total = matched.len();

        // 分组聚合模式
        if let Some(group_field) = opts
            .group_by
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            for item in &matched {
                let key = get_dotted_value(item, group_field)
                    .map(json_scalar_label)
                    .unwrap_or_else(|| "(null)".to_string());
                *counts.entry(key).or_insert(0) += 1;
            }
            let mut buckets: Vec<(String, usize)> = counts.into_iter().collect();
            buckets.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let total_groups = buckets.len();
            let offset = opts.offset.min(total_groups);
            let limit = opts.limit.clamp(1, 200);
            let end = (offset + limit).min(total_groups);
            let groups: Vec<Value> = buckets[offset..end]
                .iter()
                .map(|(k, c)| json!({ "value": k, "count": c }))
                .collect();
            return Ok(json!({
                "attachment_id": rec.id,
                "filename": rec.filename,
                "path": resolved_path,
                "total_before_filter": total_before_filter,
                "matched_total": matched_total,
                "group_by": group_field,
                "total_groups": total_groups,
                "offset": offset,
                "limit": limit,
                "has_more": end < total_groups,
                "groups": groups,
            }));
        }

        // 排序
        if let Some(sort_field) = opts
            .sort_by
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            matched.sort_by(|a, b| {
                let va = get_dotted_value(a, sort_field);
                let vb = get_dotted_value(b, sort_field);
                let ord = compare_opt_json_values(va, vb);
                if opts.sort_desc {
                    ord.reverse()
                } else {
                    ord
                }
            });
        }

        let offset = opts.offset.min(matched_total);
        let limit = opts.limit.clamp(1, 100);
        let end = (offset + limit).min(matched_total);
        let clip_limit = if end.saturating_sub(offset) <= 1 {
            4000
        } else {
            JSON_ITEM_STRING_CLIP_CHARS
        };

        let items: Vec<Value> = matched[offset..end]
            .iter()
            .map(|item| {
                if opts.fields.is_empty() {
                    clip_json_strings(item, clip_limit)
                } else {
                    let mut proj = Map::new();
                    for f in &opts.fields {
                        let key = f.trim();
                        if key.is_empty() {
                            continue;
                        }
                        if let Some(v) = get_dotted_value(item, key) {
                            proj.insert(key.to_string(), clip_json_strings(v, clip_limit));
                        }
                    }
                    Value::Object(proj)
                }
            })
            .collect();

        Ok(json!({
            "attachment_id": rec.id,
            "filename": rec.filename,
            "path": resolved_path,
            "total_before_filter": total_before_filter,
            "matched_total": matched_total,
            "offset": offset,
            "limit": limit,
            "has_more": end < matched_total,
            "available_fields": available_fields,
            "items": items,
        }))
    }
}

fn auto_resolve_primary_array(root: &Value) -> Option<(&'static str, &Value)> {
    const CANDIDATES: &[&str] = &[
        "items",
        "rows",
        "cases",
        "machines",
        "entries",
        "results",
        "data.items",
        "data.rows",
        "data.cases",
        "data.entries",
        "data.machines",
        "data.results",
        "data",
    ];
    for p in CANDIDATES {
        if let Ok(v) = navigate_json_path(root, p) {
            if v.is_array() {
                return Some((p, v));
            }
        }
    }
    None
}

fn navigate_json_path<'a>(root: &'a Value, raw_path: &str) -> Result<&'a Value, String> {
    let trimmed = raw_path
        .trim()
        .trim_start_matches('$')
        .trim_start_matches('.');
    if trimmed.is_empty() {
        return Ok(root);
    }

    let mut cur = root;
    for segment in trimmed.split('.') {
        if segment.is_empty() {
            continue;
        }
        // 支持 `items[0]` 或 `[0]`
        let mut rest = segment;
        if let Some(bracket_pos) = rest.find('[') {
            let key_part = &rest[..bracket_pos];
            if !key_part.is_empty() {
                cur = step_json_segment(cur, key_part, raw_path)?;
            }
            rest = &rest[bracket_pos..];
            while let Some(after_open) = rest.strip_prefix('[') {
                let Some(close_pos) = after_open.find(']') else {
                    return Err(format!("路径 `{raw_path}` 中缺少闭合的 `]`"));
                };
                let idx_str = after_open[..close_pos].trim();
                let idx: usize = idx_str
                    .parse()
                    .map_err(|_| format!("路径 `{raw_path}` 中的数组下标 `{idx_str}` 非法"))?;
                cur = cur
                    .as_array()
                    .and_then(|a| a.get(idx))
                    .ok_or_else(|| format!("路径 `{raw_path}` 中下标 `[{idx}]` 越界或非数组"))?;
                rest = &after_open[close_pos + 1..];
            }
        } else {
            cur = step_json_segment(cur, rest, raw_path)?;
        }
    }
    Ok(cur)
}

fn step_json_segment<'a>(cur: &'a Value, seg: &str, full_path: &str) -> Result<&'a Value, String> {
    match cur {
        Value::Object(map) => map.get(seg).ok_or_else(|| {
            let keys: Vec<&str> = map.keys().take(12).map(String::as_str).collect();
            format!("路径 `{full_path}` 中不存在字段 `{seg}`（当前层级可用字段: {keys:?}）")
        }),
        Value::Array(arr) => {
            let idx: usize = seg
                .parse()
                .map_err(|_| format!("路径 `{full_path}` 期望数组索引但得到 `{seg}`"))?;
            arr.get(idx).ok_or_else(|| {
                format!("路径 `{full_path}` 数组索引 `{idx}` 超出长度 {}", arr.len())
            })
        }
        _ => Err(format!(
            "路径 `{full_path}` 在 `{seg}` 处无法继续下钻（非对象/数组）"
        )),
    }
}

fn get_dotted_value<'a>(item: &'a Value, field: &str) -> Option<&'a Value> {
    let trimmed = field.trim();
    if trimmed.is_empty() || trimmed == "." {
        return Some(item);
    }
    navigate_json_path(item, trimmed).ok()
}

fn collect_sample_object_keys(arr: &[Value], sample_n: usize) -> Vec<String> {
    let mut keys = BTreeSet::new();
    for item in arr.iter().take(sample_n) {
        if let Some(obj) = item.as_object() {
            for k in obj.keys() {
                keys.insert(k.clone());
                if keys.len() >= 40 {
                    break;
                }
            }
        }
    }
    keys.into_iter().collect()
}

fn summarize_json_node(val: &Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut fields = Map::new();
            for (k, v) in map.iter().take(40) {
                let desc = match v {
                    Value::Array(a) => {
                        let sample_keys = collect_sample_object_keys(a, 5);
                        if sample_keys.is_empty() {
                            json!({ "type": "array", "len": a.len() })
                        } else {
                            json!({ "type": "array", "len": a.len(), "item_fields": sample_keys })
                        }
                    }
                    Value::Object(m) => {
                        let sub_keys: Vec<&str> = m.keys().take(15).map(String::as_str).collect();
                        json!({ "type": "object", "keys": sub_keys })
                    }
                    Value::String(s) => json!(clip_str(s, 160)),
                    other => other.clone(),
                };
                fields.insert(k.clone(), desc);
            }
            json!({
                "type": "object",
                "total_keys": map.len(),
                "fields": Value::Object(fields),
            })
        }
        Value::Array(a) => json!({
            "type": "array",
            "len": a.len(),
            "item_fields": collect_sample_object_keys(a, 10),
        }),
        Value::String(s) => json!({ "type": "string", "value": clip_str(s, 1000) }),
        other => other.clone(),
    }
}

fn clip_json_strings(val: &Value, max_chars: usize) -> Value {
    match val {
        Value::String(s) => json!(clip_str(s, max_chars)),
        Value::Array(arr) => {
            let cap = 20usize;
            let mut out: Vec<Value> = arr
                .iter()
                .take(cap)
                .map(|v| clip_json_strings(v, max_chars))
                .collect();
            if arr.len() > cap {
                out.push(json!({ "_omitted": arr.len() - cap }));
            }
            Value::Array(out)
        }
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), clip_json_strings(v, max_chars));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn json_scalar_label(v: &Value) -> String {
    match v {
        Value::Null => "(null)".to_string(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => serde_json::to_string(other).unwrap_or_else(|_| "(complex)".to_string()),
    }
}

enum CompiledOp {
    Eq { target: Value, ci: bool },
    Neq { target: Value, ci: bool },
    Contains { needle: String, ci: bool },
    NotContains { needle: String, ci: bool },
    Regex(regex::Regex),
    In { list: Vec<Value>, ci: bool },
    NotIn { list: Vec<Value>, ci: bool },
    Cmp { target: Value, mode: CmpMode },
    Exists(bool),
}

#[derive(Clone, Copy)]
enum CmpMode {
    Gt,
    Gte,
    Lt,
    Lte,
}

struct CompiledJsonFilter {
    field: String,
    op: CompiledOp,
}

impl CompiledJsonFilter {
    fn matches(&self, item: &Value) -> bool {
        let field_val = get_dotted_value(item, &self.field);
        match &self.op {
            CompiledOp::Exists(want) => {
                let present = field_val.is_some_and(|v| !v.is_null());
                present == *want
            }
            CompiledOp::Eq { target, ci } => field_val.is_some_and(|v| json_eq(v, target, *ci)),
            CompiledOp::Neq { target, ci } => !field_val.is_some_and(|v| json_eq(v, target, *ci)),
            CompiledOp::Contains { needle, ci } => {
                field_val.is_some_and(|v| json_contains(v, needle, *ci))
            }
            CompiledOp::NotContains { needle, ci } => {
                !field_val.is_some_and(|v| json_contains(v, needle, *ci))
            }
            CompiledOp::Regex(re) => field_val.is_some_and(|v| {
                let s = json_scalar_label(v);
                re.is_match(&s)
            }),
            CompiledOp::In { list, ci } => {
                field_val.is_some_and(|v| list.iter().any(|cand| json_eq(v, cand, *ci)))
            }
            CompiledOp::NotIn { list, ci } => {
                !field_val.is_some_and(|v| list.iter().any(|cand| json_eq(v, cand, *ci)))
            }
            CompiledOp::Cmp { target, mode } => {
                let Some(v) = field_val else {
                    return false;
                };
                if v.is_null() {
                    return false;
                }
                let ord = compare_json_values(v, target);
                match mode {
                    CmpMode::Gt => ord.is_gt(),
                    CmpMode::Gte => ord.is_ge(),
                    CmpMode::Lt => ord.is_lt(),
                    CmpMode::Lte => ord.is_le(),
                }
            }
        }
    }
}

fn compile_json_filters(filters: &[JsonQueryFilter]) -> Result<Vec<CompiledJsonFilter>, String> {
    let mut out = Vec::with_capacity(filters.len());
    for f in filters {
        let op_name = f.op.trim().to_ascii_lowercase();
        let op = match op_name.as_str() {
            "" | "eq" | "=" | "==" => CompiledOp::Eq {
                target: f.value.clone(),
                ci: f.case_insensitive.unwrap_or(false),
            },
            "neq" | "!=" | "<>" => CompiledOp::Neq {
                target: f.value.clone(),
                ci: f.case_insensitive.unwrap_or(false),
            },
            "contains" => CompiledOp::Contains {
                needle: json_scalar_label(&f.value),
                ci: f.case_insensitive.unwrap_or(true),
            },
            "not_contains" => CompiledOp::NotContains {
                needle: json_scalar_label(&f.value),
                ci: f.case_insensitive.unwrap_or(true),
            },
            "regex" | "matches" => {
                let pat = f
                    .value
                    .as_str()
                    .ok_or_else(|| "regex 过滤条件要求 value 为字符串".to_string())?;
                let re = RegexBuilder::new(pat)
                    .size_limit(GREP_REGEX_SIZE_LIMIT)
                    .case_insensitive(f.case_insensitive.unwrap_or(true))
                    .build()
                    .map_err(|e| format!("过滤条件正则 `{pat}` 不合法: {e}"))?;
                CompiledOp::Regex(re)
            }
            "in" => {
                let list = f
                    .value
                    .as_array()
                    .cloned()
                    .ok_or_else(|| "in 过滤条件要求 value 为数组".to_string())?;
                CompiledOp::In {
                    list,
                    ci: f.case_insensitive.unwrap_or(false),
                }
            }
            "not_in" => {
                let list = f
                    .value
                    .as_array()
                    .cloned()
                    .ok_or_else(|| "not_in 过滤条件要求 value 为数组".to_string())?;
                CompiledOp::NotIn {
                    list,
                    ci: f.case_insensitive.unwrap_or(false),
                }
            }
            "gt" | ">" => CompiledOp::Cmp {
                target: f.value.clone(),
                mode: CmpMode::Gt,
            },
            "gte" | ">=" => CompiledOp::Cmp {
                target: f.value.clone(),
                mode: CmpMode::Gte,
            },
            "lt" | "<" => CompiledOp::Cmp {
                target: f.value.clone(),
                mode: CmpMode::Lt,
            },
            "lte" | "<=" => CompiledOp::Cmp {
                target: f.value.clone(),
                mode: CmpMode::Lte,
            },
            "exists" => CompiledOp::Exists(f.value.as_bool().unwrap_or(true)),
            other => {
                return Err(format!(
                    "不支持的过滤操作符 `{other}`，支持: eq/neq/contains/not_contains/regex/in/not_in/gt/gte/lt/lte/exists"
                ));
            }
        };
        out.push(CompiledJsonFilter {
            field: f.field.trim().to_string(),
            op,
        });
    }
    Ok(out)
}

fn json_eq(a: &Value, b: &Value, ci: bool) -> bool {
    match (a, b) {
        (Value::String(sa), Value::String(sb)) => {
            if ci {
                sa.to_lowercase() == sb.to_lowercase()
            } else {
                sa == sb
            }
        }
        (Value::Number(na), Value::Number(nb)) => {
            if let (Some(fa), Some(fb)) = (na.as_f64(), nb.as_f64()) {
                (fa - fb).abs() < f64::EPSILON
            } else {
                na == nb
            }
        }
        _ => a == b,
    }
}

fn json_contains(val: &Value, needle: &str, ci: bool) -> bool {
    match val {
        Value::Array(arr) => arr.iter().any(|el| json_contains(el, needle, ci)),
        other => {
            let hay = json_scalar_label(other);
            if ci {
                hay.to_lowercase().contains(&needle.to_lowercase())
            } else {
                hay.contains(needle)
            }
        }
    }
}

fn compare_opt_json_values(a: Option<&Value>, b: Option<&Value>) -> std::cmp::Ordering {
    match (a, b) {
        (None, None) | (Some(Value::Null), Some(Value::Null)) => std::cmp::Ordering::Equal,
        (None | Some(Value::Null), Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None | Some(Value::Null)) => std::cmp::Ordering::Less,
        (Some(va), Some(vb)) => compare_json_values(va, vb),
    }
}

fn compare_json_values(a: &Value, b: &Value) -> std::cmp::Ordering {
    if let (Some(fa), Some(fb)) = (as_f64_lossy(a), as_f64_lossy(b)) {
        return fa.partial_cmp(&fb).unwrap_or(std::cmp::Ordering::Equal);
    }
    json_scalar_label(a).cmp(&json_scalar_label(b))
}

fn as_f64_lossy(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}
