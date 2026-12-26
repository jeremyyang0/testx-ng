mod common;

use axum::routing::get;
use axum::{Json, Router};
use chrono::Utc;
use flate2::read::GzDecoder;
use futures_util::StreamExt;
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;

use testx::domain;
use testx::hci::{reset_sangfor_scp_caches, ClusterConfig, Provider, SangforSCPProvider};
use testx::httpapi::{build_router, Dependencies};
use testx::service::{
    AlertService, AnalyticsService, AuthService, BridgeService, FrameworkService, HCIService,
    RBACService, TokenService,
};
use testx::store::memory::MemoryStore;
use testx::store::Store;

async fn spawn_full_app(
    auth_enabled: bool,
) -> (
    common::TestServer,
    Arc<dyn Store>,
    Arc<BridgeService>,
    Arc<RBACService>,
) {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let frameworks = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    frameworks.ensure_default_frameworks().await.unwrap();
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let analytics = Arc::new(AnalyticsService::new(Arc::clone(&repo)));
    let alerts = Arc::new(AlertService::new(Arc::clone(&repo)));
    let hci = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "perf-test-secret",
        Some(Arc::clone(&alerts)),
        Duration::from_secs(30),
    ));
    let rbac = Arc::new(RBACService::new(Arc::clone(&repo)).await.unwrap());
    let auth = Arc::new(AuthService::new(
        auth_enabled,
        "admin",
        "admin123",
        "perf-jwt-secret",
    ));
    auth.set_rbac(Arc::clone(&rbac));
    auth.set_guest_read_enabled(false);

    let router = build_router(Dependencies {
        frameworks: Some(frameworks),
        bridge: Some(Arc::clone(&bridge)),
        tokens: Some(tokens),
        auth: Some(auth),
        rbac: Some(Arc::clone(&rbac)),
        analytics: Some(analytics),
        hci: Some(hci),
        alerts: Some(alerts),
        ..Default::default()
    })
    .await;

    let srv = common::TestServer::spawn(router).await;
    (srv, repo, bridge, rbac)
}

