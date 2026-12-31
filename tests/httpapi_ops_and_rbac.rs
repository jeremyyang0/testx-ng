mod common;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::post;
use axum::Router;
use chrono::{TimeZone, Utc};
use reqwest::Method;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tempfile::tempdir;
use tokio::sync::mpsc;

use testx::domain;
use testx::httpapi::{build_router, Dependencies};
use testx::service::{
    inject_credentials_into_repo_url, match_cron5, AnalyticsService, AuthService, BridgeService,
    CreateTaskInput, CredentialService, FinishInput, FrameworkService, LocalReportStorage,
    NotifierService, OpenRunService, RBACService, ReportStorage, TemplateService, TokenService,
};
use testx::store::memory::MemoryStore;
use testx::store::Store;

#[tokio::test]
async fn test_ops_and_security_full_suite() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let auth_svc = Arc::new(AuthService::new(
        true,
        "admin",
        "secret-pass",
        "jwt-test-secret",
    ));
    let cred_svc = Arc::new(CredentialService::new(
        Arc::clone(&repo),
        "aes-master-secret",
    ));
    let notifier = Arc::new(NotifierService::new(
        Arc::clone(&repo),
        "http://testx.local",
    ));
    let report_dir = tempdir().unwrap();
    let shard_dir = tempdir().unwrap();
    let reports: Arc<dyn ReportStorage> = Arc::new(LocalReportStorage::new(
        report_dir.path().to_string_lossy().as_ref(),
        shard_dir.path().to_string_lossy().as_ref(),
        "",
    ));

    let open_runs = Arc::new(OpenRunService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    open_runs.set_notifier(Arc::clone(&notifier));
    open_runs.set_report_storage(Arc::clone(&reports));

    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    bridge.set_notifier(Arc::clone(&notifier));
    let templates = Arc::new(TemplateService::new(Arc::clone(&repo), Arc::clone(&bridge)));

    let router = build_router(Dependencies {
        frameworks: Some(Arc::clone(&fw_svc)),
        bridge: Some(Arc::clone(&bridge)),
        open_runs: Some(Arc::clone(&open_runs)),
        tokens: Some(Arc::clone(&tokens)),
        auth: Some(auth_svc),
        credentials: Some(Arc::clone(&cred_svc)),
        notifier: Some(Arc::clone(&notifier)),
        templates: Some(Arc::clone(&templates)),
        reports: Some(Arc::clone(&reports)),
        ..Default::default()
    })
    .await;
    let ts = common::TestServer::spawn(router).await;

    // 1. JWT Auth 守卫验证：/healthz 200，未认证管理面 401
    let resp = ts.req(Method::GET, "/healthz", None, None).await;
    assert_eq!(resp.status().as_u16(), 200);
    let resp = ts.req(Method::GET, "/api/v1/projects", None, None).await;
    assert_eq!(resp.status().as_u16(), 401);

    let token = ts.login("admin", "secret-pass").await;

    // 2. 创建加密 Git 凭据，验证响应永不回传明文，且服务端可正确解密注入
    let cred_resp = ts
        .req(
            Method::POST,
            "/api/v1/git-credentials",
            Some(&token),
            Some(&json!({
                "name": "internal-gitlab",
                "host_pattern": "git.internal",
                "auth_type": "token",
                "username": "ci-bot",
                "secret": "glpat-super-secret-123"
            })),
        )
        .await;
    assert_eq!(cred_resp.status().as_u16(), 201);
    let raw_cred = cred_resp.text().await.unwrap();
    assert!(
        !raw_cred.contains("glpat-super-secret-123"),
        "git credential plaintext secret leaked in HTTP response!"
    );
    let saved_cred: domain::GitCredential = serde_json::from_str(&raw_cred).unwrap();
    assert!(saved_cred.has_secret);

    fw_svc
        .register(domain::Framework {
            name: "pytest".to_string(),
            display_name: "Pytest".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
                report_link: true,
                ..Default::default()
            },
            execution_spec: domain::ExecutionSpec {
                commands: domain::StageCommands {
                    run: domain::OSCommandSet {
                        default: "pytest".to_string(),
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

    let proj = bridge
        .create_project(domain::Project {
            name: "demo-proj".to_string(),
            repository: "http://git.internal/qa/demo.git".to_string(),
            framework_name: "pytest".to_string(),
            git_credential_id: saved_cred.id.clone(),
            ..Default::default()
        })
        .await
        .unwrap();

    let (user, sec) = cred_svc
        .resolve_for_project(&proj)
        .await
        .expect("resolve_for_project");
    assert_eq!(user, "ci-bot");
    assert_eq!(sec, "glpat-super-secret-123");
    let injected = inject_credentials_into_repo_url(&proj.repository, &user, &sec);
    assert_eq!(
        injected,
        "http://ci-bot:glpat-super-secret-123@git.internal/qa/demo.git"
    );

    // 3. 模板 CRUD + 5 段 Cron 匹配与 TickCron 自动触发
    let matched = match_cron5(
        "*/15 2 * * 1-5",
        Utc.with_ymd_and_hms(2026, 12, 9, 2, 30, 0).unwrap(),
    )
    .expect("match_cron5");
    assert!(matched);

    let tpl_resp = ts
        .req(
            Method::POST,
            "/api/v1/templates",
            Some(&token),
            Some(&json!({
                "name": "nightly-smoke",
                "project_id": proj.id,
                "branch": "main",
                "parallelism": 1,
                "cron_expr": "30 2 * * *",
                "cron_enabled": true
            })),
        )
        .await;
    assert_eq!(tpl_resp.status().as_u16(), 201);
    let _tpl: domain::TaskTemplate = tpl_resp.json().await.unwrap();

    assert_eq!(
        templates
            .tick_cron(Utc.with_ymd_and_hms(2026, 12, 9, 2, 30, 5).unwrap())
            .await,
        1
    );
    assert_eq!(
        templates
            .tick_cron(Utc.with_ymd_and_hms(2026, 12, 9, 2, 30, 40).unwrap())
            .await,
        0
    );

    // 4. 终态 Webhook 通知 + 托管 HTML 报告 ZIP 上传与 `/reports/{task_id}/index.html` 在线访问
    let (tx, mut rx) = mpsc::channel::<String>(4);
    let hook_router = Router::new()
        .route(
            "/hook",
            post(
                |State(tx): State<mpsc::Sender<String>>, headers: HeaderMap, body: Bytes| async move {
                    let sig = headers
                        .get("X-TestX-Signature")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default();
                    let _ = tx
                        .send(format!("{sig}|{}", String::from_utf8_lossy(&body)))
                        .await;
                    StatusCode::OK
                },
            ),
        )
        .with_state(tx);
    let hook_srv = common::TestServer::spawn(hook_router).await;

    notifier
        .create(domain::NotificationWebhook {
            name: "qa-hook".to_string(),
            channel: "webhook".to_string(),
            url: format!("{}/hook", hook_srv.base_url),
            secret: "hook-secret".to_string(),
            events: vec!["completed".to_string(), "failed".to_string()],
            is_active: true,
            ..Default::default()
        })
        .await
        .unwrap();

    let task = bridge
        .create_task(CreateTaskInput {
            name: "report-e2e".to_string(),
            project_id: proj.id.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    let (raw_tok, _) = tokens
        .issue(
            &task.id,
            "alloc-1",
            "m-1",
            "standalone",
            Duration::from_secs(3600),
        )
        .await
        .unwrap();

    let zip_bytes = common::build_test_zip(&[
        (
            "index.html",
            "<html><body><h1>Hosted Allure Report</h1></body></html>",
        ),
        ("../escape.txt", "must-be-ignored"),
    ]);
    let up_resp = ts
        .client
        .post(format!(
            "{}/api/v1/open/runs/{}/report",
            ts.base_url, task.id
        ))
        .header("Authorization", format!("Bearer {raw_tok}"))
        .body(zip_bytes)
        .send()
        .await
        .unwrap();
    assert_eq!(up_resp.status().as_u16(), 201);
    let up_out: Value = up_resp.json().await.unwrap();
    assert_eq!(up_out["file_count"], json!(1));
    assert!(up_out["result_url"]
        .as_str()
        .unwrap_or_default()
        .ends_with(&format!("/reports/{}/index.html", task.id)));

    // 静态报告可直接在线访问（无需登录 JWT）
    let html_resp = ts
        .req(
            Method::GET,
            &format!("/reports/{}/index.html", task.id),
            None,
            None,
        )
        .await;
    assert_eq!(html_resp.status().as_u16(), 200);
    let html_body = html_resp.text().await.unwrap();
    assert!(html_body.contains("Hosted Allure Report"));

    // /finish 触发终态通知
    open_runs
        .finish_run(
            &domain::RunToken {
                task_id: task.id.clone(),
                role: "standalone".to_string(),
                ..Default::default()
            },
            FinishInput {
                status: "completed".to_string(),
                summary: "all green".to_string(),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    let msg = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .expect("timed out waiting for terminal webhook notification")
        .expect("webhook channel closed");
    assert!(msg.starts_with("sha256="), "unexpected webhook sig: {msg}");
    assert!(msg.contains("report-e2e"), "unexpected webhook body: {msg}");

    // 5. PZAgent 运维反向代理验证（维护开关 + NDJSON 流式调试）
    let mock_agent_router = Router::new()
        .route(
            "/api/v1/agent/maintenance",
            post(|| async {
                (
                    [(header::CONTENT_TYPE, "application/json")],
                    r#"{"maintenance":true,"reason":"ops","active_operations":0}"#,
                )
                    .into_response()
            }),
        )
        .route(
            "/api/v1/agent/debug/commands",
            post(|| async {
                (
                    [(header::CONTENT_TYPE, "application/x-ndjson")],
                    "{\"type\":\"stdout\",\"data\":\"proxy-stream-ok\\n\"}\n{\"type\":\"done\",\"timed_out\":false}\n",
                )
                    .into_response()
            }),
        );
    let mock_agent = common::TestServer::spawn(mock_agent_router).await;

    bridge
        .register_machine(domain::Machine {
            machine_code: "m-proxy-1".to_string(),
            agent_instance_id: "inst-proxy-1".to_string(),
            hostname: "win7-node".to_string(),
            os_type: "Win7".to_string(),
            arch: "x86_64".to_string(),
            advertise_host: mock_agent.host.clone(),
            api_port: mock_agent.port as i32,
            screen_available: true,
            ..Default::default()
        })
        .await
        .unwrap();

    let maint_resp = ts
        .req(
            Method::POST,
            "/api/v1/machines/m-proxy-1/maintenance",
            Some(&token),
            Some(&json!({"enabled": true, "reason": "ops"})),
        )
        .await;
    assert_eq!(maint_resp.status().as_u16(), 200);
    let m_after = bridge.get_machine("m-proxy-1").await.unwrap();
    assert_eq!(m_after.execution_status, "maintenance");

    let dbg_resp = ts
        .req(
            Method::POST,
            "/api/v1/machines/m-proxy-1/debug/commands",
            Some(&token),
            Some(&json!({"command": "echo ok"})),
        )
        .await;
    assert_eq!(dbg_resp.status().as_u16(), 200);
    let dbg_raw = dbg_resp.text().await.unwrap();
    assert!(dbg_raw.contains("proxy-stream-ok"));
}

#[tokio::test]
async fn test_rbac_casbin_full_workflow() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let rbac_svc = Arc::new(RBACService::new(Arc::clone(&repo)).await.unwrap());
    let auth_svc = Arc::new(AuthService::new(
        true,
        "admin",
        "admin123",
        "rbac-jwt-secret",
    ));
    auth_svc.set_rbac(Arc::clone(&rbac_svc));
    auth_svc.set_guest_read_enabled(true);

    let cred_svc = Arc::new(CredentialService::new(
        Arc::clone(&repo),
        "aes-master-secret",
    ));
    let notifier = Arc::new(NotifierService::new(
        Arc::clone(&repo),
        "http://testx.local",
    ));
    let open_runs = Arc::new(OpenRunService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let templates = Arc::new(TemplateService::new(Arc::clone(&repo), Arc::clone(&bridge)));
    let analytics = Arc::new(AnalyticsService::new(Arc::clone(&repo)));

    let router = build_router(Dependencies {
        frameworks: Some(fw_svc),
        bridge: Some(bridge),
        open_runs: Some(open_runs),
        tokens: Some(tokens),
        auth: Some(auth_svc),
        rbac: Some(rbac_svc),
        credentials: Some(cred_svc),
        notifier: Some(notifier),
        templates: Some(templates),
        analytics: Some(analytics),
        ..Default::default()
    })
    .await;
    let ts = common::TestServer::spawn(router).await;

    // 1. 游客只读模式
    assert_eq!(
        ts.req(Method::GET, "/api/v1/projects", None, None)
            .await
            .status()
            .as_u16(),
        200
    );
    assert_eq!(
        ts.req(Method::GET, "/api/v1/analytics/overview", None, None)
            .await
            .status()
            .as_u16(),
        200
    );
    assert_eq!(
        ts.req(
            Method::POST,
            "/api/v1/projects",
            None,
            Some(&json!({"name": "p1", "framework_name": "shell"})),
        )
        .await
        .status()
        .as_u16(),
        401
    );
    assert_eq!(
        ts.req(Method::GET, "/api/v1/rbac/users", None, None)
            .await
            .status()
            .as_u16(),
        401
    );
    assert_eq!(
        ts.req(Method::GET, "/api/v1/git-credentials", None, None)
            .await
            .status()
            .as_u16(),
        401
    );

    let guest_me: Value = ts
        .req(Method::GET, "/api/v1/auth/me", None, None)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(guest_me["guest"], json!(true));
    let menus = guest_me["menus"].as_array().unwrap();
    let perms = guest_me["permissions"].as_array().unwrap();
    assert!(!menus.is_empty() && !perms.is_empty());
    for m in menus {
        assert!(!m.as_str().unwrap_or_default().starts_with("/system/"));
    }

    // 2. 超级管理员登录、检查自动同步的 API 目录与内置角色
    let admin_tok = ts.login("admin", "admin123").await;
    let apis_body: Value = ts
        .req(Method::GET, "/api/v1/rbac/apis", Some(&admin_tok), None)
        .await
        .json()
        .await
        .unwrap();
    assert!(
        apis_body["items"].as_array().unwrap().len() >= 25,
        "expected >= 25 auto-discovered APIs"
    );

    let roles_body: Value = ts
        .req(Method::GET, "/api/v1/rbac/roles", Some(&admin_tok), None)
        .await
        .json()
        .await
        .unwrap();
    let roles = roles_body["items"].as_array().unwrap();
    let viewer_role_id = roles.iter().find(|r| r["code"] == json!("viewer")).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let admin_role_id = roles.iter().find(|r| r["code"] == json!("admin")).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    // 内置角色不允许删除
    assert_eq!(
        ts.req(
            Method::DELETE,
            &format!("/api/v1/rbac/roles/{admin_role_id}"),
            Some(&admin_tok),
            None,
        )
        .await
        .status()
        .as_u16(),
        400
    );

    // 3. 创建自定义角色 project_editor
    let custom_role_resp = ts
        .req(
            Method::POST,
            "/api/v1/rbac/roles",
            Some(&admin_tok),
            Some(&json!({
                "code": "project_editor",
                "name": "项目维护员",
                "description": "仅可维护项目"
            })),
        )
        .await;
    assert_eq!(custom_role_resp.status().as_u16(), 201);
    let custom_role: domain::Role = custom_role_resp.json().await.unwrap();

    let perm_resp = ts
        .req(
            Method::PUT,
            &format!("/api/v1/rbac/roles/{}/permissions", custom_role.id),
            Some(&admin_tok),
            Some(&json!({
                "menu_keys": ["/project/management"],
                "api_keys": [
                    "GET /api/v1/projects",
                    "POST /api/v1/projects",
                    "PUT /api/v1/projects/{id}"
                ]
            })),
        )
        .await;
    assert_eq!(perm_resp.status().as_u16(), 200);

    // 4. 创建普通用户 alice 并绑定双角色（viewer + project_editor）
    let create_user_resp = ts
        .req(
            Method::POST,
            "/api/v1/rbac/users",
            Some(&admin_tok),
            Some(&json!({
                "username": "alice",
                "display_name": "测试工程师 Alice",
                "email": "alice@testx.local",
                "password": "password123",
                "is_active": true,
                "is_superuser": false,
                "role_ids": [viewer_role_id, custom_role.id]
            })),
        )
        .await;
    assert_eq!(create_user_resp.status().as_u16(), 201);
    let alice: domain::User = create_user_resp.json().await.unwrap();
    let alice_tok = ts.login("alice", "password123").await;

    assert_eq!(
        ts.req(Method::GET, "/api/v1/tasks", Some(&alice_tok), None)
            .await
            .status()
            .as_u16(),
        200
    );
    assert_eq!(
        ts.req(Method::GET, "/api/v1/rbac/users", Some(&alice_tok), None)
            .await
            .status()
            .as_u16(),
        403
    );
    assert_eq!(
        ts.req(
            Method::GET,
            "/api/v1/git-credentials",
            Some(&alice_tok),
            None
        )
        .await
        .status()
        .as_u16(),
        403
    );

    // 先由超管创建一个框架供项目绑定
    assert_eq!(
        ts.req(
            Method::POST,
            "/api/v1/frameworks",
            Some(&admin_tok),
            Some(&json!({
                "name": "shell",
                "display_name": "Shell",
                "is_active": true,
                "capabilities": {"case_results": true},
                "execution_spec": {"commands": {"run": {"default": "echo ok"}}}
            })),
        )
        .await
        .status()
        .as_u16(),
        201
    );

    let create_proj_resp = ts
        .req(
            Method::POST,
            "/api/v1/projects",
            Some(&alice_tok),
            Some(&json!({"name": "rbac-proj", "framework_name": "shell"})),
        )
        .await;
    assert_eq!(create_proj_resp.status().as_u16(), 201);
    let proj: domain::Project = create_proj_resp.json().await.unwrap();

    // keyMatch3 匹配 /api/v1/projects/{id} -> 200
    assert_eq!(
        ts.req(
            Method::PUT,
            &format!("/api/v1/projects/{}", proj.id),
            Some(&alice_tok),
            Some(&json!({"name": "rbac-proj-v2", "framework_name": "shell"})),
        )
        .await
        .status()
        .as_u16(),
        200
    );
    // 未授权 DELETE -> 403
    assert_eq!(
        ts.req(
            Method::DELETE,
            &format!("/api/v1/projects/{}", proj.id),
            Some(&alice_tok),
            None,
        )
        .await
        .status()
        .as_u16(),
        403
    );

    // 5. 动态回收 project_editor 的 PUT 权限 -> Casbin 即时生效返回 403
    assert_eq!(
        ts.req(
            Method::PUT,
            &format!("/api/v1/rbac/roles/{}/permissions", custom_role.id),
            Some(&admin_tok),
            Some(&json!({
                "menu_keys": ["/project/management"],
                "api_keys": ["GET /api/v1/projects"]
            })),
        )
        .await
        .status()
        .as_u16(),
        200
    );
    assert_eq!(
        ts.req(
            Method::PUT,
            &format!("/api/v1/projects/{}", proj.id),
            Some(&alice_tok),
            Some(&json!({"name": "rbac-proj-v3", "framework_name": "shell"})),
        )
        .await
        .status()
        .as_u16(),
        403
    );

    // 6. 自助修改密码 + 禁用账号后旧 Token 立即失效（401）
    assert_eq!(
        ts.req(
            Method::PUT,
            "/api/v1/auth/password",
            Some(&alice_tok),
            Some(&json!({"old_password": "password123", "new_password": "newpass456"})),
        )
        .await
        .status()
        .as_u16(),
        200
    );
    let alice_new_tok = ts.login("alice", "newpass456").await;

    assert_eq!(
        ts.req(
            Method::PUT,
            &format!("/api/v1/rbac/users/{}", alice.id),
            Some(&admin_tok),
            Some(&json!({
                "display_name": "测试工程师 Alice",
                "email": "alice@testx.local",
                "is_active": false,
                "is_superuser": false,
                "role_ids": [viewer_role_id]
            })),
        )
        .await
        .status()
        .as_u16(),
        200
    );
    assert_eq!(
        ts.req(Method::GET, "/api/v1/tasks", Some(&alice_new_tok), None)
            .await
            .status()
            .as_u16(),
        401
    );

    // 7. 最后一个启用的超级管理员禁止自我降权或删除
    let users_body: Value = ts
        .req(Method::GET, "/api/v1/rbac/users", Some(&admin_tok), None)
        .await
        .json()
        .await
        .unwrap();
    let admin_id = users_body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == json!("admin"))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        ts.req(
            Method::DELETE,
            &format!("/api/v1/rbac/users/{admin_id}"),
            Some(&admin_tok),
            None,
        )
        .await
        .status()
        .as_u16(),
        400
    );
}

#[tokio::test]
async fn test_offline_docs_and_bundled_scalar_assets() {
    let auth_svc = Arc::new(AuthService::new(
        true,
        "admin",
        "secret-pass",
        "jwt-docs-secret",
    ));
    let router = build_router(Dependencies {
        auth: Some(auth_svc),
        ..Default::default()
    })
    .await;
    let ts = common::TestServer::spawn(router).await;

    // 1. /docs 在开启强鉴权时也无需登录，且不依赖任何外部 CDN
    let docs_resp = ts.req(Method::GET, "/docs", None, None).await;
    assert_eq!(docs_resp.status().as_u16(), 200);
    let html = docs_resp.text().await.unwrap();
    let vt_guard_pos = html
        .find("startViewTransition")
        .expect("docs HTML must disable document.startViewTransition to avoid Chromium 111-119 dialog close crash");
    let polyfill_pos = html
        .find("URL.canParse")
        .expect("docs HTML must include URL.canParse polyfill for older intranet browsers");
    let scalar_script_pos = html
        .find(r#"<script src="/docs/scalar.js"></script>"#)
        .expect("docs HTML must load local /docs/scalar.js");
    assert!(vt_guard_pos < scalar_script_pos);
    assert!(polyfill_pos < scalar_script_pos);
    assert!(html.contains("AbortSignal.any"));
    assert!(html.contains("Array.prototype.toSorted"));
    assert!(html.contains("globalThis.structuredClone"));
    assert!(html.contains(r#""telemetry":false"#));
    assert!(html.contains(r#""withDefaultFonts":false"#));
    assert!(html.contains(r#""proxyUrl":"""#));
    assert!(html.contains("\"openapi\""));
    assert!(!html.contains("cdn.jsdelivr.net"));
    assert!(!html.contains("unpkg.com"));
    assert!(!html.contains("fonts.googleapis.com"));
    assert!(!html.contains("fonts.scalar.com"));

    // 2. /docs/scalar.js 默认返回解压后的 JS（适用于不带 gzip 的客户端）
    let plain_client = reqwest::Client::builder().build().unwrap();
    let plain_resp = plain_client
        .get(format!("{}/docs/scalar.js", ts.base_url))
        .header(header::ACCEPT_ENCODING, "identity")
        .send()
        .await
        .unwrap();
    assert_eq!(plain_resp.status().as_u16(), 200);
    assert!(plain_resp
        .headers()
        .get(header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("application/javascript"));
    assert!(plain_resp.headers().get(header::CONTENT_ENCODING).is_none());
    let plain_bytes = plain_resp.bytes().await.unwrap();
    assert!(plain_bytes.len() > 1_000_000);
    let plain_text = std::str::from_utf8(&plain_bytes).unwrap();
    assert!(plain_text.contains("createApiReference"));
    assert!(!plain_text.contains("sourceMappingURL=standalone.js.map"));

    // 3. /docs/scalar.js 带 Accept-Encoding: gzip 时直出预压缩 gzip 载荷
    let gz_resp = plain_client
        .get(format!("{}/docs/scalar.js", ts.base_url))
        .header(header::ACCEPT_ENCODING, "gzip, deflate")
        .send()
        .await
        .unwrap();
    assert_eq!(gz_resp.status().as_u16(), 200);
    assert_eq!(
        gz_resp
            .headers()
            .get(header::CONTENT_ENCODING)
            .unwrap()
            .to_str()
            .unwrap(),
        "gzip"
    );
    assert_eq!(
        gz_resp
            .headers()
            .get(header::VARY)
            .unwrap()
            .to_str()
            .unwrap(),
        "Accept-Encoding"
    );
    let gz_bytes = gz_resp.bytes().await.unwrap();
    assert!(gz_bytes.len() > 500_000 && gz_bytes.len() < plain_bytes.len());
    assert_eq!(&gz_bytes[..2], &[0x1f, 0x8b]);

    let mut decoder = flate2::read::GzDecoder::new(&gz_bytes[..]);
    let mut decoded = Vec::new();
    std::io::Read::read_to_end(&mut decoder, &mut decoded).unwrap();
    assert_eq!(decoded, plain_bytes.as_ref());
}

#[tokio::test]
async fn test_project_branches_endpoint_and_guest_read() {
    let dir = tempdir().unwrap();
    let repo_dir = dir.path().join("demo-branches-repo");
    std::fs::create_dir_all(&repo_dir).unwrap();

    let run_git = |args: &[&str]| {
        let st = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo_dir)
            .status()
            .expect("git must be available");
        assert!(st.success(), "git {args:?} failed");
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.email", "qa@example.com"]);
    run_git(&["config", "user.name", "QA"]);
    std::fs::write(repo_dir.join("README.md"), "demo").unwrap();
    run_git(&["add", "README.md"]);
    run_git(&["commit", "-m", "initial"]);
    run_git(&["checkout", "-b", "release/2.0"]);
    run_git(&["checkout", "-b", "dev"]);
    run_git(&["checkout", "main"]);

    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let open_runs = Arc::new(OpenRunService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let rbac = Arc::new(RBACService::new(Arc::clone(&repo)).await.unwrap());
    let auth = Arc::new(AuthService::new(
        true,
        "admin",
        "Admin@123456",
        "branch-endpoint-secret",
    ));
    auth.set_rbac(Arc::clone(&rbac));
    auth.set_guest_read_enabled(true);
    let cred_svc = Arc::new(CredentialService::new(Arc::clone(&repo), "branch-cred-key"));

    let _ = fw_svc.ensure_default_frameworks().await.unwrap();

    let router = build_router(Dependencies {
        frameworks: Some(Arc::clone(&fw_svc)),
        bridge: Some(Arc::clone(&bridge)),
        open_runs: Some(open_runs),
        tokens: Some(tokens),
        auth: Some(auth),
        rbac: Some(Arc::clone(&rbac)),
        credentials: Some(cred_svc),
        ..Default::default()
    })
    .await;
    let ts = common::TestServer::spawn(router).await;

    let proj_with_repo = bridge
        .create_project(domain::Project {
            name: "with-repo".to_string(),
            framework_name: "pytest".to_string(),
            repository: repo_dir.to_string_lossy().into_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
    let proj_no_repo = bridge
        .create_project(domain::Project {
            name: "no-repo".to_string(),
            framework_name: "pytest".to_string(),
            repository: String::new(),
            ..Default::default()
        })
        .await
        .unwrap();

    // 1. 未配置仓库的项目：游客只读可直接访问并返回 configured=false
    let resp_empty = ts
        .req(
            Method::GET,
            &format!("/api/v1/projects/{}/branches", proj_no_repo.id),
            None,
            None,
        )
        .await;
    assert_eq!(resp_empty.status().as_u16(), 200);
    let body_empty: Value = resp_empty.json().await.unwrap();
    assert_eq!(body_empty["configured"], json!(false));
    assert_eq!(body_empty["branches"], json!([]));

    // 2. 已配置仓库的项目：返回远端分支列表（默认分支排在首位）
    let resp_ok = ts
        .req(
            Method::GET,
            &format!("/api/v1/projects/{}/branches", proj_with_repo.id),
            None,
            None,
        )
        .await;
    assert_eq!(resp_ok.status().as_u16(), 200);
    let body_ok: Value = resp_ok.json().await.unwrap();
    assert_eq!(body_ok["configured"], json!(true));
    assert_eq!(body_ok["default_branch"], json!("main"));
    assert_eq!(body_ok["branches"], json!(["main", "dev", "release/2.0"]));

    // 3. 新增分支后带 refresh=true 可实时刷新
    run_git(&["branch", "feat/new-branch"]);
    let resp_refresh = ts
        .req(
            Method::GET,
            &format!(
                "/api/v1/projects/{}/branches?refresh=true",
                proj_with_repo.id
            ),
            None,
            None,
        )
        .await;
    assert_eq!(resp_refresh.status().as_u16(), 200);
    let body_refresh: Value = resp_refresh.json().await.unwrap();
    assert_eq!(body_refresh["cached"], json!(false));
    let branches: Vec<String> = serde_json::from_value(body_refresh["branches"].clone()).unwrap();
    assert!(branches.contains(&"feat/new-branch".to_string()));
}

#[tokio::test]
async fn test_machine_chunked_upload_proxy_and_content_length_passthrough() {
    use axum::{
        body::Bytes,
        extract::Path as AxPath,
        http::HeaderMap,
        routing::{delete, post},
        Json, Router,
    };
    use std::sync::Mutex;

    // 1. 启动 Mock PZAgent HTTP 控制面，记录收到的分片字节、Content-Length 头与取消请求
    let received_chunks: Arc<Mutex<Vec<(String, Option<String>, Vec<u8>)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let aborted_ids: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let chunks_c = Arc::clone(&received_chunks);
    let aborted_c = Arc::clone(&aborted_ids);

    let mock_agent = Router::new()
        .route(
            "/api/v1/agent/files/upload/init",
            post(|| async {
                Json(json!({
                    "ok": true,
                    "upload_id": "up-proxy-1",
                    "chunk_size": 16 * 1024 * 1024,
                    "max_upload_bytes": 8u64 * 1024 * 1024 * 1024
                }))
            }),
        )
        .route(
            "/api/v1/agent/files/upload/{upload_id}/chunk",
            post(
                move |AxPath(uid): AxPath<String>, headers: HeaderMap, body: Bytes| {
                    let store = Arc::clone(&chunks_c);
                    async move {
                        let cl = headers
                            .get(axum::http::header::CONTENT_LENGTH)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string);
                        let len = body.len() as u64;
                        store.lock().unwrap().push((uid.clone(), cl, body.to_vec()));
                        Json(json!({
                            "ok": true,
                            "upload_id": uid,
                            "received_bytes": len,
                            "total_size": len
                        }))
                    }
                },
            ),
        )
        .route(
            "/api/v1/agent/files/upload/{upload_id}/complete",
            post(|AxPath(_uid): AxPath<String>| async {
                Json(json!({
                    "ok": true,
                    "path": "/workspace/big.bin",
                    "size": 12
                }))
            }),
        )
        .route(
            "/api/v1/agent/files/upload/{upload_id}",
            delete(move |AxPath(uid): AxPath<String>| {
                let aborted = Arc::clone(&aborted_c);
                async move {
                    aborted.lock().unwrap().push(uid);
                    Json(json!({ "ok": true }))
                }
            }),
        );

    let agent_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let agent_port = agent_listener.local_addr().unwrap().port() as i32;
    tokio::spawn(async move {
        let _ = axum::serve(agent_listener, mock_agent).await;
    });

    // 2. 启动 TestX 核心并注册指向该 Mock Agent 的测试机
    let store = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(store.clone()));
    let bridge = Arc::new(BridgeService::new(store.clone(), tokens));
    bridge
        .register_machine(domain::Machine {
            machine_code: "m-chunk-1".to_string(),
            hostname: "host-chunk".to_string(),
            advertise_host: "127.0.0.1".to_string(),
            api_port: agent_port,
            ..Default::default()
        })
        .await
        .unwrap();

    let router = build_router(Dependencies {
        bridge: Some(Arc::clone(&bridge)),
        ..Default::default()
    })
    .await;
    let ts = common::TestServer::spawn(router).await;

    // 3. 验证 init -> chunk（带 Content-Length）-> complete -> delete 完整代理透传
    let init_resp = ts
        .req(
            Method::POST,
            "/api/v1/machines/m-chunk-1/files/upload/init",
            None,
            Some(&json!({ "dir": "", "filename": "big.bin", "total_size": 12, "overwrite": true })),
        )
        .await;
    assert_eq!(init_resp.status().as_u16(), 200);
    let init_json: Value = init_resp.json().await.unwrap();
    assert_eq!(init_json["upload_id"], json!("up-proxy-1"));

    let chunk_resp = ts
        .client
        .post(format!(
            "{}/api/v1/machines/m-chunk-1/files/upload/up-proxy-1/chunk?offset=0",
            ts.base_url
        ))
        .header("content-type", "application/octet-stream")
        .body(b"chunk-12byte".to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(chunk_resp.status().as_u16(), 200);

    let comp_resp = ts
        .req(
            Method::POST,
            "/api/v1/machines/m-chunk-1/files/upload/up-proxy-1/complete",
            None,
            None,
        )
        .await;
    assert_eq!(comp_resp.status().as_u16(), 200);
    let comp_json: Value = comp_resp.json().await.unwrap();
    assert_eq!(comp_json["size"], json!(12));

    let del_resp = ts
        .req(
            Method::DELETE,
            "/api/v1/machines/m-chunk-1/files/upload/up-proxy-1",
            None,
            None,
        )
        .await;
    assert_eq!(del_resp.status().as_u16(), 200);

    let rec = received_chunks.lock().unwrap();
    assert_eq!(rec.len(), 1);
    assert_eq!(rec[0].0, "up-proxy-1");
    assert_eq!(rec[0].1.as_deref(), Some("12"));
    assert_eq!(rec[0].2, b"chunk-12byte");
    assert_eq!(aborted_ids.lock().unwrap().as_slice(), &["up-proxy-1"]);
}
