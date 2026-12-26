mod common;

use async_trait::async_trait;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::sync::Arc;

use testx::command::{
    build_input_json_schema, clean_values, expand_paths, fill_defaults, get_path,
    is_forbidden_permission_path, opt, unknown_keys, validate_form, Bus, Command, CommandContext,
    CommandResult, Deps as CommandDeps, FieldRules, FormField, JsonMap, Meta, Permission,
    MODE_WRITE, SOURCE_AI, WIDGET_INPUT, WIDGET_NUMBER, WIDGET_RADIO, WIDGET_SELECT,
};
use testx::domain;
use testx::service::{
    AnalyticsService, BridgeService, FrameworkService, RBACService, TemplateService, TokenService,
};
use testx::store::memory::MemoryStore;
use testx::store::Store;

struct FakeAdminCmd {
    id: String,
    path: String,
}

#[async_trait]
impl Command for FakeAdminCmd {
    fn meta(&self) -> Meta {
        Meta {
            id: self.id.clone(),
            domain: "system".to_string(),
            label: "Forbidden Admin Op".to_string(),
            mode: MODE_WRITE.to_string(),
            permission: Permission::new("POST", &self.path),
            ..Default::default()
        }
    }

    async fn execute(
        &self,
        _ctx: &CommandContext,
        _payload: &JsonMap,
    ) -> Result<CommandResult, testx::command::CommandError> {
        Ok(CommandResult {
            message: "ok".to_string(),
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn test_registry_security_and_uniqueness_invariants() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let bridge_svc = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let tpl_svc = Arc::new(TemplateService::new(
        Arc::clone(&repo),
        Arc::clone(&bridge_svc),
    ));
    let ana_svc = Arc::new(AnalyticsService::new(Arc::clone(&repo)));
    let rbac_svc = Arc::new(
        RBACService::new(Arc::clone(&repo))
            .await
            .expect("RBACService::new"),
    );

    let bus = Bus::new_registry(CommandDeps {
        frameworks: Some(fw_svc),
        bridge: Some(bridge_svc),
        templates: Some(tpl_svc),
        analytics: Some(ana_svc),
        semantic_analytics: None,
        rbac: Some(rbac_svc),
        hci: None,
        credentials: None,
        http_client: None,
        ai_service_url: "http://127.0.0.1:8091".to_string(),
        ai_internal_token: "test-tok".to_string(),
    })
    .expect("Bus::new_registry");

    assert!(
        bus.all().len() >= 25,
        "expected >= 25 registered commands, got {}",
        bus.all().len()
    );
    for cmd in bus.all() {
        let meta = cmd.meta();
        assert!(
            !is_forbidden_permission_path(&meta.permission.path),
            "command {} exposes forbidden permission path {}",
            meta.id,
            meta.permission.path
        );
    }

    // 验证系统敏感前缀强制拒绝注册
    for forbidden in [
        "/api/v1/rbac/users",
        "/api/v1/auth/login",
        "/api/v1/git-credentials",
        "/api/v1/webhooks",
        "/api/v1/system/hci-clusters",
    ] {
        let res = Bus::new(
            None,
            vec![Arc::new(FakeAdminCmd {
                id: "bad.cmd".to_string(),
                path: forbidden.to_string(),
            })],
        );
        assert!(
            res.is_err(),
            "expected Bus::new to reject forbidden path {forbidden}"
        );
    }

    // 验证重复命令 ID 拒绝注册
    let dup = Bus::new(
        None,
        vec![
            Arc::new(FakeAdminCmd {
                id: "dup.cmd".to_string(),
                path: "/api/v1/tasks".to_string(),
            }),
            Arc::new(FakeAdminCmd {
                id: "dup.cmd".to_string(),
                path: "/api/v1/projects".to_string(),
            }),
        ],
    );
    assert!(
        dup.is_err(),
        "expected Bus::new to reject duplicate command ID"
    );
}

#[test]
fn test_form_engine_paths_validation_coercion_and_schema() {
    // 1. expand_paths 必须完整保留 params.* 下的 CLI 标志（含连字符与点号）
    let expanded = expand_paths(&common::map_from_json(json!({
        "name": "nightly",
        "params.-m": "smoke",
        "params.--retries": 2,
        "params.env.tier": "staging"
    })));
    assert_eq!(get_path(&expanded, "params.-m"), Some(&json!("smoke")));
    assert_eq!(
        get_path(&expanded, "params.env.tier"),
        Some(&json!("staging"))
    );

    let fields = vec![
        FormField {
            key: "project_id".to_string(),
            label: "项目".to_string(),
            widget: WIDGET_SELECT.to_string(),
            required: true,
            options: vec![
                opt("proj-uuid-1", "核心接口项目"),
                opt("proj-uuid-2", "桌面客户端项目"),
            ],
            ..Default::default()
        },
        FormField {
            key: "schedule_type".to_string(),
            label: "触发方式".to_string(),
            widget: WIDGET_RADIO.to_string(),
            default: Some(json!("none")),
            options: vec![
                opt("none", "手动"),
                opt("cron", "Cron"),
                opt("interval", "间隔"),
            ],
            ..Default::default()
        },
        FormField {
            key: "cron_expr".to_string(),
            label: "Cron".to_string(),
            widget: WIDGET_INPUT.to_string(),
            required: true,
            visible_when: common::map_from_json(json!({"schedule_type": "cron"})),
            ..Default::default()
        },
        FormField {
            key: "params.-m".to_string(),
            label: "用例标记".to_string(),
            widget: WIDGET_INPUT.to_string(),
            required: false,
            ..Default::default()
        },
        FormField {
            key: "params.--retries".to_string(),
            label: "重试次数".to_string(),
            widget: WIDGET_NUMBER.to_string(),
            required: true,
            rules: FieldRules {
                integer: true,
                min: Some(0.0),
                max: Some(5.0),
                ..Default::default()
            },
            ..Default::default()
        },
        FormField {
            key: "params.env.tier".to_string(),
            label: "环境层级".to_string(),
            widget: WIDGET_SELECT.to_string(),
            options: vec![opt("staging", "预发"), opt("prod", "生产")],
            ..Default::default()
        },
    ];

    // 2. unknown_keys 对 params.env.tier 不误报，对非法字段准确拦截
    let unknown = unknown_keys(&fields, &expanded);
    assert_eq!(unknown, vec!["name".to_string()]);

    // 3. CoerceChoice 按项目展示名唯一匹配自动归一化为 UUID；隐藏字段 cron_expr 在 schedule_type=none 时不校验
    let raw_submit = expand_paths(&common::map_from_json(json!({
        "project_id": "核心接口项目",
        "schedule_type": "none",
        "params.--retries": "3",
        "params.env.tier": "预发"
    })));
    let filled = fill_defaults(&fields, &raw_submit);
    assert_eq!(get_path(&filled, "project_id"), Some(&json!("proj-uuid-1")));
    let errs = validate_form(&fields, &filled);
    assert!(
        errs.is_empty(),
        "expected zero validation errors, got {errs:?}"
    );
    let cleaned = clean_values(&fields, &filled);
    assert_eq!(get_path(&cleaned, "params.--retries"), Some(&json!(3)));
    assert_eq!(
        get_path(&cleaned, "params.env.tier"),
        Some(&json!("staging"))
    );

    // 4. 条件显隐触发必填校验（schedule_type=cron 时 cron_expr 必填）
    let cron_missing = fill_defaults(
        &fields,
        &common::map_from_json(json!({
            "project_id": "proj-uuid-1",
            "schedule_type": "cron",
            "params.--retries": 99
        })),
    );
    let errs = validate_form(&fields, &cron_missing);
    assert!(
        errs.contains_key("cron_expr") && errs.contains_key("params.--retries"),
        "expected cron_expr & params.--retries errors, got {errs:?}"
    );

    // 5. build_input_json_schema 自动嵌套 params 对象
    let schema = build_input_json_schema(&fields);
    let params_props = &schema["properties"]["params"]["properties"];
    assert!(
        params_props.get("-m").is_some(),
        "expected -m inside params.properties, got {schema}"
    );
}

#[tokio::test]
async fn test_machine_exec_command_against_fake_pzagent() {
    let fake_router = Router::new().route(
        "/api/v1/agent/debug/commands",
        post(|Json(req): Json<Value>| async move {
            let shell = req["shell"].as_str().unwrap_or_default().to_string();
            let big = "A".repeat(25_000);
            let lines = [
                json!({"type": "started", "execution_id": "exec-123"}).to_string(),
                json!({"type": "stdout", "data": format!("shell={shell}\n")}).to_string(),
                json!({"type": "stdout", "data": big}).to_string(),
                json!({"type": "exit", "return_code": 0}).to_string(),
                json!({"type": "done", "timed_out": false, "killed": false}).to_string(),
            ]
            .join("\n")
                + "\n";
            ([(header::CONTENT_TYPE, "application/x-ndjson")], lines).into_response()
        }),
    );
    let fake_agent = common::TestServer::spawn(fake_router).await;

    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let bridge_svc = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    bridge_svc
        .register_machine(domain::Machine {
            machine_code: "win-box-1".to_string(),
            agent_instance_id: "inst-1".to_string(),
            hostname: "WIN-BOX-1".to_string(),
            os_type: "windows".to_string(),
            advertise_host: fake_agent.host.clone(),
            api_port: fake_agent.port as i32,
            agent_status: "online".to_string(),
            execution_status: "idle".to_string(),
            ..Default::default()
        })
        .await
        .expect("register_machine");

    let bus = Bus::new_registry(CommandDeps {
        frameworks: None,
        bridge: Some(bridge_svc),
        templates: None,
        analytics: None,
        semantic_analytics: None,
        rbac: None,
        hci: None,
        credentials: None,
        http_client: Some(fake_agent.client.clone()),
        ..Default::default()
    })
    .expect("Bus::new_registry");

    let ai_ctx = CommandContext {
        source: SOURCE_AI.to_string(),
        ..Default::default()
    };

    // Draft 自动按 Windows 机器生成默认 shell=cmd
    let (spec, field_errs) = bus
        .draft(
            "machine.exec",
            &common::map_from_json(json!({
                "machine_code": "win-box-1",
                "command": "echo hello"
            })),
            &ai_ctx,
            true,
        )
        .await
        .expect("draft machine.exec");
    assert!(
        field_errs.is_empty(),
        "expected valid draft, got {field_errs:?}"
    );
    assert_eq!(spec.values.get("shell"), Some(&json!("cmd")));

    // SubmitForm 执行并验证输出截断与返回码
    let (res, _) = bus
        .submit_form(
            "machine.exec",
            &common::map_from_json(json!({
                "machine_code": "win-box-1",
                "shell": "powershell",
                "command": "Write-Host ok"
            })),
            &ai_ctx,
        )
        .await
        .expect("submit_form machine.exec");
    let data = res.data.expect("command result data");
    assert_eq!(data["succeeded"], json!(true));
    assert_eq!(data["truncated"], json!(true));
    let output = data["output"].as_str().unwrap_or_default();
    assert!(
        output.contains("shell=powershell"),
        "expected shell=powershell in output, got {:.120}",
        output
    );

    // 不存在的命令返回 404 CommandError
    let err = bus
        .run("nonexistent.cmd", &JsonMap::new(), &ai_ctx)
        .await
        .expect_err("expected 404");
    assert_eq!(err.status_code, 404);
}
