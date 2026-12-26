mod common;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use chrono::{Duration as ChronoDuration, Utc};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use testx::domain;
use testx::hci::{
    normalize_power_state, reset_mock_clusters, reset_sangfor_scp_caches, rsa_pkcs1v15_encrypt_hex,
    set_mock_vm_snapshots, CloneVMRequest, ClusterConfig, ManualCloneInput, Provider,
    ResizeVMRequest, SangforSCPProvider, VMSnapshotInfo,
};
use testx::service::{
    AlertService, BridgeService, HCIClusterUpsertInput, HCIService, HCIVmTemplateUpsertInput,
    TokenService,
};
use testx::store::memory::MemoryStore;
use testx::store::Store;

fn sangfor_cfg(
    base_url: &str,
    auth_type: &str,
    user: &str,
    secret: &str,
    opts: Value,
) -> ClusterConfig {
    ClusterConfig {
        cluster: domain::HCICluster {
            id: "c-scp-test".into(),
            name: "SCP-Test".into(),
            provider_type: domain::HCI_PROVIDER_SANGFOR_SCP.into(),
            base_url: base_url.into(),
            auth_type: auth_type.into(),
            auth_username: user.into(),
            provider_options: common::btree_from_json(opts),
            verify_ssl: false,
            timeout_seconds: 10,
            ..Default::default()
        },
        plain_auth_secret: secret.into(),
        extra_headers: BTreeMap::new(),
    }
}

/// 1. 原始 TCP 抓包验证：确认 `SangforSCPProvider` 发出的 HTTP/1.1 报文使用 Title-Case 请求头
/// （`X-Amz-Date:` / `Authorization:`），与 Python `aiohttp` 报文一致，修复深信服 SCP 0x020170010002。
#[tokio::test]
async fn test_sangfor_scp_sends_http1_title_case_headers_on_wire() {
    reset_sangfor_scp_caches();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let captured = Arc::new(Mutex::new(String::new()));
    let cap_clone = Arc::clone(&captured);

    let srv = tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            *cap_clone.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = r#"{"code":0,"data":{"build_version":"SCP-6.11.0"}}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let cfg = sangfor_cfg(
        &format!("http://{addr}"),
        "sangfor_ec2",
        "AK_WIRE_TEST",
        "SK_WIRE_SECRET",
        json!({ "az_id": "az-1" }),
    );
    let prov = SangforSCPProvider::new(cfg).unwrap();
    let health = prov.health().await.expect("health ok");
    assert_eq!(health.status, "ok");
    assert_eq!(health.provider_version, "SCP-6.11.0");
    let _ = srv.await;

    let raw_req = captured.lock().unwrap().clone();
    assert!(
        raw_req.starts_with("GET /janus/20180725/system/version HTTP/1.1\r\n"),
        "expected HTTP/1.1 request line, got:\n{raw_req}"
    );
    assert!(
        raw_req.contains("\r\nX-Amz-Date: "),
        "expected Title-Case X-Amz-Date header on wire, got:\n{raw_req}"
    );
    assert!(
        raw_req.contains("\r\nAuthorization: AWS4-HMAC-SHA256 "),
        "expected Title-Case Authorization header on wire, got:\n{raw_req}"
    );
}

