mod common;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{Duration as ChronoDuration, TimeZone, Utc};
use http_body_util::BodyExt;
use rsa::traits::PublicKeyParts;
use rsa::{Pkcs1v15Encrypt, RsaPrivateKey};
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use testx::domain;
use testx::hci::{
    build_ec2_auth_headers, delete_mock_vm, reset_mock_clusters, reset_sangfor_scp_caches,
    rewrite_html_for_proxy, rsa_pkcs1v15_encrypt_hex, ClusterConfig, EC2SignProfile, Provider,
    SangforSCPProvider,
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
    cluster = repo.update_hci_cluster(cluster).await.expect("update cluster");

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
        .open_machine_console("m-run", "user-1", true, None)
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
    let body_bytes = proxy_resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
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
    assert_eq!(hdrs.get("X-Amz-Date").map(String::as_str), Some("20261211T140000Z"));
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
    assert!(cs.url.contains("vnc_auto.html"), "unexpected console: {cs:?}");
}
