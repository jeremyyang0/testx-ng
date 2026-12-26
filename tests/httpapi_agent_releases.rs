use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

use testx::httpapi::{build_router, Dependencies};
use testx::service::{AgentReleaseService, AuthService, BridgeService, RBACService, TokenService};
use testx::store::memory::MemoryStore;

async fn read_json(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

#[allow(clippy::too_many_arguments)]
fn build_multipart_upload(
    boundary: &str,
    version: &str,
    os: &str,
    arch: &str,
    notes: &str,
    set_active: bool,
    filename: &str,
    payload: &[u8],
) -> Vec<u8> {
    let mut body = Vec::new();
    let mut push_text = |name: &str, val: &str| {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{val}\r\n").as_bytes(),
        );
    };
    push_text("version", version);
    push_text("os", os);
    push_text("arch", arch);
    push_text("notes", notes);
    push_text("set_active", if set_active { "true" } else { "false" });

    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(payload);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

#[tokio::test]
async fn agent_release_upload_anonymous_download_check_updates_and_batch_edit() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(MemoryStore::new());
    let token_svc = Arc::new(TokenService::new(store.clone()));
    let bridge_svc = Arc::new(BridgeService::new(store.clone(), token_svc.clone()));
    let rbac_svc = Arc::new(RBACService::new(store.clone()).await.unwrap());
    let auth_svc = Arc::new(AuthService::new(
        true,
        "admin",
        "admin123",
        "test-jwt-secret-key",
    ));
    auth_svc.set_rbac(rbac_svc.clone());
    auth_svc.set_guest_read_enabled(false);
    let release_svc = Arc::new(AgentReleaseService::new(
        store.clone(),
        tmp.path(),
        "http://192.168.10.10:18090",
    ));

    let router = build_router(Dependencies {
        bridge: Some(bridge_svc.clone()),
        tokens: Some(token_svc),
        auth: Some(auth_svc),
        rbac: Some(rbac_svc),
        agent_releases: Some(release_svc),
        ..Default::default()
    })
    .await;

    // 1. 管理员登录拿 Token
    let login_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "username": "admin", "password": "admin123" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_resp.status(), StatusCode::OK);
    let login_json = read_json(login_resp).await;
    let admin_token = login_json["access_token"].as_str().unwrap().to_string();

    // 2. 未登录不能上传版本包（返回 401）
    let boundary = "----TestXBoundary123";
    let win_payload = b"MZ\x90\x00fake-windows-pzagent-binary";
    let upload_body = build_multipart_upload(
        boundary,
        "1.0.1",
        "windows",
        "amd64",
        "修复文件锁问题",
        true,
        "pzagent.exe",
        win_payload,
    );
    let unauth_upload = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/agent-releases/upload")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(upload_body.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth_upload.status(), StatusCode::UNAUTHORIZED);

    // 3. 管理员上传 Windows amd64 1.0.1
    let auth_upload = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/agent-releases/upload")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(upload_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(auth_upload.status(), StatusCode::OK);
    let up_json = read_json(auth_upload).await;
    assert_eq!(up_json["release"]["version"], "1.0.1");
    assert_eq!(up_json["release"]["is_active"], true);
    assert_eq!(
        up_json["artifact"]["filename"],
        "pzagent-1.0.1-windows-amd64.exe"
    );

    // 4. 开启鉴权且禁用游客只读时，下载接口依然免登录可下载（便于裸机 curl / Agent 自升级）
    let dl_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/v1/agent-releases/latest/download?os=windows&arch=amd64")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dl_resp.status(), StatusCode::OK);
    assert_eq!(
        dl_resp
            .headers()
            .get("x-agent-version")
            .and_then(|v| v.to_str().ok()),
        Some("1.0.1")
    );
    let dl_bytes = dl_resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&dl_bytes[..], win_payload);

    // 5. 注册一台旧版 Windows 机器与一台新版 Windows 机器，检测更新与机器列表聚合字段
    for (code, ver) in [("m-old", "1.0.0"), ("m-new", "1.0.1")] {
        let reg = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/v1/agent/machines/register")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "machine_code": code,
                            "agent_instance_id": format!("inst-{code}"),
                            "agent_version": ver,
                            "hostname": code,
                            "os_type": "Win10",
                            "arch": "x86_64",
                            "advertise_host": "192.168.10.50",
                            "api_port": 19700
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reg.status(), StatusCode::OK);
    }

    let check_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/v1/agent-releases/check-updates")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(check_resp.status(), StatusCode::OK);
    let check_json = read_json(check_resp).await;
    assert_eq!(check_json["active_version"], "1.0.1");
    assert_eq!(check_json["updatable_count"], 1);
    assert_eq!(check_json["updatable_online_count"], 1);

    // 6. 批量编辑支持备注与锁定展示名
    let batch_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/machines/batch-edit")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "machine_codes": ["m-old", "m-missing"],
                        "project_mode": "keep",
                        "project_ids": [],
                        "hci_power_policy": "",
                        "description": "批量备注测试",
                        "hci_name_locked": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(batch_resp.status(), StatusCode::OK);
    let batch_json = read_json(batch_resp).await;
    assert_eq!(batch_json["items"][0]["ok"], true);
    assert_eq!(batch_json["items"][0]["name"], "m-old");
    assert_eq!(batch_json["items"][1]["ok"], false);

    let m_old = bridge_svc.get_machine("m-old").await.unwrap();
    assert_eq!(m_old.description, "批量备注测试");
    assert!(m_old.hci_name_locked);
}
