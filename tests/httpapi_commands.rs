mod common;

use reqwest::Method;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

use testx::domain;
use testx::httpapi::{build_router, Dependencies};
use testx::service::{
    AnalyticsService, AuthService, BridgeService, CreateUserInput, FrameworkService, RBACService,
    TemplateService, TokenService,
};
use testx::store::memory::MemoryStore;
use testx::store::Store;

async fn setup_command_bus_server(
    auth_enabled: bool,
    guest_read: bool,
) -> (common::TestServer, Arc<RBACService>, Arc<FrameworkService>) {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let rbac_svc = Arc::new(RBACService::new(Arc::clone(&repo)).await.unwrap());
    let auth_svc = Arc::new(AuthService::new(
        auth_enabled,
        "admin",
        "admin123",
        "cmdbus-test-secret",
    ));
    auth_svc.set_rbac(Arc::clone(&rbac_svc));
    auth_svc.set_guest_read_enabled(guest_read);
    let bridge_svc = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let tpl_svc = Arc::new(TemplateService::new(
        Arc::clone(&repo),
        Arc::clone(&bridge_svc),
    ));
    let ana_svc = Arc::new(AnalyticsService::new(Arc::clone(&repo)));

    let router = build_router(Dependencies {
        frameworks: Some(Arc::clone(&fw_svc)),
        bridge: Some(bridge_svc),
        tokens: Some(tokens),
        auth: Some(auth_svc),
        rbac: Some(Arc::clone(&rbac_svc)),
        templates: Some(tpl_svc),
        analytics: Some(ana_svc),
        ..Default::default()
    })
    .await;

    let ts = common::TestServer::spawn(router).await;
    (ts, rbac_svc, fw_svc)
}

