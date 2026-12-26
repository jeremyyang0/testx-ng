mod common;

use chrono::Utc;
use reqwest::Method;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

use testx::command::{is_forbidden_permission_path, Bus, Deps as CommandDeps};
use testx::domain;
use testx::hci::{reset_mock_clusters, SyncResult};
use testx::httpapi::{build_router, Dependencies};
use testx::service::{
    AlertService, AnalyticsService, AuthService, BridgeService, CreateConsoleResult,
    CreateUserInput, FrameworkService, HCIService, RBACService, TemplateService, TokenService,
};
use testx::store::memory::MemoryStore;
use testx::store::Store;

#[tokio::test]
async fn test_hci_clusters_machines_console_alerts_and_rbac() {
    reset_mock_clusters();
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fws = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let _ = fws.ensure_default_frameworks().await;
    let rbac_svc = Arc::new(RBACService::new(Arc::clone(&repo)).await.unwrap());
    let auth_svc = Arc::new(AuthService::new(true, "admin", "admin123", "jwt-secret"));
    auth_svc.set_rbac(Arc::clone(&rbac_svc));
    auth_svc.set_guest_read_enabled(true);
    let alerts = Arc::new(AlertService::new(Arc::clone(&repo)));
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "aes-secret-key",
        Some(Arc::clone(&alerts)),
        Duration::from_secs(10),
    ));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let analytics = Arc::new(AnalyticsService::new(Arc::clone(&repo)));
    let templates = Arc::new(TemplateService::new(Arc::clone(&repo), Arc::clone(&bridge)));

    let bus = Arc::new(
        Bus::new_registry(CommandDeps {
            frameworks: Some(Arc::clone(&fws)),
            bridge: Some(Arc::clone(&bridge)),
            templates: Some(Arc::clone(&templates)),
            analytics: Some(Arc::clone(&analytics)),
            semantic_analytics: None,
            rbac: Some(Arc::clone(&rbac_svc)),
            hci: Some(Arc::clone(&hci_svc)),
            credentials: None,
            http_client: None,
            ..Default::default()
        })
        .unwrap(),
    );

    let router = build_router(Dependencies {
        frameworks: Some(fws),
        bridge: Some(Arc::clone(&bridge)),
        tokens: Some(tokens),
        auth: Some(auth_svc),
        rbac: Some(Arc::clone(&rbac_svc)),
        templates: Some(templates),
        analytics: Some(analytics),
        hci: Some(hci_svc),
        alerts: Some(Arc::clone(&alerts)),
        commands: Some(bus),
        ..Default::default()
    })
    .await;
    let ts = common::TestServer::spawn(router).await;

    // 登录 admin 并创建一个 tester 用户
    let admin_token = ts.login("admin", "admin123").await;
    let roles = rbac_svc.list_roles().await.unwrap();
    let tester_role_id = roles
        .iter()
        .find(|r| r.code == "tester")
        .expect("tester role")
        .id
        .clone();
    rbac_svc
        .create_user(CreateUserInput {
            username: "qa1".to_string(),
            display_name: "QA1".to_string(),
            password: "qa123456".to_string(),
            is_active: true,
            role_ids: vec![tester_role_id],
            ..Default::default()
        })
        .await
        .unwrap();
    let tester_token = ts.login("qa1", "qa123456").await;

    // 1. 权限隔离：tester 访问 /api/v1/system/hci-clusters 返回 403，且命令总线禁止注册该前缀
    assert!(is_forbidden_permission_path("/api/v1/system/hci-clusters"));
    let resp = ts
        .req(
            Method::GET,
            "/api/v1/system/hci-clusters",
            Some(&tester_token),
            None,
        )
        .await;
    assert_eq!(resp.status().as_u16(), 403);

    // 2. admin 创建 Mock 超融合集群（带密钥确认响应脱敏）
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/system/hci-clusters",
            Some(&admin_token),
            Some(&json!({
                "name": "本地Mock集群",
                "provider_type": "mock",
                "base_url": "mock://http-test",
                "auth_secret": "super-secret-value"
            })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let raw_cluster = resp.text().await.unwrap();
    assert!(!raw_cluster.contains("super-secret-value"));
    let cluster: domain::HCICluster = serde_json::from_str(&raw_cluster).unwrap();
    assert!(cluster.has_auth_secret);

    // 3. 测试连接 & 注册一台带 MAC 的测试机 & 上报心跳
    let resp = ts
        .req(
            Method::POST,
            &format!("/api/v1/system/hci-clusters/{}/test", cluster.id),
            Some(&admin_token),
            None,
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);

    let resp = ts
        .req(
            Method::POST,
            "/api/v1/agent/machines/register",
            None,
            Some(&json!({
                "machine_code": "m-http-win1",
                "protocol_version": 3,
                "agent_instance_id": "inst-1",
                "agent_version": "0.1.1",
                "hostname": "win10-pool-01",
                "os_type": "Win10",
                "arch": "amd64",
                "advertise_host": "10.10.1.11",
                "api_port": 19700,
                "mac_address": "52:54:00:10:01:01",
                "mac_addresses": ["52:54:00:10:01:01"]
            })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);

    let resp = ts
        .req(
            Method::POST,
            "/api/v1/agent/machines/heartbeat",
            None,
            Some(&json!({
                "machine_code": "m-http-win1",
                "protocol_version": 3,
                "agent_instance_id": "inst-1",
                "agent_sync_version": 2,
                "execution_status": "idle",
                "screen_available": true,
                "hostname": "win10-pool-01",
                "advertise_host": "10.10.1.11",
                "api_port": 19700,
                "mac_address": "52:54:00:10:01:01",
                "mac_addresses": ["52:54:00:10:01:01"],
                "resources": {"cpu_percent": 42.5},
                "timestamp": Utc::now().to_rfc3339()
            })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);

    // 4. 同步并自动绑定（按 MAC 强一致命中 vm-win10-01）
    let resp = ts
        .req(
            Method::POST,
            &format!("/api/v1/system/hci-clusters/{}/sync", cluster.id),
            Some(&admin_token),
            Some(&json!({"auto_bind": true})),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let sync_res: SyncResult = resp.json().await.unwrap();
    assert_eq!(sync_res.auto_bound.len(), 1);
    assert_eq!(sync_res.auto_bound[0].match_by, "mac");

    // 5. tester 个人收藏 + 机器编辑与项目双向同步 + 打开远程控制台 + 代理访问（免 JWT）
    let proj = bridge
        .create_project(domain::Project {
            name: "P1".to_string(),
            framework_name: "pytest".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    let resp = ts
        .req(
            Method::POST,
            "/api/v1/machines/m-http-win1/favorite",
            Some(&tester_token),
            None,
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);

    let resp = ts
        .req(
            Method::PUT,
            "/api/v1/machines/m-http-win1",
            Some(&tester_token),
            Some(&json!({
                "name": "桌面主力机-01",
                "description": "Win10 回归机",
                "project_ids": [proj.id]
            })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let refreshed_proj = bridge.get_project(&proj.id).await.unwrap();
    assert_eq!(
        refreshed_proj.machine_codes,
        vec!["m-http-win1".to_string()]
    );

    let resp = ts
        .req(
            Method::POST,
            "/api/v1/machines/m-http-win1/console",
            Some(&tester_token),
            Some(&json!({"auto_wake": true})),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let console_res: CreateConsoleResult = resp.json().await.unwrap();
    assert_eq!(console_res.status, "ready");
    assert!(!console_res.proxy_url.is_empty());

    // 无 JWT 直接访问同源代理页
    let proxy_resp = ts
        .req(Method::GET, &console_res.proxy_url, None, None)
        .await;
    assert_eq!(proxy_resp.status().as_u16(), 200);
    assert!(proxy_resp.text().await.unwrap().contains("Mock noVNC"));

    // 6. 站内告警产生、未读数查询与标记已处理
    let a = alerts
        .raise(
            domain::ALERT_LEVEL_WARNING,
            "hci",
            "fp:test:1",
            "测试告警",
            "内容",
            std::collections::BTreeMap::new(),
        )
        .await
        .unwrap();
    let resp = ts
        .req(
            Method::GET,
            "/api/v1/alerts/unread-count",
            Some(&tester_token),
            None,
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    assert!(resp.text().await.unwrap().contains(r#""open_count":1"#));

    let resp = ts
        .req(
            Method::POST,
            &format!("/api/v1/alerts/{}/resolve", a.id),
            Some(&tester_token),
            None,
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);

    let resp = ts
        .req(
            Method::GET,
            "/api/v1/alerts/unread-count",
            Some(&tester_token),
            None,
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    assert!(resp.text().await.unwrap().contains(r#""open_count":0"#));

    // 7. tester 删除机器被 RBAC 拦截（403），admin 可删除（200）
    let resp = ts
        .req(
            Method::DELETE,
            "/api/v1/machines/m-http-win1",
            Some(&tester_token),
            None,
        )
        .await;
    assert_eq!(resp.status().as_u16(), 403);

    let resp = ts
        .req(
            Method::DELETE,
            "/api/v1/machines/m-http-win1",
            Some(&admin_token),
            None,
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);

    // 8. 验证 Agent 注册/心跳命中 machine_code 冲突时返回 HTTP 409 Conflict（而非 500）
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/agent/machines/register",
            None,
            Some(&json!({
                "machine_code": "ng-httpconflict01",
                "agent_instance_id": "inst-orig",
                "hostname": "host-orig",
                "mac_address": "aa:bb:cc:11:22:01",
                "mac_addresses": ["aa:bb:cc:11:22:01"]
            })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);

    let resp = ts
        .req(
            Method::POST,
            "/api/v1/agent/machines/heartbeat",
            None,
            Some(&json!({
                "machine_code": "ng-httpconflict01",
                "agent_instance_id": "inst-clone",
                "hostname": "host-orig",
                "execution_status": "idle",
                "mac_address": "aa:bb:cc:11:22:99",
                "mac_addresses": ["aa:bb:cc:11:22:99"]
            })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 409);
    let body = resp.text().await.unwrap();
    assert!(body.contains("machine_code"), "unexpected 409 body: {body}");
}