/// 2. 复现并验证租户角色访问 `/system/version` 返回 HTTP 403 (`0x020170010002`) 时：
/// - EC2 签名循环不会把 403 当作签名错误继续盲试所有变体；
/// - `health()` 准确回退到 `/janus/20240725/servers?page_size=1` 并验证连通成功。
#[tokio::test]
async fn test_sangfor_scp_health_403_fallback_and_full_protocol_parity() {
    reset_sangfor_scp_caches();

    #[derive(Default)]
    struct MockScpState {
        version_calls: AtomicUsize,
        start_body_empty: AtomicBool,
        start_429_once: AtomicBool,
        clone_2019_called: AtomicBool,
        clone_2018_called: AtomicBool,
        resize_called: AtomicBool,
        group_move_called: AtomicBool,
        delete_force_seen: Mutex<Option<i64>>,
    }

    let st = Arc::new(MockScpState::default());
    st.start_429_once.store(true, Ordering::SeqCst);

    let app = Router::new()
        .route(
            "/janus/20180725/system/version",
            get(|State(s): State<Arc<MockScpState>>, hdrs: HeaderMap| async move {
                s.version_calls.fetch_add(1, Ordering::SeqCst);
                let auth = hdrs
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                // 仅 profile p6 (SignedHeaders=cookie;x-amz-date) 通过签名，但返回 403 模拟非超管租户无版本接口权限
                if !auth.contains("SignedHeaders=cookie;x-amz-date") {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({ "errcode": "0x020170010002", "message": "signature mismatch" })),
                    )
                        .into_response();
                }
                (
                    StatusCode::FORBIDDEN,
                    Json(json!({ "errcode": "0x020170010002", "message": "no permission for system version" })),
                )
                    .into_response()
            }),
        )
        .route(
            "/janus/20240725/servers",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                if let Some(ids) = q.get("ids") {
                    let rows: Vec<Value> = ids
                        .split(',')
                        .map(|id| {
                            json!({
                                "id": id,
                                "name": format!("srv-{id}"),
                                "status": "stoping",
                                "cores": 4,
                                "memory_mb": 8192,
                                "group_id": "grp-auto",
                                "networks": [{ "mac_address": "52:54:00:aa:bb:cc", "ip_address": "10.1.1.10" }]
                            })
                        })
                        .collect();
                    return Json(json!({ "errcode": "", "data": { "data": rows, "next_page_num": "" } }));
                }
                if q.get("power_state").map(String::as_str) == Some("on") {
                    return Json(json!({
                        "errcode": "",
                        "data": {
                            "data": [
                                { "id": "vm-run-1", "name": "run-1", "status": "running", "cores": 4, "memory_mb": 8192, "az_id": "az-prod" },
                                { "id": "vm-placeholder", "name": "dr-ph", "status": "running", "vmtype": "placeholder", "cores": 16, "memory_mb": 32768, "az_id": "az-prod" },
                                { "id": "vm-stopped-flag", "name": "off-1", "status": "running", "is_stopped": 1, "cores": 8, "memory_mb": 16384, "az_id": "az-prod" }
                            ],
                            "next_page_num": ""
                        }
                    }));
                }
                let page = q.get("page_num").and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
                if page == 0 {
                    Json(json!({
                        "errcode": "",
                        "data": {
                            "data": [{
                                "id": "vm-1",
                                "name": "win10-01",
                                "status": "running",
                                "cores": 4,
                                "memory_mb": 8192,
                                "group_id": "grp-auto",
                                "group_id_path": "/grp-root/grp-auto",
                                "networks": [{ "mac_address": "52:54:00:11:22:33", "real_ip": "10.1.1.11", "connect": 0, "vif_id": "net0" }]
                            }],
                            "next_page_num": "1"
                        }
                    }))
                } else {
                    Json(json!({
                        "errcode": "",
                        "data": {
                            "data": [{
                                "id": "vm-2",
                                "name": "win10-02",
                                "status": "suspend",
                                "sockets": 2,
                                "cores_per_socket": 4,
                                "memory_mb": 16384,
                                "group_id": "grp-child",
                                "group_id_path": "/grp-root/grp-auto/grp-child",
                                "networks": [{ "mac_address": "52:54:00:11:22:44", "ip_address": "10.1.1.12" }]
                            }],
                            "next_page_num": ""
                        }
                    }))
                }
            }),
        )
        .route(
            "/janus/20180725/server-groups",
            get(|| async {
                Json(json!({
                    "code": 0,
                    "data": {
                        "data": [
                            { "id": "grp-auto", "name": "自动化测试", "parent_id": "", "az_id": "az-prod" },
                            { "id": "grp-child", "name": "Win10子组", "parent_id": "grp-auto", "az_id": "az-prod" }
                        ],
                        "next_page_num": ""
                    }
                }))
            }),
        )
        .route(
            "/janus/20240725/hosts",
            get(|| async {
                Json(json!({
                    "errcode": "",
                    "data": {
                        "data": [
                            {
                                "id": "h1",
                                "status": "normal",
                                "az_id": "az-prod",
                                "cpu": {
                                    "socket_count": 2,
                                    "cores_per_socket": 16,
                                    "thread_per_socket": 32,
                                    "core_count": 32,
                                    "allocation_ratio": 300,
                                    "allocation_max": 96,
                                    "total_mhz": 80000,
                                    "used_mhz": 20000
                                },
                                "memory": { "total_mb": 131072, "used_mb": 32768, "allocation_max": 122880 },
                                "reserves": { "memory_mb": 8192 }
                            },
                            {
                                "id": "h2",
                                "status": "normal",
                                "az_id": "az-prod",
                                "cpu": {
                                    "socket_count": 2,
                                    "cores_per_socket": 16,
                                    "thread_per_socket": 32,
                                    "core_count": 32,
                                    "allocation_ratio": 3.0,
                                    "allocation_max": 96,
                                    "total_mhz": 80000,
                                    "used_mhz": 20000
                                },
                                "memory": { "total_mb": 131072, "used_mb": 32768, "allocation_max": 122880 }
                            }
                        ],
                        "next_page_num": ""
                    }
                }))
            }),
        )
        .route(
            "/janus/20200725/azs/{az_id}",
            get(|| async {
                // 真实深信服 SCP 数组形态：limit=-1（未开配额限额）
                Json(json!({
                    "code": 0,
                    "data": {
                        "physical_resources": [
                            { "name": "cpu", "total": 160000, "used": 40000 },
                            { "name": "memory", "total": 262144, "used": 65536 }
                        ],
                        "virtual_resources": [
                            { "name": "cpu", "resource": "pool_cpu", "total": 192, "limit": -1, "occupied": 88, "allocated": 120 },
                            { "name": "memory", "resource": "pool_memory", "total": 245760, "occupied": 65536 }
                        ]
                    }
                }))
            }),
        )
        .route(
            "/janus/20180725/overview",
            get(|| async {
                Json(json!({
                    "code": 0,
                    "data": {
                        "az": { "total": 1 },
                        "virtual_resources": [
                            { "name": "cpu", "resource": "pool_cpu", "total": 256, "limit": -1 }
                        ]
                    }
                }))
            }),
        )
        .route(
            "/janus/20180725/servers/{id}",
            get(|Path(id): Path<String>| async move {
                match id.as_str() {
                    "vm-deleted-404" => (
                        StatusCode::NOT_FOUND,
                        Json(json!({ "code": 404, "message": "server not exist" })),
                    )
                        .into_response(),
                    "vm-recycled" => Json(json!({
                        "code": 0,
                        "data": { "id": "vm-recycled", "status": "in_recycle", "is_deleted": 1 }
                    }))
                    .into_response(),
                    "vm-other-group" => Json(json!({
                        "code": 0,
                        "data": { "id": "vm-other-group", "status": "running", "group_id": "grp-prod" }
                    }))
                    .into_response(),
                    _ => Json(json!({
                        "code": 0,
                        "data": {
                            "id": id,
                            "name": "vm-detail",
                            "status": "running",
                            "cores": 4,
                            "memory_mb": 8192,
                            "group_id": "grp-other",
                            "networks": [{ "vif_id": "net0", "connect": 0, "mac_address": "52:54:00:aa:bb:cc" }]
                        }
                    }))
                    .into_response(),
                }
            }),
        )
        .route(
            "/janus/20180725/servers/{id}/start",
            post(|State(s): State<Arc<MockScpState>>, body: String| async move {
                s.start_body_empty.store(body.is_empty(), Ordering::SeqCst);
                if s.start_429_once.swap(false, Ordering::SeqCst) {
                    return (
                        StatusCode::TOO_MANY_REQUESTS,
                        Json(json!({ "message": "duplicate X-Client-Token" })),
                    )
                        .into_response();
                }
                Json(json!({ "code": 0, "data": { "task_id": "t-start-1" } })).into_response()
            }),
        )
        .route(
            "/janus/20180725/tasks/{tid}",
            get(|Path(tid): Path<String>| async move {
                if tid == "t-fail" {
                    Json(json!({ "code": 0, "data": { "status": "failure", "progress": 40, "description": "disk full" } }))
                } else {
                    Json(json!({
                        "code": 0,
                        "data": { "status": "finish", "progress": 100, "entities": { "object_id": "vm-new-99" } }
                    }))
                }
            }),
        )
        .route(
            "/janus/20210725/servers/{id}/snapshots",
            get(|| async {
                Json(json!({
                    "code": 0,
                    "data": [{ "id": "snap-1", "name": "clean-base", "is_latest": true, "status": "active" }]
                }))
            }),
        )
        .route(
            "/janus/20190725/servers/{id}/clone",
            post(|State(s): State<Arc<MockScpState>>, Json(body): Json<Value>| async move {
                s.clone_2019_called.store(true, Ordering::SeqCst);
                assert_eq!(body["networks"][0]["connect"], 1);
                // 模拟老版本 SCP 无 20190725/clone 返回 404，触发自动回退 20180725/clone
                (StatusCode::NOT_FOUND, Json(json!({ "message": "not found" }))).into_response()
            }),
        )
        .route(
            "/janus/20180725/servers/{id}/clone",
            post(|State(s): State<Arc<MockScpState>>, Json(body): Json<Value>| async move {
                s.clone_2018_called.store(true, Ordering::SeqCst);
                assert_eq!(body["count"], 2);
                assert_eq!(body["advance_param"]["return_uuids"], 1);
                Json(json!({ "code": 0, "data": { "uuids": ["vm-c1", "vm-c2"], "task_id": "t-clone-1" } }))
            }),
        )
        .route(
            "/janus/20210725/servers/{id}",
            put(|State(s): State<Arc<MockScpState>>, Json(body): Json<Value>| async move {
                s.resize_called.store(true, Ordering::SeqCst);
                assert_eq!(body["networks"][0]["connect"], 1);
                Json(json!({ "code": 0, "data": { "task_id": "t-resize-1" } }))
            }),
        )
        .route(
            "/janus/20180725/servers/groups/{gid}",
            put(|State(s): State<Arc<MockScpState>>| async move {
                s.group_move_called.store(true, Ordering::SeqCst);
                Json(json!({ "code": 0, "data": {} }))
            }),
        )
        .route(
            "/janus/20180725/servers/{id}",
            delete(|State(s): State<Arc<MockScpState>>, Json(body): Json<Value>| async move {
                *s.delete_force_seen.lock().unwrap() = body.get("force").and_then(|v| v.as_i64());
                Json(json!({ "code": 0, "data": { "task_id": "t-del-1" } }))
            }),
        )
        .with_state(Arc::clone(&st));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let _srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let cfg = sangfor_cfg(
        &format!("http://{addr}"),
        "sangfor_ec2",
        "TENANT_AK",
        "TENANT_SK",
        json!({ "group_name": "自动化测试" }),
    );
    let prov = SangforSCPProvider::new(cfg).unwrap();

    // A. health() 在 /system/version 403 后成功回退 /servers?page_size=1，并自动锁定分组与 AZ
    let health = prov.health().await.expect("health with 403 fallback");
    assert_eq!(health.status, "ok");
    assert_eq!(
        health.raw.get("group_id").and_then(|v| v.as_str()),
        Some("grp-auto")
    );
    assert_eq!(
        health
            .raw
            .get("scoped_group_count")
            .and_then(|v| v.as_u64()),
        Some(2)
    );
    // Profile 1(401) -> Profile 2(401) -> Profile 3(403 立即终止循环并回退 /servers)，只应调用 3 次而非 6 次！
    assert_eq!(st.version_calls.load(Ordering::SeqCst), 3);

    // B. get_capacity() 完整解析嵌套 /hosts + 数组 /azs + /overview(limit=-1) + 排除 placeholder/is_stopped
    let cap = prov.get_capacity().await.expect("get_capacity");
    assert_eq!(cap.physical_cpu_cores, 64);
    assert_eq!(cap.logical_cpu_cores, 128);
    assert_eq!(cap.host_count, 2);
    assert_eq!(cap.max_host_vcpu, 64);
    assert_eq!(cap.max_host_memory_mb, 122880);
    assert_eq!(cap.total_vcpu, 256); // overview_cpu_total (256) > max(64, 192)
    assert_eq!(cap.vcpu_capacity_source, "overview_cpu_total");
    assert_eq!(cap.allocated_vcpu, 4); // 仅 vm-run-1，排除 placeholder(16c) 和 is_stopped=1(8c)
    assert_eq!(cap.running_vm_count, 1);
    assert_eq!(cap.vcpu_usage_source, "live_running_servers");
    assert_eq!(cap.cpu_usage_percent, Some(25.0));

    // C. list_vms() 按 next_page_num 翻页 + 归一化 suspend + sockets*cores_per_socket
    let vms = prov.list_vms().await.expect("list_vms");
    assert_eq!(vms.len(), 2);
    let vm2 = vms.iter().find(|v| v.vm_id == "vm-2").unwrap();
    assert_eq!(vm2.power_state, domain::HCI_POWER_SUSPENDED);
    assert_eq!(vm2.vcpu, 8);

    // D. batch_get_vms() + normalize stoping -> stopping
    assert_eq!(normalize_power_state("stoping"), domain::HCI_POWER_STOPPING);
    let batch = prov
        .batch_get_vms(&["vm-a".into()])
        .await
        .expect("batch_get_vms");
    assert_eq!(
        batch.get("vm-a").unwrap().power_state,
        domain::HCI_POWER_STOPPING
    );

    // E. 三态 check_vm_deleted
    assert_eq!(prov.check_vm_deleted("vm-deleted-404").await, Some(true));
    assert_eq!(prov.check_vm_deleted("vm-recycled").await, Some(true));
    assert_eq!(prov.check_vm_deleted("vm-other-group").await, Some(false));

    // F. power_on 空请求体 + HTTP 429 幂等命中
    let p_res = prov
        .power_on("vm-1", "req-429")
        .await
        .expect("power_on 429 idempotent");
    assert!(st.start_body_empty.load(Ordering::SeqCst));
    assert!(p_res.accepted && p_res.already_in_state);

    // G. get_task (finish + object_id / failure -> failed)
    let ok_t = prov.get_task("t-ok").await.unwrap().unwrap();
    assert_eq!(ok_t.status, "succeeded");
    assert_eq!(ok_t.progress, Some(100));
    assert_eq!(ok_t.object_id, "vm-new-99");
    let fail_t = prov.get_task("t-fail").await.unwrap().unwrap();
    assert_eq!(fail_t.status, "failed");

    // H. list_snapshots / clone_vm (2019 -> 2018 回退) / resize_vm / ensure_vm_group / delete_vm
    let snaps = prov.list_snapshots("vm-1").await.expect("list_snapshots");
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0].snapshot_id, "snap-1");

    let c_res = prov
        .clone_vm(CloneVMRequest {
            source_vm_id: "vm-1".into(),
            name: "auto-win".into(),
            count: 2,
            clone_type: "link".into(),
            connect_network: true,
            ..Default::default()
        })
        .await
        .expect("clone_vm");
    assert!(st.clone_2019_called.load(Ordering::SeqCst));
    assert!(st.clone_2018_called.load(Ordering::SeqCst));
    assert_eq!(c_res.vm_ids, vec!["vm-c1", "vm-c2"]);

    let r_res = prov
        .resize_vm(
            "vm-c1",
            ResizeVMRequest {
                vcpu: Some(8),
                memory_mb: Some(16384),
                ensure_network_connected: true,
                ..Default::default()
            },
        )
        .await
        .expect("resize_vm");
    assert!(st.resize_called.load(Ordering::SeqCst));
    assert_eq!(r_res.vcpu, Some(8));

    assert!(
        prov.ensure_vm_group("vm-c1", Some("grp-auto"), "req-grp")
            .await
    );
    assert!(st.group_move_called.load(Ordering::SeqCst));

    let d_res = prov
        .delete_vm("vm-c1", true, "req-del")
        .await
        .expect("delete_vm");
    assert!(d_res.accepted);
    assert_eq!(*st.delete_force_seen.lock().unwrap(), Some(1));
}

