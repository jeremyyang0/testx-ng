use serde_json::{json, Value};
use std::time::Duration;

use crate::command::{
    map_service_error, CmdResult, CommandError, Deps, JsonMap, SummaryItem, TargetInfo,
};
use crate::domain;

pub(super) const MACHINE_EXEC_DEFAULT_TIMEOUT: i32 = 60;
pub(super) const MACHINE_EXEC_MAX_TIMEOUT: i32 = 3600;
pub(super) const MACHINE_EXEC_MAX_OUTPUT_RUNES: usize = 20000;

pub(crate) fn check_agent_ready(m: &domain::Machine) -> CmdResult<()> {
    if m.advertise_host.trim().is_empty() || m.api_port <= 0 {
        return Err(CommandError::new(
            502,
            "目标机器未上报有效 PZAgent 控制面地址",
        ));
    }
    Ok(())
}

pub(crate) async fn get_pzagent(
    deps: &Deps,
    code: &str,
    path: &str,
    query: &[(&str, String)],
    timeout: Duration,
) -> CmdResult<reqwest::Response> {
    let m = deps
        .bridge
        .as_ref()
        .unwrap()
        .get_machine(code)
        .await
        .map_err(|e| map_service_error(e, "机器不存在", ""))?;
    check_agent_ready(&m)?;
    let url = format!("http://{}:{}{}", m.advertise_host.trim(), m.api_port, path);
    let mut req = deps.client().get(&url);
    if !query.is_empty() {
        req = req.query(query);
    }
    if !timeout.is_zero() {
        req = req.timeout(timeout);
    }
    req.send()
        .await
        .map_err(|e| CommandError::new(502, format!("连接目标 PZAgent 失败: {e}")))
}

pub(crate) async fn post_pzagent(
    deps: &Deps,
    code: &str,
    path: &str,
    body: &Value,
    timeout: Duration,
) -> CmdResult<reqwest::Response> {
    let m = deps
        .bridge
        .as_ref()
        .unwrap()
        .get_machine(code)
        .await
        .map_err(|e| map_service_error(e, "机器不存在", ""))?;
    check_agent_ready(&m)?;
    let url = format!("http://{}:{}{}", m.advertise_host.trim(), m.api_port, path);
    let mut req = deps.client().post(&url).json(body);
    if !timeout.is_zero() {
        req = req.timeout(timeout);
    }
    req.send()
        .await
        .map_err(|e| CommandError::new(502, format!("连接目标 PZAgent 失败: {e}")))
}

pub(crate) async fn delete_pzagent(
    deps: &Deps,
    code: &str,
    path: &str,
    timeout: Duration,
) -> CmdResult<reqwest::Response> {
    let m = deps
        .bridge
        .as_ref()
        .unwrap()
        .get_machine(code)
        .await
        .map_err(|e| map_service_error(e, "机器不存在", ""))?;
    check_agent_ready(&m)?;
    let url = format!("http://{}:{}{}", m.advertise_host.trim(), m.api_port, path);
    let mut req = deps.client().delete(&url);
    if !timeout.is_zero() {
        req = req.timeout(timeout);
    }
    req.send()
        .await
        .map_err(|e| CommandError::new(502, format!("连接目标 PZAgent 失败: {e}")))
}

pub(crate) fn map_pzagent_terminal_http_error(
    status: reqwest::StatusCode,
    text: &str,
    action_label: &str,
) -> CommandError {
    let json_msg = serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| {
            v.get("message")
                .or_else(|| v.get("detail"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .filter(|s| !s.trim().is_empty());
    if status == reqwest::StatusCode::NOT_FOUND && json_msg.is_none() {
        return CommandError::new(
            501,
            "目标测试机 PZAgent 版本暂不支持托管交互终端会话，请升级该测试机 PZAgent，或改用 machine.exec 执行单次命令",
        );
    }
    let detail = json_msg.unwrap_or_else(|| text.trim().to_owned());
    CommandError::new(
        status.as_u16(),
        if detail.is_empty() {
            format!("{action_label}失败 (HTTP {})", status.as_u16())
        } else {
            format!("{action_label}失败: {detail}")
        },
    )
}

pub(super) fn encode_uri_segment(seg: &str) -> String {
    url::form_urlencoded::byte_serialize(seg.trim().as_bytes()).collect()
}

pub(super) fn machine_target_info(m: &domain::Machine, notice: &str) -> TargetInfo {
    let mut refs = JsonMap::new();
    refs.insert("machine_code".to_string(), json!(m.machine_code));
    refs.insert("machine_path".to_string(), json!("/test/machines"));
    let mut notices = Vec::new();
    if !notice.is_empty() {
        notices.push(notice.to_string());
    }
    TargetInfo {
        items: vec![
            SummaryItem {
                label: "机器码".to_string(),
                value: json!(m.machine_code),
            },
            SummaryItem {
                label: "主机名".to_string(),
                value: json!(m.hostname),
            },
            SummaryItem {
                label: "操作系统".to_string(),
                value: json!(m.os_type),
            },
            SummaryItem {
                label: "在线状态".to_string(),
                value: json!(m.agent_status),
            },
            SummaryItem {
                label: "执行状态".to_string(),
                value: json!(m.execution_status),
            },
        ],
        refs,
        notices,
    }
}