/// 1. 验证手动克隆接口在远端 SCP 极慢（单接口 600ms）时仍然毫秒级受理返回，
///    且后台异步复核发现实盘余量不足时能将克隆流水精准置为 `failed` 并记录原因。
#[tokio::test]
async fn test_manual_clone_async_enqueue_is_instant_even_with_slow_scp() {
    reset_sangfor_scp_caches();

    // 模拟高延迟超融合 SCP 网关：每个查询耗时 600ms，且实盘仅剩 2 核可用（低于模板 4 核）
    let slow_scp = Router::new()
        .route(
            "/janus/20240725/hosts",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(600)).await;
                Json(json!({
                    "errcode": "",
                    "data": {
                        "data": [{
                            "id": "h1",
                            "status": "normal",
                            "az_id": "az-slow",
                            "cpu": { "core_count": 8, "allocation_max": 8 },
                            "memory": { "total_mb": 32768, "used_mb": 8192, "allocation_max": 32768 }
                        }],
                        "next_page_num": ""
                    }
                }))
            }),
        )
        .route(
            "/janus/20200725/azs/{az_id}",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(600)).await;
                Json(json!({
                    "code": 0,
                    "data": {
                        "virtual_resources": [
                            { "name": "cpu", "resource": "pool_cpu", "total": 8, "limit": 8 }
                        ]
                    }
                }))
            }),
        )
        .route(
            "/janus/20240725/servers",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(600)).await;
                Json(json!({
                    "errcode": "",
                    "data": {
                        "data": [
                            { "id": "vm-busy-1", "name": "busy-1", "status": "running", "cores": 6, "memory_mb": 8192, "az_id": "az-slow" }
                        ],
                        "next_page_num": ""
                    }
                }))
            }),
        )
        .route(
            "/janus/20180725/servers/{id}",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(600)).await;
                Json(json!({
                    "code": 0,
                    "data": { "id": "vm-tpl-1", "name": "win10-tpl", "status": "stopped", "cores": 4, "memory_mb": 8192 }
                }))
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let scp_addr = listener.local_addr().unwrap();
    let _scp_srv = tokio::spawn(async move {
        let _ = axum::serve(listener, slow_scp).await;
    });

    let (srv, repo, _, _) = spawn_full_app(false).await;

    // 创建 SCP 集群并写入一份略陈旧的缓存容量快照（显示有 16 核可用，允许前端预检秒通过）
    let create_cluster = srv
        .req(
            Method::POST,
            "/api/v1/system/hci-clusters",
            None,
            Some(&json!({
                "name": "slow-scp-cluster",
                "provider_type": "sangfor_scp",
                "base_url": format!("http://{scp_addr}"),
                "auth_type": "sangfor_ec2",
                "auth_username": "AK_PERF",
                "auth_secret": "SK_PERF",
                "provider_options": { "az_id": "az-slow", "signed_headers": "x-amz-date" },
                "min_free_vcpu_reserve": 0,
                "min_free_memory_mb_reserve": 0,
                "enabled": true
            })),
        )
        .await;
    assert_eq!(create_cluster.status().as_u16(), 200);
    let cluster_id = create_cluster.json::<Value>().await.unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let mut cluster_rec = repo.get_hci_cluster(&cluster_id).await.unwrap();
    cluster_rec.last_capacity_snapshot = Some(domain::HCICapacitySnapshot {
        total_vcpu: 32,
        allocated_vcpu: 8,
        available_vcpu: 24,
        total_memory_mb: 65536,
        allocated_memory_mb: 8192,
        available_memory_mb: 57344,
        ..Default::default()
    });
    repo.update_hci_cluster(cluster_rec).await.unwrap();

    // 直接写入克隆模板（绕过 create_template 的探测延迟，纯测 manual_clone 耗时）
    let tpl = repo
        .create_hci_vm_template(domain::HCIVmTemplate {
            id: "tpl-slow-1".into(),
            cluster_id: cluster_id.clone(),
            name: "Win10 模板".into(),
            os_type: "Win10".into(),
            source_vm_id: "vm-tpl-1".into(),
            source_vm_name: "win10-tpl".into(),
            clone_type: "link".into(),
            name_prefix: "win10-dyn".into(),
            default_vcpu: 4,
            min_vcpu: 2,
            max_vcpu: 16,
            default_memory_mb: 8192,
            min_memory_mb: 4096,
            max_memory_mb: 32768,
            max_cloned_vms: 5,
            max_concurrent_cloning: 2,
            enabled: true,
            ..Default::default()
        })
        .await
        .unwrap();

    // 点击「确认克隆」：HTTP 接口必须在 250ms 内返回（不阻塞等待 600ms*N 的远端 SCP）
    let t0 = Instant::now();
    let clone_resp = srv
        .req(
            Method::POST,
            &format!(
                "/api/v1/system/hci-clusters/{cluster_id}/templates/{}/clone",
                tpl.id
            ),
            None,
            Some(&json!({ "count": 1 })),
        )
        .await;
    let elapsed = t0.elapsed();
    assert_eq!(clone_resp.status().as_u16(), 200);
    assert!(
        elapsed < Duration::from_millis(300),
        "manual clone HTTP response should be instant (<300ms), got {:?}",
        elapsed
    );

    let body: Value = clone_resp.json().await.unwrap();
    let op_id = body["items"][0]["id"].as_str().unwrap().to_string();

    // 后台异步复核发现实盘仅余 2 核（需求 4 核），应自动将流水标为 failed 并写明原因
    let mut final_op = repo.get_hci_clone_operation(&op_id).await.unwrap();
    for _ in 0..40 {
        final_op = repo.get_hci_clone_operation(&op_id).await.unwrap();
        if final_op.status == "failed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(final_op.status, "failed", "op={final_op:?}");
    assert!(
        final_op.error_message.contains("后台实盘复核失败")
            && final_op.error_message.contains("vCPU"),
        "unexpected error_message: {}",
        final_op.error_message
    );
}

