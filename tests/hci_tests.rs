mod common;

use axum::extract::ws::{Message as AxumWsMsg, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{Duration as ChronoDuration, TimeZone, Utc};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use rsa::traits::PublicKeyParts;
use rsa::{Pkcs1v15Encrypt, RsaPrivateKey};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as TungMsg;

use testx::domain;
use testx::hci::{
    build_ec2_auth_headers, build_rfb_fbur, build_rfb_key_event, delete_mock_vm,
    extract_rfb_fbur_size, reset_mock_clusters, reset_sangfor_scp_caches, rewrite_html_for_proxy,
    rsa_pkcs1v15_encrypt_hex, ClusterConfig, ConsoleProxyManager, ConsoleSession, EC2SignProfile,
    Provider, SangforSCPProvider,
};
use testx::service::{AlertService, HCIClusterUpsertInput, HCIService};
use testx::store::memory::MemoryStore;
use testx::store::Store;

#[tokio::test]
async fn test_hci_auto_bind_mac_guard_external_delete_and_elastic_orchestration() {
    reset_mock_clusters();
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let alerts = Arc::new(AlertService::new(Arc::clone(&repo)));
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "test-secret",
        Some(Arc::clone(&alerts)),
        Duration::from_secs(10),
    ));

    // 创建 Mock 集群：总核数 12，预留 0
    let mut cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "mock-elastic".to_string(),
            provider_type: domain::HCI_PROVIDER_MOCK.to_string(),
            base_url: "mock://elastic-test".to_string(),
            provider_options: Some(common::btree_from_json(json!({
                "mock_total_vcpu": 12,
                "mock_total_memory_mb": 32768
            }))),
            min_free_vcpu_reserve: Some(0),
            min_free_memory_mb_reserve: Some(0),
            idle_shutdown_minutes: Some(5),
            min_boot_hold_minutes: Some(1),
            graceful_shutdown_timeout_seconds: Some(15),
            ..Default::default()
        })
        .await
        .expect("create_cluster");

    // 只保留 3 台测试机对应 Mock VM：win10-01(空闲很久)、win10-02(处于维护模式保护锁)、kylin-01(已关机)
    for id in [
        "vm-win10-03",
        "vm-win10-04",
        "vm-kylin-02",
        "vm-kylin-03",
        "vm-kylin-04",
    ] {
        delete_mock_vm("mock://elastic-test", id);
    }
    // 设置 mock 总核数仅 8c（只够跑 2 台 4c VM：win10-01 + win10-02）
    cluster
        .provider_options
        .insert("mock_total_vcpu".to_string(), json!(8));
    cluster = repo
        .update_hci_cluster(cluster)
        .await
        .expect("update cluster");

    let old_idle = Utc::now() - ChronoDuration::minutes(20);
    repo.upsert_machine(domain::Machine {
        machine_code: "m-win-idle".to_string(),
        hostname: "win10-pool-01".to_string(),
        os_type: "Win10".to_string(),
        advertise_host: "10.10.1.11".to_string(),
        api_port: 19700,
        mac_address: "52:54:00:10:01:01".to_string(),
        mac_addresses: vec!["52:54:00:10:01:01".to_string()],
        agent_status: "online".to_string(),
        execution_status: "idle".to_string(),
        last_heartbeat_at: Utc::now(),
        hci_idle_since: Some(old_idle),
        ..Default::default()
    })
    .await
    .unwrap();
    repo.upsert_machine(domain::Machine {
        machine_code: "m-win-maint".to_string(),
        hostname: "win10-pool-02".to_string(),
        os_type: "Win10".to_string(),
        advertise_host: "10.10.1.12".to_string(),
        api_port: 19700,
        mac_address: "52:54:00:10:01:02".to_string(),
        mac_addresses: vec!["52:54:00:10:01:02".to_string()],
        agent_status: "online".to_string(),
        execution_status: "maintenance".to_string(),
        last_heartbeat_at: Utc::now(),
        hci_idle_since: Some(old_idle),
        ..Default::default()
    })
    .await
    .unwrap();
    repo.upsert_machine(domain::Machine {
        machine_code: "m-kylin-off".to_string(),
        hostname: "kylin-x86-pool-01".to_string(),
        os_type: "麒麟(x86)".to_string(),
        advertise_host: "10.10.2.11".to_string(),
        api_port: 19700,
        mac_address: "52:54:00:20:02:01".to_string(),
        mac_addresses: vec!["52:54:00:20:02:01".to_string()],
        agent_status: "offline".to_string(),
        execution_status: "unknown".to_string(),
        last_heartbeat_at: old_idle,
        ..Default::default()
    })
    .await
    .unwrap();
    // 故意放一台 IP 相同但 MAC 不同的机器：因为集群提供 MAC，绝不能误按 IP 自动绑定
    repo.upsert_machine(domain::Machine {
        machine_code: "m-no-mac-match".to_string(),
        hostname: "kylin-x86-pool-01".to_string(),
        os_type: "麒麟(x86)".to_string(),
        advertise_host: "10.10.2.11".to_string(),
        api_port: 19700,
        mac_address: "52:54:00:99:99:99".to_string(),
        mac_addresses: vec!["52:54:00:99:99:99".to_string()],
        agent_status: "offline".to_string(),
        execution_status: "unknown".to_string(),
        last_heartbeat_at: old_idle,
        ..Default::default()
    })
    .await
    .unwrap();

    // 1. 同步并自动绑定
    let sync_res = hci_svc
        .sync_cluster(&cluster.id, true, None)
        .await
        .expect("sync_cluster");
    assert_eq!(
        sync_res.auto_bound.len(),
        3,
        "expected 3 MAC-bound machines, got {:?}",
        sync_res.auto_bound
    );
    let unbound = repo.get_machine("m-no-mac-match").await.unwrap();
    assert!(
        !unbound.is_hci_managed(),
        "machine with non-matching MAC must never be bound by IP/hostname"
    );

    // 2. 创建一条 麒麟(x86) 任务：总核数 8c 已被两台 Win10 占满；
    // 演练预览应计划驱逐空闲的 m-win-idle，绝对不会触碰处于维护模式的 m-win-maint！
    repo.create_framework(domain::Framework {
        name: "pytest".to_string(),
        display_name: "Pytest".to_string(),
        is_active: true,
        ..Default::default()
    })
    .await
    .unwrap();
    let proj = repo
        .create_project(domain::Project {
            id: "p-1".to_string(),
            name: "KylinProj".to_string(),
            framework_name: "pytest".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();
    repo.create_task(domain::Task {
        id: "t-kylin-1".to_string(),
        name: "麒麟回归".to_string(),
        project_id: proj.id.clone(),
        framework_name: "pytest".to_string(),
        status: "queued".to_string(),
        parallelism: 1,
        target_os_types: vec!["麒麟(x86)".to_string()],
        priority: 5,
        ..Default::default()
    })
    .await
    .unwrap();

    // 保持 m-win-idle 拥有 20 分钟空闲时间
    let mut m_idle = repo.get_machine("m-win-idle").await.unwrap();
    m_idle.hci_idle_since = Some(old_idle);
    repo.upsert_machine(m_idle).await.unwrap();

    // 未给 m-kylin-off 关联任何项目时，HCI 编排器不得唤醒该机，也不得为此腾挪关闭其他机
    let preview_unbound = hci_svc
        .preview_reconcile(&cluster.id)
        .await
        .expect("preview_reconcile unbound");
    assert!(
        preview_unbound.planned_boots.is_empty(),
        "unbound machine must NOT be booted for a project"
    );
    assert!(
        preview_unbound.planned_evictions.is_empty(),
        "unbound machine must NOT trigger eviction"
    );

    // 将 m-kylin-off 关联到项目 p-1 后，编排器应规划腾挪 m-win-idle 并在次轮拉起 m-kylin-off
    repo.set_machine_projects("m-kylin-off", std::slice::from_ref(&proj.id))
        .await
        .unwrap();

    let preview = hci_svc
        .preview_reconcile(&cluster.id)
        .await
        .expect("preview_reconcile");
    assert_eq!(preview.planned_evictions.len(), 1);
    assert_eq!(preview.planned_evictions[0].machine_code, "m-win-idle");
    for off in preview
        .planned_evictions
        .iter()
        .chain(preview.planned_idle_shutdowns.iter())
    {
        assert_ne!(
            off.machine_code, "m-win-maint",
            "maintenance machine must NEVER be auto-evicted or idle-shutdown!"
        );
    }

    // 3. 真正执行第一轮编排 -> 关掉 m-win-idle；第二轮编排 -> 拉起 m-kylin-off！
    hci_svc
        .reconcile_cluster(&cluster.id)
        .await
        .expect("reconcile round 1");
    let m_idle_after = repo.get_machine("m-win-idle").await.unwrap();
    assert_eq!(m_idle_after.hci_power_state, domain::HCI_POWER_STOPPED);

    hci_svc
        .reconcile_cluster(&cluster.id)
        .await
        .expect("reconcile round 2");
    let m_kylin_after = repo.get_machine("m-kylin-off").await.unwrap();
    assert_eq!(m_kylin_after.hci_power_state, domain::HCI_POWER_RUNNING);

    // 4. 测试 MAC 冲突告警 + 外部删机告警
    let mut m_maint = repo.get_machine("m-win-maint").await.unwrap();
    m_maint.mac_addresses = vec!["52:54:00:ff:ff:ff".to_string()];
    repo.upsert_machine(m_maint).await.unwrap();
    delete_mock_vm("mock://elastic-test", "vm-win10-01");

    let sync_res2 = hci_svc
        .sync_cluster(&cluster.id, false, None)
        .await
        .expect("sync_cluster 2");
    assert_eq!(sync_res2.mac_mismatches, vec!["m-win-maint".to_string()]);
    assert_eq!(sync_res2.unbound_deleted, vec!["m-win-idle".to_string()]);
    let open_count = alerts.count_open().await.expect("count_open");
    assert_eq!(open_count, 2);
}

#[tokio::test]
async fn test_console_proxy_html_rewrite_and_readonly_guard() {
    reset_mock_clusters();
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let alerts = Arc::new(AlertService::new(Arc::clone(&repo)));
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "test-secret",
        Some(Arc::clone(&alerts)),
        Duration::from_secs(10),
    ));

    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "mock-console".to_string(),
            provider_type: domain::HCI_PROVIDER_MOCK.to_string(),
            base_url: "mock://console-test".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();
    repo.upsert_machine(domain::Machine {
        machine_code: "m-run".to_string(),
        hostname: "win10-pool-01".to_string(),
        os_type: "Win10".to_string(),
        agent_status: "online".to_string(),
        execution_status: "running".to_string(),
        current_task_id: "task-1".to_string(),
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-win10-01".to_string(),
        hci_power_policy: domain::HCI_POLICY_ELASTIC.to_string(),
        hci_power_state: domain::HCI_POWER_RUNNING.to_string(),
        ..Default::default()
    })
    .await
    .unwrap();

    // 任务运行中打开控制台 -> 默认自动进入观摩只读模式，并写入 120s 活跃保护锁
    let res = hci_svc
        .open_machine_console("m-run", "user-1", true, None, None, None)
        .await
        .expect("open_machine_console");
    assert_eq!(res.status, "ready");
    assert!(res.read_only && res.auto_read_only && res.is_mock);

    let m = repo.get_machine("m-run").await.unwrap();
    assert!(
        m.hci_console_active_until
            .map(|t| t > Utc::now())
            .unwrap_or(false),
        "expected console active protection lease to be set"
    );

    // 请求同源代理页面，确认注入了观摩只读拦截脚本
    let proxy_resp = hci_svc
        .console_proxy()
        .serve_http(
            &res.session_id,
            "entry",
            axum::http::Method::GET,
            None,
            &HeaderMap::new(),
            axum::body::Bytes::new(),
        )
        .await;
    assert_eq!(proxy_resp.status(), StatusCode::OK);
    let body_bytes = proxy_resp.into_body().collect().await.unwrap().to_bytes();
    let body_str = String::from_utf8_lossy(&body_bytes);
    assert!(
        body_str.contains("testx_console_read_only"),
        "unexpected mock console response: {body_str}"
    );

    // 验证真实 HTML 重写与 <base>/WS 垫片注入
    let rewritten = rewrite_html_for_proxy(
        r#"<html><head><script src="/app.js"></script></head><body>ok</body></html>"#,
        "/api/v1/machines/console-proxy/sid1",
        "https://10.0.0.1",
        "/vnc/index.html",
        true,
    );
    assert!(rewritten.contains(r#"<base href="/api/v1/machines/console-proxy/sid1/vnc/">"#));
    assert!(rewritten.contains(r#"src="/api/v1/machines/console-proxy/sid1/app.js""#));
    assert!(rewritten.contains("var RO=true;"));
    assert!(rewritten.contains("__TESTX_CONSOLE_RO_MAP__"));
    assert!(rewritten.contains("removeEventListener"));
    assert!(rewritten.contains("window.frames"));
    assert!(rewritten.contains("testx_console_blank_detected"));
}

#[test]
fn test_rfb_fbur_parser_and_packet_builders() {
    // 1. 单独 10 字节 FramebufferUpdateRequest
    let single = build_rfb_fbur(true, 1920, 1080);
    assert_eq!(single.len(), 10);
    assert_eq!(extract_rfb_fbur_size(&single), Some((1920, 1080)));

    // 2. 合并发送 SetPixelFormat(20B) + SetEncodings(4+8=12B) + FramebufferUpdateRequest(10B)
    let mut batched = Vec::new();
    batched.push(0u8);
    batched.extend_from_slice(&[0u8; 19]);
    batched.extend_from_slice(&[2, 0, 0, 2]);
    batched.extend_from_slice(&[0u8; 8]);
    batched.extend_from_slice(&build_rfb_fbur(false, 1280, 720));
    assert_eq!(extract_rfb_fbur_size(&batched), Some((1280, 720)));

    // 3. 截断帧或非 RFB 帧应返回 None（避免误注入破坏非 RFB 协议）
    assert_eq!(extract_rfb_fbur_size(&single[..9]), None);
    assert_eq!(extract_rfb_fbur_size(b"{\"hello\":\"world\"}"), None);

    // 4. Shift_L KeyEvent 格式校验
    let down = build_rfb_key_event(true, 0xFFE1);
    assert_eq!(down, vec![4, 1, 0, 0, 0, 0, 0xFF, 0xE1]);
}

#[tokio::test]
async fn test_console_ws_proxy_auto_refresh_and_wake_display_respects_readonly() {
    // 模拟上游 VNC WebSocket 服务端：先发 RFB 握手头，随后记录客户端发来的所有二进制消息
    let upstream_received: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));
    let upstream_router = Router::new()
        .route(
            "/websockify",
            get(
                |ws: WebSocketUpgrade, State(rec): State<Arc<Mutex<Vec<Vec<u8>>>>>| async move {
                    ws.on_upgrade(move |mut sock| async move {
                        let _ = sock
                            .send(AxumWsMsg::Binary(b"RFB 003.008\n".to_vec().into()))
                            .await;
                        while let Some(Ok(msg)) = sock.next().await {
                            if let AxumWsMsg::Binary(b) = msg {
                                rec.lock().unwrap().push(b.to_vec());
                            }
                        }
                    })
                },
            ),
        )
        .with_state(Arc::clone(&upstream_received));
    let upstream_srv = common::TestServer::spawn(upstream_router).await;

    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let mgr = Arc::new(ConsoleProxyManager::new(Arc::clone(&repo)));
    let sess = mgr
        .create_session(
            &domain::Machine {
                machine_code: "m-rfb-1".to_string(),
                hostname: "win-rfb".to_string(),
                ..Default::default()
            },
            &domain::HCICluster {
                base_url: upstream_srv.base_url.clone(),
                verify_ssl: false,
                ..Default::default()
            },
            &ConsoleSession {
                url: format!("{}/vnc.html", upstream_srv.base_url),
                protocol: "vnc".to_string(),
                console_type: "novnc".to_string(),
                expires_in: 600,
                headers: BTreeMap::new(),
            },
            "u-1",
            true, // 初始为观摩只读模式
        )
        .await
        .expect("create_session");

    // 挂载同源 WS 代理路由
    let proxy_router = Router::new()
        .route(
            "/proxy/{sid}/{sub}",
            get(
                |ws: WebSocketUpgrade,
                 Path((sid, sub)): Path<(String, String)>,
                 headers: HeaderMap,
                 State(m): State<Arc<ConsoleProxyManager>>| async move {
                    m.serve_websocket(ws, sid, sub, None, headers).await
                },
            ),
        )
        .with_state(Arc::clone(&mgr));
    let proxy_srv = common::TestServer::spawn(proxy_router).await;

    let ws_url = format!(
        "ws://{}:{}/proxy/{}/websockify",
        proxy_srv.host, proxy_srv.port, sess.session_id
    );
    let (mut client_ws, _) = connect_async(&ws_url).await.expect("connect proxy ws");

    // 1. 收到上游 RFB 握手头
    let first = client_ws.next().await.unwrap().unwrap();
    assert_eq!(first.into_data().as_ref(), b"RFB 003.008\n");

    // 2. 模拟 noVNC 发送一次增量 FramebufferUpdateRequest (1280x720, incremental=1)
    let inc_fbur = build_rfb_fbur(true, 1280, 720);
    client_ws
        .send(TungMsg::Binary(inc_fbur.clone().into()))
        .await
        .unwrap();

    // 等待自动全帧刷新（+500ms）触发：上游应收到 incremental=0 的完整帧请求
    let full_fbur = build_rfb_fbur(false, 1280, 720);
    tokio::time::sleep(Duration::from_millis(750)).await;
    {
        let rec = upstream_received.lock().unwrap();
        assert!(
            rec.iter().any(|m| m == &full_fbur),
            "expected automatic non-incremental FramebufferUpdateRequest(0), got: {:?}",
            *rec
        );
    }

    // 3. 观摩只读模式下调用 wake_display=true -> 必须降级为纯只读刷新，绝不发送 Shift_L 按键
    let delivered = mgr
        .trigger_console_action(&sess.session_id, true)
        .await
        .unwrap();
    assert!(delivered);
    tokio::time::sleep(Duration::from_millis(120)).await;
    {
        let rec = upstream_received.lock().unwrap();
        let shift_down = build_rfb_key_event(true, 0xFFE1);
        assert!(
            !rec.iter().any(|m| m == &shift_down),
            "read-only mode must NEVER inject KeyEvent, got: {:?}",
            *rec
        );
    }

    // 4. 切换为交互控制模式后再触发 wake_display=true -> 必须发送 Shift_L down + up + 全帧刷新
    mgr.heartbeat_session(&sess.session_id, Some(false))
        .await
        .expect("unlock read_only");
    let delivered2 = mgr
        .trigger_console_action(&sess.session_id, true)
        .await
        .unwrap();
    assert!(delivered2);
    tokio::time::sleep(Duration::from_millis(450)).await;
    {
        let rec = upstream_received.lock().unwrap();
        let shift_down = build_rfb_key_event(true, 0xFFE1);
        let shift_up = build_rfb_key_event(false, 0xFFE1);
        assert!(
            rec.iter().any(|m| m == &shift_down),
            "interactive wake must send Shift_L down"
        );
        assert!(
            rec.iter().any(|m| m == &shift_up),
            "interactive wake must send Shift_L up"
        );
        assert!(
            rec.last() == Some(&full_fbur),
            "wake sequence must end with full-frame refresh, got last={:?}",
            rec.last()
        );
    }
}

#[test]
fn test_build_ec2_auth_headers_and_rsa_pkcs1v15() {
    let prof = EC2SignProfile {
        name: "p11".to_string(),
        region: "cn-south-1".to_string(),
        service: "open-api".to_string(),
        signed_headers: "path;x-amz-date".to_string(),
        include_query_string: true,
        use_cookie: false,
    };
    let now = Utc.with_ymd_and_hms(2026, 12, 11, 14, 0, 0).unwrap();
    let hdrs = build_ec2_auth_headers(
        "GET",
        "https://10.0.0.10/janus/20180725/servers?b=2&a=1",
        &[],
        "AKTEST",
        "SKTEST",
        &prof,
        "",
        now,
    );
    assert_eq!(
        hdrs.get("X-Amz-Date").map(String::as_str),
        Some("20261211T140000Z")
    );
    let auth = hdrs.get("Authorization").expect("Authorization header");
    assert!(
        auth.starts_with(
            "AWS4-HMAC-SHA256 Credential=AKTEST/20261211/cn-south-1/open-api/aws4_request, SignedHeaders=path;x-amz-date, Signature="
        ),
        "unexpected Authorization header: {auth}"
    );
    assert!(
        !auth.to_ascii_lowercase().contains("host"),
        "host must not be in SignedHeaders: {auth}"
    );

    // 验证 RFC 8017 PKCS#1 v1.5 加密可被真实 RSA 私钥精确解密还原
    let mut rng = rand::thread_rng();
    let priv_key = RsaPrivateKey::new(&mut rng, 1024).expect("generate 1024-bit RSA key");
    let mod_hex = priv_key.n().to_str_radix(16);
    let cipher_hex = rsa_pkcs1v15_encrypt_hex("Secret#2026", &mod_hex).expect("encrypt");
    let cipher_bytes = hex::decode(&cipher_hex).expect("hex decode");
    let plain_bytes = priv_key
        .decrypt(Pkcs1v15Encrypt, &cipher_bytes)
        .expect("rsa decrypt");
    assert_eq!(String::from_utf8(plain_bytes).unwrap(), "Secret#2026");
}

#[tokio::test]
async fn test_sangfor_scp_provider_ec2_probe_groups_capacity_and_console() {
    reset_sangfor_scp_caches();
    let probe_hits = Arc::new(AtomicUsize::new(0));

    fn check_auth(headers: &HeaderMap, hits: &AtomicUsize) -> Option<axum::response::Response> {
        let auth = headers
            .get("Authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        // 模拟仅接受第 2 个变体 SignedHeaders=x-amz-date，验证自动探测与缓存生效
        if !auth.contains("SignedHeaders=x-amz-date,") {
            hits.fetch_add(1, Ordering::SeqCst);
            return Some(
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"errcode": "401", "message": "bad signed headers"})),
                )
                    .into_response(),
            );
        }
        None
    }

    let mock_scp = Router::new()
        .route(
            "/janus/20180725/system/version",
            get(|State(hits): State<Arc<AtomicUsize>>, headers: HeaderMap| async move {
                if let Some(err) = check_auth(&headers, &hits) {
                    return err;
                }
                Json(json!({"code": 0, "data": {"version": "6.11.0"}})).into_response()
            }),
        )
        .route(
            "/janus/20180725/server-groups",
            get(|State(hits): State<Arc<AtomicUsize>>, headers: HeaderMap| async move {
                if let Some(err) = check_auth(&headers, &hits) {
                    return err;
                }
                Json(json!({
                    "errcode": "",
                    "data": {
                        "data": [
                            {"id": "g-root", "name": "研发集群", "az_id": "az-1"},
                            {"id": "g-test", "name": "自动化测试", "parent_id": "g-root", "az_id": "az-1"},
                            {"id": "g-test-sub", "name": "麒麟子组", "parent_id": "g-test", "az_id": "az-1"},
                            {"id": "g-prod", "name": "生产业务", "parent_id": "g-root", "az_id": "az-1"}
                        ]
                    }
                }))
                .into_response()
            }),
        )
        .route(
            "/janus/20240725/hosts",
            get(|State(hits): State<Arc<AtomicUsize>>, headers: HeaderMap| async move {
                if let Some(err) = check_auth(&headers, &hits) {
                    return err;
                }
                Json(json!({
                    "errcode": "",
                    "data": {
                        "data": [
                            {"cpu_cores": 32, "memory_mb": 131072, "cpu_usage_ratio": 0.45, "memory_usage_ratio": 0.55}
                        ]
                    }
                }))
                .into_response()
            }),
        )
        .route(
            "/janus/20200725/azs/az-1",
            get(|State(hits): State<Arc<AtomicUsize>>, headers: HeaderMap| async move {
                if let Some(err) = check_auth(&headers, &hits) {
                    return err;
                }
                Json(json!({
                    "errcode": "",
                    "data": {
                        "virtual_resources": {
                            "pool_cpu": {"limit": 64},
                            "pool_memory": {"limit": 131072}
                        }
                    }
                }))
                .into_response()
            }),
        )
        .route(
            "/janus/20240725/servers",
            get(
                |State(hits): State<Arc<AtomicUsize>>,
                 headers: HeaderMap,
                 Query(q): Query<HashMap<String, String>>| async move {
                    if let Some(err) = check_auth(&headers, &hits) {
                        return err;
                    }
                    let all = vec![
                        json!({"id": "vm-1", "name": "win10-01", "power_state": "on", "cores": 4, "memory_mb": 8192, "group_id": "g-test", "networks": [{"ip_address": "10.0.1.11", "mac_address": "AA-BB-CC-00-00-01"}]}),
                        json!({"id": "vm-2", "name": "kylin-01", "power_state": "off", "cores": 4, "memory_mb": 8192, "group_id": "g-test-sub", "networks": [{"ip_address": "10.0.1.12", "mac_address": "AA:BB:CC:00:00:02"}]}),
                        json!({"id": "vm-prod", "name": "prod-db", "power_state": "on", "cores": 16, "memory_mb": 32768, "group_id": "g-prod", "networks": [{"ip_address": "10.0.9.9", "mac_address": "AA:BB:CC:99:99:99"}]}),
                    ];
                    if q.get("power_state").map(String::as_str) == Some("on") {
                        return Json(json!({"errcode": "", "data": {"data": [all[0].clone(), all[2].clone()]}}))
                            .into_response();
                    }
                    Json(json!({"errcode": "", "data": {"data": all}})).into_response()
                },
            ),
        )
        .route(
            "/janus/20180725/servers/vm-1/remote-consoles",
            post(|State(hits): State<Arc<AtomicUsize>>, headers: HeaderMap| async move {
                if let Some(err) = check_auth(&headers, &hits) {
                    return err;
                }
                Json(json!({
                    "code": 0,
                    "data": {
                        "remote_console": {"protocol": "vnc", "type": "novnc", "url": "https://10.0.0.10/vnc_auto.html?token=abc"}
                    }
                }))
                .into_response()
            }),
        )
        .with_state(Arc::clone(&probe_hits));

    let srv = common::TestServer::spawn(mock_scp).await;

    let prov = SangforSCPProvider::new(ClusterConfig {
        cluster: domain::HCICluster {
            id: "c-scp-1".to_string(),
            name: "SCP测试集群".to_string(),
            provider_type: domain::HCI_PROVIDER_SANGFOR_SCP.to_string(),
            base_url: srv.base_url.clone(),
            auth_type: "sangfor_ec2".to_string(),
            auth_username: "AK1".to_string(),
            provider_options: common::btree_from_json(json!({
                "group_name": "自动化测试",
                "include_child_groups": true
            })),
            ..Default::default()
        },
        plain_auth_secret: "SK1".to_string(),
        extra_headers: std::collections::BTreeMap::new(),
    })
    .expect("SangforSCPProvider::new");

    let health = prov.health().await.expect("health");
    assert_eq!(health.provider_version, "6.11.0");
    assert_eq!(
        probe_hits.load(Ordering::SeqCst),
        1,
        "expected exactly 1 EC2 probe miss before caching"
    );

    // 验证分组隔离：仅可见自动化测试及其子分组 2 台 VM，绝不暴露 prod-db
    let vms = prov.list_vms().await.expect("list_vms");
    assert_eq!(vms.len(), 2, "expected 2 isolated VMs, got {vms:?}");
    let macs: Vec<String> = vms
        .iter()
        .flat_map(|v| v.mac_addresses.iter().cloned())
        .collect();
    assert!(
        macs.contains(&"aa:bb:cc:00:00:01".to_string())
            && macs.contains(&"aa:bb:cc:00:00:02".to_string()),
        "expected normalized lowercase MACs, got {macs:?}"
    );

    // 验证容量口径：分母=64 (AZ virtual_resources limit)，分子=20 (实盘开机 vm-1 + vm-prod)
    let cap_snap = prov.get_capacity().await.expect("get_capacity");
    assert_eq!(cap_snap.total_vcpu, 64);
    assert_eq!(cap_snap.allocated_vcpu, 20);
    assert_eq!(cap_snap.available_vcpu, 44);

    let cs = prov.get_console("vm-1").await.expect("get_console");
    assert!(
        cs.url.contains("vnc_auto.html"),
        "unexpected console: {cs:?}"
    );
}

