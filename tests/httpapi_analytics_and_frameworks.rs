mod common;

use chrono::Utc;
use reqwest::Method;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tempfile::tempdir;

use testx::domain;
use testx::httpapi::{build_router, Dependencies};
use testx::service::{
    resolve_execution_commands, AnalyticsService, BridgeService, CreateTaskInput, FinishInput,
    FrameworkService, LocalReportStorage, OpenRunService, ReportStorage, TokenService,
};
use testx::store::memory::MemoryStore;
use testx::store::Store;

#[tokio::test]
async fn test_failure_triage_and_analytics_overview() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let open_runs = Arc::new(OpenRunService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let analytics = Arc::new(AnalyticsService::new(Arc::clone(&repo)));

    fw_svc
        .register(domain::Framework {
            name: "pytest".to_string(),
            display_name: "Pytest".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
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
            name: "triage-proj".to_string(),
            framework_name: "pytest".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    // 运行 1：test_stable 通过，test_flaky 通过
    let t1 = bridge
        .create_task(CreateTaskInput {
            name: "run-1".to_string(),
            project_id: proj.id.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    let tok1 = domain::RunToken {
        task_id: t1.id.clone(),
        role: "standalone".to_string(),
        ..Default::default()
    };
    open_runs
        .batch_upsert_cases(
            &tok1,
            "",
            vec![
                domain::CaseResult {
                    case_key: "tests/test_app.py::test_stable".to_string(),
                    display_name: "test_stable".to_string(),
                    status: "passed".to_string(),
                    ..Default::default()
                },
                domain::CaseResult {
                    case_key: "tests/test_app.py::test_flaky".to_string(),
                    display_name: "test_flaky".to_string(),
                    status: "passed".to_string(),
                    ..Default::default()
                },
            ],
        )
        .await
        .unwrap();
    open_runs
        .finish_run(
            &tok1,
            FinishInput {
                status: "completed".to_string(),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    // 运行 2：test_stable 通过，test_flaky 失败
    let t2 = bridge
        .create_task(CreateTaskInput {
            name: "run-2".to_string(),
            project_id: proj.id.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    let tok2 = domain::RunToken {
        task_id: t2.id.clone(),
        role: "standalone".to_string(),
        ..Default::default()
    };
    let now = Utc::now();
    open_runs
        .batch_upsert_cases(
            &tok2,
            "",
            vec![
                domain::CaseResult {
                    case_key: "tests/test_app.py::test_stable".to_string(),
                    display_name: "test_stable".to_string(),
                    status: "passed".to_string(),
                    completed_at: Some(now),
                    ..Default::default()
                },
                domain::CaseResult {
                    case_key: "tests/test_app.py::test_flaky".to_string(),
                    display_name: "test_flaky".to_string(),
                    status: "failed".to_string(),
                    completed_at: Some(now),
                    ..Default::default()
                },
            ],
        )
        .await
        .unwrap();
    open_runs
        .finish_run(
            &tok2,
            FinishInput {
                status: "completed".to_string(),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    let router = build_router(Dependencies {
        frameworks: Some(fw_svc),
        bridge: Some(bridge),
        open_runs: Some(open_runs),
        tokens: Some(tokens),
        analytics: Some(analytics),
        ..Default::default()
    })
    .await;
    let ts = common::TestServer::spawn(router).await;

    // 验证纯通过率驱动下 t2（2 过 1 败）保持 completed 且不被标为 result="failed"，同时摘要携带通过率
    let t2_after = repo.get_task(&t2.id).await.unwrap();
    assert_eq!(t2_after.status, "completed");
    assert_eq!(t2_after.result, "completed");
    assert!(t2_after.summary.contains("50.0%"));

    // 1. 验证总览统计（纯用例通过率驱动：共 4 条用例通过 3 条 = 75.0%，同时待处理失败仍为 1）
    let resp = ts
        .req(Method::GET, "/api/v1/analytics/overview?days=7", None, None)
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let ov: domain::AnalyticsOverview = resp.json().await.unwrap();
    assert_eq!(ov.total_tasks, 2);
    assert_eq!(ov.completed_tasks, 2);
    assert_eq!(ov.passed_tasks, 2);
    assert_eq!(ov.failed_tasks, 0);
    assert_eq!(ov.total_cases, 4);
    assert_eq!(ov.passed_cases, 3);
    assert_eq!(ov.failed_cases, 1);
    assert_eq!(ov.skipped_cases, 0);
    assert_eq!(ov.pending_failures, 1);
    assert!((ov.case_pass_rate - 75.0).abs() < 0.01);
    assert!((ov.task_pass_rate - 75.0).abs() < 0.01);
    let today_pt = ov
        .daily_trends
        .iter()
        .find(|p| p.case_total > 0)
        .expect("today trend point");
    assert_eq!(today_pt.case_passed, 3);
    assert_eq!(today_pt.case_failed, 1);
    assert!((today_pt.case_pass_rate - 75.0).abs() < 0.01);
    assert!((today_pt.pass_rate - 75.0).abs() < 0.01);
    assert_eq!(ov.framework_breakdown.len(), 1);
    assert!((ov.framework_breakdown[0].case_pass_rate - 75.0).abs() < 0.01);
    assert_eq!(ov.flaky_cases.len(), 1);
    assert_eq!(ov.flaky_cases[0].case_key, "tests/test_app.py::test_flaky");

    // 2. 验证失败任务列表仅返回 t2（待处理）
    let resp = ts
        .req(
            Method::GET,
            "/api/v1/failure-analyses?status=pending",
            None,
            None,
        )
        .await;
    assert_eq!(resp.status().as_u16(), 200);
    let list_body: Value = resp.json().await.unwrap();
    let items = list_body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["task"]["id"], json!(t2.id));

    // 3. 归因解决 t2 后，待处理失败数自动归零
    let put_resp = ts
        .req(
            Method::PUT,
            &format!("/api/v1/tasks/{}/failure-analysis", t2.id),
            None,
            Some(&json!({
                "status": "resolved",
                "category": "flaky",
                "owner": "alice",
                "root_cause": "等待元素超时",
                "resolution": "已改为显式等待",
                "issue_url": "https://jira.internal/QA-42"
            })),
        )
        .await;
    assert_eq!(put_resp.status().as_u16(), 200);

    let resp = ts
        .req(Method::GET, "/api/v1/analytics/overview?days=7", None, None)
        .await;
    let ov_after: domain::AnalyticsOverview = resp.json().await.unwrap();
    assert_eq!(ov_after.pending_failures, 0);

    // 4. OpenAPI / Scalar / Healthz 完整性校验（含 `{id}` 权限路径别名）
    let health = ts.req(Method::GET, "/healthz", None, None).await;
    assert_eq!(health.status().as_u16(), 200);

    let oapi_json = ts.req(Method::GET, "/openapi.json", None, None).await;
    assert_eq!(oapi_json.status().as_u16(), 200);
    let spec: Value = oapi_json.json().await.unwrap();
    assert!(
        spec["paths"]
            .get("/api/v1/tasks/{id}/failure-analysis")
            .is_some(),
        "OpenAPI must expose /api/v1/tasks/{{id}}/failure-analysis for frontend RBAC compatibility"
    );

    let oapi_yaml = ts.req(Method::GET, "/openapi.yaml", None, None).await;
    assert_eq!(oapi_yaml.status().as_u16(), 200);
    assert!(oapi_yaml
        .text()
        .await
        .unwrap()
        .contains("/api/v1/tasks/{id}/failure-analysis"));

    let docs = ts.req(Method::GET, "/docs", None, None).await;
    assert_eq!(docs.status().as_u16(), 200);
}

#[tokio::test]
async fn test_framework_params_stage_env_teardown_and_extensible_report() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let report_dir = tempdir().unwrap();
    let shard_dir = tempdir().unwrap();
    let reports: Arc<dyn ReportStorage> = Arc::new(LocalReportStorage::new(
        report_dir.path().to_string_lossy().as_ref(),
        shard_dir.path().to_string_lossy().as_ref(),
        "http://testx.local",
    ));
    let open_runs = Arc::new(OpenRunService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    open_runs.set_report_storage(Arc::clone(&reports));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));

    let router = build_router(Dependencies {
        frameworks: Some(Arc::clone(&fw_svc)),
        bridge: Some(Arc::clone(&bridge)),
        open_runs: Some(Arc::clone(&open_runs)),
        tokens: Some(Arc::clone(&tokens)),
        reports: Some(Arc::clone(&reports)),
        ..Default::default()
    })
    .await;
    let ts = common::TestServer::spawn(router).await;

    // 1. 注册带全局 env、各阶段独立 env、任务级 setup/teardown 与初始参数的 markrunner 框架
    let create_fw_body = json!({
        "name": "markrunner",
        "display_name": "MarkRunner (Allure)",
        "is_active": true,
        "capabilities": {
            "case_results": true,
            "case_retry": true,
            "case_queue_distributed": true,
            "shard_artifacts": true,
            "report_link": true
        },
        "execution_spec": {
            "env": {"GLOBAL_KEY": "from-global", "OVERRIDE_KEY": "global-val"},
            "setup": {"default": "echo setup", "env": {"STAGE_NAME": "setup", "OVERRIDE_KEY": "setup-val"}},
            "teardown": {"default": "echo teardown-{{params.env_name}}", "env": {"STAGE_NAME": "teardown", "TARGET_ENV": "{{params.env_name}}"}},
            "commands": {
                "collect": {"default": "markrunner run --testx-collect", "env": {"STAGE_NAME": "collect"}},
                "run": {"default": "markrunner run --testx-allure-shard", "env": {"STAGE_NAME": "run", "TESTX_ENABLE_SHARDS": "1"}},
                "aggregate": {"default": "pytest-testx-aggregate-allure", "env": {"TESTX_REPORT_BACKEND": "both", "TESTX_REPORT_TYPE": "allure"}}
            }
        },
        "params": [
            {"key": "env_name", "label": "环境", "field_type": "string", "default_value": "staging", "sort_order": 1}
        ]
    });
    let resp = ts
        .req(
            Method::POST,
            "/api/v1/frameworks",
            None,
            Some(&create_fw_body),
        )
        .await;
    assert_eq!(resp.status().as_u16(), 201);

    // 2. 框架参数独立 CRUD（新增 / 更新 / 删除）
    let add_resp = ts
        .req(
            Method::POST,
            "/api/v1/frameworks/markrunner/params",
            None,
            Some(&json!({
                "key": "tags",
                "label": "用例标签",
                "field_type": "string",
                "required": false,
                "default_value": "smoke",
                "sort_order": 2
            })),
        )
        .await;
    assert_eq!(add_resp.status().as_u16(), 201);

    let upd_resp = ts
        .req(
            Method::PUT,
            "/api/v1/frameworks/markrunner/params/tags",
            None,
            Some(&json!({
                "key": "tags",
                "label": "业务标签",
                "field_type": "multi_select",
                "options": ["smoke", "regression"],
                "default_value": ["smoke"],
                "sort_order": 2
            })),
        )
        .await;
    assert_eq!(upd_resp.status().as_u16(), 200);
    let fw_after_update: domain::Framework = upd_resp.json().await.unwrap();
    assert_eq!(fw_after_update.params.len(), 2);
    assert_eq!(fw_after_update.params[1].label, "业务标签");
    assert_eq!(fw_after_update.params[1].field_type, "multi_select");

    // 3. 校验分阶段环境变量解析与任务级 teardown 模板渲染
    let proj = domain::Project {
        id: "p-1".to_string(),
        name: "demo".to_string(),
        framework_name: "markrunner".to_string(),
        ..Default::default()
    };
    let resolved = resolve_execution_commands(
        &fw_after_update,
        &proj,
        "run",
        "Linux",
        &common::btree_from_json(json!({"env_name": "prod"})),
        &[],
        "main",
    )
    .unwrap();
    assert_eq!(resolved.teardown_command, "echo teardown-prod");
    assert_eq!(
        resolved.env.get("GLOBAL_KEY").map(String::as_str),
        Some("from-global")
    );
    assert_eq!(
        resolved.setup_env.get("OVERRIDE_KEY").map(String::as_str),
        Some("setup-val")
    );
    assert_eq!(
        resolved.collect_env.get("STAGE_NAME").map(String::as_str),
        Some("collect")
    );
    assert_eq!(
        resolved
            .run_env
            .get("TESTX_ENABLE_SHARDS")
            .map(String::as_str),
        Some("1")
    );
    assert_eq!(
        resolved.teardown_env.get("TARGET_ENV").map(String::as_str),
        Some("prod")
    );

    let resolved_agg = resolve_execution_commands(
        &fw_after_update,
        &proj,
        "aggregate",
        "Linux",
        &std::collections::BTreeMap::new(),
        &[],
        "main",
    )
    .unwrap();
    assert_eq!(
        resolved_agg
            .run_env
            .get("TESTX_REPORT_BACKEND")
            .map(String::as_str),
        Some("both")
    );

    // 删除刚加的 tags 参数
    let del_resp = ts
        .req(
            Method::DELETE,
            "/api/v1/frameworks/markrunner/params/tags",
            None,
            None,
        )
        .await;
    assert_eq!(del_resp.status().as_u16(), 200);

    // 4. 验证托管报告多类型扩展（report_type=playwright + 自定义 entry）
    let created_proj = bridge
        .create_project(domain::Project {
            name: "report-proj".to_string(),
            framework_name: "markrunner".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();
    let task = bridge
        .create_task(CreateTaskInput {
            name: "report-task".to_string(),
            project_id: created_proj.id.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    let (raw_tok, _) = tokens
        .issue(
            &task.id,
            "alloc-agg",
            "m-1",
            "aggregator",
            Duration::from_secs(3600),
        )
        .await
        .unwrap();

    let zip_bytes = common::build_test_zip(&[(
        "custom-report.html",
        "<html><body>Playwright Custom Report</body></html>",
    )]);
    let up_resp = ts
        .client
        .post(format!(
            "{}/api/v1/open/runs/{}/report?report_type=playwright&entry=custom-report.html",
            ts.base_url, task.id
        ))
        .header("Authorization", format!("Bearer {raw_tok}"))
        .body(zip_bytes)
        .send()
        .await
        .unwrap();
    assert_eq!(up_resp.status().as_u16(), 201);
    let up_out: Value = up_resp.json().await.unwrap();
    assert_eq!(up_out["ok"], json!(true));
    assert_eq!(up_out["report_type"], json!("playwright"));
    assert_eq!(up_out["entry_file"], json!("custom-report.html"));
    assert!(up_out["result_url"]
        .as_str()
        .unwrap_or_default()
        .ends_with("/custom-report.html"));

    let meta_path: PathBuf = report_dir.path().join(&task.id).join(".testx-report.json");
    assert!(
        meta_path.is_file(),
        "expected .testx-report.json metadata file"
    );
}
