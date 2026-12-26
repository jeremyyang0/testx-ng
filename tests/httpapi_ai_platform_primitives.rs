mod common;

use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use reqwest::Method;
use serde_json::{json, Value};
use std::sync::Arc;

use testx::command::{Bus, Deps as CommandDeps};
use testx::domain;
use testx::httpapi::{build_router, Dependencies};
use testx::service::{
    ActionAuditService, AnalyticsService, AuthService, BridgeService, CreateUserInput,
    FrameworkService, RBACService, SemanticAnalyticsService, TemplateService, TokenService,
};
use testx::store::memory::MemoryStore;
use testx::store::Store;

async fn spawn_mock_pzagent() -> common::TestServer {
    let app = Router::new()
        .route(
            "/api/v1/agent/files/list",
            get(|| async {
                Json(json!({
                    "path": "/workspace",
                    "entries": [
                        { "name": "config.toml", "path": "/workspace/config.toml", "is_dir": false, "size": 42, "protected": false }
                    ]
                }))
            }),
        )
        .route(
            "/api/v1/agent/files/read",
            get(|| async {
                Json(json!({
                    "path": "/workspace/config.toml",
                    "size": 42,
                    "encoding": "utf-8",
                    "is_binary": false,
                    "total_lines": 2,
                    "start_line": 1,
                    "end_line": 2,
                    "truncated": false,
                    "content": "mode = \"debug\"\nretries = 3\n"
                }))
            }),
        )
        .route(
            "/api/v1/agent/files/write",
            post(|Json(body): Json<Value>| async move {
                Json(json!({
                    "ok": true,
                    "path": body["path"],
                    "size": body["content"].as_str().unwrap_or_default().len(),
                    "created": true
                }))
            }),
        )
        .route(
            "/api/v1/agent/files/edit",
            post(|Json(body): Json<Value>| async move {
                let dry_run = body["dry_run"].as_bool().unwrap_or(false);
                Json(json!({
                    "ok": true,
                    "path": body["path"],
                    "replacements": 1,
                    "encoding": "utf-8",
                    "dry_run": dry_run,
                    "diff_preview": "--- old\n+++ new\n-retries = 3\n+retries = 5\n"
                }))
            }),
        )
        .route(
            "/api/v1/agent/screen/capture",
            get(|| async {
                // 最小合法 PNG 头（验证二进制透传与 base64 编码）
                let fake_png: Vec<u8> = vec![137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13];
                let mut resp = (StatusCode::OK, Body::from(fake_png)).into_response();
                resp.headers_mut()
                    .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
                resp.headers_mut()
                    .insert("x-screen-width", HeaderValue::from_static("1280"));
                resp.headers_mut()
                    .insert("x-screen-height", HeaderValue::from_static("720"));
                resp.headers_mut()
                    .insert("x-screen-monitors", HeaderValue::from_static("1"));
                resp.headers_mut()
                    .insert("x-screen-backend", HeaderValue::from_static("mock"));
                resp
            }),
        );
    common::TestServer::spawn(app).await
}

async fn spawn_mock_ai_sidecar(expected_internal: String) -> common::TestServer {
    let app = Router::new()
        .route(
            "/healthz",
            get(|| async { Json(json!({ "status": "ok", "version": env!("CARGO_PKG_VERSION") })) }),
        )
        .route(
            "/api/v1/ai/workspace/echo",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let expected = expected_internal.clone();
                async move {
                    let got_internal = headers
                        .get("x-testx-internal-token")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                    let user_id = headers
                        .get("x-testx-user-id")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                    let username = headers
                        .get("x-testx-username")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                    let is_super = headers
                        .get("x-testx-is-superuser")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                    let delegated = headers
                        .get("x-testx-delegated-auth")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                    assert_eq!(got_internal, expected);
                    Json(json!({
                        "user_id": user_id,
                        "username": username,
                        "is_superuser": is_super,
                        "delegated_auth": delegated,
                        "echo": body
                    }))
                }
            }),
        )
        .route(
            "/api/v1/ai/admin/ping",
            get(|| async { Json(json!({ "admin_ok": true })) }),
        );
    common::TestServer::spawn(app).await
}

