mod common;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use chrono::{Duration as ChronoDuration, Utc};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use testx::domain;
use testx::service::{
    build_bridge_execution_payload, resolve_execution_commands,
    resolve_execution_commands_with_extra, BridgeService, CreateTaskInput, Dispatcher, FinishInput,
    FrameworkService, LifecycleInput, OpenRunService, TemplateService, TokenService,
};
use testx::store::memory::MemoryStore;
use testx::store::Store;

#[tokio::test]
async fn test_cli_param_assembly_clear_on_retry_and_default_seeds() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let tpl_svc = Arc::new(TemplateService::new(Arc::clone(&repo), Arc::clone(&bridge)));

    // 1. 首次启动自动初始化 markrunner 与 pytest，重复调用幂等不覆盖
    let seeded = fw_svc
        .ensure_default_frameworks()
        .await
        .expect("ensure_default_frameworks");
    assert_eq!(seeded, 2);
    let seeded_again = fw_svc
        .ensure_default_frameworks()
        .await
        .expect("ensure_default_frameworks second");
    assert_eq!(seeded_again, 0);

    let mr = fw_svc.get("markrunner").await.expect("get markrunner");

    // 2. 验证按适用阶段（collect vs run）与排序拼装 CLI 参数 + OS 安全转义 + extra_cli_args
    let proj = bridge
        .create_project(domain::Project {
            name: "cli-demo".to_string(),
            framework_name: mr.name.clone(),
            support_distributed: true,
            ..Default::default()
        })
        .await
        .expect("create_project");

    let params = common::btree_from_json(json!({
        "-k": "smoke and not slow",
        "-p": "tests/order",
        "--reruns": 2,
        "--job-start": "echo hello world",
        "--force-backfill": true
    }));

    let win_cmds = resolve_execution_commands_with_extra(
        &mr,
        &proj,
        "run",
        "Windows",
        &params,
        &[],
        "main",
        "--tb=short",
    )
    .expect("resolve win cmds");
    assert!(
        win_cmds
            .collect_command
            .contains(r#"-k "smoke and not slow" -p tests/order"#),
        "unexpected win collect: {}",
        win_cmds.collect_command
    );
    assert!(
        !win_cmds.collect_command.contains("--reruns")
            && !win_cmds.collect_command.contains("--tb=short"),
        "collect command should not contain run-only flags: {}",
        win_cmds.collect_command
    );
    for token in [
        r#"-k "smoke and not slow""#,
        "-p tests/order",
        "--reruns 2",
        r#"--job-start "echo hello world""#,
        "--force-backfill",
        "--tb=short",
    ] {
        assert!(
            win_cmds.run_command.contains(token),
            "missing {token} in win run command: {}",
            win_cmds.run_command
        );
    }
    assert!(
        !win_cmds
            .run_env
            .get("TESTX_CLI_ARGS")
            .map(String::as_str)
            .unwrap_or_default()
            .is_empty()
            && !win_cmds
                .collect_env
                .get("TESTX_CLI_ARGS")
                .map(String::as_str)
                .unwrap_or_default()
                .is_empty()
    );

    // Linux 单引号安全转义
    let linux_cmds = resolve_execution_commands_with_extra(
        &mr, &proj, "run", "Ubuntu", &params, &[], "main", "",
    )
    .expect("resolve linux cmds");
    assert!(
        linux_cmds.run_command.contains("-k 'smoke and not slow'"),
        "expected POSIX single-quoted arg on Linux: {}",
        linux_cmds.run_command
    );

    // 单行无占位符命令自动追加 cli_args；多行无占位符命令不盲目追加
    let mut auto_fw = mr.clone();
    auto_fw.execution_spec.commands.run.default = "markrunner run --no-report".to_string();
    let auto_cmds = resolve_execution_commands_with_extra(
        &auto_fw,
        &proj,
        "run",
        "Linux",
        &common::btree_from_json(json!({"-p": "tests/a.py"})),
        &[],
        "main",
        "-x",
    )
    .unwrap();
    assert_eq!(
        auto_cmds.run_command,
        "markrunner run --no-report -p tests/a.py -x"
    );

    let mut ml_fw = mr.clone();
    ml_fw.execution_spec.commands.run.default =
        "echo step1\nmarkrunner run --no-report".to_string();
    let ml_cmds = resolve_execution_commands_with_extra(
        &ml_fw,
        &proj,
        "run",
        "Linux",
        &common::btree_from_json(json!({"-p": "tests/a.py"})),
        &[],
        "main",
        "-x",
    )
    .unwrap();
    assert_eq!(ml_cmds.run_command, "echo step1\nmarkrunner run --no-report");

    // 3. 验证 clear_on_retry 在重跑时自动清空 -k / -p，保留 --reruns / --job-start
    let src_task = bridge
        .create_task(CreateTaskInput {
            name: "原始任务".to_string(),
            project_id: proj.id.clone(),
            params: params.clone(),
            preferred_machine_code: "win-01".to_string(),
            extra_cli_args: "--tb=short".to_string(),
            ..Default::default()
        })
        .await
        .expect("create_task");
    let retry_task = bridge
        .retry_cases(
            &src_task.id,
            &["tests/order/test_a.py::test_1".to_string()],
        )
        .await
        .expect("retry_cases");
    assert!(!retry_task.params.contains_key("-k"));
    assert!(!retry_task.params.contains_key("-p"));
    assert_eq!(retry_task.params.get("--reruns"), Some(&json!(2)));
    assert_eq!(
        retry_task.params.get("--job-start"),
        Some(&json!("echo hello world"))
    );
    assert_eq!(retry_task.preferred_machine_code, "win-01");
    assert_eq!(retry_task.extra_cli_args, "--tb=short");

    // 4. 验证模板 interval / cron 定时计算、覆盖名/描述触发与历史任务查询
    let tpl = tpl_svc
        .create(domain::TaskTemplate {
            name: "每30分钟回归".to_string(),
            description: "默认模板描述".to_string(),
            project_id: proj.id.clone(),
            parallelism: 1,
            preferred_machine_code: "win-01".to_string(),
            target_os_types: vec!["Win10".to_string()],
            require_screen: true,
            params: common::btree_from_json(json!({"-m": "smoke"})),
            extra_cli_args: "-x".to_string(),
            schedule_type: "interval".to_string(),
            interval_minutes: 30,
            cron_enabled: true,
            ..Default::default()
        })
        .await
        .expect("create template");
    assert!(tpl.next_run_at.is_some() && tpl.schedule_type == "interval");

    let triggered = tpl_svc
        .run_template_with_options(&tpl.id, "手动覆盖任务名", "覆盖描述")
        .await
        .expect("run_template_with_options");
    assert_eq!(triggered.name, "手动覆盖任务名");
    assert_eq!(triggered.description, "覆盖描述");
    assert_eq!(triggered.template_id, tpl.id);
    assert_eq!(triggered.params.get("require_screen"), Some(&json!(true)));
    assert_eq!(triggered.extra_cli_args, "-x");

    let history = tpl_svc.list_tasks(&tpl.id).await.expect("list_tasks");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, triggered.id);

    let fired = tpl_svc
        .tick_cron(Utc::now() + ChronoDuration::minutes(31))
        .await;
    assert_eq!(fired, 1);
    let history_after = tpl_svc.list_tasks(&tpl.id).await.unwrap();
    assert_eq!(history_after.len(), 2);
}