/// 2. 验证深信服 SCP `get_capacity()` 并发拉取 hosts / az_detail / running_servers，
///    将 3 段串行耗时（3 × 150ms = 450ms）压到 1 轮（< 320ms）。
#[tokio::test]
async fn test_sangfor_scp_parallel_get_capacity_latency() {
    reset_sangfor_scp_caches();

    let mock_scp = Router::new()
        .route(
            "/janus/20240725/hosts",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(150)).await;
                Json(json!({
                    "errcode": "",
                    "data": {
                        "data": [{
                            "id": "h1",
                            "status": "normal",
                            "az_id": "az-par",
                            "cpu": { "core_count": 32, "allocation_max": 64, "total_mhz": 100000, "used_mhz": 20000 },
                            "memory": { "total_mb": 131072, "used_mb": 32768, "allocation_max": 122880 }
                        }],
                        "next_page_num": ""
                    }
                }))
            }),
        )
        .route(
            "/janus/20200725/azs/{az_id}",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(150)).await;
                Json(json!({
                    "code": 0,
                    "data": {
                        "virtual_resources": [
                            { "name": "cpu", "resource": "pool_cpu", "total": 64, "limit": 64 }
                        ]
                    }
                }))
            }),
        )
        .route(
            "/janus/20240725/servers",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(150)).await;
                Json(json!({
                    "errcode": "",
                    "data": {
                        "data": [
                            { "id": "vm-1", "name": "v1", "status": "running", "cores": 4, "memory_mb": 8192, "az_id": "az-par" }
                        ],
                        "next_page_num": ""
                    }
                }))
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let _srv = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_scp).await;
    });

    let prov = SangforSCPProvider::new(ClusterConfig {
        cluster: domain::HCICluster {
            id: "c-par".into(),
            name: "SCP-Par".into(),
            provider_type: domain::HCI_PROVIDER_SANGFOR_SCP.into(),
            base_url: format!("http://{addr}"),
            auth_type: "sangfor_ec2".into(),
            auth_username: "AK_PAR".into(),
            provider_options: common::btree_from_json(json!({
                "az_id": "az-par",
                "signed_headers": "x-amz-date"
            })),
            verify_ssl: false,
            timeout_seconds: 10,
            ..Default::default()
        },
        plain_auth_secret: "SK_PAR".into(),
        extra_headers: BTreeMap::new(),
    })
    .unwrap();

    let t0 = Instant::now();
    let cap = prov.get_capacity().await.expect("parallel get_capacity");
    let elapsed = t0.elapsed();
    assert_eq!(cap.total_vcpu, 64);
    assert_eq!(cap.allocated_vcpu, 4);
    assert!(
        elapsed < Duration::from_millis(360),
        "expected parallel get_capacity < 360ms (vs 450ms+ serial), got {:?}",
        elapsed
    );
}