#[tokio::test]
async fn test_semantic_analytics_action_audits_machine_commands_and_ai_proxy() {
    let fake_agent = spawn_mock_pzagent().await;
    let fake_ai = spawn_mock_ai_sidecar("internal-secret-token".to_string()).await;

    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    fw_svc.ensure_default_frameworks().await.unwrap();
    let rbac_svc = Arc::new(RBACService::new(Arc::clone(&repo)).await.unwrap());
    let auth_svc = Arc::new(AuthService::new(true, "admin", "admin123", "ai-jwt-secret"));
    auth_svc.set_rbac(Arc::clone(&rbac_svc));
    let bridge_svc = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let tpl_svc = Arc::new(TemplateService::new(
        Arc::clone(&repo),
        Arc::clone(&bridge_svc),
    ));
    let ana_svc = Arc::new(AnalyticsService::new(Arc::clone(&repo)));
    let sem_svc = Arc::new(SemanticAnalyticsService::new(Arc::clone(&repo)));

    let bus = Arc::new(
        Bus::new_registry(CommandDeps {
            frameworks: Some(Arc::clone(&fw_svc)),
            bridge: Some(Arc::clone(&bridge_svc)),
            templates: Some(Arc::clone(&tpl_svc)),
            analytics: Some(Arc::clone(&ana_svc)),
            semantic_analytics: Some(Arc::clone(&sem_svc)),
            rbac: Some(Arc::clone(&rbac_svc)),
            hci: None,
            credentials: None,
            http_client: Some(fake_agent.client.clone()),
            ..Default::default()
        })
        .unwrap(),
    );
    let audits = Arc::new(ActionAuditService::new(Arc::clone(&repo), Arc::clone(&bus)));

    // 预置机器与项目，供新机器诊断命令与语义统计验证
    bridge_svc
        .register_machine(domain::Machine {
            machine_code: "win7-box-01".to_string(),
            hostname: "WIN7-TEST-01".to_string(),
            os_type: "windows".to_string(),
            advertise_host: fake_agent.host.clone(),
            api_port: fake_agent.port as i32,
            agent_status: "online".to_string(),
            execution_status: "busy".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();
    let _ = bridge_svc
        .update_machine_status("win7-box-01", "busy")
        .await;

    let router = build_router(Dependencies {
        frameworks: Some(fw_svc),
        bridge: Some(bridge_svc),
        tokens: Some(tokens),
        auth: Some(Arc::clone(&auth_svc)),
        rbac: Some(Arc::clone(&rbac_svc)),
        templates: Some(tpl_svc),
        analytics: Some(ana_svc),
        semantic_analytics: Some(sem_svc),
        commands: Some(bus),
        action_audits: Some(audits),
        ai_service_url: fake_ai.base_url.clone(),
        ai_internal_token: "internal-secret-token".to_string(),
        ..Default::default()
    })
    .await;

    let ts = common::TestServer::spawn(router).await;
    let admin_tok = ts.login("admin", "admin123").await;

    // 1. /api/v1/ai/status 匿名可查
    let status_resp = ts.req(Method::GET, "/api/v1/ai/status", None, None).await;
    assert_eq!(status_resp.status().as_u16(), 200);
    let status_json: Value = status_resp.json().await.unwrap();
    assert_eq!(status_json["enabled"], json!(true));
    assert_eq!(status_json["reachable"], json!(true));
    assert_eq!(status_json["version"], json!(env!("CARGO_PKG_VERSION")));
    assert_eq!(status_json["version_matched"], json!(true));

    // 2. 普通用户可访问 /api/v1/ai/workspace/*（注入合法短期委托 JWT），但不能访问 /api/v1/ai/admin/*
    let normal_user = rbac_svc
        .create_user(CreateUserInput {
            username: "qa_tester".to_string(),
            display_name: "测试工程师".to_string(),
            email: "qa@example.com".to_string(),
            password: "qa_password_123".to_string(),
            is_active: true,
            is_superuser: false,
            role_ids: vec![],
        })
        .await
        .unwrap();
    let qa_tok = ts.login("qa_tester", "qa_password_123").await;

    let echo_resp = ts
        .req(
            Method::POST,
            "/api/v1/ai/workspace/echo",
            Some(&qa_tok),
            Some(&json!({ "hello": "world" })),
        )
        .await;
    assert_eq!(echo_resp.status().as_u16(), 200);
    let echo_json: Value = echo_resp.json().await.unwrap();
    assert_eq!(echo_json["user_id"], json!(normal_user.id));
    assert_eq!(echo_json["is_superuser"], json!("false"));
    let delegated_header = echo_json["delegated_auth"].as_str().unwrap();
    let delegated_jwt = delegated_header.strip_prefix("Bearer ").unwrap();
    let claims = auth_svc.verify(delegated_jwt).expect("delegated jwt valid");
    assert_eq!(claims.user_id, normal_user.id);

    let forbidden_admin = ts
        .req(Method::GET, "/api/v1/ai/admin/ping", Some(&qa_tok), None)
        .await;
    assert_eq!(forbidden_admin.status().as_u16(), 403);

    let ok_admin = ts
        .req(Method::GET, "/api/v1/ai/admin/ping", Some(&admin_tok), None)
        .await;
    assert_eq!(ok_admin.status().as_u16(), 200);

    // 3. 语义分析元数据与查询（含非法数据集拦截）
    let meta_resp = ts
        .req(
            Method::GET,
            "/api/v1/analytics/semantic/meta",
            Some(&admin_tok),
            None,
        )
        .await;
    assert_eq!(meta_resp.status().as_u16(), 200);
    let meta_json: Value = meta_resp.json().await.unwrap();
    assert_eq!(meta_json["datasets"].as_array().unwrap().len(), 7);

    let query_resp = ts
        .req(
            Method::POST,
            "/api/v1/analytics/semantic/query",
            Some(&admin_tok),
            Some(&json!({
                "dataset": "machines",
                "measures": ["count"],
                "dimensions": ["os_type"]
            })),
        )
        .await;
    assert_eq!(query_resp.status().as_u16(), 200);
    let query_json: Value = query_resp.json().await.unwrap();
    assert_eq!(query_json["rows"][0]["os_type"], json!("windows"));
    assert_eq!(query_json["rows"][0]["count"], json!(1));
    assert_eq!(query_json["chart_hint"], json!("bar"));

    let bad_ds = ts
        .req(
            Method::POST,
            "/api/v1/analytics/semantic/query",
            Some(&admin_tok),
            Some(&json!({ "dataset": "users_secret" })),
        )
        .await;
    assert_eq!(bad_ds.status().as_u16(), 400);

    // 4. 测试机只读诊断命令：file_list / file_read / screenshot
    let list_resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/machine.file_list/execute",
            Some(&admin_tok),
            Some(&json!({ "payload": { "machine_code": "win7-box-01" } })),
        )
        .await;
    assert_eq!(list_resp.status().as_u16(), 200);
    let list_json: Value = list_resp.json().await.unwrap();
    assert_eq!(
        list_json["data"]["entries"][0]["name"],
        json!("config.toml")
    );

    let read_resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/machine.file_read/execute",
            Some(&admin_tok),
            Some(&json!({
                "payload": {
                    "machine_code": "win7-box-01",
                    "path": "/workspace/config.toml",
                    "limit_lines": 50
                }
            })),
        )
        .await;
    assert_eq!(read_resp.status().as_u16(), 200);
    let read_json: Value = read_resp.json().await.unwrap();
    assert_eq!(read_json["data"]["encoding"], json!("utf-8"));

    let shot_resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/machine.screenshot/execute",
            Some(&admin_tok),
            Some(&json!({ "payload": { "machine_code": "win7-box-01" } })),
        )
        .await;
    assert_eq!(shot_resp.status().as_u16(), 200);
    let shot_json: Value = shot_resp.json().await.unwrap();
    assert_eq!(shot_json["data"]["width"], json!(1280));
    assert_eq!(shot_json["data"]["height"], json!(720));
    assert_eq!(shot_json["data"]["mime_type"], json!("image/png"));
    assert!(!shot_json["data"]["image_base64"]
        .as_str()
        .unwrap()
        .is_empty());

    // 5. 写操作审批草稿 + Diff 预览 + busy 告警 + 防重放幂等确认
    let draft_resp = ts
        .req(
            Method::POST,
            "/api/v1/commands/actions/draft",
            Some(&admin_tok),
            Some(&json!({
                "session_id": "sess-001",
                "command_id": "machine.file_edit",
                "values": {
                    "machine_code": "win7-box-01",
                    "path": "/workspace/config.toml",
                    "old_text": "retries = 3",
                    "new_text": "retries = 5"
                }
            })),
        )
        .await;
    assert_eq!(draft_resp.status().as_u16(), 200);
    let draft_json: Value = draft_resp.json().await.unwrap();
    let audit_id = draft_json["audit"]["id"].as_str().unwrap().to_string();
    assert_eq!(draft_json["audit"]["danger"], json!(true));
    assert!(
        draft_json["spec"]["refs"]["diff_preview"]
            .as_str()
            .unwrap_or_default()
            .contains("+retries = 5"),
        "expected dry_run diff preview in target refs: {draft_json}"
    );
    let notices = draft_json["spec"]["notices"].as_array().unwrap();
    assert!(
        notices
            .iter()
            .any(|n| n.as_str().unwrap_or_default().contains("busy")),
        "expected busy machine warning notice: {notices:?}"
    );

    // 确认执行并验证二次提交幂等返回原结果
    let confirm_resp = ts
        .req(
            Method::POST,
            &format!("/api/v1/commands/actions/{audit_id}/confirm"),
            Some(&admin_tok),
            Some(&json!({})),
        )
        .await;
    assert_eq!(confirm_resp.status().as_u16(), 200);
    let confirm_json: Value = confirm_resp.json().await.unwrap();
    assert_eq!(confirm_json["ok"], json!(true));
    assert_eq!(confirm_json["audit"]["status"], json!("confirmed"));

    let replay_resp = ts
        .req(
            Method::POST,
            &format!("/api/v1/commands/actions/{audit_id}/confirm"),
            Some(&admin_tok),
            Some(&json!({})),
        )
        .await;
    assert_eq!(replay_resp.status().as_u16(), 200);
    let replay_json: Value = replay_resp.json().await.unwrap();
    assert_eq!(replay_json["audit"]["status"], json!("confirmed"));

    // 6. 中文二元组关键词检索：搜索“查看机器截图”能命中 machine.screenshot
    let search_resp = ts
        .req(
            Method::GET,
            "/api/v1/commands?keyword=%E6%9F%A5%E7%9C%8B%E6%9C%BA%E5%99%A8%E6%88%AA%E5%9B%BE",
            Some(&admin_tok),
            None,
        )
        .await;
    assert_eq!(search_resp.status().as_u16(), 200);
    let search_json: Value = search_resp.json().await.unwrap();
    let ids: Vec<&str> = search_json["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|it| it["id"].as_str())
        .collect();
    assert!(
        ids.contains(&"machine.screenshot"),
        "expected machine.screenshot in search results: {ids:?}"
    );
}