#[test]
fn test_resolve_execution_commands_cross_os_and_override() {
    let fw = domain::Framework {
        name: "pytest".to_string(),
        display_name: "Pytest".to_string(),
        capabilities: domain::FrameworkCapabilities {
            case_results: true,
            case_retry: true,
            case_queue_distributed: true,
            ..Default::default()
        },
        execution_spec: domain::ExecutionSpec {
            setup: domain::OSCommandSet {
                windows: r"py -3 -m venv .venv && .venv\Scripts\pip install -r requirements.txt"
                    .to_string(),
                linux: "python3 -m venv .venv && .venv/bin/pip install -r requirements.txt"
                    .to_string(),
                ..Default::default()
            },
            commands: domain::StageCommands {
                collect: domain::OSCommandSet {
                    windows: r".venv\Scripts\pytest --collect-only -p pytest_testx".to_string(),
                    linux: ".venv/bin/pytest --collect-only -p pytest_testx".to_string(),
                    ..Default::default()
                },
                run: domain::OSCommandSet {
                    windows: r".venv\Scripts\pytest -p pytest_testx {{params.extra_args}}"
                        .to_string(),
                    linux: ".venv/bin/pytest -p pytest_testx {{params.extra_args}}".to_string(),
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    };

    let proj = domain::Project {
        name: "demo".to_string(),
        framework_name: "pytest".to_string(),
        support_distributed: true,
        execution_spec_override: domain::ExecutionSpec {
            setup: domain::OSCommandSet {
                linux: "uv sync".to_string(),
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    };

    let win_cmd = resolve_execution_commands(
        &fw,
        &proj,
        "worker",
        "Win11",
        &common::btree_from_json(json!({"extra_args": "-q"})),
        &[],
        "main",
    )
    .expect("win resolve");
    assert_eq!(win_cmd.batch_mode, "agent_loop");
    assert_eq!(
        win_cmd.collect_command,
        r".venv\Scripts\pytest --collect-only -p pytest_testx"
    );
    assert_eq!(
        win_cmd.run_command,
        r".venv\Scripts\pytest -p pytest_testx -q"
    );

    let linux_cmd = resolve_execution_commands(
        &fw,
        &proj,
        "run",
        "Ubuntu",
        &BTreeMap::new(),
        &[],
        "main",
    )
    .expect("linux resolve");
    assert_eq!(linux_cmd.setup_command, "uv sync");
}

#[tokio::test]
async fn test_platform_native_xrun_case_queue_lifecycle() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let bridge_svc = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let open_svc = Arc::new(OpenRunService::new(Arc::clone(&repo), Arc::clone(&tokens)));

    fw_svc
        .register(domain::Framework {
            name: "pytest".to_string(),
            display_name: "Pytest".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
                case_retry: true,
                case_queue_distributed: true,
                ..Default::default()
            },
            execution_spec: domain::ExecutionSpec {
                commands: domain::StageCommands {
                    collect: domain::OSCommandSet {
                        default: "pytest --collect-only".to_string(),
                        ..Default::default()
                    },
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

    let proj = bridge_svc
        .create_project(domain::Project {
            name: "demo-proj".to_string(),
            framework_name: "pytest".to_string(),
            support_distributed: true,
            ..Default::default()
        })
        .await
        .unwrap();

    let task = bridge_svc
        .create_task(CreateTaskInput {
            name: "dist-run".to_string(),
            project_id: proj.id.clone(),
            parallelism: 2,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(task.queue_state, "collecting");

    let (_, w1_tok) = tokens
        .issue(&task.id, "alloc-1", "m-1", "worker", Duration::from_secs(3600))
        .await
        .unwrap();
    let (_, w2_tok) = tokens
        .issue(&task.id, "alloc-2", "m-2", "worker", Duration::from_secs(3600))
        .await
        .unwrap();

    // 1. 收集完成前 Worker 认领应返回 collecting 等待态
    let wait_resp = open_svc.claim_batch(&w2_tok, 2, 60).await.unwrap();
    assert_eq!(wait_resp.state, "collecting");

    // 2. 首机注册 3 条用例并标记 is_final=true
    let reg_resp = open_svc
        .register_cases(
            &w1_tok,
            vec![
                domain::CaseResult {
                    case_key: "test_a.py::test_1".to_string(),
                    ..Default::default()
                },
                domain::CaseResult {
                    case_key: "test_a.py::test_2".to_string(),
                    ..Default::default()
                },
                domain::CaseResult {
                    case_key: "test_a.py::test_3".to_string(),
                    ..Default::default()
                },
            ],
            true,
        )
        .await
        .unwrap();
    assert_eq!(reg_resp.queue_state, "ready");
    assert_eq!(reg_resp.total_cases, 3);

    // 3. 自适应尾部衰减：3 条 / 2 并行 -> 每批最多 2 条，再 1 条
    let b1 = open_svc.claim_batch(&w1_tok, 10, 60).await.unwrap();
    assert_eq!(b1.state, "claimed");
    assert_eq!(b1.cases.len(), 2);

    let b2 = open_svc.claim_batch(&w2_tok, 10, 60).await.unwrap();
    assert_eq!(b2.state, "claimed");
    assert_eq!(b2.cases.len(), 1);

    // 4. worker 2 归还，worker 1 接盘且 attempt=2
    let rel = open_svc
        .release_batch(&w2_tok, &b2.batch_id, true)
        .await
        .unwrap();
    assert_eq!(rel.requeued_cases, 1);

    let b3 = open_svc.claim_batch(&w1_tok, 10, 60).await.unwrap();
    assert_eq!(b3.state, "claimed");
    assert_eq!(b3.cases.len(), 1);
    assert_eq!(b3.cases[0].attempt, 2);

    // 5. 队列耗尽返回 exhausted
    let done_resp = open_svc.claim_batch(&w1_tok, 10, 60).await.unwrap();
    assert_eq!(done_resp.state, "exhausted");
}

#[tokio::test]
async fn test_platform_native_xrun_aggregator_auto_orchestration() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let bridge_svc = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let open_svc = Arc::new(OpenRunService::new(Arc::clone(&repo), Arc::clone(&tokens)));

    let dispatched: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let mock_router = Router::new()
        .route(
            "/api/v1/agent/executions",
            post(
                |State(log): State<Arc<Mutex<Vec<Value>>>>, Json(body): Json<Value>| async move {
                    log.lock().unwrap().push(body);
                    (StatusCode::ACCEPTED, Json(json!({"accepted": true})))
                },
            ),
        )
        .with_state(Arc::clone(&dispatched));
    let mock_agent = common::TestServer::spawn(mock_router).await;

    let disp = Arc::new(Dispatcher::new(
        Arc::clone(&repo),
        Arc::clone(&tokens),
        "http://127.0.0.1:8080/api/v1/open",
        Duration::from_secs(30),
    ));
    bridge_svc.set_dispatcher(Arc::clone(&disp));
    open_svc.set_dispatcher(Arc::clone(&disp));

    fw_svc
        .register(domain::Framework {
            name: "markrunner-open".to_string(),
            display_name: "MarkRunner Open Run".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
                case_retry: true,
                report_link: true,
                case_queue_distributed: true,
                shard_artifacts: true,
                ..Default::default()
            },
            execution_spec: domain::ExecutionSpec {
                commands: domain::StageCommands {
                    collect: domain::OSCommandSet {
                        default: "markrunner open-run --collect".to_string(),
                        ..Default::default()
                    },
                    run: domain::OSCommandSet {
                        default: "markrunner open-run --run".to_string(),
                        ..Default::default()
                    },
                    aggregate: domain::OSCommandSet {
                        default: "markrunner open-run --aggregate".to_string(),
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

    let proj = bridge_svc
        .create_project(domain::Project {
            name: "mr-demo".to_string(),
            framework_name: "markrunner-open".to_string(),
            support_distributed: true,
            ..Default::default()
        })
        .await
        .unwrap();

    bridge_svc
        .register_machine(domain::Machine {
            machine_code: "m-agg-1".to_string(),
            hostname: "host-1".to_string(),
            os_type: "windows".to_string(),
            arch: "amd64".to_string(),
            advertise_host: mock_agent.host.clone(),
            api_port: mock_agent.port as i32,
            execution_status: "idle".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    let task = bridge_svc
        .create_task(CreateTaskInput {
            name: "agg-e2e".to_string(),
            project_id: proj.id.clone(),
            parallelism: 1,
            ..Default::default()
        })
        .await
        .unwrap();

    // 1. 首次对账派发 worker 租约
    disp.reconcile_once().await;
    let (w_tok_raw, w_alloc_id) = {
        let log = dispatched.lock().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0]["role"], json!("worker"));
        (
            log[0]["run_token"].as_str().unwrap().to_string(),
            log[0]["execution_id"].as_str().unwrap().to_string(),
        )
    };
    let w_tok = tokens
        .verify(&format!("Bearer {w_tok_raw}"), &task.id)
        .await
        .unwrap();

    // 2. Worker 收集、上报用例终态并上传分片，随后退出释放机器
    open_svc
        .register_cases(
            &w_tok,
            vec![domain::CaseResult {
                case_key: "tests/test_a.py::test_ok".to_string(),
                ..Default::default()
            }],
            true,
        )
        .await
        .unwrap();
    open_svc
        .batch_upsert_cases(
            &w_tok,
            "",
            vec![domain::CaseResult {
                case_key: "tests/test_a.py::test_ok".to_string(),
                status: "passed".to_string(),
                ..Default::default()
            }],
        )
        .await
        .unwrap();
    open_svc
        .save_shard(
            &w_tok,
            "allure_results",
            "batch-1.zip",
            "",
            b"PK\x03\x04fake-zip",
        )
        .await
        .unwrap();
    bridge_svc
        .handle_execution_lifecycle(LifecycleInput {
            execution_id: w_alloc_id,
            task_id: task.id.clone(),
            machine_code: "m-agg-1".to_string(),
            phase: "exited".to_string(),
            stage: "run".to_string(),
            exit_code: Some(0),
            batches_completed: 1,
            ..Default::default()
        })
        .await
        .unwrap();

    // 3. 对账进入 aggregating 并自动派发 aggregator
    disp.reconcile_once().await;
    let mid_task = bridge_svc.get_task(&task.id).await.unwrap();
    assert_eq!(mid_task.status, "aggregating");
    let agg_tok_raw = {
        let log = dispatched.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[1]["role"], json!("aggregator"));
        assert_eq!(log[1]["dispatch_mode"], json!("oneshot"));
        assert_eq!(log[1]["run_command"], json!("markrunner open-run --aggregate"));
        log[1]["run_token"].as_str().unwrap().to_string()
    };

    // 4. Aggregator 拉取分片并 /finish 回填 result_url
    let agg_tok = tokens
        .verify(&format!("Bearer {agg_tok_raw}"), &task.id)
        .await
        .unwrap();
    let shards = open_svc.list_shards(&agg_tok, "allure_results").await.unwrap();
    assert_eq!(shards.len(), 1);

    open_svc
        .finish_run(
            &agg_tok,
            FinishInput {
                status: "completed".to_string(),
                summary: "聚合完成（1 条通过，1 份 Allure 分片）".to_string(),
                result_url: "http://127.0.0.1:18090/reports/test-agg".to_string(),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    let final_task = bridge_svc.get_task(&task.id).await.unwrap();
    assert_eq!(final_task.status, "completed");
    assert_eq!(final_task.result, "passed");
    assert_eq!(
        final_task.result_url,
        "http://127.0.0.1:18090/reports/test-agg"
    );
}

#[tokio::test]
async fn test_task_and_template_hooks_dispatch_payload() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let tpl_svc = Arc::new(TemplateService::new(Arc::clone(&repo), Arc::clone(&bridge)));

    let fw = fw_svc
        .register(domain::Framework {
            name: "markrunner".to_string(),
            display_name: "MarkRunner".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
                case_retry: true,
                case_queue_distributed: true,
                shard_artifacts: true,
                report_link: true,
                ..Default::default()
            },
            execution_spec: domain::ExecutionSpec {
                env: common::btree_str_map(&[("GLOBAL_VAR", "1")]),
                commands: domain::StageCommands {
                    collect: domain::OSCommandSet {
                        default: "markrunner run --testx-collect".to_string(),
                        ..Default::default()
                    },
                    run: domain::OSCommandSet {
                        default: "markrunner run --testx-allure-shard".to_string(),
                        ..Default::default()
                    },
                    aggregate: domain::OSCommandSet {
                        default: "pytest-testx-aggregate-allure".to_string(),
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
            name: "核心交易回归".to_string(),
            framework_name: fw.name.clone(),
            support_distributed: true,
            ..Default::default()
        })
        .await
        .unwrap();

    // 1. 创建带多行任务前/任务后脚本与阶段环境变量的执行模板
    let tpl = tpl_svc
        .create(domain::TaskTemplate {
            name: "晚间回归模板".to_string(),
            project_id: proj.id.clone(),
            branch: "release/1.0".to_string(),
            parallelism: 1,
            params: common::btree_from_json(json!({"env_name": "staging"})),
            setup_script: "echo line1-{{params.env_name}}\necho branch={{project_branch}}"
                .to_string(),
            setup_env: common::btree_str_map(&[("HOOK_ENV", "setup-{{params.env_name}}")]),
            teardown_script: "echo clean1\necho clean2-{{params.env_name}}".to_string(),
            teardown_env: common::btree_str_map(&[("CLEAN_MODE", "strict")]),
            ..Default::default()
        })
        .await
        .unwrap();

    // 2. 通过模板触发任务并验证继承
    let task = tpl_svc.run_template(&tpl.id, "模板触发任务").await.unwrap();
    assert_eq!(task.setup_script, tpl.setup_script);
    assert_eq!(task.teardown_script, tpl.teardown_script);
    assert_eq!(
        task.setup_env.get("HOOK_ENV").map(String::as_str),
        Some("setup-{{params.env_name}}")
    );
    assert_eq!(
        task.teardown_env.get("CLEAN_MODE").map(String::as_str),
        Some("strict")
    );

    // 3. 验证执行节点（execute/standalone）下发渲染后的多行任务级 setup / teardown 与阶段环境变量
    let exec_cmds = resolve_execution_commands(
        &fw,
        &proj,
        "execute",
        "Windows",
        &task.params,
        &task.retry_targets,
        &task.branch,
    )
    .unwrap();
    let exec_payload = build_bridge_execution_payload(
        &task,
        &proj,
        "alloc-exec",
        "worker",
        "execute",
        "batch_worker",
        &exec_cmds,
        &exec_cmds.collect_command,
        "http://testx.local",
        "tok-1",
    );
    assert_eq!(
        exec_payload["setup_command"],
        json!("echo line1-staging\necho branch=release/1.0")
    );
    assert_eq!(
        exec_payload["teardown_command"],
        json!("echo clean1\necho clean2-staging")
    );
    assert_eq!(exec_payload["setup_env"]["HOOK_ENV"], json!("setup-staging"));
    assert_eq!(exec_payload["teardown_env"]["CLEAN_MODE"], json!("strict"));

    // 4. 验证聚合节点（aggregate）不会重复执行任务级 setup_script / teardown_script
    let agg_cmds = resolve_execution_commands(
        &fw,
        &proj,
        "aggregate",
        "Windows",
        &task.params,
        &task.retry_targets,
        &task.branch,
    )
    .unwrap();
    let agg_payload = build_bridge_execution_payload(
        &task,
        &proj,
        "alloc-agg",
        "aggregator",
        "aggregate",
        "oneshot",
        &agg_cmds,
        "",
        "http://testx.local",
        "tok-2",
    );
    assert!(agg_payload["setup_command"].is_null());
    assert!(agg_payload["teardown_command"].is_null());

    // 5. 验证重跑任务同样继承源任务的 setup / teardown 脚本与环境变量
    let retry_task = bridge
        .retry_cases(&task.id, &["tests/test_a.py::test_1".to_string()])
        .await
        .unwrap();
    assert_eq!(retry_task.setup_script, task.setup_script);
    assert_eq!(retry_task.teardown_script, task.teardown_script);
    assert_eq!(
        retry_task.setup_env,
        BTreeMap::from([("HOOK_ENV".to_string(), "setup-{{params.env_name}}".to_string())])
    );
    assert_eq!(
        retry_task.teardown_env,
        BTreeMap::from([("CLEAN_MODE".to_string(), "strict".to_string())])
    );
}

#[tokio::test]
async fn test_worker_failure_does_not_loop_same_machine_and_converges_to_error() {
    let dispatched: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let mock_router = Router::new()
        .route(
            "/api/v1/agent/executions",
            post(
                |State(log): State<Arc<Mutex<Vec<Value>>>>, Json(body): Json<Value>| async move {
                    log.lock().unwrap().push(body);
                    (StatusCode::ACCEPTED, Json(json!({"accepted": true})))
                },
            ),
        )
        .with_state(Arc::clone(&dispatched));
    let mock_agent = common::TestServer::spawn(mock_router).await;

    let repo = Arc::new(MemoryStore::new());
    let fw_svc = FrameworkService::new(repo.clone());
    let tokens = Arc::new(TokenService::new(repo.clone()));
    let bridge_svc = BridgeService::new(repo.clone(), tokens.clone());
    let disp = Dispatcher::new(
        repo.clone(),
        tokens.clone(),
        "http://testx.local/api/v1/open",
        Duration::from_secs(30),
    );

    fw_svc
        .register(domain::Framework {
            name: "pytest-loop-guard".to_string(),
            display_name: "Pytest".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
                case_queue_distributed: true,
                ..Default::default()
            },
            execution_spec: domain::ExecutionSpec {
                commands: domain::StageCommands {
                    collect: domain::OSCommandSet {
                        default: "pytest --collect-only".to_string(),
                        ..Default::default()
                    },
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

    let proj = bridge_svc
        .create_project(domain::Project {
            name: "single-node-proj".to_string(),
            framework_name: "pytest-loop-guard".to_string(),
            support_distributed: true,
            ..Default::default()
        })
        .await
        .unwrap();

    bridge_svc
        .register_machine(domain::Machine {
            machine_code: "m-broken-1".to_string(),
            hostname: "host-broken".to_string(),
            os_type: "windows".to_string(),
            arch: "amd64".to_string(),
            advertise_host: mock_agent.host.clone(),
            api_port: mock_agent.port as i32,
            execution_status: "idle".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    let task = bridge_svc
        .create_task(CreateTaskInput {
            name: "git-fail-no-loop".to_string(),
            project_id: proj.id.clone(),
            parallelism: 1,
            ..Default::default()
        })
        .await
        .unwrap();

    disp.reconcile_once().await;
    let first_alloc_id = {
        let log = dispatched.lock().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0]["collect_command"], json!("pytest --collect-only"));
        log[0]["execution_id"].as_str().unwrap().to_string()
    };

    // 模拟该机器在 git 同步阶段失败退出
    bridge_svc
        .handle_execution_lifecycle(LifecycleInput {
            execution_id: first_alloc_id,
            task_id: task.id.clone(),
            machine_code: "m-broken-1".to_string(),
            phase: "exited".to_string(),
            stage: "git".to_string(),
            exit_code: None,
            error_message: "代码同步失败: git fetch 失败 (exit_code=Some(128))".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    // 连续对账多次：不得重复派发给同一台失败机器，应直接收敛为 error
    for _ in 0..3 {
        disp.reconcile_once().await;
    }

    assert_eq!(
        dispatched.lock().unwrap().len(),
        1,
        "must NOT re-dispatch the same task to an already-failed machine"
    );
    let allocs = bridge_svc.list_allocations_by_task(&task.id).await.unwrap();
    assert_eq!(allocs.len(), 1);
    assert_eq!(allocs[0].status, "failed");

    let final_task = bridge_svc.get_task(&task.id).await.unwrap();
    assert_eq!(final_task.status, "error");
    assert_eq!(final_task.result, "error");
    assert!(
        final_task.error_message.contains("代码同步失败"),
        "error_message={}",
        final_task.error_message
    );
}

#[tokio::test]
async fn test_worker_failure_fails_over_collector_to_healthy_machine() {
    let dispatched: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let mock_router = Router::new()
        .route(
            "/api/v1/agent/executions",
            post(
                |State(log): State<Arc<Mutex<Vec<Value>>>>, Json(body): Json<Value>| async move {
                    log.lock().unwrap().push(body);
                    (StatusCode::ACCEPTED, Json(json!({"accepted": true})))
                },
            ),
        )
        .with_state(Arc::clone(&dispatched));
    let mock_agent = common::TestServer::spawn(mock_router).await;

    let repo = Arc::new(MemoryStore::new());
    let fw_svc = FrameworkService::new(repo.clone());
    let tokens = Arc::new(TokenService::new(repo.clone()));
    let bridge_svc = BridgeService::new(repo.clone(), tokens.clone());
    let disp = Dispatcher::new(
        repo.clone(),
        tokens.clone(),
        "http://testx.local/api/v1/open",
        Duration::from_secs(30),
    );

    fw_svc
        .register(domain::Framework {
            name: "pytest-failover".to_string(),
            display_name: "Pytest".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
                case_queue_distributed: true,
                ..Default::default()
            },
            execution_spec: domain::ExecutionSpec {
                commands: domain::StageCommands {
                    collect: domain::OSCommandSet {
                        default: "pytest --collect-only".to_string(),
                        ..Default::default()
                    },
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

    let proj = bridge_svc
        .create_project(domain::Project {
            name: "failover-proj".to_string(),
            framework_name: "pytest-failover".to_string(),
            support_distributed: true,
            ..Default::default()
        })
        .await
        .unwrap();

    for code in ["m-a", "m-b"] {
        bridge_svc
            .register_machine(domain::Machine {
                machine_code: code.to_string(),
                hostname: code.to_string(),
                os_type: "windows".to_string(),
                arch: "amd64".to_string(),
                advertise_host: mock_agent.host.clone(),
                api_port: mock_agent.port as i32,
                execution_status: "idle".to_string(),
                ..Default::default()
            })
            .await
            .unwrap();
    }

    let task = bridge_svc
        .create_task(CreateTaskInput {
            name: "collector-failover".to_string(),
            project_id: proj.id.clone(),
            parallelism: 1,
            ..Default::default()
        })
        .await
        .unwrap();

    // 1. 首轮派发给 m-a（携带 collect_command）
    disp.reconcile_once().await;
    let alloc_a = {
        let log = dispatched.lock().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0]["collect_command"], json!("pytest --collect-only"));
        log[0]["execution_id"].as_str().unwrap().to_string()
    };
    let allocs_after_1 = bridge_svc.list_allocations_by_task(&task.id).await.unwrap();
    let first_machine = allocs_after_1[0].machine_code.clone();

    // 2. 第一台机器 git 同步失败
    bridge_svc
        .handle_execution_lifecycle(LifecycleInput {
            execution_id: alloc_a,
            task_id: task.id.clone(),
            machine_code: first_machine.clone(),
            phase: "exited".to_string(),
            stage: "git".to_string(),
            exit_code: None,
            error_message: "代码同步失败".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    // 3. 第二轮对账：必须故障转移到另一台健康机器，且新机器重新获得 collect_command
    disp.reconcile_once().await;
    let alloc_b = {
        let log = dispatched.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(
            log[1]["collect_command"],
            json!("pytest --collect-only"),
            "failover machine must receive collect_command when previous collector failed"
        );
        log[1]["execution_id"].as_str().unwrap().to_string()
    };
    let allocs_after_2 = bridge_svc.list_allocations_by_task(&task.id).await.unwrap();
    assert_eq!(allocs_after_2.len(), 2);
    let second_machine = allocs_after_2
        .iter()
        .find(|a| a.id == alloc_b)
        .unwrap()
        .machine_code
        .clone();
    assert_ne!(second_machine, first_machine);

    // 4. 若第二台也失败，所有候选机耗尽，任务直接收敛 error
    bridge_svc
        .handle_execution_lifecycle(LifecycleInput {
            execution_id: alloc_b,
            task_id: task.id.clone(),
            machine_code: second_machine,
            phase: "exited".to_string(),
            stage: "git".to_string(),
            exit_code: None,
            error_message: "仓库鉴权失败".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();
    disp.reconcile_once().await;

    let final_task = bridge_svc.get_task(&task.id).await.unwrap();
    assert_eq!(final_task.status, "error");
    assert!(final_task.error_message.contains("仓库鉴权失败"));
    assert_eq!(dispatched.lock().unwrap().len(), 2);
}