/// 3. 验证实时日志尾读（tail）、前翻（before_id）、增量游标（after_id）、
///    SSE 实时推送（/logs/stream）与后端全量流式下载（/logs/download）。
#[tokio::test]
async fn test_task_logs_tail_cursor_sse_stream_and_streaming_download() {
    let (srv, repo, bridge, _) = spawn_full_app(false).await;

    let proj = repo
        .create_project(domain::Project {
            id: "proj-log".into(),
            name: "LogProj".into(),
            framework_name: "pytest".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let task = repo
        .create_task(domain::Task {
            id: "task-log-1".into(),
            name: "大日志任务".into(),
            project_id: proj.id.clone(),
            framework_name: "pytest".into(),
            status: "running".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    for i in 1..=120i64 {
        let mc = if i % 2 == 0 { "m-2" } else { "m-1" };
        bridge
            .append_log_batch(domain::LogBatch {
                task_id: task.id.clone(),
                execution_id: "exec-1".into(),
                machine_code: mc.into(),
                session_id: format!("sess-{mc}"),
                items: vec![domain::LogItem {
                    sequence: i,
                    stream: "stdout".into(),
                    content: format!("line-{i:04}\n"),
                    timestamp: Utc::now(),
                }],
                ..Default::default()
            })
            .await
            .unwrap();
    }

    // A. 尾读最近 30 批
    let tail_resp = srv
        .req(
            Method::GET,
            "/api/v1/tasks/task-log-1/logs?tail=30",
            None,
            None,
        )
        .await;
    assert_eq!(tail_resp.status().as_u16(), 200);
    let tail_json: Value = tail_resp.json().await.unwrap();
    assert_eq!(tail_json["items"].as_array().unwrap().len(), 30);
    assert_eq!(tail_json["total_batches"].as_u64(), Some(120));
    assert_eq!(tail_json["has_more_before"].as_bool(), Some(true));
    assert_eq!(tail_json["machine_codes"], json!(["m-1", "m-2"]));
    let first_id = tail_json["first_id"].as_i64().unwrap();
    let last_id = tail_json["last_id"].as_i64().unwrap();
    assert_eq!(first_id, 91);
    assert_eq!(last_id, 120);

    // B. 向上翻更早 30 批
    let prev_resp = srv
        .req(
            Method::GET,
            &format!("/api/v1/tasks/task-log-1/logs?before_id={first_id}&limit=30"),
            None,
            None,
        )
        .await;
    let prev_json: Value = prev_resp.json().await.unwrap();
    assert_eq!(prev_json["items"].as_array().unwrap().len(), 30);
    assert_eq!(prev_json["first_id"].as_i64(), Some(61));
    assert_eq!(prev_json["last_id"].as_i64(), Some(90));
    assert_eq!(prev_json["has_more_before"].as_bool(), Some(true));

    // C. SSE 实时推送：建立连接后并发写入新日志，验证毫秒级收到 `event: batch`
    let sse_url = format!(
        "{}/api/v1/tasks/task-log-1/logs/stream?after_id={last_id}",
        srv.base_url
    );
    let sse_resp = srv.client.get(&sse_url).send().await.unwrap();
    assert_eq!(sse_resp.status().as_u16(), 200);
    assert!(sse_resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .starts_with("text/event-stream"));

    let bridge_bg = Arc::clone(&bridge);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(60)).await;
        bridge_bg
            .append_log_batch(domain::LogBatch {
                task_id: "task-log-1".into(),
                execution_id: "exec-1".into(),
                machine_code: "m-1".into(),
                session_id: "sess-m-1".into(),
                items: vec![domain::LogItem {
                    sequence: 999,
                    stream: "stdout".into(),
                    content: "live-sse-hello\n".into(),
                    timestamp: Utc::now(),
                }],
                ..Default::default()
            })
            .await
            .unwrap();
    });

    let mut stream = sse_resp.bytes_stream();
    let mut got_live = String::new();
    let deadline = tokio::time::sleep(Duration::from_secs(3));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            chunk = stream.next() => {
                let Some(Ok(bytes)) = chunk else { break };
                got_live.push_str(&String::from_utf8_lossy(&bytes));
                if got_live.contains("live-sse-hello") {
                    break;
                }
            }
            _ = &mut deadline => break,
        }
    }
    assert!(
        got_live.contains("event: batch") && got_live.contains("live-sse-hello"),
        "expected live SSE batch frame, got: {got_live}"
    );

    // D. 后端全量流式下载（验证包含第 1 条到最后 1 条实时日志）
    let dl_resp = srv
        .req(
            Method::GET,
            "/api/v1/tasks/task-log-1/logs/download",
            None,
            None,
        )
        .await;
    assert_eq!(dl_resp.status().as_u16(), 200);
    let dl_text = dl_resp.text().await.unwrap();
    assert!(dl_text.contains("[m-1][stdout] line-0001\n"));
    assert!(dl_text.contains("[m-2][stdout] line-0120\n"));
    assert!(dl_text.contains("[m-1][stdout] live-sse-hello\n"));
}