#[tokio::test]
async fn test_hci_template_pre_clone_exec_once_per_task_and_failure_safety() {
    reset_mock_clusters();
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let alerts = Arc::new(AlertService::new(Arc::clone(&repo)));
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "test-secret",
        Some(Arc::clone(&alerts)),
        Duration::from_secs(10),
    ));

    let base_url = "mock://pre-clone-test";
    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "mock-pre-clone".to_string(),
            provider_type: domain::HCI_PROVIDER_MOCK.to_string(),
            base_url: base_url.to_string(),
            provider_options: Some(common::btree_from_json(json!({
                "mock_total_vcpu": 32,
                "mock_total_memory_mb": 65536
            }))),
            auto_schedule_enabled: Some(true),
            min_free_vcpu_reserve: Some(0),
            min_free_memory_mb_reserve: Some(0),
            boot_timeout_seconds: Some(30),
            graceful_shutdown_timeout_seconds: Some(15),
            ..Default::default()
        })
        .await
        .expect("create_cluster");

    // 清理默认 Mock VM，仅保留一台已关机的源模板虚拟机 vm-tpl-kylin
    for id in [
        "vm-win10-01",
        "vm-win10-02",
        "vm-win10-03",
        "vm-win10-04",
        "vm-kylin-01",
        "vm-kylin-02",
        "vm-kylin-03",
        "vm-kylin-04",
    ] {
        delete_mock_vm(base_url, id);
    }
    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-tpl-kylin".into(),
            name: "kylin-tpl-src".into(),
            power_state: domain::HCI_POWER_STOPPED.into(),
            vcpu: 4,
            memory_mb: 8192,
            ip_addresses: vec!["127.0.0.1".into()],
            mac_addresses: vec!["52:54:00:aa:bb:01".into()],
            hostname: "kylin-tpl-src".into(),
            os_family: "麒麟(x86)".into(),
            host_name: "hci-host-01".into(),
            group_id: "grp-autotest".into(),
            group_name: "自动化测试".into(),
            tags: BTreeMap::new(),
        },
    );

    // 启动模拟模板机 PZAgent HTTP 服务（真实路径 /api/v1/agent/health + /api/v1/agent/debug/commands）
    #[derive(Clone)]
    struct MockAgentState {
        calls: Arc<Mutex<Vec<(String, String)>>>,
        health_hits: Arc<Mutex<usize>>,
        cluster_base_url: String,
        repo: Arc<dyn Store>,
    }
    let recorded_calls: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let health_hits: Arc<Mutex<usize>> = Arc::new(Mutex::new(0));
    let agent_state = MockAgentState {
        calls: Arc::clone(&recorded_calls),
        health_hits: Arc::clone(&health_hits),
        cluster_base_url: base_url.to_string(),
        repo: Arc::clone(&repo),
    };
    let mock_agent_app = Router::new()
        .route(
            "/api/v1/agent/health",
            get(|State(st): State<MockAgentState>| async move {
                *st.health_hits.lock().unwrap() += 1;
                StatusCode::OK
            }),
        )
        .route(
            "/api/v1/agent/debug/commands",
            post(
                |State(st): State<MockAgentState>, Json(body): Json<serde_json::Value>| async move {
                    let cmd = body
                        .get("command")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let shell = body
                        .get("shell")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    // 断言调用模板机命令时，源模板机已拉起运行且尚未克隆出新 VM
                    let prov = testx::hci::build_provider(ClusterConfig {
                        cluster: domain::HCICluster {
                            id: "probe".into(),
                            provider_type: domain::HCI_PROVIDER_MOCK.into(),
                            base_url: st.cluster_base_url.clone(),
                            ..Default::default()
                        },
                        plain_auth_secret: String::new(),
                        extra_headers: BTreeMap::new(),
                    })
                    .unwrap();
                    let src_vm = prov.get_vm("vm-tpl-kylin").await.unwrap();
                    assert_eq!(
                        src_vm.power_state,
                        domain::HCI_POWER_RUNNING,
                        "template source VM must be running when pre-clone command executes"
                    );
                    let active_ops = st
                        .repo
                        .list_active_hci_clone_operations()
                        .await
                        .unwrap_or_default();
                    assert!(
                        active_ops
                            .iter()
                            .any(|op| op.status == "preparing_template"),
                        "clone op status should be preparing_template during pre-clone exec"
                    );

                    st.calls.lock().unwrap().push((cmd.clone(), shell));
                    if cmd.contains("FAIL_NOW") {
                        let ndjson = format!(
                            "{}\n{}\n{}\n{}\n",
                            json!({"type":"started","execution_id":"exec-fail"}),
                            json!({"type":"stderr","data":"simulated error: boom\n"}),
                            json!({"type":"exit","return_code":1,"duration_ms":12}),
                            json!({"type":"done","timed_out":false,"killed":false})
                        );
                        return (StatusCode::OK, ndjson);
                    }
                    let ndjson = format!(
                        "{}\n{}\n{}\n{}\n",
                        json!({"type":"started","execution_id":"exec-ok"}),
                        json!({"type":"stdout","data": format!("executed: {cmd}\n")}),
                        json!({"type":"exit","return_code":0,"duration_ms":25}),
                        json!({"type":"done","timed_out":false,"killed":false})
                    );
                    (StatusCode::OK, ndjson)
                },
            ),
        )
        .with_state(agent_state);
    let mock_agent_srv = common::TestServer::spawn(mock_agent_app).await;
    let mock_agent_port = mock_agent_srv
        .base_url
        .rsplit(':')
        .next()
        .unwrap()
        .parse::<i32>()
        .unwrap();

    // 源模板机记录：初始处于已关机离线态，绑定至 vm-tpl-kylin（power_policy=manual 不被常规唤醒）
    repo.upsert_machine(domain::Machine {
        machine_code: "m-tpl-kylin".into(),
        hostname: "kylin-tpl-src".into(),
        os_type: "麒麟(x86)".into(),
        advertise_host: "127.0.0.1".into(),
        api_port: mock_agent_port,
        mac_address: "52:54:00:aa:bb:01".into(),
        mac_addresses: vec!["52:54:00:aa:bb:01".into()],
        agent_status: "offline".into(),
        execution_status: "unknown".into(),
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-tpl-kylin".into(),
        hci_vm_name: "kylin-tpl-src".into(),
        hci_power_policy: domain::HCI_POLICY_MANUAL.into(),
        hci_power_state: domain::HCI_POWER_STOPPED.into(),
        hci_vcpu: 4,
        hci_memory_mb: 8192,
        ..Default::default()
    })
    .await
    .unwrap();

    // 后台模拟真实 PZAgent 开机上报心跳：当 MockProvider 将 vm-tpl-kylin 拉起后，自动置 m-tpl-kylin online
    let watcher_repo = Arc::clone(&repo);
    let watcher_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let watcher_stop_clone = Arc::clone(&watcher_stop);
    let watcher = tokio::spawn(async move {
        let prov = testx::hci::build_provider(ClusterConfig {
            cluster: domain::HCICluster {
                id: "watch".into(),
                provider_type: domain::HCI_PROVIDER_MOCK.into(),
                base_url: base_url.to_string(),
                ..Default::default()
            },
            plain_auth_secret: String::new(),
            extra_headers: BTreeMap::new(),
        })
        .unwrap();
        while !watcher_stop_clone.load(Ordering::SeqCst) {
            if let Ok(vm) = prov.get_vm("vm-tpl-kylin").await {
                if vm.power_state == domain::HCI_POWER_RUNNING {
                    if let Ok(mut m) = watcher_repo.get_machine("m-tpl-kylin").await {
                        if m.agent_status != "online" {
                            m.agent_status = "online".into();
                            m.execution_status = "idle".into();
                            m.hci_power_state = domain::HCI_POWER_RUNNING.into();
                            m.last_heartbeat_at = Utc::now();
                            let _ = watcher_repo.upsert_machine(m).await;
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });

    // 创建框架、项目与自动扩容克隆模板（特意配置 source_snapshot_id 验证预执行时自动忽略旧快照）
    repo.create_framework(domain::Framework {
        name: "pytest".into(),
        display_name: "Pytest".into(),
        is_active: true,
        ..Default::default()
    })
    .await
    .unwrap();
    let proj = repo
        .create_project(domain::Project {
            id: "proj-pre-clone".into(),
            name: "PreCloneProj".into(),
            framework_name: "pytest".into(),
            support_distributed: true,
            ..Default::default()
        })
        .await
        .unwrap();

    let vm_tpl = hci_svc
        .create_template(
            &cluster.id,
            testx::service::HCIVmTemplateUpsertInput {
                name: "麒麟动态克隆模板".into(),
                source_vm_id: "vm-tpl-kylin".into(),
                source_snapshot_id: Some("snap-vm-tpl-kylin-old".into()),
                os_type: "麒麟(x86)".into(),
                clone_type: "link".into(),
                name_prefix: "kylin-auto".into(),
                project_ids: Some(vec![proj.id.clone()]),
                enabled: Some(true),
                auto_scale_enabled: Some(true),
                max_cloned_vms: Some(5),
                max_concurrent_cloning: Some(2),
                ..Default::default()
            },
        )
        .await
        .expect("create_template");

    // 场景 1：不需要克隆机器的任务（已有在线空闲机足够承接），即便配置了 template_pre_clone_script 也绝不拉起模板机
    repo.upsert_machine(domain::Machine {
        machine_code: "m-existing-online".into(),
        hostname: "kylin-existing-01".into(),
        os_type: "麒麟(x86)".into(),
        advertise_host: "10.0.0.99".into(),
        api_port: 19700,
        agent_status: "online".into(),
        execution_status: "idle".into(),
        last_heartbeat_at: Utc::now(),
        ..Default::default()
    })
    .await
    .unwrap();
    let mut proj_with_existing = proj.clone();
    proj_with_existing.machine_codes = vec!["m-existing-online".into()];
    repo.update_project(proj_with_existing).await.unwrap();

    let task_no_clone = repo
        .create_task(domain::Task {
            id: "task-no-clone".into(),
            name: "无需克隆任务".into(),
            project_id: proj.id.clone(),
            framework_name: "pytest".into(),
            status: "running".into(),
            parallelism: 1,
            target_os_types: vec!["麒麟(x86)".into()],
            template_pre_clone_script: "echo should-not-run".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    repo.create_allocation(domain::Allocation {
        id: "alloc-existing-1".into(),
        task_id: task_no_clone.id.clone(),
        machine_code: "m-existing-online".into(),
        role: "standalone".into(),
        status: "running".into(),
        ..Default::default()
    })
    .await
    .unwrap();

    let preview_no_clone = hci_svc
        .reconcile_cluster(&cluster.id)
        .await
        .expect("reconcile no-clone");
    assert!(preview_no_clone.planned_clones.is_empty());
    assert_eq!(recorded_calls.lock().unwrap().len(), 0);
    let t_no_clone_after = repo.get_task(&task_no_clone.id).await.unwrap();
    assert!(!t_no_clone_after.template_pre_clone_done);

    // 清理场景 1 任务
    repo.delete_task(&task_no_clone.id).await.unwrap();
    let mut proj_empty_pool = repo.get_project(&proj.id).await.unwrap();
    proj_empty_pool.machine_codes.clear();
    repo.update_project(proj_empty_pool).await.unwrap();

    // 场景 2：需要克隆机器的任务（先克隆 1 台，再模拟同一任务追加第 2 批克隆），验证：
    //   a) 先拉起模板机 -> 执行命令（支持 {{params.*}} 渲染） -> 关机模板机 -> 再克隆
    //   b) 同一任务后续再次克隆时，不再重复执行模板机命令（全任务仅生效 1 次）
    let mut task_params = BTreeMap::new();
    task_params.insert("pkg".into(), json!("v2.5"));
    let task_clone = repo
        .create_task(domain::Task {
            id: "task-with-pre-clone".into(),
            name: "需克隆任务".into(),
            project_id: proj.id.clone(),
            framework_name: "pytest".into(),
            status: "queued".into(),
            parallelism: 1,
            target_os_types: vec!["麒麟(x86)".into()],
            params: task_params,
            template_pre_clone_script: "echo prep-{{params.pkg}}".into(),
            template_pre_clone_shell: "bash".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let res1 = hci_svc
        .reconcile_cluster(&cluster.id)
        .await
        .expect("reconcile clone 1");
    assert_eq!(res1.planned_clones.len(), 1);
    let op1_id = res1.planned_clones[0].operation_id.clone();

    // 等待异步克隆流水收敛至 waiting_claim
    let wait_deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        let op = repo.get_hci_clone_operation(&op1_id).await.unwrap();
        if op.status == "waiting_claim" {
            assert!(!op.new_vm_id.is_empty());
            assert!(
                op.source_snapshot_id.is_empty(),
                "pre-clone task should clone from live template state instead of stale snapshot"
            );
            break;
        }
        assert_ne!(
            op.status, "failed",
            "clone op1 failed: {}",
            op.error_message
        );
        assert!(
            std::time::Instant::now() < wait_deadline,
            "timeout waiting op1, current status={}",
            op.status
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // 校验命令严格执行 1 次、真实健康探针 /api/v1/agent/health 被命中、参数已渲染、任务状态落库、且源模板机已关闭
    assert!(
        *health_hits.lock().unwrap() >= 1,
        "must probe real PZAgent /api/v1/agent/health endpoint"
    );
    {
        let calls = recorded_calls.lock().unwrap();
        assert_eq!(calls.len(), 1, "expected exactly 1 pre-clone execution");
        assert_eq!(calls[0].0, "echo prep-v2.5");
        assert_eq!(calls[0].1, "bash");
    }
    let t_after_1 = repo.get_task(&task_clone.id).await.unwrap();
    assert!(t_after_1.template_pre_clone_done);
    assert_eq!(t_after_1.template_pre_clone_status, "succeeded");
    assert!(t_after_1.template_pre_clone_executed_at.is_some());
    assert!(t_after_1
        .template_pre_clone_output
        .contains("executed: echo prep-v2.5"));

    let prov_check = testx::hci::build_provider(ClusterConfig {
        cluster: cluster.clone(),
        plain_auth_secret: String::new(),
        extra_headers: BTreeMap::new(),
    })
    .unwrap();
    let tpl_vm_after = prov_check.get_vm("vm-tpl-kylin").await.unwrap();
    assert_eq!(
        tpl_vm_after.power_state,
        domain::HCI_POWER_STOPPED,
        "template source VM must be shut down after pre-clone execution"
    );

    // 同一任务再发起第 2 批克隆（直接构造 auto_demand 克隆流水并执行 execute_clone_batch），
    // 验证模板机预命令不再重复执行（总调用次数仍为 1）
    let op2 = repo
        .create_hci_clone_operation(domain::HCICloneOperation {
            id: "op-same-task-second-batch".into(),
            cluster_id: cluster.id.clone(),
            template_id: vm_tpl.id.clone(),
            action: "clone".into(),
            status: "pending".into(),
            trigger_source: "auto_demand".into(),
            trigger_task_id: task_clone.id.clone(),
            source_vm_id: "vm-tpl-kylin".into(),
            clone_type: "link".into(),
            target_vm_name: "kylin-auto-second".into(),
            target_vcpu: 4,
            target_memory_mb: 8192,
            ..Default::default()
        })
        .await
        .unwrap();
    hci_svc
        .clone_service()
        .execute_clone_batch(&cluster.id, std::slice::from_ref(&op2.id))
        .await
        .expect("second clone batch should succeed without re-running pre-clone");
    let op2_after = repo.get_hci_clone_operation(&op2.id).await.unwrap();
    assert_eq!(op2_after.status, "waiting_claim");

    // 场景 2.5：若某任务正处于模板机执行中 (template_pre_clone_status = running)，巡检绝不得为其再并发规划克隆单
    let task_running_pre = repo
        .create_task(domain::Task {
            id: "task-pre-clone-running-gate".into(),
            name: "模板机执行中门禁测试任务".into(),
            project_id: proj.id.clone(),
            framework_name: "pytest".into(),
            status: "queued".into(),
            parallelism: 2,
            target_os_types: vec!["麒麟(x86)".into()],
            template_pre_clone_script: "echo preparing".into(),
            template_pre_clone_shell: "bash".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    repo.update_task_template_pre_clone(&task_running_pre.id, "running", false, None, "")
        .await
        .unwrap();
    let res_gated = hci_svc
        .reconcile_cluster(&cluster.id)
        .await
        .expect("reconcile while pre-clone running");
    assert!(
        !res_gated
            .planned_clones
            .iter()
            .any(|p| p.for_task_id == task_running_pre.id),
        "must NOT plan parallel clones while task template_pre_clone is still running"
    );
    assert!(
        res_gated
            .blocked_reasons
            .iter()
            .any(|r| r.contains("正在执行模板机克隆前命令")),
        "expected serial-gate blocked reason, got: {:?}",
        res_gated.blocked_reasons
    );
    // 收尾该门禁测试任务，避免干扰后续失败路径断言
    repo.delete_task(&task_running_pre.id).await.unwrap();

    assert_eq!(
        recorded_calls.lock().unwrap().len(),
        1,
        "template pre-clone command must execute at most ONCE per task"
    );

    // 清理场景 2 任务与流水，进入场景 3：预命令退出码非 0 失败安全校验
    repo.delete_task(&task_clone.id).await.unwrap();
    let vms_before_fail = prov_check.list_vms().await.unwrap().len();
    let task_fail = repo
        .create_task(domain::Task {
            id: "task-pre-clone-fail".into(),
            name: "预执行失败任务".into(),
            project_id: proj.id.clone(),
            framework_name: "pytest".into(),
            status: "queued".into(),
            parallelism: 1,
            target_os_types: vec!["麒麟(x86)".into()],
            template_pre_clone_script: "FAIL_NOW".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let op_fail = repo
        .create_hci_clone_operation(domain::HCICloneOperation {
            id: "op-pre-clone-fail".into(),
            cluster_id: cluster.id.clone(),
            template_id: vm_tpl.id.clone(),
            action: "clone".into(),
            status: "pending".into(),
            trigger_source: "auto_demand".into(),
            trigger_task_id: task_fail.id.clone(),
            source_vm_id: "vm-tpl-kylin".into(),
            clone_type: "link".into(),
            target_vm_name: "kylin-auto-fail".into(),
            target_vcpu: 4,
            target_memory_mb: 8192,
            ..Default::default()
        })
        .await
        .unwrap();
    let fail_res = hci_svc
        .clone_service()
        .execute_clone_batch(&cluster.id, std::slice::from_ref(&op_fail.id))
        .await;
    assert!(
        fail_res.is_err(),
        "non-zero pre-clone command must fail batch"
    );

    let op_fail_after = repo.get_hci_clone_operation(&op_fail.id).await.unwrap();
    assert_eq!(op_fail_after.status, "failed");
    assert!(
        op_fail_after.error_message.contains("退出码 1")
            && op_fail_after.error_message.contains("boom"),
        "unexpected error_message: {}",
        op_fail_after.error_message
    );
    assert_eq!(
        prov_check.list_vms().await.unwrap().len(),
        vms_before_fail,
        "must NOT clone any VM when template pre-clone command fails"
    );
    assert_eq!(
        prov_check.get_vm("vm-tpl-kylin").await.unwrap().power_state,
        domain::HCI_POWER_STOPPED,
        "template source VM must STILL be shut down after failed pre-clone command"
    );
    let t_fail_after = repo.get_task(&task_fail.id).await.unwrap();
    assert_eq!(t_fail_after.template_pre_clone_status, "failed");
    assert!(!t_fail_after.template_pre_clone_done);
    assert_eq!(
        t_fail_after.status, "failed",
        "pure-clone task with no other pool machines should fail fast instead of hanging in queued"
    );

    watcher_stop.store(true, Ordering::SeqCst);
    let _ = watcher.await;
}

#[tokio::test]
async fn test_batch_delete_machines_powers_off_then_force_deletes_in_batch() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let alerts = Arc::new(AlertService::new(Arc::clone(&repo)));
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "batch-delete-secret",
        Some(alerts),
        Duration::from_secs(60),
    ));
    let tokens = Arc::new(testx::service::TokenService::new(Arc::clone(&repo)));
    let bridge_svc = Arc::new(testx::service::BridgeService::new(
        Arc::clone(&repo),
        Arc::clone(&tokens),
    ));
    bridge_svc.set_hci_clone(hci_svc.clone_service());

    let base_url = "mock://batch-delete-phase-test";
    testx::hci::clear_mock_operation_timeline(base_url);
    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "批量删除测试集群".into(),
            provider_type: domain::HCI_PROVIDER_MOCK.into(),
            base_url: base_url.into(),
            enabled: Some(true),
            auto_schedule_enabled: Some(false),
            ..Default::default()
        })
        .await
        .expect("create cluster");

    // 创建 3 台开机中可删克隆机 + 1 台有活跃租约的开机克隆机 + 1 台普通非克隆测试机
    for idx in 1..=4 {
        let vm_id = format!("vm-bdel-{idx}");
        let code = format!("m-bdel-{idx}");
        testx::hci::set_mock_vm(
            base_url,
            testx::hci::VMInfo {
                vm_id: vm_id.clone(),
                name: format!("bdel-cloned-{idx}"),
                power_state: domain::HCI_POWER_RUNNING.into(),
                vcpu: 4,
                memory_mb: 8192,
                ip_addresses: vec![format!("10.20.1.{idx}")],
                mac_addresses: vec![format!("52:54:00:b0:01:0{idx}")],
                ..Default::default()
            },
        );
        repo.upsert_machine(domain::Machine {
            machine_code: code,
            name: format!("bdel-cloned-{idx}"),
            hostname: format!("bdel-cloned-{idx}"),
            os_type: "麒麟(x86)".into(),
            advertise_host: format!("10.20.1.{idx}"),
            api_port: 19700,
            agent_status: "online".into(),
            execution_status: "idle".into(),
            hci_cluster_id: cluster.id.clone(),
            hci_vm_id: vm_id,
            hci_vm_name: format!("bdel-cloned-{idx}"),
            hci_is_cloned: true,
            hci_power_state: domain::HCI_POWER_RUNNING.into(),
            last_heartbeat_at: Utc::now(),
            ..Default::default()
        })
        .await
        .unwrap();
    }
    // 第 4 台绑定活跃任务租约，应被安全跳过而不阻塞其他机器
    repo.create_allocation(domain::Allocation {
        id: "alloc-busy-4".into(),
        task_id: "task-busy-4".into(),
        machine_code: "m-bdel-4".into(),
        role: "worker".into(),
        status: "running".into(),
        ..Default::default()
    })
    .await
    .unwrap();
    // 第 5 台普通物理/静态机
    repo.upsert_machine(domain::Machine {
        machine_code: "m-normal-5".into(),
        name: "normal-box-5".into(),
        hostname: "normal-box-5".into(),
        agent_status: "offline".into(),
        ..Default::default()
    })
    .await
    .unwrap();

    let codes = vec![
        "m-bdel-1".to_string(),
        "m-bdel-2".to_string(),
        "m-bdel-3".to_string(),
        "m-bdel-4".to_string(),
        "m-normal-5".to_string(),
    ];
    let results = bridge_svc
        .batch_delete_machines_with_actor(&codes, "admin")
        .await;
    assert_eq!(results.len(), 5);
    assert!(results[0].ok && results[0].hci_deleted);
    assert!(results[1].ok && results[1].hci_deleted);
    assert!(results[2].ok && results[2].hci_deleted);
    assert!(!results[3].ok && results[3].error.contains("活跃任务租约"));
    assert!(results[4].ok && !results[4].hci_deleted);

    // 断言阶段 1：3 台开机克隆机合并为 1 次批量强断电调用
    let batch_off_calls = testx::hci::mock_batch_power_off_calls(base_url);
    assert_eq!(
        batch_off_calls.len(),
        1,
        "expected exactly ONE batch_power_off call for all 3 VMs, got: {:?}",
        batch_off_calls
    );
    let mut powered_ids = batch_off_calls[0].clone();
    powered_ids.sort();
    assert_eq!(powered_ids, vec!["vm-bdel-1", "vm-bdel-2", "vm-bdel-3"]);

    // 断言两阶段严格顺序：批量关机必须在所有 delete_vm 之前，且全部使用 force=true 彻底删除
    let timeline = testx::hci::mock_operation_timeline(base_url);
    let batch_off_pos = timeline
        .iter()
        .position(|e| e.starts_with("batch_power_off:"))
        .expect("batch_power_off event");
    let first_delete_pos = timeline
        .iter()
        .position(|e| e.starts_with("delete_vm:"))
        .expect("delete_vm event");
    assert!(
        batch_off_pos < first_delete_pos,
        "batch_power_off must finish BEFORE any delete_vm, timeline={:?}",
        timeline
    );
    for idx in 1..=3 {
        let vid = format!("vm-bdel-{idx}");
        assert_eq!(
            testx::hci::mock_last_delete_force(base_url, &vid),
            Some(true),
            "{vid} must be permanently deleted with force=true"
        );
        assert!(repo.get_machine(&format!("m-bdel-{idx}")).await.is_err());
    }
    assert!(repo.get_machine("m-normal-5").await.is_err());

    // 第 4 台有活跃任务的机器与超融合 VM 均完整保留
    assert!(repo.get_machine("m-bdel-4").await.is_ok());
    let prov = testx::hci::build_provider(ClusterConfig {
        cluster: cluster.clone(),
        plain_auth_secret: String::new(),
        extra_headers: BTreeMap::new(),
    })
    .unwrap();
    assert!(prov.get_vm("vm-bdel-1").await.is_err());
    assert!(prov.get_vm("vm-bdel-2").await.is_err());
    assert!(prov.get_vm("vm-bdel-3").await.is_err());
    assert_eq!(
        prov.get_vm("vm-bdel-4").await.unwrap().power_state,
        domain::HCI_POWER_RUNNING
    );
}

#[tokio::test]
async fn test_task_stopped_cancels_remaining_clones_and_force_deletes_task_cloned_vms() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let alerts = Arc::new(AlertService::new(Arc::clone(&repo)));
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "task-stop-cleanup-secret",
        Some(alerts),
        Duration::from_secs(60),
    ));
    let tokens = Arc::new(testx::service::TokenService::new(Arc::clone(&repo)));
    let bridge_svc = Arc::new(testx::service::BridgeService::new(
        Arc::clone(&repo),
        Arc::clone(&tokens),
    ));
    bridge_svc.set_hci_clone(hci_svc.clone_service());

    let base_url = "mock://task-stop-cleanup-test";
    testx::hci::clear_mock_operation_timeline(base_url);
    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "任务停止清理测试集群".into(),
            provider_type: domain::HCI_PROVIDER_MOCK.into(),
            base_url: base_url.into(),
            enabled: Some(true),
            auto_schedule_enabled: Some(false),
            ..Default::default()
        })
        .await
        .expect("create cluster");

    // 准备 Task A（将被手动取消）与 Task B（无关正常任务）
    repo.create_framework(domain::Framework {
        name: "pytest".into(),
        display_name: "Pytest".into(),
        is_active: true,
        capabilities: domain::FrameworkCapabilities {
            case_queue_distributed: true,
            ..Default::default()
        },
        ..Default::default()
    })
    .await
    .unwrap();
    let proj = repo
        .create_project(domain::Project {
            id: "proj-abort".into(),
            name: "AbortCleanupProj".into(),
            framework_name: "pytest".into(),
            support_distributed: true,
            ..Default::default()
        })
        .await
        .unwrap();

    let task_a = repo
        .create_task(domain::Task {
            id: "task-abort-a".into(),
            name: "待取消任务A".into(),
            project_id: proj.id.clone(),
            framework_name: "pytest".into(),
            status: "running".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let task_b = repo
        .create_task(domain::Task {
            id: "task-keep-b".into(),
            name: "运行中任务B".into(),
            project_id: proj.id.clone(),
            framework_name: "pytest".into(),
            status: "running".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    // 为 Task A 创建：
    //  1) m-a1（已认领且正持有 Task A 自身活跃租约）
    //  2) m-a2（已认领空闲）
    //  3) vm-a-wait（已克隆开机，处于 waiting_claim 尚未认领）
    //  4) op-a-pend（尚在 pending 队列中未开始克隆）
    for (vm_id, code, mac, running_for_a) in [
        ("vm-a1", "m-a1", "52:54:00:a1:00:01", true),
        ("vm-a2", "m-a2", "52:54:00:a1:00:02", false),
    ] {
        testx::hci::set_mock_vm(
            base_url,
            testx::hci::VMInfo {
                vm_id: vm_id.into(),
                name: format!("clone-{vm_id}"),
                power_state: domain::HCI_POWER_RUNNING.into(),
                mac_addresses: vec![mac.into()],
                ..Default::default()
            },
        );
        repo.upsert_machine(domain::Machine {
            machine_code: code.into(),
            name: format!("clone-{vm_id}"),
            agent_status: "online".into(),
            execution_status: if running_for_a { "running" } else { "idle" }.into(),
            current_task_id: if running_for_a {
                task_a.id.clone()
            } else {
                String::new()
            },
            current_execution_id: if running_for_a {
                "alloc-a1".into()
            } else {
                String::new()
            },
            hci_cluster_id: cluster.id.clone(),
            hci_vm_id: vm_id.into(),
            hci_vm_name: format!("clone-{vm_id}"),
            hci_is_cloned: true,
            hci_power_state: domain::HCI_POWER_RUNNING.into(),
            mac_address: mac.into(),
            mac_addresses: vec![mac.into()],
            ..Default::default()
        })
        .await
        .unwrap();
        repo.create_hci_clone_operation(domain::HCICloneOperation {
            id: format!("op-{vm_id}"),
            cluster_id: cluster.id.clone(),
            action: "clone".into(),
            status: "succeeded".into(),
            trigger_source: "auto_demand".into(),
            trigger_task_id: task_a.id.clone(),
            source_vm_id: "vm-tpl-src".into(),
            new_vm_id: vm_id.into(),
            new_mac_addresses: vec![mac.into()],
            claimed_machine_code: code.into(),
            target_vm_name: format!("clone-{vm_id}"),
            ..Default::default()
        })
        .await
        .unwrap();
    }
    repo.create_allocation(domain::Allocation {
        id: "alloc-a1".into(),
        task_id: task_a.id.clone(),
        machine_code: "m-a1".into(),
        role: "worker".into(),
        status: "running".into(),
        ..Default::default()
    })
    .await
    .unwrap();

    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-a-wait".into(),
            name: "clone-a-wait".into(),
            power_state: domain::HCI_POWER_RUNNING.into(),
            mac_addresses: vec!["52:54:00:a1:00:03".into()],
            ..Default::default()
        },
    );
    repo.create_hci_clone_operation(domain::HCICloneOperation {
        id: "op-a-wait".into(),
        cluster_id: cluster.id.clone(),
        action: "clone".into(),
        status: "waiting_claim".into(),
        trigger_source: "auto_demand".into(),
        trigger_task_id: task_a.id.clone(),
        source_vm_id: "vm-tpl-src".into(),
        new_vm_id: "vm-a-wait".into(),
        new_mac_addresses: vec!["52:54:00:a1:00:03".into()],
        target_vm_name: "clone-a-wait".into(),
        ..Default::default()
    })
    .await
    .unwrap();
    repo.create_hci_clone_operation(domain::HCICloneOperation {
        id: "op-a-pend".into(),
        cluster_id: cluster.id.clone(),
        action: "clone".into(),
        status: "pending".into(),
        trigger_source: "auto_demand".into(),
        trigger_task_id: task_a.id.clone(),
        source_vm_id: "vm-tpl-src".into(),
        target_vm_name: "clone-a-pend".into(),
        ..Default::default()
    })
    .await
    .unwrap();

    // Task B 的克隆机（不应受 Task A 取消影响）
    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-b1".into(),
            name: "clone-b1".into(),
            power_state: domain::HCI_POWER_RUNNING.into(),
            mac_addresses: vec!["52:54:00:b1:00:01".into()],
            ..Default::default()
        },
    );
    repo.upsert_machine(domain::Machine {
        machine_code: "m-b1".into(),
        name: "clone-b1".into(),
        agent_status: "online".into(),
        execution_status: "idle".into(),
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-b1".into(),
        hci_is_cloned: true,
        hci_power_state: domain::HCI_POWER_RUNNING.into(),
        ..Default::default()
    })
    .await
    .unwrap();
    repo.create_hci_clone_operation(domain::HCICloneOperation {
        id: "op-b1".into(),
        cluster_id: cluster.id.clone(),
        action: "clone".into(),
        status: "succeeded".into(),
        trigger_source: "auto_demand".into(),
        trigger_task_id: task_b.id.clone(),
        source_vm_id: "vm-tpl-src".into(),
        new_vm_id: "vm-b1".into(),
        claimed_machine_code: "m-b1".into(),
        target_vm_name: "clone-b1".into(),
        ..Default::default()
    })
    .await
    .unwrap();

    // 取消 Task A
    bridge_svc
        .cancel_task(&task_a.id, "用户手动终止测试")
        .await
        .expect("cancel task A");

    let prov = testx::hci::build_provider(ClusterConfig {
        cluster: cluster.clone(),
        plain_auth_secret: String::new(),
        extra_headers: BTreeMap::new(),
    })
    .unwrap();

    // 等待后台两阶段批量彻底删除完成
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let gone_a1 = prov.get_vm("vm-a1").await.is_err();
        let gone_a2 = prov.get_vm("vm-a2").await.is_err();
        let gone_wait = prov.get_vm("vm-a-wait").await.is_err();
        let db_clean =
            repo.get_machine("m-a1").await.is_err() && repo.get_machine("m-a2").await.is_err();
        if gone_a1 && gone_a2 && gone_wait && db_clean {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timeout waiting Task A cloned VMs cleanup"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    assert_eq!(
        repo.get_hci_clone_operation("op-a-pend")
            .await
            .unwrap()
            .status,
        "cancelled"
    );
    assert_eq!(
        repo.get_hci_clone_operation("op-a-wait")
            .await
            .unwrap()
            .status,
        "cancelled"
    );
    for vid in ["vm-a1", "vm-a2", "vm-a-wait"] {
        assert_eq!(
            testx::hci::mock_last_delete_force(base_url, vid),
            Some(true),
            "{vid} must be permanently deleted with force=true"
        );
    }
    // Task B 的克隆机完全不受影响
    assert!(repo.get_machine("m-b1").await.is_ok());
    assert_eq!(
        prov.get_vm("vm-b1").await.unwrap().power_state,
        domain::HCI_POWER_RUNNING
    );

    // 场景 2：异常终止（用例收集失败 collect_failed -> status=error），同样取消剩余克隆单并彻底删机
    let task_c = repo
        .create_task(domain::Task {
            id: "task-collect-abort-c".into(),
            name: "收集失败任务C".into(),
            project_id: proj.id.clone(),
            framework_name: "pytest".into(),
            status: "running".into(),
            framework_snapshot: domain::FrameworkSnapshot {
                name: "pytest".into(),
                capabilities: domain::FrameworkCapabilities {
                    case_queue_distributed: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        })
        .await
        .unwrap();
    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-c1".into(),
            name: "clone-c1".into(),
            power_state: domain::HCI_POWER_RUNNING.into(),
            mac_addresses: vec!["52:54:00:c1:00:01".into()],
            ..Default::default()
        },
    );
    repo.upsert_machine(domain::Machine {
        machine_code: "m-c1".into(),
        name: "clone-c1".into(),
        agent_status: "online".into(),
        execution_status: "running".into(),
        current_task_id: task_c.id.clone(),
        current_execution_id: "alloc-c1".into(),
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-c1".into(),
        hci_is_cloned: true,
        hci_power_state: domain::HCI_POWER_RUNNING.into(),
        ..Default::default()
    })
    .await
    .unwrap();
    repo.create_allocation(domain::Allocation {
        id: "alloc-c1".into(),
        task_id: task_c.id.clone(),
        machine_code: "m-c1".into(),
        role: "worker".into(),
        status: "running".into(),
        ..Default::default()
    })
    .await
    .unwrap();
    repo.create_hci_clone_operation(domain::HCICloneOperation {
        id: "op-c1".into(),
        cluster_id: cluster.id.clone(),
        action: "clone".into(),
        status: "succeeded".into(),
        trigger_source: "auto_demand".into(),
        trigger_task_id: task_c.id.clone(),
        source_vm_id: "vm-tpl-src".into(),
        new_vm_id: "vm-c1".into(),
        claimed_machine_code: "m-c1".into(),
        target_vm_name: "clone-c1".into(),
        ..Default::default()
    })
    .await
    .unwrap();
    repo.create_hci_clone_operation(domain::HCICloneOperation {
        id: "op-c-pend".into(),
        cluster_id: cluster.id.clone(),
        action: "clone".into(),
        status: "pending".into(),
        trigger_source: "auto_demand".into(),
        trigger_task_id: task_c.id.clone(),
        source_vm_id: "vm-tpl-src".into(),
        target_vm_name: "clone-c-pend".into(),
        ..Default::default()
    })
    .await
    .unwrap();

    bridge_svc
        .handle_execution_lifecycle(testx::service::LifecycleInput {
            execution_id: "alloc-c1".into(),
            task_id: task_c.id.clone(),
            machine_code: "m-c1".into(),
            phase: "exited".into(),
            stage: "collect".into(),
            exit_code: Some(2),
            error_message: "ImportError during pytest collect".into(),
            ..Default::default()
        })
        .await
        .expect("handle collect fail lifecycle");

    let deadline2 = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if prov.get_vm("vm-c1").await.is_err() && repo.get_machine("m-c1").await.is_err() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline2,
            "timeout waiting Task C cloned VM cleanup on collect failure"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(
        repo.get_hci_clone_operation("op-c-pend")
            .await
            .unwrap()
            .status,
        "cancelled"
    );
    assert_eq!(
        testx::hci::mock_last_delete_force(base_url, "vm-c1"),
        Some(true)
    );
}

#[tokio::test]
async fn test_task_cancelled_during_template_pre_clone_aborts_and_shuts_down_source_vm() {
    let cmd_started = Arc::new(tokio::sync::Notify::new());
    let cmd_cancelled_notify = Arc::new(tokio::sync::Notify::new());
    let cancel_endpoint_hit = Arc::new(std::sync::atomic::AtomicBool::new(false));

    let started_tx = Arc::clone(&cmd_started);
    let cancel_rx = Arc::clone(&cmd_cancelled_notify);
    let cancel_tx = Arc::clone(&cmd_cancelled_notify);
    let cancel_hit_flag = Arc::clone(&cancel_endpoint_hit);

    let agent_router = Router::new()
        .route(
            "/api/v1/agent/health",
            get(|| async { Json(json!({ "status": "ok" })) }),
        )
        .route(
            "/api/v1/agent/debug/commands",
            post(move |Json(_body): Json<serde_json::Value>| {
                let started = Arc::clone(&started_tx);
                let cancelled = Arc::clone(&cancel_rx);
                async move {
                    let (tx, rx) =
                        tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(8);
                    tokio::spawn(async move {
                        let first = format!(
                            "{}\n",
                            json!({"type": "started", "execution_id": "dbg-slow-1"})
                        );
                        let _ = tx.send(Ok(axum::body::Bytes::from(first))).await;
                        // 等客户端 HTTP 流读完首个 started 事件后再触发测试取消，确定性验证 /cancel 转发
                        tokio::time::sleep(Duration::from_millis(120)).await;
                        started.notify_one();
                        let _ = tokio::time::timeout(Duration::from_secs(10), cancelled.notified())
                            .await;
                        let done = format!(
                            "{}\n",
                            json!({"type": "done", "timed_out": false, "killed": true})
                        );
                        let _ = tx.send(Ok(axum::body::Bytes::from(done))).await;
                    });
                    let stream = tokio_stream::wrappers::ReceiverStream::new(rx);
                    axum::response::Response::builder()
                        .status(StatusCode::OK)
                        .header("content-type", "application/x-ndjson")
                        .body(axum::body::Body::from_stream(stream))
                        .unwrap()
                }
            }),
        )
        .route(
            "/api/v1/agent/debug/commands/{exec_id}/cancel",
            post(move |Path(exec_id): Path<String>| {
                let hit = Arc::clone(&cancel_hit_flag);
                let notify = Arc::clone(&cancel_tx);
                async move {
                    if exec_id == "dbg-slow-1" {
                        hit.store(true, Ordering::SeqCst);
                        notify.notify_one();
                    }
                    Json(json!({ "ok": true, "execution_id": exec_id, "cancelled": true }))
                }
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let agent_port = listener.local_addr().unwrap().port() as i32;
    tokio::spawn(async move {
        let _ = axum::serve(listener, agent_router).await;
    });

    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let alerts = Arc::new(AlertService::new(Arc::clone(&repo)));
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "tpl-cancel-secret",
        Some(alerts),
        Duration::from_secs(60),
    ));
    let tokens = Arc::new(testx::service::TokenService::new(Arc::clone(&repo)));
    let bridge_svc = Arc::new(testx::service::BridgeService::new(
        Arc::clone(&repo),
        Arc::clone(&tokens),
    ));
    bridge_svc.set_hci_clone(hci_svc.clone_service());

    let base_url = "mock://tpl-cancel-mid-cmd-test";
    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "模板取消测试集群".into(),
            provider_type: domain::HCI_PROVIDER_MOCK.into(),
            base_url: base_url.into(),
            enabled: Some(true),
            auto_schedule_enabled: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();

    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-tpl-cancel".into(),
            name: "tpl-cancel-src".into(),
            power_state: domain::HCI_POWER_STOPPED.into(),
            vcpu: 4,
            memory_mb: 8192,
            ip_addresses: vec!["127.0.0.1".into()],
            mac_addresses: vec!["52:54:00:cc:cc:01".into()],
            ..Default::default()
        },
    );
    repo.upsert_machine(domain::Machine {
        machine_code: "m-tpl-cancel".into(),
        hostname: "tpl-cancel-src".into(),
        os_type: "麒麟(x86)".into(),
        advertise_host: "127.0.0.1".into(),
        api_port: agent_port,
        agent_status: "offline".into(),
        execution_status: "unknown".into(),
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-tpl-cancel".into(),
        hci_power_state: domain::HCI_POWER_STOPPED.into(),
        mac_address: "52:54:00:cc:cc:01".into(),
        mac_addresses: vec!["52:54:00:cc:cc:01".into()],
        ..Default::default()
    })
    .await
    .unwrap();

    // 模拟源模板机开机后 PZAgent 上线
    let w_repo = Arc::clone(&repo);
    let w_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let w_stop_clone = Arc::clone(&w_stop);
    let watcher = tokio::spawn(async move {
        let prov = testx::hci::build_provider(ClusterConfig {
            cluster: domain::HCICluster {
                id: "w".into(),
                provider_type: domain::HCI_PROVIDER_MOCK.into(),
                base_url: base_url.into(),
                ..Default::default()
            },
            plain_auth_secret: String::new(),
            extra_headers: BTreeMap::new(),
        })
        .unwrap();
        while !w_stop_clone.load(Ordering::SeqCst) {
            if let Ok(vm) = prov.get_vm("vm-tpl-cancel").await {
                if vm.power_state == domain::HCI_POWER_RUNNING {
                    if let Ok(mut m) = w_repo.get_machine("m-tpl-cancel").await {
                        if m.agent_status != "online" {
                            m.agent_status = "online".into();
                            m.execution_status = "idle".into();
                            m.hci_power_state = domain::HCI_POWER_RUNNING.into();
                            m.last_heartbeat_at = Utc::now();
                            let _ = w_repo.upsert_machine(m).await;
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    });

    let prov_check = testx::hci::build_provider(ClusterConfig {
        cluster: cluster.clone(),
        plain_auth_secret: String::new(),
        extra_headers: BTreeMap::new(),
    })
    .unwrap();
    let vms_before = prov_check.list_vms().await.unwrap().len();

    let task = repo
        .create_task(domain::Task {
            id: "task-cancel-mid-tpl".into(),
            name: "模板预执行途中取消任务".into(),
            project_id: "proj-1".into(),
            framework_name: "pytest".into(),
            status: "queued".into(),
            parallelism: 2,
            target_os_types: vec!["麒麟(x86)".into()],
            template_pre_clone_script: "sleep 300".into(),
            template_pre_clone_shell: "bash".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let op = repo
        .create_hci_clone_operation(domain::HCICloneOperation {
            id: "op-cancel-mid-tpl".into(),
            cluster_id: cluster.id.clone(),
            action: "clone".into(),
            status: "pending".into(),
            trigger_source: "auto_demand".into(),
            trigger_task_id: task.id.clone(),
            source_vm_id: "vm-tpl-cancel".into(),
            clone_type: "link".into(),
            target_vm_name: "kylin-cancel-mid".into(),
            target_vcpu: 4,
            target_memory_mb: 8192,
            ..Default::default()
        })
        .await
        .unwrap();

    let cs = hci_svc.clone_service();
    let cid = cluster.id.clone();
    let oid = op.id.clone();
    let clone_handle = tokio::spawn(async move { cs.execute_clone_batch(&cid, &[oid]).await });

    // 等模板机预命令真正进入执行态后，立刻取消任务
    tokio::time::timeout(Duration::from_secs(5), cmd_started.notified())
        .await
        .expect("template pre-clone command should start");

    bridge_svc
        .cancel_task(&task.id, "模板机执行中途取消")
        .await
        .expect("cancel task mid pre-clone");

    let batch_res = tokio::time::timeout(Duration::from_secs(5), clone_handle)
        .await
        .expect("clone batch should exit promptly on cancel")
        .unwrap();
    assert!(batch_res.is_ok());

    assert!(
        cancel_endpoint_hit.load(Ordering::SeqCst),
        "must invoke PZAgent /api/v1/agent/debug/commands/{{exec_id}}/cancel"
    );
    assert_eq!(
        prov_check
            .get_vm("vm-tpl-cancel")
            .await
            .unwrap()
            .power_state,
        domain::HCI_POWER_STOPPED,
        "source template VM must be safely shut down and NEVER deleted"
    );
    assert_eq!(
        prov_check.list_vms().await.unwrap().len(),
        vms_before,
        "must NOT clone any VM after task was cancelled during template pre-clone"
    );
    assert_eq!(
        repo.get_hci_clone_operation(&op.id).await.unwrap().status,
        "cancelled"
    );
    assert_eq!(
        repo.get_task(&task.id)
            .await
            .unwrap()
            .template_pre_clone_status,
        "cancelled"
    );

    w_stop.store(true, Ordering::SeqCst);
    let _ = watcher.await;
}

#[tokio::test]
async fn test_deleting_machine_status_blocks_task_dispatch_and_survives_heartbeat() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let alerts = Arc::new(AlertService::new(Arc::clone(&repo)));
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "deleting-status-secret",
        Some(alerts),
        Duration::from_secs(60),
    ));
    let tokens = Arc::new(testx::service::TokenService::new(Arc::clone(&repo)));
    let bridge_svc = Arc::new(testx::service::BridgeService::new(
        Arc::clone(&repo),
        Arc::clone(&tokens),
    ));
    bridge_svc.set_hci_clone(hci_svc.clone_service());
    let dispatcher = Arc::new(testx::service::Dispatcher::new(
        Arc::clone(&repo),
        Arc::clone(&tokens),
        "http://127.0.0.1:18090",
        Duration::from_secs(45),
    ));

    let base_url = "mock://deleting-status-test";
    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "删除中状态测试集群".into(),
            provider_type: domain::HCI_PROVIDER_MOCK.into(),
            base_url: base_url.into(),
            enabled: Some(true),
            auto_schedule_enabled: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();

    repo.create_framework(domain::Framework {
        name: "pytest".into(),
        display_name: "Pytest".into(),
        is_active: true,
        execution_spec: domain::ExecutionSpec {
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

    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-del-lock".into(),
            name: "cloned-deleting".into(),
            power_state: domain::HCI_POWER_STOPPED.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:dd:00:01".into()],
            ..Default::default()
        },
    );
    repo.upsert_machine(domain::Machine {
        machine_code: "m-del-lock".into(),
        name: "cloned-deleting".into(),
        hostname: "cloned-deleting".into(),
        os_type: "麒麟(x86)".into(),
        advertise_host: "127.0.0.1".into(),
        api_port: 19999,
        agent_status: "online".into(),
        execution_status: "deleting".into(),
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-del-lock".into(),
        hci_is_cloned: true,
        hci_power_policy: domain::HCI_POLICY_ELASTIC.into(),
        hci_power_state: domain::HCI_POWER_STOPPED.into(),
        mac_address: "52:54:00:dd:00:01".into(),
        mac_addresses: vec!["52:54:00:dd:00:01".into()],
        last_heartbeat_at: Utc::now(),
        ..Default::default()
    })
    .await
    .unwrap();

    let proj = repo
        .create_project(domain::Project {
            id: "proj-del-lock".into(),
            name: "DeletingLockProj".into(),
            framework_name: "pytest".into(),
            machine_codes: vec!["m-del-lock".into()],
            ..Default::default()
        })
        .await
        .unwrap();

    // 1. 即使 PZAgent 在关机前又发来一次 idle 心跳，也不得把 deleting 覆写回 idle
    let (after_hb, _) = bridge_svc
        .machine_heartbeat(domain::Machine {
            machine_code: "m-del-lock".into(),
            hostname: "cloned-deleting".into(),
            advertise_host: "127.0.0.1".into(),
            api_port: 19999,
            execution_status: "idle".into(),
            mac_address: "52:54:00:dd:00:01".into(),
            mac_addresses: vec!["52:54:00:dd:00:01".into()],
            ..Default::default()
        })
        .await
        .expect("heartbeat on deleting machine");
    assert_eq!(
        after_hb.execution_status, "deleting",
        "heartbeat must NOT overwrite deleting back to idle"
    );

    // 2. 新建任务显式指定该「删除中」机器必须直接被拒绝
    let create_err = bridge_svc
        .create_task(testx::service::CreateTaskInput {
            name: "指定删除中机器任务".into(),
            project_id: proj.id.clone(),
            parallelism: 1,
            preferred_machine_code: "m-del-lock".into(),
            ..Default::default()
        })
        .await;
    assert!(
        create_err.is_err(),
        "creating task pinned to a deleting machine must fail"
    );

    // 3. 普通排队任务由调度器巡检时，绝不得派发给「删除中」机器，超融合编排器也不得唤醒它
    let task_q = bridge_svc
        .create_task(testx::service::CreateTaskInput {
            name: "普通排队任务".into(),
            project_id: proj.id.clone(),
            parallelism: 1,
            target_os_types: vec!["麒麟(x86)".into()],
            ..Default::default()
        })
        .await
        .unwrap();
    dispatcher.reconcile_once().await;
    let allocs = repo.list_allocations_by_task(&task_q.id).await.unwrap();
    assert!(
        allocs.is_empty(),
        "dispatcher must NOT dispatch tasks to a deleting machine, got: {:?}",
        allocs
    );

    let preview = hci_svc
        .preview_reconcile(&cluster.id)
        .await
        .expect("preview reconcile");
    assert!(
        !preview
            .planned_boots
            .iter()
            .any(|b| b.machine_code == "m-del-lock"),
        "orchestrator must NOT wake up a deleting machine"
    );

    // 4. 销毁失败时自动恢复状态（避免永久卡死在 deleting）
    // 删掉关联集群触发失败路径
    repo.delete_hci_cluster(&cluster.id).await.unwrap();
    let fail_outcomes = hci_svc
        .clone_service()
        .destroy_targets_batch(
            vec![testx::hci::BatchDestroyTarget {
                cluster_id: cluster.id.clone(),
                vm_id: "vm-del-lock".into(),
                vm_name: "cloned-deleting".into(),
                machine_code: "m-del-lock".into(),
                ..Default::default()
            }],
            true,
            "触发失败恢复校验",
            "admin",
            "test",
        )
        .await;
    assert_eq!(fail_outcomes.len(), 1);
    assert!(!fail_outcomes[0].ok);
    let m_recovered = repo.get_machine("m-del-lock").await.unwrap();
    assert_ne!(
        m_recovered.execution_status, "deleting",
        "failed deletion must restore machine out of deleting status"
    );
}

#[tokio::test]
async fn test_hci_cluster_budget_update_not_clobbered_by_sync_and_validates_bounds() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "budget-test-secret",
        None,
        Duration::from_secs(60),
    ));

    let base_url = "mock://hci-budget-guardrails-01";
    let mut opts = BTreeMap::new();
    opts.insert("mock_total_vcpu".into(), json!(256));
    opts.insert("mock_total_memory_mb".into(), json!(524288));

    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "预算持久化测试集群".into(),
            provider_type: domain::HCI_PROVIDER_MOCK.into(),
            base_url: base_url.into(),
            provider_options: Some(opts),
            enabled: Some(true),
            auto_schedule_enabled: Some(true),
            max_vcpu_budget: Some(32),
            max_memory_mb_budget: Some(65536),
            max_running_vms: Some(8),
            min_free_vcpu_reserve: Some(4),
            min_free_memory_mb_reserve: Some(4096),
            max_cpu_usage_percent: Some(85.0),
            max_concurrent_booting: Some(3),
            idle_shutdown_minutes: Some(10),
            min_boot_hold_minutes: Some(5),
            boot_timeout_seconds: Some(240),
            graceful_shutdown_timeout_seconds: Some(90),
            warm_standby_count: Some(0),
            ..Default::default()
        })
        .await
        .expect("create cluster");

    // 1. 修改全部算力预算与护栏（含 max_cpu_usage_percent=0 关闭熔断、idle_shutdown_minutes=0 关闭空闲回收）
    let updated = hci_svc
        .update_cluster(
            &cluster.id,
            HCIClusterUpsertInput {
                name: cluster.name.clone(),
                provider_type: domain::HCI_PROVIDER_MOCK.into(),
                base_url: base_url.into(),
                enabled: Some(true),
                auto_schedule_enabled: Some(true),
                max_vcpu_budget: Some(160),
                max_memory_mb_budget: Some(327680),
                max_running_vms: Some(50),
                min_free_vcpu_reserve: Some(12),
                min_free_memory_mb_reserve: Some(16384),
                max_cpu_usage_percent: Some(0.0),
                max_concurrent_booting: Some(10),
                idle_shutdown_minutes: Some(0),
                min_boot_hold_minutes: Some(15),
                boot_timeout_seconds: Some(360),
                graceful_shutdown_timeout_seconds: Some(120),
                warm_standby_count: Some(4),
                ..Default::default()
            },
        )
        .await
        .expect("update cluster budgets");
    assert_eq!(updated.max_vcpu_budget, Some(160));
    assert_eq!(updated.max_cpu_usage_percent, 0.0);

    // 2. 紧接着触发同步、测试连接、刷新容量及局部状态写回，确认绝不会覆盖刚刚保存的算力预算与护栏
    let _ = hci_svc
        .sync_cluster(&cluster.id, false, None)
        .await
        .unwrap();
    let _ = hci_svc.test_cluster(&cluster.id).await.unwrap();
    let _ = hci_svc
        .get_cluster_capacity(&cluster.id, true)
        .await
        .unwrap();
    repo.update_hci_cluster_sync_state(
        &cluster.id,
        None,
        false,
        Some(Utc::now()),
        "simulated transient error".into(),
    )
    .await
    .unwrap();

    let reloaded = hci_svc.get_cluster(&cluster.id).await.unwrap();
    assert_eq!(reloaded.max_vcpu_budget, Some(160));
    assert_eq!(reloaded.max_memory_mb_budget, Some(327680));
    assert_eq!(reloaded.max_running_vms, Some(50));
    assert_eq!(reloaded.min_free_vcpu_reserve, 12);
    assert_eq!(reloaded.min_free_memory_mb_reserve, 16384);
    assert_eq!(reloaded.max_cpu_usage_percent, 0.0);
    assert_eq!(reloaded.max_concurrent_booting, 10);
    assert_eq!(reloaded.idle_shutdown_minutes, 0);
    assert_eq!(reloaded.min_boot_hold_minutes, 15);
    assert_eq!(reloaded.boot_timeout_seconds, 360);
    assert_eq!(reloaded.graceful_shutdown_timeout_seconds, 120);
    assert_eq!(reloaded.warm_standby_count, 4);
    assert_eq!(reloaded.last_error, "simulated transient error");
    assert!(reloaded.last_capacity_snapshot.is_some());

    // 3. 非法护栏参数应明确返回错误，而非静默忽略导致刷新还原旧值
    let bad = hci_svc
        .update_cluster(
            &cluster.id,
            HCIClusterUpsertInput {
                name: cluster.name.clone(),
                provider_type: domain::HCI_PROVIDER_MOCK.into(),
                base_url: base_url.into(),
                boot_timeout_seconds: Some(5),
                ..Default::default()
            },
        )
        .await;
    assert!(bad.is_err(), "boot_timeout_seconds < 30 must return error");
}

#[tokio::test]
async fn test_auto_clone_maintains_full_concurrency_window_across_rounds() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let fw_svc = testx::service::FrameworkService::new(Arc::clone(&repo));
    fw_svc.ensure_default_frameworks().await.unwrap();

    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "full-window-clone-secret",
        None,
        Duration::from_secs(60),
    ));

    let base_url = "mock://hci-full-concurrency-window-01";
    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-src-win10".into(),
            name: "win10-template".into(),
            power_state: domain::HCI_POWER_STOPPED.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:bb:00:01".into()],
            ..Default::default()
        },
    );

    let mut opts = BTreeMap::new();
    opts.insert("mock_total_vcpu".into(), json!(200));
    opts.insert("mock_total_memory_mb".into(), json!(409600));

    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "满额并发克隆测试集群".into(),
            provider_type: domain::HCI_PROVIDER_MOCK.into(),
            base_url: base_url.into(),
            provider_options: Some(opts),
            enabled: Some(true),
            auto_schedule_enabled: Some(true),
            min_free_vcpu_reserve: Some(4),
            min_free_memory_mb_reserve: Some(4096),
            ..Default::default()
        })
        .await
        .expect("create cluster");

    let proj = repo
        .create_project(domain::Project {
            id: "proj-full-win".into(),
            name: "满额并发测试项目".into(),
            framework_name: "pytest".into(),
            support_distributed: true,
            ..Default::default()
        })
        .await
        .unwrap();

    let tpl = hci_svc
        .create_template(
            &cluster.id,
            testx::service::HCIVmTemplateUpsertInput {
                name: "Win10并发克隆模板".into(),
                source_vm_id: "vm-src-win10".into(),
                os_type: "win10".into(),
                clone_type: "link".into(),
                name_prefix: "win10-auto".into(),
                project_ids: Some(vec![proj.id.clone()]),
                default_vcpu: Some(4),
                default_memory_mb: Some(8192),
                enabled: Some(true),
                auto_scale_enabled: Some(true),
                max_cloned_vms: Some(40),
                max_concurrent_cloning: Some(10),
                ..Default::default()
            },
        )
        .await
        .expect("create template");

    // 需求 25 台执行机，模板并发克隆上限 = 10
    let task = repo
        .create_task(domain::Task {
            id: "task-25-parallel".into(),
            name: "25并发动态扩容任务".into(),
            project_id: proj.id.clone(),
            framework_name: "pytest".into(),
            status: "queued".into(),
            parallelism: 25,
            target_os_types: vec!["win10".into()],
            ..Default::default()
        })
        .await
        .unwrap();

    // 第 1 轮：应一次规划满额 10 台并发克隆
    let r1 = hci_svc.reconcile_cluster(&cluster.id).await.unwrap();
    assert_eq!(
        r1.planned_clones.len(),
        10,
        "round 1 must plan full 10 clones"
    );
    let r1_ids: Vec<String> = r1
        .planned_clones
        .iter()
        .map(|c| c.operation_id.clone())
        .collect();

    // 等待第 1 轮 10 台全部完成阶段 1 克隆并进入 waiting_claim
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        let mut ready = 0usize;
        for oid in &r1_ids {
            let op = repo.get_hci_clone_operation(oid).await.unwrap();
            assert_ne!(op.status, "failed", "r1 op failed: {}", op.error_message);
            if op.status == "waiting_claim" {
                ready += 1;
            }
        }
        if ready == 10 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timeout waiting r1 waiting_claim"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    // 模拟其中仅 2 台先上线认领（仍有 8 台停留在 waiting_claim 等待 Agent 启动）
    for oid in r1_ids.iter().take(2) {
        let op = repo.get_hci_clone_operation(oid).await.unwrap();
        let mac = op.new_mac_addresses[0].clone();
        let code = format!("m-claimed-{}", &oid[..8]);
        repo.upsert_machine(domain::Machine {
            machine_code: code.clone(),
            hostname: op.target_vm_name.clone(),
            os_type: "win10".into(),
            agent_status: "online".into(),
            execution_status: "idle".into(),
            mac_address: mac.clone(),
            mac_addresses: vec![mac],
            last_heartbeat_at: Utc::now(),
            ..Default::default()
        })
        .await
        .unwrap();
        let claimed = hci_svc
            .clone_service()
            .claim_cloned_machine(&code)
            .await
            .unwrap();
        assert!(claimed);
    }

    // 第 2 轮：旧实现因把 8 台 waiting_claim 算作“克隆中”，此处只能克隆 2 台；
    // 修复后阶段 1 克隆槽位已全部释放，第 2 轮必须依然满额规划 10 台！
    let r2 = hci_svc.reconcile_cluster(&cluster.id).await.unwrap();
    assert_eq!(
        r2.planned_clones.len(),
        10,
        "round 2 must plan FULL 10 clones even while 8 prior VMs are in waiting_claim; blocked={:?}",
        r2.blocked_reasons
    );
    let r2_ids: Vec<String> = r2
        .planned_clones
        .iter()
        .map(|c| c.operation_id.clone())
        .collect();

    // 等待第 2 轮 10 台进入 waiting_claim（此时已供 2 台已认领 + 18 台 waiting_claim = 20 台）
    let deadline2 = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        let mut ready = 0usize;
        for oid in &r2_ids {
            let op = repo.get_hci_clone_operation(oid).await.unwrap();
            assert_ne!(op.status, "failed", "r2 op failed: {}", op.error_message);
            if op.status == "waiting_claim" {
                ready += 1;
            }
        }
        if ready == 10 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline2,
            "timeout waiting r2 waiting_claim"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    // 第 3 轮：已有 2 台已认领在线空闲机 + 18 台在途 waiting_claim = 20 台供给，
    // 剩余缺口严格等于 25 - 20 = 5 台（不得因在线空闲机尚未被 Dispatcher 分配而超克隆出第 26~27 台）
    let r3 = hci_svc.reconcile_cluster(&cluster.id).await.unwrap();
    assert_eq!(r3.planned_clones.len(), 5);

    // 模拟有 1 台处于阶段 1 cloning 时（源模板机锁被占），巡检不得穿插规划零星小批次
    let r3_ids: Vec<String> = r3
        .planned_clones
        .iter()
        .map(|c| c.operation_id.clone())
        .collect();
    let deadline3 = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        let mut ready = 0usize;
        for oid in &r3_ids {
            let op = repo.get_hci_clone_operation(oid).await.unwrap();
            if op.status == "waiting_claim" {
                ready += 1;
            }
        }
        if ready == r3_ids.len() {
            break;
        }
        assert!(std::time::Instant::now() < deadline3);
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    // 把任务并行度扩到 35，并手工插入 1 条同源模板的 cloning 操作，验证本轮不会碎片化补克隆
    let mut t_more = repo.get_task(&task.id).await.unwrap();
    t_more.parallelism = 35;
    repo.update_task(t_more).await.unwrap();
    repo.create_hci_clone_operation(domain::HCICloneOperation {
        id: "op-stage1-busy-guard".into(),
        cluster_id: cluster.id.clone(),
        template_id: tpl.id.clone(),
        action: "clone".into(),
        status: "cloning".into(),
        trigger_source: "auto_demand".into(),
        trigger_task_id: task.id.clone(),
        source_vm_id: "vm-src-win10".into(),
        target_vm_name: "win10-auto-busy".into(),
        target_vcpu: 4,
        target_memory_mb: 8192,
        ..Default::default()
    })
    .await
    .unwrap();
    let r4 = hci_svc.reconcile_cluster(&cluster.id).await.unwrap();
    assert!(
        r4.planned_clones.is_empty(),
        "must NOT spawn fragmented mini-batch while source VM still has stage-1 cloning op in flight"
    );
}

