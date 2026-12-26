use std::sync::Arc;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

use testx::command::{Bus, Deps as CommandDeps};
use testx::config::Config;
use testx::hci::ensure_rustls_provider;
use testx::httpapi::ai_proxy::run_ai_version_watch;
use testx::httpapi::{build_router, Dependencies};
use testx::service::{
    ActionAuditService, AgentReleaseService, AlertService, AnalyticsService, AuthService,
    BridgeService, CredentialService, Dispatcher, FrameworkService, HCIService, LocalReportStorage,
    NotifierService, OpenRunService, RBACService, ReportStorage, SemanticAnalyticsService,
    TemplateService, TokenService,
};
use testx::store::memory::MemoryStore;
use testx::store::postgres::PostgresStore;
use testx::store::Store;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    ensure_rustls_provider();
    let cfg = Config::load_from_env();

    let repo: Arc<dyn Store> = if !cfg.database_url.is_empty() {
        match PostgresStore::connect_with_pool_size(
            &cfg.database_url,
            &cfg.shard_dir,
            cfg.db_max_connections,
        )
        .await
        {
            Ok(pg) => {
                info!(
                    db_max_connections = cfg.db_max_connections,
                    "已连接 PostgreSQL 存储并完成数据库迁移"
                );
                Arc::new(pg)
            }
            Err(err) => {
                error!(error = %err, "初始化 PostgreSQL 存储失败");
                std::process::exit(1);
            }
        }
    } else {
        info!("未配置 TESTX_DATABASE_URL，使用内存仓储启动（适合本地联调与验证）");
        Arc::new(MemoryStore::new())
    };

    let token_svc = Arc::new(TokenService::new(Arc::clone(&repo)));
    let framework_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    match framework_svc.ensure_default_frameworks().await {
        Ok(seeded) if seeded > 0 => {
            info!(
                count = seeded,
                "已初始化默认测试框架（MarkRunner / Pytest）"
            );
        }
        Ok(_) => {}
        Err(err) => {
            warn!(error = %err, "初始化默认测试框架失败");
        }
    }

    let rbac_svc = match RBACService::new(Arc::clone(&repo)).await {
        Ok(s) => Arc::new(s),
        Err(err) => {
            error!(error = %err, "初始化 Casbin RBAC 权限引擎失败");
            std::process::exit(1);
        }
    };

    let auth_svc = Arc::new(AuthService::new(
        cfg.auth_enabled,
        &cfg.admin_username,
        &cfg.admin_password,
        &cfg.jwt_secret,
    ));
    auth_svc.set_rbac(Arc::clone(&rbac_svc));
    auth_svc.set_guest_read_enabled(cfg.guest_read_enabled);

    let cred_svc = Arc::new(CredentialService::new(Arc::clone(&repo), &cfg.secret_key));
    let notifier_svc = Arc::new(NotifierService::new(
        Arc::clone(&repo),
        &cfg.public_base_url,
    ));
    let alert_svc = Arc::new(AlertService::new(Arc::clone(&repo)));
    let agent_release_svc = Arc::new(AgentReleaseService::new(
        Arc::clone(&repo),
        &cfg.agent_release_dir,
        &cfg.public_base_url,
    ));
    let hci_svc = Arc::new(HCIService::new(
        Arc::clone(&repo),
        &cfg.secret_key,
        Some(Arc::clone(&alert_svc)),
        cfg.hci_orchestrator_interval,
    ));
    let report_storage = Arc::new(LocalReportStorage::new(
        &cfg.report_dir,
        &cfg.shard_dir,
        &cfg.public_base_url,
    ));

    let open_run_svc = Arc::new(OpenRunService::new(
        Arc::clone(&repo),
        Arc::clone(&token_svc),
    ));
    open_run_svc.set_notifier(Arc::clone(&notifier_svc));
    open_run_svc.set_report_storage(Arc::clone(&report_storage) as Arc<dyn ReportStorage>);

    let bridge_svc = Arc::new(BridgeService::new(
        Arc::clone(&repo),
        Arc::clone(&token_svc),
    ));
    bridge_svc.set_credentials(Arc::clone(&cred_svc));
    bridge_svc.set_notifier(Arc::clone(&notifier_svc));

    let dispatcher = Arc::new(Dispatcher::new(
        Arc::clone(&repo),
        Arc::clone(&token_svc),
        &cfg.open_api_base_url,
        cfg.heartbeat_timeout,
    ));
    dispatcher.set_credentials(Arc::clone(&cred_svc));
    dispatcher.set_notifier(Arc::clone(&notifier_svc));

    bridge_svc.set_dispatcher(Arc::clone(&dispatcher));
    open_run_svc.set_dispatcher(Arc::clone(&dispatcher));
    if cfg.hci_enabled {
        let orch_for_disp = hci_svc.orchestrator();
        dispatcher.set_hci_wake(move || orch_for_disp.notify());
        dispatcher.set_hci_clone(hci_svc.clone_service());
        let orch_for_bridge = hci_svc.orchestrator();
        bridge_svc.set_hci_wake(move || orch_for_bridge.notify());
        bridge_svc.set_hci_clone(hci_svc.clone_service());
        open_run_svc.set_hci_clone(hci_svc.clone_service());
        hci_svc
            .orchestrator()
            .set_dispatch_wake(dispatcher.wake_handle());
    }

    let template_svc = Arc::new(TemplateService::new(
        Arc::clone(&repo),
        Arc::clone(&bridge_svc),
    ));
    let analytics_svc = Arc::new(AnalyticsService::new(Arc::clone(&repo)));
    let semantic_analytics_svc = Arc::new(SemanticAnalyticsService::new(Arc::clone(&repo)));

    let cmd_bus = match Bus::new_registry(CommandDeps {
        frameworks: Some(Arc::clone(&framework_svc)),
        bridge: Some(Arc::clone(&bridge_svc)),
        templates: Some(Arc::clone(&template_svc)),
        analytics: Some(Arc::clone(&analytics_svc)),
        semantic_analytics: Some(Arc::clone(&semantic_analytics_svc)),
        rbac: Some(Arc::clone(&rbac_svc)),
        hci: Some(Arc::clone(&hci_svc)),
        credentials: Some(Arc::clone(&cred_svc)),
        http_client: None,
        ai_service_url: cfg.ai_service_url.clone(),
        ai_internal_token: cfg.ai_internal_token.clone(),
    }) {
        Ok(b) => Arc::new(b),
        Err(err) => {
            error!(error = %err, "初始化统一命令总线失败");
            std::process::exit(1);
        }
    };
    let action_audit_svc = Arc::new(ActionAuditService::new(
        Arc::clone(&repo),
        Arc::clone(&cmd_bus),
    ));
    info!(commands = cmd_bus.all().len(), "已注册统一业务命令总线");

    let cancel = CancellationToken::new();
    tokio::spawn(Arc::clone(&dispatcher).run(cancel.clone()));
    tokio::spawn(Arc::clone(&template_svc).run_cron_loop(cancel.clone()));
    tokio::spawn(
        Arc::clone(&report_storage).run_ttl_cleaner(cancel.clone(), cfg.artifact_ttl_days),
    );
    if cfg.log_ttl_days > 0 {
        let log_repo = Arc::clone(&repo);
        let log_cancel = cancel.clone();
        let log_ttl_days = cfg.log_ttl_days;
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(std::time::Duration::from_secs(3600));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = log_cancel.cancelled() => return,
                    _ = ticker.tick() => {
                        let cutoff = chrono::Utc::now() - chrono::Duration::days(log_ttl_days as i64);
                        match log_repo.prune_expired_log_batches(cutoff).await {
                            Ok(deleted) if deleted > 0 => {
                                info!(deleted, log_ttl_days, "已按 TTL 分批清理过期执行日志批次");
                            }
                            Ok(_) => {}
                            Err(err) => {
                                warn!(error = %err, log_ttl_days, "清理过期执行日志批次失败");
                            }
                        }
                    }
                }
            }
        });
    }
    if cfg.hci_enabled {
        // 启动前执行一次持久化断点恢复：续跑进程重启中断的克隆/删除/改配单，释放卡死源模板锁并清扫孤儿虚拟机
        let clone_svc = hci_svc.clone_service();
        let _ = clone_svc.recover_interrupted_operations().await;

        let orch = hci_svc.orchestrator();
        let orch_cancel = cancel.clone();
        tokio::spawn(async move {
            orch.run(orch_cancel).await;
        });
    }
    // 独立的 AI 排障克隆机到期强制销毁看门狗（30s 周期，不依赖集群巡检间隔，防止 AI 忘记释放）
    {
        let clone_svc = hci_svc.clone_service();
        let reap_cancel = cancel.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(std::time::Duration::from_secs(30));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = reap_cancel.cancelled() => return,
                    _ = ticker.tick() => {
                        let _ = clone_svc.reap_expired_ai_diagnostic_clones().await;
                    }
                }
            }
        });
    }

    if !cfg.ai_service_url.is_empty() {
        tokio::spawn(run_ai_version_watch(
            cfg.ai_service_url.clone(),
            cancel.clone(),
        ));
    }

    let app = build_router(Dependencies {
        frameworks: Some(framework_svc),
        bridge: Some(bridge_svc),
        open_runs: Some(open_run_svc),
        tokens: Some(token_svc),
        auth: Some(auth_svc),
        rbac: Some(rbac_svc),
        credentials: Some(cred_svc),
        notifier: Some(notifier_svc),
        templates: Some(template_svc),
        analytics: Some(analytics_svc),
        semantic_analytics: Some(semantic_analytics_svc),
        hci: Some(hci_svc),
        alerts: Some(alert_svc),
        agent_releases: Some(agent_release_svc),
        commands: Some(cmd_bus),
        action_audits: Some(action_audit_svc),
        reports: Some(report_storage as Arc<dyn ReportStorage>),
        ai_service_url: cfg.ai_service_url.clone(),
        ai_internal_token: cfg.ai_internal_token.clone(),
        web_dist_dir: cfg.web_dist_dir.clone(),
    })
    .await;

    let bind_addr = normalize_bind_addr(&cfg.server_addr);
    let listener = match TcpListener::bind(&bind_addr).await {
        Ok(l) => l,
        Err(err) => {
            error!(addr = %bind_addr, error = %err, "绑定监听端口失败");
            std::process::exit(1);
        }
    };

    let display_base = if cfg.server_addr.starts_with(':') {
        format!("http://127.0.0.1{}", cfg.server_addr)
    } else {
        format!("http://{}", cfg.server_addr)
    };
    info!(
        addr = %cfg.server_addr,
        open_api_base_url = %cfg.open_api_base_url,
        public_base_url = %cfg.public_base_url,
        auth_enabled = cfg.auth_enabled,
        db_max_connections = cfg.db_max_connections,
        heartbeat_timeout_secs = cfg.heartbeat_timeout.as_secs(),
        report_dir = %cfg.report_dir,
        artifact_ttl_days = cfg.artifact_ttl_days,
        log_ttl_days = cfg.log_ttl_days,
        web_ui = %format!("{display_base}/"),
        docs = %format!("{display_base}/docs"),
        "TestX NG 执行内核已启动"
    );

    let shutdown_cancel = cancel.clone();
    let serve_result = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            info!("收到停止信号，正在优雅关闭 TestX NG");
            shutdown_cancel.cancel();
        })
        .await;

    if let Err(err) = serve_result {
        error!(error = %err, "HTTP 服务异常退出");
        std::process::exit(1);
    }
}

fn normalize_bind_addr(addr: &str) -> String {
    let trimmed = addr.trim();
    if trimmed.starts_with(':') {
        format!("0.0.0.0{trimmed}")
    } else if trimmed.is_empty() {
        "0.0.0.0:8080".to_string()
    } else {
        trimmed.to_string()
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut sig) = signal(SignalKind::terminate()) {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}