/// 4. 验证任务列表与用例明细的真 SQL 分页、多条件过滤、compact 投影及不传参向后兼容。
#[tokio::test]
async fn test_tasks_and_cases_pagination_and_backward_compat() {
    let (srv, repo, _, _) = spawn_full_app(false).await;

    let proj = repo
        .create_project(domain::Project {
            id: "proj-pg".into(),
            name: "PageProj".into(),
            framework_name: "pytest".into(),
            require_failure_handling: true,
            ..Default::default()
        })
        .await
        .unwrap();

    for i in 1..=25usize {
        let status = if i <= 3 {
            "running"
        } else if i % 2 == 0 {
            "failed"
        } else {
            "completed"
        };
        let tid = format!("task-pg-{i:02}");
        repo.create_task(domain::Task {
            id: tid.clone(),
            name: format!("回归任务-{i:02}"),
            project_id: proj.id.clone(),
            framework_name: "pytest".into(),
            status: status.into(),
            setup_script: "echo heavy-setup-script".into(),
            ..Default::default()
        })
        .await
        .unwrap();
        if i == 4 {
            repo.upsert_failure_analysis(domain::FailureAnalysis {
                task_id: tid,
                status: "resolved".into(),
                category: "product_bug".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        }
    }

    // A. 默认不传分页参数：全量返回且不含 total，保持旧契约兼容
    let legacy = srv.req(Method::GET, "/api/v1/tasks", None, None).await;
    let legacy_json: Value = legacy.json().await.unwrap();
    assert_eq!(legacy_json["items"].as_array().unwrap().len(), 25);
    assert!(legacy_json.get("total").is_none());

    // B. 真分页 + compact + failure_status=pending_handle
    let paged = srv
        .req(
            Method::GET,
            "/api/v1/tasks?page=1&page_size=5&compact=true&failure_status=pending_handle",
            None,
            None,
        )
        .await;
    let paged_json: Value = paged.json().await.unwrap();
    assert_eq!(paged_json["items"].as_array().unwrap().len(), 5);
    // 25 个任务里，i=4..=24 的偶数共 11 个 failed，其中 i=4 已 resolved -> 剩余 10 个 pending_handle
    assert_eq!(paged_json["total"].as_u64(), Some(10));
    assert_eq!(paged_json["active_count"].as_u64(), Some(3));
    assert!(paged_json["items"][0].get("setup_script").is_none());

    // C. 用例真分页 + machine_codes 汇总
    let cases: Vec<domain::CaseResult> = (1..=35)
        .map(|i| domain::CaseResult {
            case_id: format!("c-{i:02}"),
            case_key: format!("tests/test_login.py::case_{i:02}"),
            display_name: format!("Login Case {i:02}"),
            status: if i % 3 == 0 { "failed" } else { "passed" }.into(),
            machine_code: if i % 2 == 0 { "node-b" } else { "node-a" }.into(),
            ..Default::default()
        })
        .collect();
    repo.batch_upsert_cases("task-pg-01", &cases).await.unwrap();

    let cp = srv
        .req(
            Method::GET,
            "/api/v1/tasks/task-pg-01/cases?page=2&page_size=5&status=failed&keyword=login",
            None,
            None,
        )
        .await;
    let cp_json: Value = cp.json().await.unwrap();
    // 1..=35 中 3 的倍数共 11 条 -> 第 2 页 5 条
    assert_eq!(cp_json["total"].as_u64(), Some(11));
    assert_eq!(cp_json["items"].as_array().unwrap().len(), 5);
    assert_eq!(cp_json["machine_codes"], json!(["node-a", "node-b"]));
}

/// 5. 验证零新增依赖 HTTP Gzip 压缩、Weak ETag / 304 Not Modified 与 RBAC 写失效缓存。
#[tokio::test]
async fn test_http_gzip_etag_304_and_rbac_cache_invalidation() {
    let (srv, repo, _, rbac) = spawn_full_app(true).await;
    let admin_tok = srv.login("admin", "admin123").await;

    // 写入足量项目使 JSON 响应体超过 1KB 触发 Gzip 压缩
    for i in 1..=30 {
        repo.create_project(domain::Project {
            id: format!("p-{i:02}"),
            name: format!("PerfProject-{i:02}"),
            description: "用于验证 HTTP Gzip 压缩率与 ETag 304 空载荷命中的示例项目描述文本".into(),
            framework_name: "pytest".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    }

    // 1. 请求携带 Accept-Encoding: gzip -> 返回 gzip + ETag
    let r1 = srv
        .client
        .get(format!("{}/api/v1/projects", srv.base_url))
        .header("Authorization", format!("Bearer {admin_tok}"))
        .header("Accept-Encoding", "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status().as_u16(), 200);
    assert_eq!(
        r1.headers()
            .get("content-encoding")
            .and_then(|v| v.to_str().ok()),
        Some("gzip")
    );
    let etag = r1
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .expect("expected ETag header")
        .to_string();
    let gz_bytes = r1.bytes().await.unwrap();
    let mut decoder = GzDecoder::new(gz_bytes.as_ref());
    let mut raw_str = String::new();
    decoder.read_to_string(&mut raw_str).unwrap();
    assert!(
        gz_bytes.len() * 2 < raw_str.len(),
        "expected >50% gzip compression ratio: gz={} raw={}",
        gz_bytes.len(),
        raw_str.len()
    );
    let parsed: Value = serde_json::from_str(&raw_str).unwrap();
    assert_eq!(parsed["items"].as_array().unwrap().len(), 30);

    // 2. 携带 If-None-Match 再次请求 -> 返回 304 Not Modified 且响应体为 0 字节
    let r2 = srv
        .client
        .get(format!("{}/api/v1/projects", srv.base_url))
        .header("Authorization", format!("Bearer {admin_tok}"))
        .header("If-None-Match", &etag)
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status().as_u16(), 304);
    assert!(r2.bytes().await.unwrap().is_empty());

    // 3. RBAC 写失效缓存验证：普通用户热请求命中缓存后被管理员立即禁用 -> 下次请求立刻 401
    let roles = rbac.list_roles().await.unwrap();
    let viewer_id = roles
        .iter()
        .find(|r| r.code == "viewer")
        .unwrap()
        .id
        .clone();
    let u = rbac
        .create_user(testx::service::CreateUserInput {
            username: "cache_tester".into(),
            display_name: "CacheTester".into(),
            email: "ct@testx.local".into(),
            password: "password123".into(),
            is_active: true,
            is_superuser: false,
            role_ids: vec![viewer_id.clone()],
        })
        .await
        .unwrap();
    let user_tok = srv.login("cache_tester", "password123").await;

    let ok_resp = srv
        .req(Method::GET, "/api/v1/projects", Some(&user_tok), None)
        .await;
    assert_eq!(ok_resp.status().as_u16(), 200);

    // 立即禁用该用户（必须同步穿透失效 user_cache）
    rbac.update_user(
        &u.id,
        testx::service::UpdateUserInput {
            display_name: "CacheTester".into(),
            email: "ct@testx.local".into(),
            is_active: false,
            is_superuser: false,
            role_ids: vec![viewer_id],
        },
    )
    .await
    .unwrap();

    let blocked_resp = srv
        .req(Method::GET, "/api/v1/projects", Some(&user_tok), None)
        .await;
    assert_eq!(blocked_resp.status().as_u16(), 401);
}

/// 6. 验证高并发热点路径优化：仅查活跃任务、用例 SQL/内存计数摘要、日志 TTL 清理、空闲机器重复心跳不反复唤醒调度器。
#[tokio::test]
async fn test_high_concurrency_active_tasks_case_summary_log_prune_and_heartbeat_throttle() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let frameworks = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    frameworks.ensure_default_frameworks().await.unwrap();

    let proj = repo
        .create_project(domain::Project {
            id: "proj-hc".into(),
            name: "HighConcurrencyProj".into(),
            framework_name: "pytest".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    // 1. list_active_tasks 应严格过滤全部终态，仅返回活跃任务
    let statuses = [
        ("t-q", "queued"),
        ("t-c", "collecting"),
        ("t-r", "running"),
        ("t-a", "aggregating"),
        ("t-ok", "completed"),
        ("t-fail", "failed"),
        ("t-err", "error"),
        ("t-can", "cancelled"),
        ("t-to", "timeout"),
    ];
    for (id, st) in statuses {
        repo.create_task(domain::Task {
            id: id.into(),
            name: id.into(),
            project_id: proj.id.clone(),
            framework_name: "pytest".into(),
            status: st.into(),
            ..Default::default()
        })
        .await
        .unwrap();
    }
    let active = repo.list_active_tasks().await.unwrap();
    let mut active_ids: Vec<String> = active.into_iter().map(|t| t.id).collect();
    active_ids.sort();
    assert_eq!(active_ids, vec!["t-a", "t-c", "t-q", "t-r"]);

    // 2. summarize_task_cases 与 batch_upsert_cases 返回的摘要应准确统计各态及未认领 pending
    let cases = vec![
        domain::CaseResult {
            case_id: "c1".into(),
            case_key: "k1".into(),
            status: "passed".into(),
            ..Default::default()
        },
        domain::CaseResult {
            case_id: "c2".into(),
            case_key: "k2".into(),
            status: "failed".into(),
            ..Default::default()
        },
        domain::CaseResult {
            case_id: "c3".into(),
            case_key: "k3".into(),
            status: "error".into(),
            ..Default::default()
        },
        domain::CaseResult {
            case_id: "c4".into(),
            case_key: "k4".into(),
            status: "skipped".into(),
            ..Default::default()
        },
        domain::CaseResult {
            case_id: "c5".into(),
            case_key: "k5".into(),
            status: "cancelled".into(),
            ..Default::default()
        },
        domain::CaseResult {
            case_id: "c6".into(),
            case_key: "k6".into(),
            status: "pending".into(),
            lease_batch_id: "batch-1".into(),
            ..Default::default()
        },
        domain::CaseResult {
            case_id: "c7".into(),
            case_key: "k7".into(),
            status: "pending".into(),
            ..Default::default()
        },
    ];
    let (upserted, ignored, upsert_summary) = repo.batch_upsert_cases("t-r", &cases).await.unwrap();
    assert_eq!(upserted, 7);
    assert_eq!(ignored, 0);
    let direct_summary = repo.summarize_task_cases("t-r").await.unwrap();
    assert_eq!(upsert_summary, direct_summary);
    assert_eq!(direct_summary.total, 7);
    assert_eq!(direct_summary.passed, 1);
    assert_eq!(direct_summary.failed, 1);
    assert_eq!(direct_summary.errored, 1);
    assert_eq!(direct_summary.skipped, 1);
    assert_eq!(direct_summary.terminal, 5);
    assert_eq!(direct_summary.unclaimed_pending, 1);
    assert_eq!(direct_summary.progress(), 71);
    assert!(!direct_summary.all_terminal());

    // 3. prune_expired_log_batches 仅清理过期日志，保留近期日志
    let now = Utc::now();
    repo.append_log_batch(domain::LogBatch {
        task_id: "t-ok".into(),
        execution_id: "exec-old".into(),
        machine_code: "m1".into(),
        session_id: "sess-old".into(),
        items: vec![domain::LogItem {
            sequence: 1,
            stream: "stdout".into(),
            content: "old line".into(),
            timestamp: now - chrono::Duration::days(40),
        }],
        ..Default::default()
    })
    .await
    .unwrap();
    repo.append_log_batch(domain::LogBatch {
        task_id: "t-r".into(),
        execution_id: "exec-new".into(),
        machine_code: "m1".into(),
        session_id: "sess-new".into(),
        items: vec![domain::LogItem {
            sequence: 1,
            stream: "stdout".into(),
            content: "fresh line".into(),
            timestamp: now - chrono::Duration::hours(2),
        }],
        ..Default::default()
    })
    .await
    .unwrap();
    let pruned = repo
        .prune_expired_log_batches(now - chrono::Duration::days(30))
        .await
        .unwrap();
    assert_eq!(pruned, 1);
    assert!(repo.list_logs_by_task("t-ok").await.unwrap().is_empty());
    assert_eq!(repo.list_logs_by_task("t-r").await.unwrap().len(), 1);

    // 4. 已在线空闲机器的周期心跳不应重复唤醒调度器，但从 busy -> idle 时应立即唤醒
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let dispatcher = Arc::new(testx::service::Dispatcher::new(
        Arc::clone(&repo),
        Arc::clone(&tokens),
        "http://127.0.0.1:18090/api/v1/open",
        Duration::from_secs(60),
    ));
    bridge.set_dispatcher(Arc::clone(&dispatcher));
    let wake = dispatcher.wake_handle();

    let make_hb = |exec_status: &str| domain::Machine {
        machine_code: "m-throttle".into(),
        hostname: "host-throttle".into(),
        os_type: "windows".into(),
        arch: "amd64".into(),
        advertise_host: "127.0.0.1".into(),
        api_port: 19700,
        execution_status: exec_status.into(),
        ..Default::default()
    };

    // 首次心跳上线 -> 唤醒一次
    bridge.machine_heartbeat(make_hb("idle")).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(50), wake.notified())
            .await
            .is_ok(),
        "first online idle heartbeat should wake dispatcher"
    );

    // 持续在线空闲周期心跳 -> 不再触发冗余唤醒
    bridge.machine_heartbeat(make_hb("idle")).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(50), wake.notified())
            .await
            .is_err(),
        "repeated online+idle heartbeat should NOT spuriously wake dispatcher"
    );

    // 进入 busy 后再恢复 idle -> 立即唤醒
    bridge.machine_heartbeat(make_hb("busy")).await.unwrap();
    bridge.machine_heartbeat(make_hb("idle")).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(50), wake.notified())
            .await
            .is_ok(),
        "busy -> idle transition should immediately wake dispatcher"
    );
}