#[tokio::test]
async fn test_stopped_cloned_vms_at_max_quota_heal_missing_project_binding_and_wake() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let fw_svc = testx::service::FrameworkService::new(Arc::clone(&repo));
    fw_svc.ensure_default_frameworks().await.unwrap();

    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "heal-stopped-clones-secret",
        None,
        Duration::from_secs(60),
    ));

    let base_url = "mock://hci-heal-stopped-clones-01";
    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-src-tpl".into(),
            name: "win10-tpl-src".into(),
            power_state: domain::HCI_POWER_STOPPED.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:dd:00:01".into()],
            ..Default::default()
        },
    );
    for (idx, vm_id, mac) in [
        (1, "vm-clone-01", "52:54:00:dd:00:11"),
        (2, "vm-clone-02", "52:54:00:dd:00:12"),
    ] {
        testx::hci::set_mock_vm(
            base_url,
            testx::hci::VMInfo {
                vm_id: vm_id.into(),
                name: format!("win10-clone-{idx:03}"),
                power_state: domain::HCI_POWER_STOPPED.into(),
                vcpu: 4,
                memory_mb: 8192,
                mac_addresses: vec![mac.into()],
                ..Default::default()
            },
        );
    }

    let mut opts = BTreeMap::new();
    opts.insert("mock_total_vcpu".into(), json!(128));
    opts.insert("mock_total_memory_mb".into(), json!(262144));

    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "满配额关机自愈唤醒集群".into(),
            provider_type: domain::HCI_PROVIDER_MOCK.into(),
            base_url: base_url.into(),
            provider_options: Some(opts),
            enabled: Some(true),
            auto_schedule_enabled: Some(true),
            max_concurrent_booting: Some(10),
            min_free_vcpu_reserve: Some(4),
            min_free_memory_mb_reserve: Some(4096),
            ..Default::default()
        })
        .await
        .expect("create cluster");

    // 项目机器池为空（模拟历史原因导致克隆机丢失项目关联）
    let proj = repo
        .create_project(domain::Project {
            id: "proj-heal-wake".into(),
            name: "满额克隆机自愈唤醒项目".into(),
            framework_name: "pytest".into(),
            support_distributed: true,
            machine_codes: vec![],
            ..Default::default()
        })
        .await
        .unwrap();

    // 模板勾选了 proj，max_cloned_vms = 2（已达上限），回收模式为 24 小时后销毁（尚未到期）
    let tpl = hci_svc
        .create_template(
            &cluster.id,
            testx::service::HCIVmTemplateUpsertInput {
                name: "Win10满额模板".into(),
                source_vm_id: "vm-src-tpl".into(),
                os_type: "win10".into(),
                clone_type: "link".into(),
                name_prefix: "win10-clone".into(),
                project_ids: Some(vec![proj.id.clone()]),
                default_vcpu: Some(4),
                default_memory_mb: Some(8192),
                enabled: Some(true),
                auto_scale_enabled: Some(true),
                max_cloned_vms: Some(2),
                max_concurrent_cloning: Some(2),
                reclaim_mode: domain::HCI_RECLAIM_DELETE_AFTER_IDLE.into(),
                reclaim_idle_hours: Some(24),
                ..Default::default()
            },
        )
        .await
        .expect("create template");

    // 预置 2 台已关机但未到销毁阶段的同模板克隆机（未关联 proj），外加 1 台关机模板源机
    let stopped_recent = Utc::now() - ChronoDuration::hours(1);
    for (code, vm_id, mac) in [
        ("m-heal-clone-1", "vm-clone-01", "52:54:00:dd:00:11"),
        ("m-heal-clone-2", "vm-clone-02", "52:54:00:dd:00:12"),
    ] {
        repo.upsert_machine(domain::Machine {
            machine_code: code.into(),
            name: code.into(),
            os_type: "win10".into(),
            agent_status: "offline".into(),
            execution_status: "unknown".into(),
            mac_address: mac.into(),
            mac_addresses: vec![mac.into()],
            hci_cluster_id: cluster.id.clone(),
            hci_vm_id: vm_id.into(),
            hci_vm_name: code.into(),
            hci_is_cloned: true,
            hci_template_id: tpl.id.clone(),
            hci_power_policy: domain::HCI_POLICY_ELASTIC.into(),
            hci_power_state: domain::HCI_POWER_STOPPED.into(),
            hci_vcpu: 4,
            hci_memory_mb: 8192,
            hci_stopped_since: Some(stopped_recent),
            ..Default::default()
        })
        .await
        .unwrap();
    }
    repo.upsert_machine(domain::Machine {
        machine_code: "m-heal-tpl-src".into(),
        name: "win10-tpl-src".into(),
        os_type: "win10".into(),
        agent_status: "offline".into(),
        execution_status: "unknown".into(),
        mac_address: "52:54:00:dd:00:01".into(),
        mac_addresses: vec!["52:54:00:dd:00:01".into()],
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-src-tpl".into(),
        hci_vm_name: "win10-tpl-src".into(),
        hci_is_cloned: false,
        hci_power_policy: domain::HCI_POLICY_ELASTIC.into(),
        hci_power_state: domain::HCI_POWER_STOPPED.into(),
        hci_vcpu: 4,
        hci_memory_mb: 8192,
        ..Default::default()
    })
    .await
    .unwrap();

    // 重跑/入队一个并发 2 的任务
    repo.create_task(domain::Task {
        id: "task-rerun-deadlock".into(),
        name: "满额停机重跑任务".into(),
        project_id: proj.id.clone(),
        framework_name: "pytest".into(),
        status: "queued".into(),
        parallelism: 2,
        target_os_types: vec!["win10".into()],
        ..Default::default()
    })
    .await
    .unwrap();

    // 1. 预演（dry_run=true）应能规划拉起 2 台存量关机克隆机，且不修改数据库项目关联
    let dry = hci_svc.preview_reconcile(&cluster.id).await.unwrap();
    assert_eq!(
        dry.planned_boots.len(),
        2,
        "dry_run should plan waking both template-authorized stopped clones; blocked={:?}",
        dry.blocked_reasons
    );
    assert!(dry.planned_clones.is_empty());
    assert!(dry.planned_reclaims.is_empty());
    assert!(
        repo.get_project(&proj.id)
            .await
            .unwrap()
            .machine_codes
            .is_empty(),
        "dry_run must NOT mutate project machine_codes"
    );

    // 2. 实际编排（dry_run=false）应自动补绑项目关联并直接拉起 2 台关机克隆机（不拉起模板源机、不触发克隆）
    let res = hci_svc.reconcile_cluster(&cluster.id).await.unwrap();
    assert_eq!(
        res.planned_boots.len(),
        2,
        "reconcile must wake both stopped clones instead of deadlocking at max_cloned_vms; blocked={:?}",
        res.blocked_reasons
    );
    assert!(res.planned_clones.is_empty());
    assert!(res.planned_reclaims.is_empty());
    let booted_codes: Vec<String> = res
        .planned_boots
        .iter()
        .map(|b| b.machine_code.clone())
        .collect();
    assert!(booted_codes.contains(&"m-heal-clone-1".to_string()));
    assert!(booted_codes.contains(&"m-heal-clone-2".to_string()));
    assert!(!booted_codes.contains(&"m-heal-tpl-src".to_string()));

    let updated_proj = repo.get_project(&proj.id).await.unwrap();
    assert!(
        updated_proj
            .machine_codes
            .contains(&"m-heal-clone-1".to_string())
            && updated_proj
                .machine_codes
                .contains(&"m-heal-clone-2".to_string()),
        "healed stopped clones must be bound back to project: {:?}",
        updated_proj.machine_codes
    );

    // 3. 在线空闲但缺失项目绑定的同模板克隆机也应自动补绑，不额外开机/克隆
    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-clone-online-03".into(),
            name: "win10-clone-003".into(),
            power_state: domain::HCI_POWER_RUNNING.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:dd:00:13".into()],
            ..Default::default()
        },
    );
    repo.upsert_machine(domain::Machine {
        machine_code: "m-heal-clone-online-3".into(),
        name: "win10-clone-003".into(),
        os_type: "win10".into(),
        agent_status: "online".into(),
        execution_status: "idle".into(),
        mac_address: "52:54:00:dd:00:13".into(),
        mac_addresses: vec!["52:54:00:dd:00:13".into()],
        last_heartbeat_at: Utc::now(),
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-clone-online-03".into(),
        hci_vm_name: "win10-clone-003".into(),
        hci_is_cloned: true,
        hci_template_id: tpl.id.clone(),
        hci_power_policy: domain::HCI_POLICY_ELASTIC.into(),
        hci_power_state: domain::HCI_POWER_RUNNING.into(),
        hci_vcpu: 4,
        hci_memory_mb: 8192,
        ..Default::default()
    })
    .await
    .unwrap();
    repo.create_task(domain::Task {
        id: "task-heal-online-idle".into(),
        name: "在线空闲自愈补绑任务".into(),
        project_id: proj.id.clone(),
        framework_name: "pytest".into(),
        status: "queued".into(),
        parallelism: 1,
        target_os_types: vec!["win10".into()],
        ..Default::default()
    })
    .await
    .unwrap();

    let res2 = hci_svc.reconcile_cluster(&cluster.id).await.unwrap();
    assert!(res2.planned_boots.is_empty());
    assert!(res2.planned_clones.is_empty());
    let updated_proj2 = repo.get_project(&proj.id).await.unwrap();
    assert!(
        updated_proj2
            .machine_codes
            .contains(&"m-heal-clone-online-3".to_string()),
        "online idle clone missing project binding must be auto-healed: {:?}",
        updated_proj2.machine_codes
    );
}