#[tokio::test]
async fn test_command_bus_dynamic_form_draft_submit_and_mcp_tools() {
    let (ts, _, fw_svc) = setup_command_bus_server(true, true).await;
    let admin_token = ts.login("admin", "admin123").await;

    // 1. 注册带动态参数的测试框架
    fw_svc
        .register(domain::Framework {
            name: "custom_pytest".to_string(),
            display_name: "Custom Pytest".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
                case_retry: true,
                case_queue_distributed: true,
                ..Default::default()
            },
            execution_spec: domain::ExecutionSpec {
                shell: "auto".to_string(),
                commands: domain::StageCommands {
                    collect: domain::OSCommandSet {
                        default: "pytest --testx-collect {{cli_args}}".to_string(),
                        ..Default::default()
                    },
                    run: domain::OSCommandSet {
                        default: "pytest {{cli_args}}".to_string(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            },
            params: vec![
                domain::ParamSpec {
                    key: "-m".to_string(),
                    label: "Mark 表达式".to_string(),
                    field_type: "string".to_string(),
                    apply_stage: "both".to_string(),
                    sort_order: 1,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "--retries".to_string(),
                    label: "重试次数".to_string(),
                    field_type: "int".to_string(),
                    required: true,
                    apply_stage: "run".to_string(),
                    sort_order: 2,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "--browser".to_string(),
                    label: "浏览器".to_string(),
                    field_type: "select".to_string(),
                    options: vec![json!("chromium"), json!("firefox")],
                    default_value: Some(json!("chromium")),
                    sort_order: 3,
                    ..Default::default()
                },
            ],
            ..Default::default()
        })
        .await
        .unwrap();

    // 2. 通过 CommandBus SubmitForm 创建项目
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/project.create/submit",
            Some(&admin_token),
            Some(&json!({
                "values": {
                    "name": "统一命令总线演示项目",
                    "framework_name": "custom_pytest",
                    "support_distributed": true
                }
            })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let proj_resp: Value = resp.json().await.unwrap();
    assert_eq!(proj_resp["ok"], json!(true));
    let proj_id = proj_resp["data"]["id"].as_str().unwrap().to_string();
    assert!(!proj_id.is_empty());

    // 3. Draft 测试：按项目名称传入，自动归一化为 project_id 并带出动态框架参数字段
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/execution.create/draft",
            Some(&admin_token),
            Some(&json!({
                "values": {"project_id": "统一命令总线演示项目"}
            })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let draft_resp: Value = resp.json().await.unwrap();
    assert_eq!(draft_resp["spec"]["values"]["project_id"], json!(proj_id));
    assert_eq!(draft_resp["valid"], json!(false));
    assert!(
        !draft_resp["errors"]["params.--retries"]
            .as_str()
            .unwrap_or_default()
            .is_empty(),
        "expected missing required dynamic param error, got {draft_resp}"
    );
    let has_browser = draft_resp["spec"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["key"] == json!("params.--browser"));
    assert!(has_browser, "expected params.--browser in draft spec");

    // 4. Draft 传入未知字段必须被 422 + field_errors 拦截
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/execution.create/draft",
            Some(&admin_token),
            Some(&json!({
                "values": {"project_id": proj_id, "hallucinated": "oops"}
            })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 422);
    let err_resp: Value = resp.json().await.unwrap();
    assert!(!err_resp["field_errors"]["hallucinated"]
        .as_str()
        .unwrap_or_default()
        .is_empty());

    // 5. SubmitForm 创建任务并验证框架动态参数与 Shell 正确落库
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/execution.create/submit",
            Some(&admin_token),
            Some(&json!({
                "values": {
                    "name": "CommandBus 联调任务",
                    "project_id": proj_id,
                    "parallelism": 2,
                    "setup_shell": "powershell",
                    "setup_script": "Write-Host 'setup ok'",
                    "params.-m": "smoke",
                    "params.--retries": 2
                }
            })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let task_resp: Value = resp.json().await.unwrap();
    let task_id = task_resp["data"]["id"].as_str().unwrap().to_string();
    assert_eq!(task_resp["data"]["setup_shell"], json!("powershell"));
    assert_eq!(task_resp["data"]["params"]["-m"], json!("smoke"));

    // 6. 取消后再删除该任务
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/execution.cancel/submit",
            Some(&admin_token),
            Some(&json!({"values": {"task_id": task_id, "reason": "test cancel"}})),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);

    let resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/execution.delete/submit",
            Some(&admin_token),
            Some(&json!({"values": {"task_id": task_id}})),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);

    // 7. 模板 Cron 5 段校验：非法 Cron 返回 422 field_errors.cron_expr
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/template.create/submit",
            Some(&admin_token),
            Some(&json!({
                "values": {
                    "name": "非法 Cron 模板",
                    "project_id": proj_id,
                    "params.--retries": 1,
                    "schedule_type": "cron",
                    "cron_expr": "0 2 *",
                    "cron_enabled": true
                }
            })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 422);
    let cron_err: Value = resp.json().await.unwrap();
    assert!(!cron_err["field_errors"]["cron_expr"]
        .as_str()
        .unwrap_or_default()
        .is_empty());

    // 8. MCP Tools 导出验证
    let resp = ts
        .req(
            Method::GET,
            "/api/v1/commands/mcp-tools",
            Some(&admin_token),
            None,
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let mcp_resp: Value = resp.json().await.unwrap();
    let tools = mcp_resp["tools"].as_array().unwrap();
    assert!(tools.len() >= 20, "expected >= 20 MCP tools, got {}", tools.len());
    let found_create = tools.iter().any(|t| {
        t["name"] == json!("testx_execution_create")
            && t["annotations"]["readOnlyHint"] == json!(false)
            && t["annotations"]["destructiveHint"] == json!(false)
    });
    let found_delete = tools.iter().any(|t| {
        t["name"] == json!("testx_project_delete")
            && t["annotations"]["destructiveHint"] == json!(true)
    });
    assert!(found_create && found_delete);
}

#[tokio::test]
async fn test_command_bus_rbac_inheritance_and_live_revocation() {
    let (ts, rbac_svc, _) = setup_command_bus_server(true, true).await;

    // 1. 游客只读模式：只能看到 read 命令，禁止执行写命令（401）
    let resp = ts.req(Method::GET, "/api/v1/commands", None, None).await;
    assert_eq!(resp.status().as_u16(), 200);
    let guest_cat: Value = resp.json().await.unwrap();
    let guest_items = guest_cat["items"].as_array().unwrap();
    assert!(!guest_items.is_empty());
    for item in guest_items {
        assert_eq!(item["mode"], json!("read"), "guest saw write cmd: {item}");
    }

    let resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/project.list/execute",
            None,
            Some(&json!({"payload": {}})),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);

    let resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/project.create/execute",
            None,
            Some(&json!({"payload": {"name": "hack", "framework_name": "pytest"}})),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 401);

    // 2. 创建仅拥有「新建任务」权限的自定义角色与用户，验证精确继承与实时撤权
    let role = rbac_svc
        .create_role("ci_bot", "CI 触发机器人", "仅允许查询项目与创建任务")
        .await
        .unwrap();
    rbac_svc
        .set_role_permissions(
            &role.id,
            &[],
            &[
                "GET /api/v1/projects".to_string(),
                "POST /api/v1/tasks".to_string(),
            ],
        )
        .await
        .unwrap();
    rbac_svc
        .create_user(CreateUserInput {
            username: "cibot".to_string(),
            password: "password123".to_string(),
            is_active: true,
            role_ids: vec![role.id.clone()],
            ..Default::default()
        })
        .await
        .unwrap();

    let bot_token = ts.login("cibot", "password123").await;
    let resp = ts
        .req(Method::GET, "/api/v1/commands", Some(&bot_token), None)
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let bot_cat: Value = resp.json().await.unwrap();
    let ids: HashSet<String> = bot_cat["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|it| it["id"].as_str().map(String::from))
        .collect();
    assert!(ids.contains("project.list"));
    assert!(ids.contains("execution.create"));
    assert!(!ids.contains("project.delete"));

    // 未授权命令必须返回 403
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/project.delete/execute",
            Some(&bot_token),
            Some(&json!({"payload": {"project_id": "any"}})),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 403);

    // 撤回 POST /api/v1/tasks 后，CommandBus 立即拒绝 execution.create（无需重新登录）
    rbac_svc
        .set_role_permissions(&role.id, &[], &["GET /api/v1/projects".to_string()])
        .await
        .unwrap();
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/execution.create/draft",
            Some(&bot_token),
            Some(&json!({"values": {}})),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 403);
}
