mod common;

use axum::extract::ws::{Message as AxumWsMsg, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use reqwest::Method;
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as TungMsg;

use testx::httpapi::{build_router, Dependencies};
use testx::service::{
    AlertService, AuthService, BridgeService, CreateConsoleResult, CreateUserInput,
    FrameworkService, HCIService, RBACService, TokenService,
};
use testx::store::memory::MemoryStore;
use testx::store::Store;

#[tokio::test]
async fn test_non_hci_machine_agent_rfb_console_proxy_and_protocol_readonly() {
    let expected_token = "agent-rfb-secret-token-e2e";
    let received_c2s_types: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let received_ref = Arc::clone(&received_c2s_types);

    // 1. 启动模拟的目标机 PZAgent RFB WebSocket 服务端
    let mock_agent_app = Router::new().route(
        "/api/v1/agent/console/ws",
        get(move |ws: WebSocketUpgrade, headers: HeaderMap| {
            let log = Arc::clone(&received_ref);
            async move {
                let tok = headers
                    .get("x-pzagent-console-token")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                if tok != expected_token {
                    return (StatusCode::UNAUTHORIZED, "bad console token").into_response();
                }
                ws.protocols(["binary"])
                    .on_upgrade(move |mut sock| async move {
                        // RFB 3.8 握手
                        let _ = sock
                            .send(AxumWsMsg::Binary(b"RFB 003.008\n".to_vec().into()))
                            .await;
                        let _ = sock.recv().await; // client version
                        let _ = sock.send(AxumWsMsg::Binary(vec![1u8, 1u8].into())).await;
                        let _ = sock.recv().await; // select none
                        let _ = sock
                            .send(AxumWsMsg::Binary(vec![0u8, 0, 0, 0].into()))
                            .await;
                        let _ = sock.recv().await; // ClientInit
                                                   // ServerInit (128x64)
                        let mut init = vec![
                            0, 128, 0, 64, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0,
                        ];
                        init.extend_from_slice(&4u32.to_be_bytes());
                        init.extend_from_slice(b"mock");
                        let _ = sock.send(AxumWsMsg::Binary(init.into())).await;

                        while let Some(Ok(msg)) = sock.recv().await {
                            if let AxumWsMsg::Binary(data) = msg {
                                if !data.is_empty() {
                                    let msg_type = data[0];
                                    log.lock().unwrap().push(msg_type);
                                    if msg_type == 3 {
                                        // 回传极简 FramebufferUpdate（0 rects 标记确认收到）
                                        let _ = sock
                                            .send(AxumWsMsg::Binary(vec![0u8, 0, 0, 0].into()))
                                            .await;
                                    }
                                }
                            }
                        }
                    })
            }
        }),
    );

    let agent_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let agent_addr = agent_listener.local_addr().unwrap();
    let agent_task = tokio::spawn(async move {
        axum::serve(agent_listener, mock_agent_app).await.unwrap();
    });

    // 2. 启动 TestX 后端
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fws = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let _ = fws.ensure_default_frameworks().await;
    let rbac_svc = Arc::new(RBACService::new(Arc::clone(&repo)).await.unwrap());
    let auth_svc = Arc::new(AuthService::new(true, "admin", "admin123", "jwt-secret"));
    auth_svc.set_rbac(Arc::clone(&rbac_svc));
    let alerts = Arc::new(AlertService::new(Arc::clone(&repo)));
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        "aes-secret-key",
        Some(Arc::clone(&alerts)),
        Duration::from_secs(10),
    ));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));

    let router = build_router(Dependencies {
        frameworks: Some(fws),
        bridge: Some(Arc::clone(&bridge)),
        tokens: Some(tokens),
        auth: Some(auth_svc),
        rbac: Some(Arc::clone(&rbac_svc)),
        hci: Some(hci_svc),
        alerts: Some(alerts),
        ..Default::default()
    })
    .await;
    let ts = common::TestServer::spawn(router).await;

    let roles = rbac_svc.list_roles().await.unwrap();
    let tester_role_id = roles
        .iter()
        .find(|r| r.code == "tester")
        .expect("tester role")
        .id
        .clone();
    rbac_svc
        .create_user(CreateUserInput {
            username: "qa_rfb".to_string(),
            display_name: "QA RFB".to_string(),
            password: "qa123456".to_string(),
            is_active: true,
            role_ids: vec![tester_role_id],
            ..Default::default()
        })
        .await
        .unwrap();
    let tester_token = ts.login("qa_rfb", "qa123456").await;

    // 3. 注册一台未绑定任何超融合集群的物理机（上报 rfb_available + console_token）
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/agent/machines/register",
            None,
            Some(&json!({
                "machine_code": "ng-phys-rfb-01",
                "protocol_version": 3,
                "agent_instance_id": "inst-rfb-1",
                "agent_version": "1.2.0",
                "hostname": "baremetal-win7-01",
                "os_type": "Win7",
                "arch": "amd64",
                "advertise_host": "127.0.0.1",
                "api_port": agent_addr.port(),
                "mac_address": "aa:bb:cc:dd:ee:01",
                "mac_addresses": ["aa:bb:cc:dd:ee:01"],
                "rfb_available": true,
                "console_token": expected_token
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
                "machine_code": "ng-phys-rfb-01",
                "protocol_version": 3,
                "agent_instance_id": "inst-rfb-1",
                "agent_sync_version": 1,
                "execution_status": "idle",
                "screen_available": true,
                "hostname": "baremetal-win7-01",
                "advertise_host": "127.0.0.1",
                "api_port": agent_addr.port(),
                "rfb_available": true,
                "console_token": expected_token,
                "timestamp": Utc::now().to_rfc3339()
            })),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);

    // 4. 校验机器详情对外显示 agent_rfb_available=true，且严禁泄露 console_token
    let resp = ts
        .req(
            Method::GET,
            "/api/v1/machines/ng-phys-rfb-01",
            Some(&tester_token),
            None,
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let raw_machine = resp.text().await.unwrap();
    assert!(
        raw_machine.contains(r#""agent_rfb_available":true"#),
        "body={raw_machine}"
    );
    assert!(
        !raw_machine.contains(expected_token),
        "console_token 不得泄露到 API 响应"
    );

    // 5. 未绑定超融合的机器直接申请远程控制台（默认以只读模式打开）
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/machines/ng-phys-rfb-01/console",
            Some(&tester_token),
            Some(&json!({"read_only": true})),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let console: CreateConsoleResult = resp.json().await.unwrap();
    assert_eq!(console.status, "ready");
    assert_eq!(console.console_type, "agent_rfb");
    assert_eq!(console.channel, "agent");
    assert_eq!(console.available_channels, vec!["agent".to_string()]);
    assert!(console.read_only);
    assert!(console.proxy_url.ends_with("/ws"));

    // 6. 模拟浏览器 noVNC 连接同源 WS 代理（自动向 Agent 注入 console_token）
    let ws_url = format!(
        "{}{}",
        ts.base_url.replacen("http://", "ws://", 1),
        console.proxy_url
    );
    let (mut client_ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();

    // 完成 RFB 3.8 握手
    let ver = client_ws.next().await.unwrap().unwrap();
    assert_eq!(ver.into_data().as_ref(), b"RFB 003.008\n");
    client_ws
        .send(TungMsg::Binary(b"RFB 003.008\n".to_vec().into()))
        .await
        .unwrap();
    let _sec = client_ws.next().await.unwrap().unwrap();
    client_ws
        .send(TungMsg::Binary(vec![1u8].into()))
        .await
        .unwrap();
    let _sec_ok = client_ws.next().await.unwrap().unwrap();
    client_ws
        .send(TungMsg::Binary(vec![1u8].into()))
        .await
        .unwrap();
    let server_init = client_ws.next().await.unwrap().unwrap().into_data();
    assert_eq!(u16::from_be_bytes([server_init[0], server_init[1]]), 128);

    // 7. 只读模式下发送 FBUR + KeyEvent + PointerEvent -> 仅 FBUR (3) 应到达 Agent
    client_ws
        .send(TungMsg::Binary(
            vec![3, 0, 0, 0, 0, 0, 0, 128, 0, 64].into(),
        ))
        .await
        .unwrap();
    let fbu_ack = client_ws.next().await.unwrap().unwrap();
    assert_eq!(fbu_ack.into_data().as_ref(), &[0u8, 0, 0, 0]);

    client_ws
        .send(TungMsg::Binary(vec![4, 1, 0, 0, 0, 0, 0, b'x'].into()))
        .await
        .unwrap();
    client_ws
        .send(TungMsg::Binary(vec![5, 1, 0, 10, 0, 20].into()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    {
        let log = received_c2s_types.lock().unwrap();
        assert_eq!(
            *log,
            vec![3],
            "观摩只读模式下不得向目标机透传 KeyEvent(4) 或 PointerEvent(5)"
        );
    }

    // 8. 通过心跳动态切回交互控制模式 (read_only=false)，再发送键鼠应被正常透传
    let resp = ts
        .req(
            Method::POST,
            &format!(
                "/api/v1/machines/ng-phys-rfb-01/console/{}/heartbeat",
                console.session_id
            ),
            Some(&tester_token),
            Some(&json!({"read_only": false})),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);

    client_ws
        .send(TungMsg::Binary(vec![4, 1, 0, 0, 0, 0, 0, b'y'].into()))
        .await
        .unwrap();
    client_ws
        .send(TungMsg::Binary(vec![5, 1, 0, 30, 0, 40].into()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    {
        let log = received_c2s_types.lock().unwrap();
        assert_eq!(
            *log,
            vec![3, 4, 5],
            "切换交互模式后键鼠事件应正常透传给目标机"
        );
    }

    let _ = client_ws.close(None).await;
    agent_task.abort();
}
