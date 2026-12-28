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
    assert!(
        tools.len() >= 20,
        "expected >= 20 MCP tools, got {}",
        tools.len()
    );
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

#[tokio::test]
async fn test_http_retry_modes_and_strict_machine_options() {
    let (ts, _, fw_svc) = setup_command_bus_server(true, true).await;
    let admin_token = ts.login("admin", "admin123").await;

    fw_svc
        .register(domain::Framework {
            name: "bare-http".to_string(),
            display_name: "Bare HTTP".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: false,
                case_retry: false,
                ..Default::default()
            },
            execution_spec: domain::ExecutionSpec {
                commands: domain::StageCommands {
                    run: domain::OSCommandSet {
                        default: "echo run-bare".to_string(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        })
        .await
        .unwrap();

    // 注册两台测试机：m-unbound 不绑定项目，m-bound 绑定到新建项目
    for code in ["m-unbound", "m-bound"] {
        let resp = ts
            .req(
                Method::POST,
                "/api/v1/agent/machines/register",
                None,
                Some(&json!({
                    "machine_code": code,
                    "agent_instance_id": format!("inst-{code}"),
                    "hostname": code,
                    "os_type": "linux",
                    "arch": "amd64",
                    "advertise_host": "127.0.0.1",
                    "api_port": 18888
                })),
            )
            .await;
        assert_eq!(resp.status().as_u16(), 200);
    }

    // 创建未绑定任何机器的项目
    let proj_resp = ts
        .req(
            Method::POST,
            "/api/v1/projects",
            Some(&admin_token),
            Some(&json!({
                "name": "strict-http-proj",
                "framework_name": "bare-http",
                "machine_codes": []
            })),
        )
        .await;
    assert_eq!(proj_resp.status().as_u16(), 201);
    let proj: Value = proj_resp.json().await.unwrap();
    let proj_id = proj["id"].as_str().unwrap().to_string();

    // 1. execution.create 动态表单对未绑定机器的项目不暴露未配置项目的 m-unbound
    let draft_resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/execution.create/draft",
            Some(&admin_token),
            Some(&json!({"values": {"project_id": proj_id}})),
        )
        .await;
    assert_eq!(draft_resp.status().as_u16(), 200);
    let draft: Value = draft_resp.json().await.unwrap();
    let pref_field = draft["spec"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == "preferred_machine_code")
        .unwrap();
    let pref_opts = pref_field
        .get("options")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    assert!(
        pref_opts
            .iter()
            .all(|o| o["value"].as_str().unwrap_or("") != "m-unbound"),
        "unbound machine must not appear in project machine options: {:?}",
        pref_opts
    );

    // 绑定 m-bound 后，动态表单仅暴露 m-bound（依然不暴露 m-unbound）
    let bind_resp = ts
        .req(
            Method::PUT,
            "/api/v1/machines/m-bound",
            Some(&admin_token),
            Some(&json!({"project_ids": [proj_id]})),
        )
        .await;
    assert_eq!(bind_resp.status().as_u16(), 200);

    let draft_resp2 = ts
        .req(
            Method::POST,
            "/api/v1/commands/execution.create/draft",
            Some(&admin_token),
            Some(&json!({"values": {"project_id": proj_id}})),
        )
        .await;
    assert_eq!(draft_resp2.status().as_u16(), 200);
    let draft2: Value = draft_resp2.json().await.unwrap();
    let pref_opts2 = draft2["spec"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == "preferred_machine_code")
        .unwrap()
        .get("options")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    assert!(pref_opts2.iter().any(|o| o["value"] == "m-bound"));
    assert!(pref_opts2.iter().all(|o| o["value"] != "m-unbound"));

    // 2. 创建裸进程（case_retry=false）任务并通过 HTTP API 执行整任务重跑（{} 与 mode="full"）
    let create_resp = ts
        .req(
            Method::POST,
            "/api/v1/tasks",
            Some(&admin_token),
            Some(&json!({
                "name": "bare-http-task",
                "project_id": proj_id,
                "extra_cli_args": "--smoke"
            })),
        )
        .await;
    assert_eq!(create_resp.status().as_u16(), 201);
    let created: Value = create_resp.json().await.unwrap();
    let task_id = created["id"].as_str().unwrap();

    let retry_full_resp = ts
        .req(
            Method::POST,
            &format!("/api/v1/tasks/{task_id}/retry"),
            Some(&admin_token),
            Some(&json!({})),
        )
        .await;
    assert_eq!(retry_full_resp.status().as_u16(), 201);
    let retried: Value = retry_full_resp.json().await.unwrap();
    assert_eq!(retried["name"], "bare-http-task (重跑)");
    assert_eq!(retried["extra_cli_args"], "--smoke");

    // 裸进程框架调用 mode="failed" 仍返回 403
    let retry_failed_resp = ts
        .req(
            Method::POST,
            &format!("/api/v1/tasks/{task_id}/retry"),
            Some(&admin_token),
            Some(&json!({"mode": "failed"})),
        )
        .await;
    assert_eq!(retry_failed_resp.status().as_u16(), 403);

    // 3. 更新项目时不传 machine_codes，必须保留机器配置侧已绑定的机器池（不误清空 m-bound）
    let upd_proj_resp = ts
        .req(
            Method::PUT,
            &format!("/api/v1/projects/{proj_id}"),
            Some(&admin_token),
            Some(&json!({
                "name": "strict-http-proj-renamed",
                "description": "updated without machine_codes",
                "framework_name": "bare-http",
                "support_distributed": false
            })),
        )
        .await;
    assert_eq!(upd_proj_resp.status().as_u16(), 200);
    let upd_proj: Value = upd_proj_resp.json().await.unwrap();
    assert_eq!(upd_proj["name"], "strict-http-proj-renamed");
    assert_eq!(upd_proj["machine_codes"], json!(["m-bound"]));
}

#[tokio::test]
async fn test_read_commands_pagination_filters_and_compact_projections() {
    let (ts, _, fw_svc) = setup_command_bus_server(true, true).await;
    let admin_token = ts.login("admin", "admin123").await;
    fw_svc.ensure_default_frameworks().await.unwrap();

    // 注册 30 台测试机（包含 windows / linux 与多条心跳历史采样）
    let mut bound_codes = Vec::new();
    for i in 0..30 {
        let code = format!("m-pool-{i:03}");
        if i < 12 {
            bound_codes.push(code.clone());
        }
        let os_type = if i % 2 == 0 { "windows" } else { "linux" };
        let resp = ts
            .req(
                Method::POST,
                "/api/v1/agent/machines/register",
                None,
                Some(&json!({
                    "machine_code": code,
                    "agent_instance_id": format!("inst-{i}"),
                    "hostname": format!("host-{i:03}"),
                    "os_type": os_type,
                    "arch": "amd64",
                    "advertise_host": format!("10.0.0.{}", i + 1),
                    "api_port": 18888,
                    "mac_addresses": [format!("aa:bb:cc:dd:ee:{i:02x}")]
                })),
            )
            .await;
        assert_eq!(resp.status().as_u16(), 200);
        // 写入 5 次心跳，产生 resource_history
        for step in 0..5 {
            let hb = ts
                .req(
                    Method::POST,
                    "/api/v1/agent/machines/heartbeat",
                    None,
                    Some(&json!({
                        "machine_code": code,
                        "agent_instance_id": format!("inst-{i}"),
                        "resources": { "cpu_percent": 10.0 + step as f64, "memory_percent": 40.0 }
                    })),
                )
                .await;
            assert_eq!(hb.status().as_u16(), 200);
        }
    }

    // 创建绑定 12 台机器的项目
    let proj_resp = ts
        .req(
            Method::POST,
            "/api/v1/projects",
            Some(&admin_token),
            Some(&json!({
                "name": "large-pool-proj",
                "framework_name": "pytest",
                "machine_codes": bound_codes
            })),
        )
        .await;
    assert_eq!(proj_resp.status().as_u16(), 201);
    let proj: Value = proj_resp.json().await.unwrap();
    let proj_id = proj["id"].as_str().unwrap().to_string();

    // 1. machine.list 默认分页为 20，带池级 summary，且不包含 resource_history / mac_addresses
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/machine.list/execute",
            Some(&admin_token),
            Some(&json!({ "payload": {} })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let ml: Value = resp.json().await.unwrap();
    assert_eq!(ml["data"]["total"], json!(30));
    assert_eq!(ml["data"]["has_more"], json!(true));
    assert_eq!(ml["data"]["summary"]["total"], json!(30));
    assert_eq!(ml["data"]["summary"]["online"], json!(30));
    let items = ml["data"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 20);
    assert!(items[0].get("resource_history").is_none());
    assert!(items[0].get("mac_addresses").is_none());

    // 2. machine.list 支持 project_id + os_type + 分页过滤
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/machine.list/execute",
            Some(&admin_token),
            Some(&json!({
                "payload": { "project_id": proj_id, "os_type": "linux", "page": 1, "limit": 5 }
            })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let ml_filtered: Value = resp.json().await.unwrap();
    assert_eq!(ml_filtered["data"]["total"], json!(6));
    assert_eq!(ml_filtered["data"]["has_more"], json!(true));
    assert_eq!(ml_filtered["data"]["items"].as_array().unwrap().len(), 5);

    // 3. machine.get 默认仅保留最近 3 条 resource_history，include_history=true 返回全部
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/machine.get/execute",
            Some(&admin_token),
            Some(&json!({ "payload": { "machine_code": "m-pool-000" } })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let mg: Value = resp.json().await.unwrap();
    assert!(mg["data"]["resource_history"].as_array().unwrap().len() <= 3);

    let resp_full = ts
        .req(
            Method::POST,
            "/api/v1/commands/machine.get/execute",
            Some(&admin_token),
            Some(&json!({ "payload": { "machine_code": "m-pool-000", "include_history": true } })),
        )
        .await;
    assert_eq!(resp_full.status().as_u16(), 200);
    let mg_full: Value = resp_full.json().await.unwrap();
    assert_eq!(
        mg_full["data"]["resource_history"]
            .as_array()
            .unwrap()
            .len(),
        5
    );

    // 4. project.list 返回精简投影（machine_count=12，省略超长 machine_codes 与 execution_spec_override）
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/project.list/execute",
            Some(&admin_token),
            Some(&json!({ "payload": { "keyword": "large-pool" } })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let pl: Value = resp.json().await.unwrap();
    assert_eq!(pl["data"]["total"], json!(1));
    assert_eq!(pl["data"]["items"][0]["machine_count"], json!(12));
    assert!(pl["data"]["items"][0].get("machine_codes").is_none());
    assert!(pl["data"]["items"][0]
        .get("execution_spec_override")
        .is_none());

    // 5. execution.get 默认省略长脚本正本，仅返回 has_setup_script 标志；传 include_scripts=true 返回正文
    let task_resp = ts
        .req(
            Method::POST,
            "/api/v1/tasks",
            Some(&admin_token),
            Some(&json!({
                "name": "script-task",
                "project_id": proj_id,
                "setup_script": "echo hello_world_setup"
            })),
        )
        .await;
    assert_eq!(task_resp.status().as_u16(), 201);
    let task_id = task_resp.json::<Value>().await.unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let eg: Value = ts
        .req(
            Method::POST,
            "/api/v1/commands/execution.get/execute",
            Some(&admin_token),
            Some(&json!({ "payload": { "task_id": task_id } })),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(eg["data"]["has_setup_script"], json!(true));
    assert!(eg["data"].get("setup_script").is_none());

    let eg_scripts: Value = ts
        .req(
            Method::POST,
            "/api/v1/commands/execution.get/execute",
            Some(&admin_token),
            Some(&json!({ "payload": { "task_id": task_id, "include_scripts": true } })),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        eg_scripts["data"]["setup_script"],
        json!("echo hello_world_setup")
    );
}

#[tokio::test]
async fn test_machine_glob_grep_and_execution_logs_search() {
    use axum::extract::Query;
    use axum::routing::get;
    use axum::{Json, Router};
    use std::collections::HashMap;
    use tokio::net::TcpListener;

    // 1. 启动本地 Mock PZAgent，验证 machine.file_glob 与 machine.file_grep 命令透传与权限放行
    let agent_router = Router::new()
        .route(
            "/api/v1/agent/files/glob",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                Json(json!({
                    "root": "/workspace",
                    "pattern": q.get("pattern").cloned().unwrap_or_default(),
                    "total_matched": 2,
                    "returned": 2,
                    "scanned_entries": 15,
                    "truncated": false,
                    "entries": [
                        { "name": "pytest.log", "relative_path": "runs/t1/pytest.log", "path": "/workspace/runs/t1/pytest.log", "is_dir": false, "size": 1024 },
                        { "name": "agent.log", "relative_path": "runs/t2/agent.log", "path": "/workspace/runs/t2/agent.log", "is_dir": false, "size": 2048 }
                    ]
                }))
            }),
        )
        .route(
            "/api/v1/agent/files/grep",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                Json(json!({
                    "root": "/workspace/runs",
                    "pattern": q.get("pattern").cloned().unwrap_or_default(),
                    "is_regex": q.get("is_regex").map(|s| s == "true").unwrap_or(false),
                    "files_scanned": 2,
                    "files_matched": 1,
                    "files_skipped_binary": 0,
                    "files_skipped_large": 0,
                    "total_matches": 1,
                    "returned_matches": 1,
                    "truncated": false,
                    "matches": [
                        {
                            "path": "/workspace/runs/t1/pytest.log",
                            "relative_path": "t1/pytest.log",
                            "line": 42,
                            "text": "[ERROR] TimeoutError connecting to target"
                        }
                    ]
                }))
            }),
        );
    let agent_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let agent_port = agent_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(agent_listener, agent_router).await;
    });

    // 2. 启动带可访问 repo 的 CommandBus 服务器
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let rbac_svc = Arc::new(RBACService::new(Arc::clone(&repo)).await.unwrap());
    let auth_svc = Arc::new(AuthService::new(
        true,
        "admin",
        "admin123",
        "cmdbus-search-secret",
    ));
    auth_svc.set_rbac(Arc::clone(&rbac_svc));
    let bridge_svc = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let router = build_router(Dependencies {
        frameworks: Some(Arc::clone(&fw_svc)),
        bridge: Some(bridge_svc),
        tokens: Some(tokens),
        auth: Some(auth_svc),
        rbac: Some(Arc::clone(&rbac_svc)),
        ..Default::default()
    })
    .await;
    let ts = common::TestServer::spawn(router).await;
    let admin_token = ts.login("admin", "admin123").await;

    // 注册指向 mock agent 的机器
    let hb = ts
        .req(
            Method::POST,
            "/api/v1/agent/machines/register",
            None,
            Some(&json!({
                "machine_code": "m-search-01",
                "agent_instance_id": "inst-search-01",
                "hostname": "search-host",
                "os_type": "linux",
                "arch": "amd64",
                "advertise_host": "127.0.0.1",
                "api_port": agent_port
            })),
        )
        .await;
    assert_eq!(hb.status().as_u16(), 200);

    // 验证 capability search 能检索到 machine.file_glob 与 machine.file_grep
    let catalog: Value = ts
        .req(
            Method::GET,
            "/api/v1/commands?domain=machine&mode=read",
            Some(&admin_token),
            None,
        )
        .await
        .json()
        .await
        .unwrap();
    let ids: HashSet<String> = catalog["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|it| it["id"].as_str().map(str::to_string))
        .collect();
    assert!(
        ids.contains("machine.file_glob"),
        "missing machine.file_glob in {ids:?}"
    );
    assert!(
        ids.contains("machine.file_grep"),
        "missing machine.file_grep in {ids:?}"
    );

    // 执行 machine.file_glob
    let glob_resp: Value = ts
        .req(
            Method::POST,
            "/api/v1/commands/machine.file_glob/execute",
            Some(&admin_token),
            Some(&json!({
                "payload": { "machine_code": "m-search-01", "pattern": "**/*.log" }
            })),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(glob_resp["data"]["pattern"], json!("**/*.log"));
    assert_eq!(glob_resp["data"]["total_matched"], json!(2));

    // 执行 machine.file_grep
    let grep_resp: Value = ts
        .req(
            Method::POST,
            "/api/v1/commands/machine.file_grep/execute",
            Some(&admin_token),
            Some(&json!({
                "payload": { "machine_code": "m-search-01", "path": "runs", "pattern": "TimeoutError", "is_regex": true }
            })),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(grep_resp["data"]["is_regex"], json!(true));
    assert_eq!(grep_resp["data"]["total_matches"], json!(1));
    assert_eq!(grep_resp["data"]["matches"][0]["line"], json!(42));

    // 3. 验证 execution.logs 支持关键词字面量与正则检索（含 context_lines）
    fw_svc
        .register(domain::Framework {
            name: "pytest".into(),
            display_name: "Pytest".into(),
            is_active: true,
            execution_spec: domain::ExecutionSpec {
                shell: "auto".into(),
                commands: domain::StageCommands {
                    run: domain::OSCommandSet {
                        default: "pytest".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        })
        .await
        .unwrap();
    let proj: Value = ts
        .req(
            Method::POST,
            "/api/v1/projects",
            Some(&admin_token),
            Some(&json!({ "name": "log-search-proj", "framework_name": "pytest" })),
        )
        .await
        .json()
        .await
        .unwrap();
    let task: Value = ts
        .req(
            Method::POST,
            "/api/v1/tasks",
            Some(&admin_token),
            Some(&json!({ "name": "log-search-task", "project_id": proj["id"] })),
        )
        .await
        .json()
        .await
        .unwrap();
    let task_id = task["id"].as_str().unwrap().to_string();

    repo.append_log_batch(domain::LogBatch {
        task_id: task_id.clone(),
        execution_id: "exec-1".into(),
        machine_code: "m-search-01".into(),
        items: vec![domain::LogItem {
            sequence: 1,
            stream: "stdout".into(),
            content: "boot ok\n[ERROR] TimeoutError on step 2\nretry scheduled\nall done\n".into(),
            timestamp: chrono::Utc::now(),
        }],
        ..Default::default()
    })
    .await
    .unwrap();
    repo.append_log_batch(domain::LogBatch {
        task_id: task_id.clone(),
        execution_id: "exec-1".into(),
        machine_code: "m-search-02".into(),
        items: vec![domain::LogItem {
            sequence: 2,
            stream: "stderr".into(),
            content: "worker start\nOOMKilled container exit 137\n".into(),
            timestamp: chrono::Utc::now(),
        }],
        ..Default::default()
    })
    .await
    .unwrap();

    // 字面量搜索 [ERROR] + 上下文
    let log_lit: Value = ts
        .req(
            Method::POST,
            "/api/v1/commands/execution.logs/execute",
            Some(&admin_token),
            Some(&json!({
                "payload": { "task_id": task_id, "keyword": "[ERROR]", "context_lines": 1 }
            })),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(log_lit["data"]["total_matches"], json!(1));
    assert_eq!(
        log_lit["data"]["matches"][0]["machine_code"],
        json!("m-search-01")
    );
    assert_eq!(
        log_lit["data"]["matches"][0]["before"][0]["text"],
        json!("boot ok")
    );
    assert_eq!(
        log_lit["data"]["matches"][0]["after"][0]["text"],
        json!("retry scheduled")
    );

    // 正则跨机器搜索 TimeoutError|OOMKilled
    let log_re: Value = ts
        .req(
            Method::POST,
            "/api/v1/commands/execution.logs/execute",
            Some(&admin_token),
            Some(&json!({
                "payload": { "task_id": task_id, "keyword": "TimeoutError|OOMKilled", "is_regex": true, "context_lines": 0 }
            })),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(log_re["data"]["total_matches"], json!(2));
    assert_eq!(log_re["data"]["returned_matches"], json!(2));
}

#[tokio::test]
async fn test_execute_write_command_enforces_form_validation_and_audits() {
    let (ts, _, fw_svc) = setup_command_bus_server(true, true).await;
    let admin_token = ts.login("admin", "admin123").await;
    fw_svc.ensure_default_frameworks().await.unwrap();

    // 注册一台测试机与一个项目
    let reg = ts
        .req(
            Method::POST,
            "/api/v1/agent/machines/register",
            None,
            Some(&json!({
                "machine_code": "m-audit-01",
                "agent_instance_id": "inst-audit-01",
                "hostname": "audit-host",
                "os_type": "linux",
                "arch": "amd64",
                "advertise_host": "127.0.0.1",
                "api_port": 18999
            })),
        )
        .await;
    assert_eq!(reg.status().as_u16(), 200);

    let proj: Value = ts
        .req(
            Method::POST,
            "/api/v1/projects",
            Some(&admin_token),
            Some(&json!({ "name": "audit-proj", "framework_name": "pytest" })),
        )
        .await
        .json()
        .await
        .unwrap();
    let proj_id = proj["id"].as_str().unwrap().to_string();

    // 1. /execute 直执行写命令传入未知字段必须被表单校验拦截（422），并落库 failed 审计
    let bad_resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/machine.update/execute",
            Some(&admin_token),
            Some(&json!({
                "payload": {
                    "machine_code": "m-audit-01",
                    "unknown_field_xyz": "boom"
                }
            })),
        )
        .await;
    assert_eq!(bad_resp.status().as_u16(), 422);

    // 2. /execute 直执行写命令携带合法字段（含 hci_name_locked 与 project_ids）成功，返回完整 Machine 并落库 confirmed 审计
    let ok_resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/machine.update/execute",
            Some(&admin_token),
            Some(&json!({
                "payload": {
                    "machine_code": "m-audit-01",
                    "name": "审计测试机",
                    "hci_name_locked": true,
                    "project_ids": [proj_id]
                }
            })),
        )
        .await;
    assert_eq!(ok_resp.status().as_u16(), 200);
    let ok_json: Value = ok_resp.json().await.unwrap();
    assert_eq!(ok_json["data"]["name"], json!("审计测试机"));
    assert_eq!(ok_json["data"]["hci_name_locked"], json!(true));
    assert_eq!(ok_json["data"]["project_ids"], json!([proj_id]));

    // 3. 查询审计表验证两条直执行写记录（failed + confirmed）均已落库（带 direct=true 标记）
    let audits: Value = ts
        .req(
            Method::GET,
            "/api/v1/commands/actions?limit=20",
            Some(&admin_token),
            None,
        )
        .await
        .json()
        .await
        .unwrap();
    let items = audits["items"].as_array().unwrap();
    assert!(
        items.iter().any(|a| a["command_id"] == "machine.update"
            && a["status"] == "failed"
            && a["request_data"]["direct"] == json!(true)),
        "expected failed direct audit record for rejected /execute write, got: {items:?}"
    );
    assert!(
        items.iter().any(|a| a["command_id"] == "machine.update"
            && a["status"] == "confirmed"
            && a["request_data"]["direct"] == json!(true)),
        "expected confirmed direct audit record for succeeded /execute write, got: {items:?}"
    );

    // 4. Bypass 经 /submit 携带 X-AI-Session-Id 执行写命令时仍落库审计，但 approval_only=true 会过滤直执行记录、仅保留审批草稿
    let submit_bypass = ts
        .client
        .post(format!(
            "{}/api/v1/commands/machine.update/submit",
            ts.base_url
        ))
        .bearer_auth(&admin_token)
        .header("X-AI-Session-Id", "sess-bypass-filter")
        .json(&json!({
            "values": {
                "machine_code": "m-audit-01",
                "description": "bypass-direct-edit"
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(submit_bypass.status().as_u16(), 200);

    let draft_review = ts
        .req(
            Method::POST,
            "/api/v1/commands/actions/draft",
            Some(&admin_token),
            Some(&json!({
                "session_id": "sess-bypass-filter",
                "command_id": "machine.update",
                "values": {
                    "machine_code": "m-audit-01",
                    "description": "review-draft-edit"
                }
            })),
        )
        .await;
    assert_eq!(draft_review.status().as_u16(), 200);
    let draft_json: Value = draft_review.json().await.unwrap();
    let draft_id = draft_json["audit"]["id"].as_str().unwrap().to_string();

    let all_sess_audits: Value = ts
        .req(
            Method::GET,
            "/api/v1/commands/actions?session_id=sess-bypass-filter&limit=20",
            Some(&admin_token),
            None,
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        all_sess_audits["items"].as_array().unwrap().len(),
        2,
        "full audit query must retain both Bypass direct submit and Request Review draft"
    );

    let approval_only_audits: Value = ts
        .req(
            Method::GET,
            "/api/v1/commands/actions?session_id=sess-bypass-filter&approval_only=true&limit=20",
            Some(&admin_token),
            None,
        )
        .await
        .json()
        .await
        .unwrap();
    let approval_items = approval_only_audits["items"].as_array().unwrap();
    assert_eq!(
        approval_items.len(),
        1,
        "approval_only=true must exclude Bypass direct-execution audit rows, got: {approval_items:?}"
    );
    assert_eq!(approval_items[0]["id"], json!(draft_id));
}