#[tokio::test]
async fn test_unbound_clone_template_with_empty_project_ids_never_clones_or_wakes() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let fw_svc = testx::service::FrameworkService::new(Arc::clone(&repo));
    fw_svc.ensure_default_frameworks().await.unwrap();

    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "unbound-tpl-strict-secret",
        None,
        Duration::from_secs(60),
    ));

    let base_url = "mock://hci-unbound-tpl-strict-01";
    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-src-unbound".into(),
            name: "win10-unbound-tpl".into(),
            power_state: domain::HCI_POWER_STOPPED.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:ee:00:01".into()],
            ..Default::default()
        },
    );
    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-clone-unbound-01".into(),
            name: "win10-unbound-clone-001".into(),
            power_state: domain::HCI_POWER_STOPPED.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:ee:00:11".into()],
            ..Default::default()
        },
    );

    let mut opts = BTreeMap::new();
    opts.insert("mock_total_vcpu".into(), json!(64));
    opts.insert("mock_total_memory_mb".into(), json!(131072));

    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "未勾选项目模板严格拦截集群".into(),
            provider_type: domain::HCI_PROVIDER_MOCK.into(),
            base_url: base_url.into(),
            provider_options: Some(opts),
            enabled: Some(true),
            auto_schedule_enabled: Some(true),
            min_free_vcpu_reserve: Some(4),
            min_free_memory_mb_reserve: Some(4096),
            ..Default::default()
        })
        .await
        .expect("create cluster");

    let proj = repo
        .create_project(domain::Project {
            id: "proj-strict-unbound".into(),
            name: "未授权项目".into(),
            framework_name: "pytest".into(),
            support_distributed: true,
            machine_codes: vec![],
            ..Default::default()
        })
        .await
        .unwrap();

    // 克隆模板未勾选任何项目（project_ids=[]）-> 严格视为不绑定任何项目，不参与自动克隆和模板授权唤醒
    let tpl = hci_svc
        .create_template(
            &cluster.id,
            testx::service::HCIVmTemplateUpsertInput {
                name: "无绑定项目模板".into(),
                source_vm_id: "vm-src-unbound".into(),
                os_type: "win10".into(),
                clone_type: "link".into(),
                name_prefix: "win10-unbound".into(),
                project_ids: Some(vec![]),
                default_vcpu: Some(4),
                default_memory_mb: Some(8192),
                enabled: Some(true),
                auto_scale_enabled: Some(true),
                max_cloned_vms: Some(10),
                max_concurrent_cloning: Some(4),
                ..Default::default()
            },
        )
        .await
        .expect("create unbound template");

    repo.upsert_machine(domain::Machine {
        machine_code: "m-unbound-clone-1".into(),
        name: "win10-unbound-clone-001".into(),
        os_type: "win10".into(),
        agent_status: "offline".into(),
        execution_status: "unknown".into(),
        mac_address: "52:54:00:ee:00:11".into(),
        mac_addresses: vec!["52:54:00:ee:00:11".into()],
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-clone-unbound-01".into(),
        hci_vm_name: "win10-unbound-clone-001".into(),
        hci_is_cloned: true,
        hci_template_id: tpl.id.clone(),
        hci_power_policy: domain::HCI_POLICY_ELASTIC.into(),
        hci_power_state: domain::HCI_POWER_STOPPED.into(),
        hci_vcpu: 4,
        hci_memory_mb: 8192,
        ..Default::default()
    })
    .await
    .unwrap();

    repo.create_task(domain::Task {
        id: "task-strict-unbound".into(),
        name: "未授权模板不应触发任务".into(),
        project_id: proj.id.clone(),
        framework_name: "pytest".into(),
        status: "queued".into(),
        parallelism: 2,
        target_os_types: vec!["win10".into()],
        ..Default::default()
    })
    .await
    .unwrap();

    let res = hci_svc.reconcile_cluster(&cluster.id).await.unwrap();
    assert!(
        res.planned_boots.is_empty(),
        "template with empty project_ids must NOT wake unbound clones: {:?}",
        res.planned_boots
    );
    assert!(
        res.planned_clones.is_empty(),
        "template with empty project_ids must NOT participate in auto-cloning: {:?}",
        res.planned_clones
    );
    assert!(
        repo.get_project(&proj.id)
            .await
            .unwrap()
            .machine_codes
            .is_empty(),
        "project must remain unbound"
    );
}