async fn ai_status_for(ai_service_url: &str) -> Value {
    let router = build_router(Dependencies {
        ai_service_url: ai_service_url.to_string(),
        ..Default::default()
    })
    .await;
    let ts = common::TestServer::spawn(router).await;
    let resp = ts.req(Method::GET, "/api/v1/ai/status", None, None).await;
    assert_eq!(resp.status().as_u16(), 200);
    resp.json().await.unwrap()
}

async fn spawn_healthz(body: Value) -> common::TestServer {
    let app = Router::new().route("/healthz", get(move || async move { Json(body) }));
    common::TestServer::spawn(app).await
}

#[tokio::test]
async fn ai_status_reports_sidecar_version_mismatch() {
    let expected = env!("CARGO_PKG_VERSION");

    let other = spawn_healthz(json!({ "status": "ok", "version": "0.0.1" })).await;
    assert_eq!(
        ai_status_for(&other.base_url).await,
        json!({
            "enabled": true, "reachable": true, "version": "0.0.1",
            "expected_version": expected, "version_matched": false
        })
    );

    // 合仓前的 testx-ai 不上报版本，同样视为不一致
    let legacy = spawn_healthz(json!({ "status": "ok", "service": "testx-ai" })).await;
    assert_eq!(
        ai_status_for(&legacy.base_url).await,
        json!({
            "enabled": true, "reachable": true, "version": null,
            "expected_version": expected, "version_matched": false
        })
    );

    assert_eq!(
        ai_status_for("http://127.0.0.1:1").await,
        json!({
            "enabled": true, "reachable": false, "version": null,
            "expected_version": expected, "version_matched": false
        })
    );
    assert_eq!(
        ai_status_for("").await,
        json!({
            "enabled": false, "reachable": false, "version": null,
            "expected_version": expected, "version_matched": false
        })
    );
}