/// 3. 验证 `rsa_pkcs1v15_encrypt_hex` 兼容 `0x` 前缀模数，以及缺失 AK/SK 凭据立即拦截。
#[test]
fn test_sangfor_rsa_0x_prefix_and_missing_credentials() {
    let mut rng = rand::thread_rng();
    let priv_key = rsa::RsaPrivateKey::new(&mut rng, 1024).unwrap();
    let mod_hex = format!(
        "0x{}",
        rsa::traits::PublicKeyParts::n(&priv_key).to_str_radix(16)
    );
    let enc = rsa_pkcs1v15_encrypt_hex("secret-pass", &mod_hex).expect("encrypt with 0x prefix");
    assert!(!enc.is_empty());

    let bad_cfg = sangfor_cfg("https://10.0.0.1", "sangfor_ec2", "AK_ONLY", "", json!({}));
    let err = SangforSCPProvider::new(bad_cfg)
        .err()
        .expect("missing SK must error");
    assert!(err.message.contains("AK / SK"));
}

/// 4. 端到端全链路测试：
/// - 4 格式 `MAC-MD5` 自动绑定（兼容未升级旧 Agent）；
/// - 动态克隆模板 CRUD + 手动克隆 + `BridgeService::register_machine` 按 MAC 自动认领（锁名+关联项目）；
/// - 关机态规格改配 + 模板范围/运行态门禁；
/// - 铁律安全保护（禁止销毁存量机和模板源机）+ 克隆机销毁回收 + `delete_after_idle` 自动回收。
#[tokio::test]
async fn test_end_to_end_mac_md5_clone_claim_resize_and_reclaim() {
    reset_mock_clusters();
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let alerts = Arc::new(AlertService::new(Arc::clone(&repo)));
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "clone-test-secret",
        Some(Arc::clone(&alerts)),
        Duration::from_secs(10),
    ));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    bridge.set_hci_clone(hci_svc.clone_service());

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
            id: "proj-clone".into(),
            name: "CloneProj".into(),
            framework_name: "pytest".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "mock-clone-cluster".into(),
            provider_type: domain::HCI_PROVIDER_MOCK.into(),
            base_url: "mock://clone-e2e".into(),
            provider_options: Some(common::btree_from_json(json!({
                "mock_total_vcpu": 48,
                "mock_total_memory_mb": 131072
            }))),
            min_free_vcpu_reserve: Some(0),
            min_free_memory_mb_reserve: Some(0),
            auto_schedule_enabled: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();

    // A. 验证 4 格式 MAC-MD5 自动绑定（模拟旧版 Windows Agent 用大写短横线 MAC 的 MD5 作为 machine_code 且未上报明文 MAC）
    let legacy_code = domain::mac_md5_candidates("52:54:00:10:01:01")
        .into_iter()
        .next()
        .unwrap();
    repo.upsert_machine(domain::Machine {
        machine_code: legacy_code.clone(),
        hostname: "old-win10-agent".into(),
        os_type: "Win10".into(),
        agent_status: "online".into(),
        execution_status: "idle".into(),
        last_heartbeat_at: Utc::now(),
        ..Default::default()
    })
    .await
    .unwrap();

    let sync_res = hci_svc
        .sync_cluster(&cluster.id, true, Some("elastic"))
        .await
        .unwrap();
    let md5_bound = sync_res
        .auto_bound
        .iter()
        .find(|b| b.machine_code == legacy_code)
        .expect("expected MAC-MD5 auto bind");
    assert_eq!(md5_bound.match_by, "mac_md5");
    assert_eq!(md5_bound.vm_id, "vm-win10-01");

    // 确认集群列表附带 managed_summary
    let clusters = hci_svc.list_clusters().await.unwrap();
    assert_eq!(clusters[0].managed_summary.as_ref().unwrap().total, 1);

    // B. 为源模板机设置快照并创建动态克隆模板
    set_mock_vm_snapshots(
        "mock://clone-e2e",
        "vm-kylin-01",
        vec![VMSnapshotInfo {
            snapshot_id: "snap-kylin-clean".into(),
            name: "纯净基线".into(),
            is_latest: true,
            ..Default::default()
        }],
    );
    let snaps = hci_svc
        .list_vm_snapshots(&cluster.id, "vm-kylin-01")
        .await
        .unwrap();
    assert_eq!(snaps[0].snapshot_id, "snap-kylin-clean");

    let tpl = hci_svc
        .create_template(
            &cluster.id,
            HCIVmTemplateUpsertInput {
                name: "麒麟链接克隆模板".into(),
                source_vm_id: "vm-kylin-01".into(),
                source_snapshot_id: Some("snap-kylin-clean".into()),
                os_type: "麒麟(x86)".into(),
                clone_type: "link".into(),
                name_prefix: "kylin-dyn".into(),
                project_ids: Some(vec![proj.id.clone()]),
                max_cloned_vms: Some(5),
                max_concurrent_cloning: Some(2),
                auto_scale_enabled: Some(true),
                reclaim_mode: domain::HCI_RECLAIM_DELETE_AFTER_IDLE.into(),
                reclaim_idle_hours: Some(1),
                reclaim_force_delete: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    // C. 手动发起克隆并等待后台任务推进到 waiting_claim（获取到新 MAC）
    let ops = hci_svc
        .manual_clone_from_template(
            &cluster.id,
            &tpl.id,
            ManualCloneInput {
                count: 1,
                user_id: "admin".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(ops.len(), 1);
    let op_id = ops[0].id.clone();

    let mut ready_op = ops[0].clone();
    for _ in 0..40 {
        ready_op = repo.get_hci_clone_operation(&op_id).await.unwrap();
        if ready_op.status == "waiting_claim" && !ready_op.new_mac_addresses.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(ready_op.status, "waiting_claim", "op={ready_op:?}");
    let cloned_mac = ready_op.new_mac_addresses[0].clone();

    // D. 新克隆机上的 PZAgent 携带新 MAC 首次注册 -> BridgeService 自动认领
    let registered = bridge
        .register_machine(domain::Machine {
            machine_code: "m-cloned-001".into(),
            hostname: "template-hostname-ignore-me".into(),
            os_type: "unknown".into(),
            mac_address: cloned_mac.clone(),
            mac_addresses: vec![cloned_mac],
            advertise_host: "10.10.9.99".into(),
            api_port: 19700,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(registered.is_hci_managed());
    assert!(registered.hci_is_cloned);
    assert!(registered.hci_name_locked);
    assert_eq!(registered.name, ready_op.target_vm_name);
    assert_eq!(registered.hci_template_id, tpl.id);
    assert_eq!(registered.os_type, "麒麟(x86)");
    let proj_map = repo.list_machine_project_map().await.unwrap();
    assert_eq!(
        proj_map.get("m-cloned-001").cloned().unwrap_or_default(),
        vec![proj.id.clone()]
    );
    let claimed_op = repo.get_hci_clone_operation(&op_id).await.unwrap();
    assert_eq!(claimed_op.status, "succeeded");
    assert_eq!(claimed_op.claimed_machine_code, "m-cloned-001");

    // E. 关机态改配：开机态必须拒绝，关机后允许调整规格并同步更新 Machine
    assert!(hci_svc
        .resize_machine_spec("m-cloned-001", 8, 16384, "开机态应拒绝", "admin")
        .await
        .is_err());

    let _ = hci_svc
        .power_off_machine("m-cloned-001", true, "测试关机改配", "admin")
        .await
        .unwrap();
    let (resized_m, resize_op) = hci_svc
        .resize_machine_spec("m-cloned-001", 8, 16384, "扩容规格", "admin")
        .await
        .unwrap();
    assert_eq!(resized_m.hci_vcpu, 8);
    assert_eq!(resized_m.hci_memory_mb, 16384);
    assert_eq!(resize_op.status, "succeeded");

    // F. 铁律门禁：存量机禁止销毁
    assert!(hci_svc
        .destroy_cloned_machine(&legacy_code, false, "非法销毁存量机", "admin")
        .await
        .is_err());

    // G. 模拟关机闲置超过 1 小时 -> Reconcile Dry-Run 规划自动销毁，真实执行后清理机器
    let mut m_stale = repo.get_machine("m-cloned-001").await.unwrap();
    m_stale.hci_stopped_since = Some(Utc::now() - ChronoDuration::hours(2));
    repo.upsert_machine(m_stale).await.unwrap();

    let preview = hci_svc.preview_reconcile(&cluster.id).await.unwrap();
    assert_eq!(preview.planned_reclaims.len(), 1);
    assert_eq!(preview.planned_reclaims[0].machine_code, "m-cloned-001");

    let run = hci_svc.reconcile_cluster(&cluster.id).await.unwrap();
    assert_eq!(run.planned_reclaims.len(), 1);
    for _ in 0..40 {
        if repo.get_machine("m-cloned-001").await.is_err() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        repo.get_machine("m-cloned-001").await.is_err(),
        "cloned machine should be destroyed and deleted by auto-reclaim"
    );
}

/// 5. 动态克隆机沿用模板机 machine_code 的身份冲突拦截与恢复测试：
/// - 克隆机用模板机 machine_code + 克隆机新 MAC 注册/心跳时，必须返回 Conflict，不得污染模板机电源状态与 MAC；
/// - 克隆流水保持 waiting_claim 并写入可定位排障提示，同时触发明确告警；
/// - 克隆机改用基于自身新 MAC 派生的 `ng-<sha256[:16]>` machine_code 注册后，立即成功认领并自动消警；
/// - 已超时失败的克隆流水对应的克隆机残留心跳，以及两台在线机器同 machine_code 不同 MAC 的并发抢占，均会被拒绝。
#[tokio::test]
async fn test_cloned_vm_reusing_template_machine_code_is_rejected_without_polluting_template() {
    reset_mock_clusters();
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let alerts = Arc::new(AlertService::new(Arc::clone(&repo)));
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "clone-conflict-secret",
        Some(Arc::clone(&alerts)),
        Duration::from_secs(10),
    ));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    bridge.set_hci_clone(hci_svc.clone_service());

    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "mock-conflict-cluster".into(),
            provider_type: domain::HCI_PROVIDER_MOCK.into(),
            base_url: "mock://clone-conflict".into(),
            provider_options: Some(common::btree_from_json(json!({
                "mock_total_vcpu": 32,
                "mock_total_memory_mb": 65536
            }))),
            min_free_vcpu_reserve: Some(0),
            min_free_memory_mb_reserve: Some(0),
            ..Default::default()
        })
        .await
        .unwrap();

    // 预置已绑定超融合模板 VM（vm-kylin-01，处于关机离线状态）的模板机记录
    let tpl_mac = "52:54:00:10:02:01".to_string();
    let tpl_code = domain::derive_ng_machine_code(&tpl_mac);
    assert!(tpl_code.starts_with("ng-"));
    assert_eq!(tpl_code.len(), 19);
    assert!(domain::mac_machine_code_candidates(&tpl_mac).contains(&tpl_code));

    repo.upsert_machine(domain::Machine {
        machine_code: tpl_code.clone(),
        name: "kylin-template".into(),
        hostname: "kylin-template".into(),
        os_type: "麒麟(x86)".into(),
        agent_instance_id: "inst-template".into(),
        agent_status: "offline".into(),
        execution_status: "unknown".into(),
        mac_address: tpl_mac.clone(),
        mac_addresses: vec![tpl_mac.clone()],
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-kylin-01".into(),
        hci_vm_name: "kylin-01".into(),
        hci_power_policy: domain::HCI_POLICY_MANUAL.into(),
        hci_power_state: domain::HCI_POWER_STOPPED.into(),
        last_heartbeat_at: Utc::now() - ChronoDuration::minutes(10),
        ..Default::default()
    })
    .await
    .unwrap();

    set_mock_vm_snapshots(
        "mock://clone-conflict",
        "vm-kylin-01",
        vec![VMSnapshotInfo {
            snapshot_id: "snap-base".into(),
            name: "基线快照".into(),
            is_latest: true,
            ..Default::default()
        }],
    );

    let tpl = hci_svc
        .create_template(
            &cluster.id,
            HCIVmTemplateUpsertInput {
                name: "麒麟模板".into(),
                source_vm_id: "vm-kylin-01".into(),
                source_snapshot_id: Some("snap-base".into()),
                os_type: "麒麟(x86)".into(),
                clone_type: "link".into(),
                name_prefix: "kylin-c".into(),
                max_cloned_vms: Some(5),
                max_concurrent_cloning: Some(2),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    // 发起手动克隆，等待流水推进到 waiting_claim 并拿到新 VM MAC
    let ops = hci_svc
        .manual_clone_from_template(
            &cluster.id,
            &tpl.id,
            ManualCloneInput {
                count: 1,
                user_id: "admin".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let op_id = ops[0].id.clone();

    let mut ready_op = ops[0].clone();
    for _ in 0..40 {
        ready_op = repo.get_hci_clone_operation(&op_id).await.unwrap();
        if ready_op.status == "waiting_claim" && !ready_op.new_mac_addresses.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(ready_op.status, "waiting_claim", "op={ready_op:?}");
    let cloned_mac = ready_op.new_mac_addresses[0].clone();

    // 1. 模拟旧版克隆机携带模板机 machine_code + 克隆机新 MAC 注册与心跳 -> 均应被 Conflict 拦截
    let reg_err = bridge
        .register_machine(domain::Machine {
            machine_code: tpl_code.clone(),
            agent_instance_id: "inst-clone-1".into(),
            hostname: "kylin-template".into(),
            mac_address: cloned_mac.clone(),
            mac_addresses: vec![cloned_mac.clone()],
            advertise_host: "10.10.9.101".into(),
            api_port: 19700,
            ..Default::default()
        })
        .await
        .expect_err("reusing template machine_code on register must fail");
    assert!(
        matches!(reg_err, testx::service::ServiceError::Conflict(_)),
        "expected Conflict, got {reg_err:?}"
    );

    let hb_err = bridge
        .machine_heartbeat(domain::Machine {
            machine_code: tpl_code.clone(),
            agent_instance_id: "inst-clone-1".into(),
            hostname: "kylin-template".into(),
            execution_status: "idle".into(),
            mac_address: cloned_mac.clone(),
            mac_addresses: vec![cloned_mac.clone()],
            advertise_host: "10.10.9.101".into(),
            api_port: 19700,
            ..Default::default()
        })
        .await
        .expect_err("reusing template machine_code on heartbeat must fail");
    assert!(
        matches!(hb_err, testx::service::ServiceError::Conflict(_)),
        "expected Conflict, got {hb_err:?}"
    );

    // 2. 验证模板机记录丝毫未被污染：仍保持关机、离线与原始模板 MAC
    let tpl_after = repo.get_machine(&tpl_code).await.unwrap();
    assert_eq!(tpl_after.agent_status, "offline");
    assert_eq!(tpl_after.hci_power_state, domain::HCI_POWER_STOPPED);
    assert_eq!(tpl_after.mac_addresses, vec![tpl_mac.clone()]);

    // 验证克隆流水仍处于 waiting_claim，且已记录排障提示 + 触发告警
    let op_after_conflict = repo.get_hci_clone_operation(&op_id).await.unwrap();
    assert_eq!(op_after_conflict.status, "waiting_claim");
    assert!(
        op_after_conflict.error_message.contains(&tpl_code),
        "op.error_message={}",
        op_after_conflict.error_message
    );
    let open_alerts = alerts.list("open", "hci", 50).await.unwrap();
    let conflict_fp = format!("hci:clone_machine_code_conflict:{op_id}");
    assert!(
        open_alerts.iter().any(|a| a.fingerprint == conflict_fp),
        "expected conflict alert {conflict_fp}, got {open_alerts:?}"
    );

    // 3. 模拟克隆机使用基于自身新 MAC 派生的 ng-<sha256[:16]> machine_code 重新注册 -> 立即认领成功并消警
    let clone_code = domain::derive_ng_machine_code(&cloned_mac);
    assert_ne!(clone_code, tpl_code);
    let claimed = bridge
        .register_machine(domain::Machine {
            machine_code: clone_code.clone(),
            agent_instance_id: "inst-clone-1".into(),
            hostname: "kylin-template".into(),
            mac_address: cloned_mac.clone(),
            mac_addresses: vec![cloned_mac.clone()],
            advertise_host: "10.10.9.101".into(),
            api_port: 19700,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(claimed.is_hci_managed());
    assert!(claimed.hci_is_cloned);
    assert_eq!(claimed.hci_vm_id, ready_op.new_vm_id);
    assert_eq!(claimed.name, ready_op.target_vm_name);

    let op_succeeded = repo.get_hci_clone_operation(&op_id).await.unwrap();
    assert_eq!(op_succeeded.status, "succeeded");
    assert_eq!(op_succeeded.claimed_machine_code, clone_code);
    assert!(op_succeeded.error_message.is_empty());

    let open_after_claim = alerts.list("open", "hci", 50).await.unwrap();
    assert!(
        !open_after_claim
            .iter()
            .any(|a| a.fingerprint == conflict_fp),
        "conflict alert should be resolved once clone is claimed"
    );

    // 4. 模拟历史已超时失败克隆流水对应的残留克隆机继续冒用模板机 machine_code（甚至模板机旧记录里已残留过错误 MAC）-> 仍应拦截
    let stale_clone_mac = "52:54:00:99:88:77".to_string();
    repo.create_hci_clone_operation(domain::HCICloneOperation {
        id: "op-failed-stale".into(),
        cluster_id: cluster.id.clone(),
        template_id: tpl.id.clone(),
        action: "clone".into(),
        status: "failed".into(),
        source_vm_id: "vm-kylin-01".into(),
        target_vm_name: "kylin-c-stale".into(),
        new_vm_id: "vm-stale-clone".into(),
        new_mac_addresses: vec![stale_clone_mac.clone()],
        ..Default::default()
    })
    .await
    .unwrap();
    let stale_err = bridge
        .machine_heartbeat(domain::Machine {
            machine_code: tpl_code.clone(),
            agent_instance_id: "inst-stale-clone".into(),
            execution_status: "idle".into(),
            mac_address: stale_clone_mac.clone(),
            mac_addresses: vec![stale_clone_mac],
            ..Default::default()
        })
        .await
        .expect_err(
            "heartbeat from timed-out cloned VM using template machine_code must be rejected",
        );
    assert!(matches!(
        stale_err,
        testx::service::ServiceError::Conflict(_)
    ));

    // 5. 非超融合克隆场景：两台在线机器同时使用同一 machine_code 且不同实例 ID + 不同 MAC -> 拒绝覆盖在线原机
    bridge
        .register_machine(domain::Machine {
            machine_code: "m-live-01".into(),
            agent_instance_id: "inst-a".into(),
            hostname: "host-a".into(),
            mac_address: "aa:bb:cc:00:00:01".into(),
            mac_addresses: vec!["aa:bb:cc:00:00:01".into()],
            ..Default::default()
        })
        .await
        .unwrap();
    let live_dup_err = bridge
        .machine_heartbeat(domain::Machine {
            machine_code: "m-live-01".into(),
            agent_instance_id: "inst-b".into(),
            hostname: "host-b".into(),
            mac_address: "aa:bb:cc:00:00:02".into(),
            mac_addresses: vec!["aa:bb:cc:00:00:02".into()],
            ..Default::default()
        })
        .await
        .expect_err("duplicate live machine_code with disjoint MAC must be rejected");
    assert!(matches!(
        live_dup_err,
        testx::service::ServiceError::Conflict(_)
    ));
}

#[tokio::test]
async fn test_delete_cloned_machine_permanently_deletes_hci_vm_and_preserves_stock_vm() {
    reset_mock_clusters();
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let alerts = Arc::new(AlertService::new(Arc::clone(&repo)));
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "delete-clone-secret",
        Some(Arc::clone(&alerts)),
        Duration::from_secs(10),
    ));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    bridge.set_hci_clone(hci_svc.clone_service());

    let base_url = "mock://delete-clone-cascade";
    let cluster = hci_svc
        .create_cluster(HCIClusterUpsertInput {
            name: "mock-del-cascade".into(),
            provider_type: domain::HCI_PROVIDER_MOCK.into(),
            base_url: base_url.into(),
            provider_options: Some(common::btree_from_json(json!({
                "mock_total_vcpu": 32,
                "mock_total_memory_mb": 65536
            }))),
            ..Default::default()
        })
        .await
        .unwrap();

    // 1. 准备一台超融合克隆机（开机态）+ 一台非克隆存量超融合机（开机态）
    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-cloned-del-1".into(),
            name: "cloned-worker-001".into(),
            power_state: domain::HCI_POWER_RUNNING.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:cc:01:01".into()],
            ..Default::default()
        },
    );
    testx::hci::set_mock_vm(
        base_url,
        testx::hci::VMInfo {
            vm_id: "vm-stock-keep-1".into(),
            name: "stock-worker-001".into(),
            power_state: domain::HCI_POWER_RUNNING.into(),
            vcpu: 4,
            memory_mb: 8192,
            mac_addresses: vec!["52:54:00:cc:02:02".into()],
            ..Default::default()
        },
    );

    repo.upsert_machine(domain::Machine {
        machine_code: "m-cloned-del".into(),
        name: "cloned-worker-001".into(),
        os_type: "Win10".into(),
        agent_status: "online".into(),
        execution_status: "idle".into(),
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-cloned-del-1".into(),
        hci_vm_name: "cloned-worker-001".into(),
        hci_is_cloned: true,
        hci_power_state: domain::HCI_POWER_RUNNING.into(),
        hci_vcpu: 4,
        hci_memory_mb: 8192,
        ..Default::default()
    })
    .await
    .unwrap();

    repo.upsert_machine(domain::Machine {
        machine_code: "m-stock-keep".into(),
        name: "stock-worker-001".into(),
        os_type: "Win10".into(),
        agent_status: "online".into(),
        execution_status: "idle".into(),
        hci_cluster_id: cluster.id.clone(),
        hci_vm_id: "vm-stock-keep-1".into(),
        hci_vm_name: "stock-worker-001".into(),
        hci_is_cloned: false,
        hci_power_state: domain::HCI_POWER_RUNNING.into(),
        hci_vcpu: 4,
        hci_memory_mb: 8192,
        ..Default::default()
    })
    .await
    .unwrap();

    let prov = testx::hci::build_provider(ClusterConfig {
        cluster: cluster.clone(),
        plain_auth_secret: String::new(),
        extra_headers: BTreeMap::new(),
    })
    .unwrap();

    // 2. 活跃租约拦截：有运行中任务时禁止删除，超融合 VM 与机器记录均保持不变
    repo.create_allocation(domain::Allocation {
        id: "alloc-lock-del".into(),
        task_id: "task-lock-del".into(),
        machine_code: "m-cloned-del".into(),
        role: "standalone".into(),
        status: "running".into(),
        ..Default::default()
    })
    .await
    .unwrap();
    assert!(bridge
        .delete_machine_with_actor("m-cloned-del", "admin")
        .await
        .is_err());
    assert!(prov.get_vm("vm-cloned-del-1").await.is_ok());
    assert!(repo.get_machine("m-cloned-del").await.is_ok());

    // 释放租约后再删除
    let mut released = repo.get_allocation("alloc-lock-del").await.unwrap();
    released.status = "released".into();
    repo.update_allocation(released).await.unwrap();

    // 3. 删除超融合动态克隆机 -> 同步断电并以 force=true（彻底删除，不进回收站）销毁超融合 VM 并移除平台记录
    let hci_deleted = bridge
        .delete_machine_with_actor("m-cloned-del", "admin")
        .await
        .expect("deleting cloned machine should also destroy HCI VM");
    assert!(
        hci_deleted,
        "expected hci_deleted = true for cloned machine"
    );
    assert!(
        repo.get_machine("m-cloned-del").await.is_err(),
        "platform machine record should be removed"
    );
    assert!(
        prov.get_vm("vm-cloned-del-1").await.is_err(),
        "cloned HCI VM must be deleted from HCI provider"
    );
    assert_eq!(
        testx::hci::mock_last_delete_force(base_url, "vm-cloned-del-1"),
        Some(true),
        "cloned HCI VM must be permanently deleted (force=true, bypassing recycle bin)"
    );
    let ops = repo
        .list_hci_clone_operations(&cluster.id, 20)
        .await
        .unwrap();
    assert!(
        ops.iter().any(|op| op.action == "delete"
            && op.claimed_machine_code == "m-cloned-del"
            && op.status == "succeeded"),
        "expected succeeded HCI delete audit op, got {ops:?}"
    );

    // 4. 删除非克隆存量超融合机 -> 仅移除平台记录，绝不触碰超融合原机
    let stock_hci_deleted = bridge
        .delete_machine_with_actor("m-stock-keep", "admin")
        .await
        .expect("deleting stock machine should succeed");
    assert!(
        !stock_hci_deleted,
        "non-cloned stock machine must NOT trigger HCI VM deletion"
    );
    assert!(repo.get_machine("m-stock-keep").await.is_err());
    assert!(
        prov.get_vm("vm-stock-keep-1").await.is_ok(),
        "stock HCI VM must remain untouched on HCI provider"
    );
    assert_eq!(
        testx::hci::mock_last_delete_force(base_url, "vm-stock-keep-1"),
        None
    );
}