#[tokio::test]
async fn test_update_template_syncs_projects_and_sync_auto_bind_skips_in_flight_clone() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "sync-tpl-and-guard-secret",
        None,
        Duration::from_secs(60),
    ));

    let base_url = "mock://hci-sync-tpl-and-guard-01";
    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-src-sync".into(),
            name: "win10-src-sync".into(),
            power_state: domain::HCI_POWER_STOPPED.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:ff:00:01".into()],
            ..Default::default()
        },
    );
    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-inflight-clone".into(),
            name: "win10-sync-002".into(),
            power_state: domain::HCI_POWER_RUNNING.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:ff:00:22".into()],
            ..Default::default()
        },
    );

    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "模板同步与防抢绑集群".into(),
            provider_type: domain::HCI_PROVIDER_MOCK.into(),
            base_url: base_url.into(),
            enabled: Some(true),
            auto_schedule_enabled: Some(true),
            ..Default::default()
        })
        .await
        .expect("create cluster");

    let proj_a = repo
        .create_project(domain::Project {
            id: "proj-sync-a".into(),
            name: "项目A".into(),
            framework_name: "pytest".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let proj_b = repo
        .create_project(domain::Project {
            id: "proj-sync-b".into(),
            name: "项目B".into(),
            framework_name: "pytest".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let tpl = hci_svc
        .create_template(
            &cluster.id,
            testx::service::HCIVmTemplateUpsertInput {
                name: "Win10同步模板".into(),
                source_vm_id: "vm-src-sync".into(),
                os_type: "win10".into(),
                clone_type: "link".into(),
                name_prefix: "win10-sync".into(),
                project_ids: Some(vec![proj_a.id.clone()]),
                enabled: Some(true),
                auto_scale_enabled: Some(true),
                ..Default::default()
            },
        )
        .await
        .expect("create template");

    // 1. 已有存量克隆机（目前只绑了 proj_a）+ 一台非克隆机 + 一台删除中克隆机
    repo.upsert_machine(domain::Machine {
        machine_code: "m-existing-clone".into(),
        name: "win10-sync-001".into(),
        os_type: "win10".into(),
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-existing-clone".into(),
        hci_is_cloned: true,
        hci_template_id: tpl.id.clone(),
        hci_power_state: domain::HCI_POWER_STOPPED.into(),
        ..Default::default()
    })
    .await
    .unwrap();
    repo.set_machine_projects("m-existing-clone", std::slice::from_ref(&proj_a.id))
        .await
        .unwrap();
    repo.upsert_machine(domain::Machine {
        machine_code: "m-deleting-clone".into(),
        name: "win10-sync-del".into(),
        os_type: "win10".into(),
        execution_status: "deleting".into(),
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-deleting-clone".into(),
        hci_is_cloned: true,
        hci_template_id: tpl.id.clone(),
        ..Default::default()
    })
    .await
    .unwrap();

    // 2. 更新模板：追加勾选 proj_b -> 存量克隆机立即增量补齐 proj_b 并保留 proj_a；删除中克隆机不受影响
    hci_svc
        .update_template(
            &cluster.id,
            &tpl.id,
            testx::service::HCIVmTemplateUpsertInput {
                name: tpl.name.clone(),
                source_vm_id: tpl.source_vm_id.clone(),
                os_type: tpl.os_type.clone(),
                clone_type: tpl.clone_type.clone(),
                name_prefix: tpl.name_prefix.clone(),
                project_ids: Some(vec![proj_a.id.clone(), proj_b.id.clone()]),
                enabled: Some(true),
                auto_scale_enabled: Some(true),
                ..Default::default()
            },
        )
        .await
        .expect("update template");

    let proj_a_after = repo.get_project(&proj_a.id).await.unwrap();
    let proj_b_after = repo.get_project(&proj_b.id).await.unwrap();
    assert!(proj_a_after
        .machine_codes
        .contains(&"m-existing-clone".to_string()));
    assert!(
        proj_b_after
            .machine_codes
            .contains(&"m-existing-clone".to_string()),
        "updating template must sync newly checked projects to existing cloned machines"
    );
    assert!(
        !proj_b_after
            .machine_codes
            .contains(&"m-deleting-clone".to_string()),
        "deleting clone must be skipped during template project sync"
    );

    // 3. 模拟在途克隆流水（创建时 target_project_ids 仅含 proj_a，等待认领），
    // 新克隆机刚注册心跳但尚未 claim，此时触发 sync_cluster(auto_bind=true) 必须避让不抢绑
    repo.create_hci_clone_operation(domain::HCICloneOperation {
        id: "op-inflight-guard".into(),
        cluster_id: cluster.id.clone(),
        template_id: tpl.id.clone(),
        action: "clone".into(),
        status: "waiting_claim".into(),
        source_vm_id: "vm-src-sync".into(),
        target_vm_name: "win10-sync-002".into(),
        new_vm_id: "vm-inflight-clone".into(),
        new_mac_addresses: vec!["52:54:00:ff:00:22".into()],
        target_project_ids: vec![proj_a.id.clone()],
        target_vcpu: 4,
        target_memory_mb: 8192,
        ..Default::default()
    })
    .await
    .unwrap();
    repo.upsert_machine(domain::Machine {
        machine_code: "m-inflight-clone".into(),
        hostname: "win10-sync-002".into(),
        os_type: "win10".into(),
        agent_status: "online".into(),
        execution_status: "idle".into(),
        mac_address: "52:54:00:ff:00:22".into(),
        mac_addresses: vec!["52:54:00:ff:00:22".into()],
        last_heartbeat_at: Utc::now(),
        ..Default::default()
    })
    .await
    .unwrap();

    let sync_res = hci_svc.sync_cluster(&cluster.id, true, None).await.unwrap();
    assert!(
        sync_res.auto_bound.is_empty(),
        "generic auto_bind must skip in-flight clone VM/MAC: {:?}",
        sync_res.auto_bound
    );
    // v1.5.17+ 集群同步 Step 1.5 会主动通过克隆认领路径兜底认领 waiting_claim 克隆机（不经 generic auto_bind）
    let m_after_sync = repo.get_machine("m-inflight-clone").await.unwrap();
    assert!(
        m_after_sync.is_hci_managed() && m_after_sync.hci_is_cloned,
        "sync_cluster Step 1.5 must claim waiting_claim clone via clone-claim path"
    );
    assert_eq!(m_after_sync.hci_template_id, tpl.id);
    assert_eq!(m_after_sync.hci_vm_id, "vm-inflight-clone");

    // 4. 重复调用 claim_cloned_machine 必须幂等返回 false，且模板最新勾选的 proj_a + proj_b 均已合并写入
    let claimed = hci_svc
        .clone_service()
        .claim_cloned_machine("m-inflight-clone")
        .await
        .unwrap();
    assert!(!claimed);
    let m_after_claim = repo.get_machine("m-inflight-clone").await.unwrap();
    assert!(m_after_claim.hci_is_cloned);
    assert_eq!(m_after_claim.hci_template_id, tpl.id);
    assert_eq!(m_after_claim.hci_vm_id, "vm-inflight-clone");

    let proj_a_final = repo.get_project(&proj_a.id).await.unwrap();
    let proj_b_final = repo.get_project(&proj_b.id).await.unwrap();
    assert!(proj_a_final
        .machine_codes
        .contains(&"m-inflight-clone".to_string()));
    assert!(
        proj_b_final
            .machine_codes
            .contains(&"m-inflight-clone".to_string()),
        "claim_cloned_machine must merge latest template project_ids (proj_b)"
    );
}

#[tokio::test]
async fn test_hci_restart_recovery_resumes_clones_deletes_and_cleans_orphans() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let alerts = Arc::new(AlertService::new(Arc::clone(&repo)));
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "test-secret-hci-recovery",
        Some(alerts),
        Duration::from_secs(60),
    ));

    let base_url = format!("mock://hci-recovery-{}", uuid::Uuid::new_v4());
    for vm in [
        testx::hci::VMInfo {
            vm_id: "vm-src-rec".into(),
            name: "tpl-src-rec".into(),
            power_state: domain::HCI_POWER_STOPPED.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:aa:00:01".into()],
            ..Default::default()
        },
        testx::hci::VMInfo {
            vm_id: "vm-orphan-crash".into(),
            name: "win10-rec-orphan".into(),
            power_state: domain::HCI_POWER_STOPPED.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:aa:00:02".into()],
            ..Default::default()
        },
        testx::hci::VMInfo {
            vm_id: "vm-del-stuck".into(),
            name: "win10-rec-del".into(),
            power_state: domain::HCI_POWER_RUNNING.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:aa:00:03".into()],
            ..Default::default()
        },
        testx::hci::VMInfo {
            vm_id: "vm-zombie-deleting".into(),
            name: "win10-rec-zombie".into(),
            power_state: domain::HCI_POWER_RUNNING.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:aa:00:04".into()],
            ..Default::default()
        },
    ] {
        testx::hci::set_mock_vm(&base_url, vm);
    }

    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "recovery-cluster".into(),
            provider_type: domain::HCI_PROVIDER_MOCK.into(),
            base_url: base_url.clone(),
            enabled: Some(true),
            auto_schedule_enabled: Some(true),
            max_vcpu_budget: Some(64),
            max_memory_mb_budget: Some(128 * 1024),
            max_running_vms: Some(20),
            min_free_vcpu_reserve: Some(0),
            min_free_memory_mb_reserve: Some(0),
            ..Default::default()
        })
        .await
        .unwrap();

    let tpl = hci_svc
        .create_template(
            &cluster.id,
            testx::service::HCIVmTemplateUpsertInput {
                name: "tpl-rec".into(),
                os_type: "win10".into(),
                source_vm_id: "vm-src-rec".into(),
                clone_type: "fast".into(),
                name_prefix: "win10-rec".into(),
                default_vcpu: Some(4),
                min_vcpu: Some(2),
                max_vcpu: Some(8),
                default_memory_mb: Some(8192),
                min_memory_mb: Some(4096),
                max_memory_mb: Some(16384),
                max_cloned_vms: Some(10),
                max_concurrent_cloning: Some(4),
                auto_scale_enabled: Some(true),
                enabled: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    // 1) 卡在 template_pre_clone_status = "running" 的活跃任务
    let active_task = repo
        .create_task(domain::Task {
            id: "task-rec-active".into(),
            name: "active-rec-task".into(),
            status: "queued".into(),
            template_pre_clone_script: "echo hi".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    repo.update_task_template_pre_clone(&active_task.id, "running", false, None, "interrupted")
        .await
        .unwrap();

    // 2) 已取消任务但在 cloning 阶段崩溃（未落 new_vm_id，但超融合侧已建出同名孤儿 VM vm-orphan-crash）
    repo.create_task(domain::Task {
        id: "task-rec-cancelled".into(),
        name: "cancelled-rec-task".into(),
        status: "cancelled".into(),
        ..Default::default()
    })
    .await
    .unwrap();
    repo.create_hci_clone_operation(domain::HCICloneOperation {
        id: "op-cloning-orphan".into(),
        cluster_id: cluster.id.clone(),
        template_id: tpl.id.clone(),
        action: "clone".into(),
        status: "cloning".into(),
        trigger_source: "auto_demand".into(),
        trigger_task_id: "task-rec-cancelled".into(),
        source_vm_id: "vm-src-rec".into(),
        target_vm_name: "win10-rec-orphan".into(),
        target_vcpu: 4,
        target_memory_mb: 8192,
        ..Default::default()
    })
    .await
    .unwrap();

    // 3) 崩溃在 configuring 阶段的删除单 + 对应的 deleting 机器
    repo.upsert_machine(domain::Machine {
        machine_code: "m-rec-del".into(),
        hostname: "win10-rec-del".into(),
        os_type: "win10".into(),
        agent_status: "online".into(),
        execution_status: "deleting".into(),
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-del-stuck".into(),
        hci_vm_name: "win10-rec-del".into(),
        hci_is_cloned: true,
        hci_template_id: tpl.id.clone(),
        last_heartbeat_at: Utc::now(),
        ..Default::default()
    })
    .await
    .unwrap();
    repo.create_hci_clone_operation(domain::HCICloneOperation {
        id: "op-del-stuck".into(),
        cluster_id: cluster.id.clone(),
        template_id: tpl.id.clone(),
        action: "delete".into(),
        status: "configuring".into(),
        trigger_source: "manual".into(),
        source_vm_id: "vm-del-stuck".into(),
        new_vm_id: "vm-del-stuck".into(),
        target_vm_name: "win10-rec-del".into(),
        claimed_machine_code: "m-rec-del".into(),
        force_delete: true,
        ..Default::default()
    })
    .await
    .unwrap();

    // 4) 没有活跃删除单的僵尸 deleting 克隆机
    repo.upsert_machine(domain::Machine {
        machine_code: "m-rec-zombie".into(),
        hostname: "win10-rec-zombie".into(),
        os_type: "win10".into(),
        agent_status: "online".into(),
        execution_status: "deleting".into(),
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-zombie-deleting".into(),
        hci_vm_name: "win10-rec-zombie".into(),
        hci_is_cloned: true,
        hci_template_id: tpl.id.clone(),
        last_heartbeat_at: Utc::now(),
        ..Default::default()
    })
    .await
    .unwrap();

    // 5) 崩溃在 pending 阶段的手动克隆单（无存活协程，重启后应自动拉起直至 waiting_claim）
    repo.create_hci_clone_operation(domain::HCICloneOperation {
        id: "op-pending-manual".into(),
        cluster_id: cluster.id.clone(),
        template_id: tpl.id.clone(),
        action: "clone".into(),
        status: "pending".into(),
        trigger_source: "manual".into(),
        source_vm_id: "vm-src-rec".into(),
        clone_type: "fast".into(),
        target_vm_name: "win10-rec-001".into(),
        target_vcpu: 4,
        target_memory_mb: 8192,
        ..Default::default()
    })
    .await
    .unwrap();

    // 执行重启恢复
    let report = hci_svc
        .clone_service()
        .recover_interrupted_operations()
        .await;
    assert_eq!(report.reset_stuck_pre_clone_tasks, 1);
    assert_eq!(report.cleaned_orphan_vms, 1);
    assert_eq!(report.recovered_delete_ops, 1);
    assert_eq!(report.recovered_orphan_deleting_machines, 1);
    assert_eq!(report.recovered_pending_clones, 1);

    // 验证卡死的模板机预执行状态已释放
    let t_after = repo.get_task(&active_task.id).await.unwrap();
    assert_eq!(t_after.template_pre_clone_status, "");

    // 等待后台恢复任务全部收敛
    for _ in 0..80 {
        let del_op = repo.get_hci_clone_operation("op-del-stuck").await.unwrap();
        let pend_op = repo
            .get_hci_clone_operation("op-pending-manual")
            .await
            .unwrap();
        let m_del_gone = repo.get_machine("m-rec-del").await.is_err();
        let m_zombie_gone = repo.get_machine("m-rec-zombie").await.is_err();
        if del_op.status == "succeeded"
            && pend_op.status == "waiting_claim"
            && m_del_gone
            && m_zombie_gone
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    assert_eq!(
        repo.get_hci_clone_operation("op-cloning-orphan")
            .await
            .unwrap()
            .status,
        "cancelled"
    );
    assert_eq!(
        repo.get_hci_clone_operation("op-del-stuck")
            .await
            .unwrap()
            .status,
        "succeeded"
    );
    let final_pending_op = repo
        .get_hci_clone_operation("op-pending-manual")
        .await
        .unwrap();
    assert_eq!(
        final_pending_op.status, "waiting_claim",
        "op-pending-manual error_message={}",
        final_pending_op.error_message
    );
    assert!(repo.get_machine("m-rec-del").await.is_err());
    assert!(repo.get_machine("m-rec-zombie").await.is_err());

    // 确认超融合侧孤儿 VM 与两个待删除 VM 都已被彻底清除，仅剩源模板机与新克隆机
    let vms = hci_svc.list_cluster_vms(&cluster.id).await.unwrap();
    assert!(
        !vms.iter().any(|v| v.vm.vm_id == "vm-orphan-crash"),
        "orphan VM from crashed cloning window must be destroyed"
    );
    assert!(
        !vms.iter().any(|v| v.vm.vm_id == "vm-del-stuck"),
        "stuck delete VM must be destroyed"
    );
    assert!(
        !vms.iter().any(|v| v.vm.vm_id == "vm-zombie-deleting"),
        "zombie deleting VM must be destroyed"
    );
}

#[tokio::test]
async fn test_over_clone_prevented_and_idle_shutdown_protected_under_queued_demand() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let fw_svc = testx::service::FrameworkService::new(Arc::clone(&repo));
    fw_svc.ensure_default_frameworks().await.unwrap();

    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "over-clone-and-reboot-guard-secret",
        None,
        Duration::from_secs(60),
    ));

    let base_url = "mock://hci-over-clone-reboot-guard-01";
    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-src-guard".into(),
            name: "win10-tpl-guard".into(),
            power_state: domain::HCI_POWER_STOPPED.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:ee:00:01".into()],
            ..Default::default()
        },
    );

    let mut opts = BTreeMap::new();
    opts.insert("mock_total_vcpu".into(), json!(200));
    opts.insert("mock_total_memory_mb".into(), json!(409600));

    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "防超克隆与防循环重启集群".into(),
            provider_type: domain::HCI_PROVIDER_MOCK.into(),
            base_url: base_url.into(),
            provider_options: Some(opts),
            enabled: Some(true),
            auto_schedule_enabled: Some(true),
            idle_shutdown_minutes: Some(10),
            min_boot_hold_minutes: Some(5),
            warm_standby_count: Some(0),
            max_concurrent_booting: Some(10),
            min_free_vcpu_reserve: Some(4),
            min_free_memory_mb_reserve: Some(4096),
            ..Default::default()
        })
        .await
        .expect("create cluster");

    let proj = repo
        .create_project(domain::Project {
            id: "proj-over-clone".into(),
            name: "防超克隆项目".into(),
            framework_name: "pytest".into(),
            support_distributed: true,
            ..Default::default()
        })
        .await
        .unwrap();

    let tpl = hci_svc
        .create_template(
            &cluster.id,
            testx::service::HCIVmTemplateUpsertInput {
                name: "Win10模板上限10".into(),
                source_vm_id: "vm-src-guard".into(),
                os_type: "win10".into(),
                clone_type: "link".into(),
                name_prefix: "win10-guard".into(),
                project_ids: Some(vec![proj.id.clone()]),
                default_vcpu: Some(4),
                default_memory_mb: Some(8192),
                enabled: Some(true),
                auto_scale_enabled: Some(true),
                max_cloned_vms: Some(10),
                max_concurrent_cloning: Some(10),
                ..Default::default()
            },
        )
        .await
        .expect("create template");

    // 1. 最大克隆上限 10，任务并行度 5：首轮应克隆 5 台
    let task = repo
        .create_task(domain::Task {
            id: "task-par-5".into(),
            name: "并行5任务".into(),
            project_id: proj.id.clone(),
            framework_name: "pytest".into(),
            status: "queued".into(),
            parallelism: 5,
            target_os_types: vec!["win10".into()],
            ..Default::default()
        })
        .await
        .unwrap();

    let r1 = hci_svc.reconcile_cluster(&cluster.id).await.unwrap();
    assert_eq!(r1.planned_clones.len(), 5);
    let r1_ids: Vec<String> = r1
        .planned_clones
        .iter()
        .map(|c| c.operation_id.clone())
        .collect();

    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        let mut ready = 0usize;
        for oid in &r1_ids {
            let op = repo.get_hci_clone_operation(oid).await.unwrap();
            assert_ne!(op.status, "failed", "clone failed: {}", op.error_message);
            if op.status == "waiting_claim" {
                ready += 1;
            }
        }
        if ready == 5 {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    // 5 台全部上线并认领为在线空闲机（模拟 Dispatcher 尚未建立租约的窗口）
    let mut claimed_codes = Vec::new();
    for oid in &r1_ids {
        let op = repo.get_hci_clone_operation(oid).await.unwrap();
        let mac = op.new_mac_addresses[0].clone();
        let code = format!("m-guard-{}", &oid[..8]);
        repo.upsert_machine(domain::Machine {
            machine_code: code.clone(),
            hostname: op.target_vm_name.clone(),
            os_type: "win10".into(),
            agent_status: "online".into(),
            execution_status: "idle".into(),
            screen_available: true,
            mac_address: mac.clone(),
            mac_addresses: vec![mac],
            last_heartbeat_at: Utc::now(),
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(hci_svc
            .clone_service()
            .claim_cloned_machine(&code)
            .await
            .unwrap());
        claimed_codes.push(code);
    }

    // 第 2 轮巡检：已有 5 台在线空闲机满足并行度 5，绝不可再补克隆第 6~10 台！
    let r2 = hci_svc.reconcile_cluster(&cluster.id).await.unwrap();
    assert!(
        r2.planned_clones.is_empty(),
        "must NOT over-clone beyond parallelism=5 when 5 clones are already online idle; got {:?}",
        r2.planned_clones
    );

    // 2. 模拟这 5 台空闲超过 30 分钟，但并行度 5 任务仍处于 queued：
    //    auto_idle 必须保护这 5 台，防止出现“空闲关机 -> 下轮按需开机”的反复重启循环
    let long_ago = Utc::now() - ChronoDuration::minutes(30);
    for code in &claimed_codes {
        let mut m = repo.get_machine(code).await.unwrap();
        m.hci_idle_since = Some(long_ago);
        m.hci_last_boot_at = Some(long_ago);
        repo.upsert_machine(m).await.unwrap();
    }
    let r3 = hci_svc.reconcile_cluster(&cluster.id).await.unwrap();
    assert!(
        r3.planned_idle_shutdowns.is_empty(),
        "must NOT auto_idle shut down machines needed by active queued task; got {:?}",
        r3.planned_idle_shutdowns
    );
    assert!(r3.planned_clones.is_empty());

    // 3. 额外放入第 6 台多余的长期空闲同项目机：应仅关闭多余的那 1 台，且下一轮不会立刻重新拉起它
    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-extra-idle-6".into(),
            name: "win10-extra-6".into(),
            power_state: domain::HCI_POWER_RUNNING.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:ee:00:99".into()],
            ..Default::default()
        },
    );
    repo.upsert_machine(domain::Machine {
        machine_code: "m-zzz-extra-6".into(),
        name: "win10-extra-6".into(),
        os_type: "win10".into(),
        agent_status: "online".into(),
        execution_status: "idle".into(),
        screen_available: true,
        mac_address: "52:54:00:ee:00:99".into(),
        mac_addresses: vec!["52:54:00:ee:00:99".into()],
        last_heartbeat_at: Utc::now(),
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-extra-idle-6".into(),
        hci_vm_name: "win10-extra-6".into(),
        hci_is_cloned: true,
        hci_template_id: tpl.id.clone(),
        hci_power_policy: domain::HCI_POLICY_ELASTIC.into(),
        hci_power_state: domain::HCI_POWER_RUNNING.into(),
        hci_vcpu: 4,
        hci_memory_mb: 8192,
        hci_idle_since: Some(long_ago),
        hci_last_boot_at: Some(long_ago),
        ..Default::default()
    })
    .await
    .unwrap();
    repo.add_machine_projects("m-zzz-extra-6", std::slice::from_ref(&proj.id))
        .await
        .unwrap();

    let r4 = hci_svc.reconcile_cluster(&cluster.id).await.unwrap();
    assert_eq!(
        r4.planned_idle_shutdowns.len(),
        1,
        "only the 1 excess idle machine beyond parallelism=5 should be auto_idle shut down"
    );
    assert_eq!(r4.planned_idle_shutdowns[0].machine_code, "m-zzz-extra-6");

    // 下一轮巡检：5 台在线机已满足并行度 5，不得把刚关机的第 6 台重新拉起！
    let r5 = hci_svc.reconcile_cluster(&cluster.id).await.unwrap();
    assert!(
        r5.planned_boots.is_empty(),
        "must NOT immediately reboot excess stopped machine when 5 online machines satisfy demand"
    );
    assert!(r5.planned_clones.is_empty());

    // 4. require_screen 熔断验证：任务勾选 require_screen=true，且已克隆上线超过 60s 的机器 screen_available=false 时，
    //    必须熔断停止继续自动克隆，避免打满 max_cloned_vms
    repo.delete_task(&task.id).await.unwrap();
    let mut screen_params = BTreeMap::new();
    screen_params.insert("require_screen".into(), json!(true));
    let screen_task = repo
        .create_task(domain::Task {
            id: "task-req-screen".into(),
            name: "要求桌面任务".into(),
            project_id: proj.id.clone(),
            framework_name: "pytest".into(),
            status: "queued".into(),
            parallelism: 2,
            target_os_types: vec!["win10".into()],
            params: screen_params,
            ..Default::default()
        })
        .await
        .unwrap();

    // 把现有 5 台都标记为无桌面，并登记一条本任务已完成认领的克隆单指向首台无桌面机
    for code in &claimed_codes {
        let mut m = repo.get_machine(code).await.unwrap();
        m.screen_available = false;
        m.screen_reason = "Session 0 无交互桌面".into();
        m.hci_last_boot_at = Some(long_ago);
        repo.upsert_machine(m).await.unwrap();
    }
    // 同时把多余的第 6 台移除避免唤醒它干扰克隆熔断路径
    repo.delete_machine("m-zzz-extra-6").await.unwrap();
    repo.create_hci_clone_operation(domain::HCICloneOperation {
        id: "op-screen-claimed-1".into(),
        cluster_id: cluster.id.clone(),
        template_id: tpl.id.clone(),
        action: "clone".into(),
        status: "succeeded".into(),
        trigger_source: "auto_demand".into(),
        trigger_task_id: screen_task.id.clone(),
        source_vm_id: "vm-src-guard".into(),
        target_vm_name: "win10-guard-001".into(),
        new_vm_id: repo.get_machine(&claimed_codes[0]).await.unwrap().hci_vm_id,
        claimed_machine_code: claimed_codes[0].clone(),
        ..Default::default()
    })
    .await
    .unwrap();

    let r_screen = hci_svc.reconcile_cluster(&cluster.id).await.unwrap();
    assert!(
        r_screen.planned_clones.is_empty(),
        "must trip require_screen circuit breaker instead of over-cloning headless VMs"
    );
    assert!(
        r_screen
            .blocked_reasons
            .iter()
            .any(|msg| msg.contains("要求交互桌面可用")),
        "expected require_screen blocked reason, got {:?}",
        r_screen.blocked_reasons
    );
}
