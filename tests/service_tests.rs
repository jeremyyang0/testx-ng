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
    FrameworkService, LifecycleInput, OpenRunService, ServiceError, TemplateService, TokenService,
    UpdateMachineInput,
};
use testx::store::memory::MemoryStore;
use testx::store::{Store, StoreError};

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
        &mr,
        &proj,
        "run",
        "Ubuntu",
        &params,
        &[],
        "main",
        "",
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
    assert_eq!(
        ml_cmds.run_command,
        "echo step1\nmarkrunner run --no-report"
    );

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
        .retry_cases(&src_task.id, &["tests/order/test_a.py::test_1".to_string()])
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

    let linux_cmd =
        resolve_execution_commands(&fw, &proj, "run", "Ubuntu", &BTreeMap::new(), &[], "main")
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
        .issue(
            &task.id,
            "alloc-1",
            "m-1",
            "worker",
            Duration::from_secs(3600),
        )
        .await
        .unwrap();
    let (_, w2_tok) = tokens
        .issue(
            &task.id,
            "alloc-2",
            "m-2",
            "worker",
            Duration::from_secs(3600),
        )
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
            machine_codes: vec!["m-agg-1".to_string()],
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
        assert_eq!(
            log[1]["run_command"],
            json!("markrunner open-run --aggregate")
        );
        log[1]["run_token"].as_str().unwrap().to_string()
    };

    // 4. Aggregator 拉取分片并 /finish 回填 result_url
    let agg_tok = tokens
        .verify(&format!("Bearer {agg_tok_raw}"), &task.id)
        .await
        .unwrap();
    let shards = open_svc
        .list_shards(&agg_tok, "allure_results")
        .await
        .unwrap();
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
            template_pre_clone_script: "echo tpl-prep-{{params.env_name}}".to_string(),
            template_pre_clone_shell: "powershell".to_string(),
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
    assert_eq!(
        task.template_pre_clone_script,
        tpl.template_pre_clone_script
    );
    assert_eq!(task.template_pre_clone_shell, "powershell");
    assert!(!task.template_pre_clone_done);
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
    assert_eq!(
        exec_payload["setup_env"]["HOOK_ENV"],
        json!("setup-staging")
    );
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

    // 5. 验证重跑任务同样继承源任务的 setup / teardown / template_pre_clone 脚本与环境变量（且重置模板机执行完成态）
    repo.update_task_template_pre_clone(&task.id, "succeeded", true, Some(Utc::now()), "ok")
        .await
        .unwrap();
    let retry_task = bridge
        .retry_cases(&task.id, &["tests/test_a.py::test_1".to_string()])
        .await
        .unwrap();
    assert_eq!(
        retry_task.template_pre_clone_script,
        task.template_pre_clone_script
    );
    assert_eq!(
        retry_task.template_pre_clone_shell,
        task.template_pre_clone_shell
    );
    assert!(!retry_task.template_pre_clone_done);
    assert_eq!(retry_task.setup_script, task.setup_script);
    assert_eq!(retry_task.teardown_script, task.teardown_script);
    assert_eq!(
        retry_task.setup_env,
        BTreeMap::from([(
            "HOOK_ENV".to_string(),
            "setup-{{params.env_name}}".to_string()
        )])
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
            machine_codes: vec!["m-broken-1".to_string()],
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
            machine_codes: vec!["m-a".to_string(), "m-b".to_string()],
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

#[tokio::test]
async fn test_allure_server_mode_aggregates_shards_and_backfills_url() {
    use axum::extract::Multipart;
    use std::io::Read as _;

    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let bridge_svc = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let open_svc = Arc::new(OpenRunService::new(Arc::clone(&repo), Arc::clone(&tokens)));

    let uploaded_zip_bytes: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let uploaded_zip_ref = Arc::clone(&uploaded_zip_bytes);
    let mock_allure_router = Router::new()
        .route(
            "/api/result",
            post(move |mut mp: Multipart| {
                let store = Arc::clone(&uploaded_zip_ref);
                async move {
                    while let Ok(Some(field)) = mp.next_field().await {
                        if field.name() == Some("allure_results") {
                            let bytes = field.bytes().await.unwrap();
                            *store.lock().unwrap() = bytes.to_vec();
                        }
                    }
                    (StatusCode::OK, Json(json!({ "uuid": "uuid-allure-1" })))
                }
            }),
        )
        .route(
            "/api/report",
            post(|Json(body): Json<Value>| async move {
                assert_eq!(body["uuid"], json!("uuid-allure-1"));
                (
                    StatusCode::OK,
                    Json(json!({ "url": "http://10.0.10.121:8000/reports/uuid-allure-1" })),
                )
            }),
        );
    let mock_allure = common::TestServer::spawn(mock_allure_router).await;

    let dispatched: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let mock_agent_router = Router::new()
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
    let mock_agent = common::TestServer::spawn(mock_agent_router).await;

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
            name: "mr-allure-srv".to_string(),
            display_name: "MarkRunner Allure Server".to_string(),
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
                aggregate_config: domain::ReportAggregationConfig {
                    mode: "allure_server".to_string(),
                    allure_server_url: mock_allure.base_url.clone(),
                    ..Default::default()
                },
                commands: domain::StageCommands {
                    collect: domain::OSCommandSet {
                        default: "markrunner run --testx-collect".to_string(),
                        ..Default::default()
                    },
                    run: domain::OSCommandSet {
                        default: "markrunner run --testx-allure-shard".to_string(),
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
            name: "srv-demo".to_string(),
            framework_name: "mr-allure-srv".to_string(),
            support_distributed: true,
            machine_codes: vec!["m-srv-1".to_string()],
            ..Default::default()
        })
        .await
        .unwrap();

    bridge_svc
        .register_machine(domain::Machine {
            machine_code: "m-srv-1".to_string(),
            hostname: "host-srv-1".to_string(),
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
            name: "allure-srv-e2e".to_string(),
            project_id: proj.id.clone(),
            parallelism: 1,
            ..Default::default()
        })
        .await
        .unwrap();

    disp.reconcile_once().await;
    let (w_tok_raw, w_alloc_id) = {
        let log = dispatched.lock().unwrap();
        assert_eq!(log.len(), 1);
        (
            log[0]["run_token"].as_str().unwrap().to_string(),
            log[0]["execution_id"].as_str().unwrap().to_string(),
        )
    };
    let w_tok = tokens
        .verify(&format!("Bearer {w_tok_raw}"), &task.id)
        .await
        .unwrap();

    open_svc
        .register_cases(
            &w_tok,
            vec![domain::CaseResult {
                case_key: "tests/test_a.py::test_1".to_string(),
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
                case_key: "tests/test_a.py::test_1".to_string(),
                status: "passed".to_string(),
                ..Default::default()
            }],
        )
        .await
        .unwrap();

    let shard1 = common::build_test_zip(&[
        ("a-result.json", r#"{"uuid":"a","status":"passed"}"#),
        ("client-env-10.0.0.1.properties", "10.0.0.1=Win11\n"),
    ]);
    let shard2 = common::build_test_zip(&[
        ("b-result.json", r#"{"uuid":"b","status":"passed"}"#),
        ("client-env-10.0.0.2.properties", "10.0.0.2=Ubuntu22\n"),
    ]);
    open_svc
        .save_shard(&w_tok, "allure_results", "s1.zip", "b1", &shard1)
        .await
        .unwrap();
    open_svc
        .save_shard(&w_tok, "allure_results", "s2.zip", "b2", &shard2)
        .await
        .unwrap();

    bridge_svc
        .handle_execution_lifecycle(LifecycleInput {
            execution_id: w_alloc_id,
            task_id: task.id.clone(),
            machine_code: "m-srv-1".to_string(),
            phase: "exited".to_string(),
            stage: "run".to_string(),
            exit_code: Some(0),
            batches_completed: 2,
            ..Default::default()
        })
        .await
        .unwrap();

    // 触发对账：由平台异步聚合推送至 Allure Server，不向执行机派发 aggregator
    disp.reconcile_once().await;

    let mut final_task = bridge_svc.get_task(&task.id).await.unwrap();
    for _ in 0..50 {
        if domain::is_terminal_task_status(&final_task.status) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        final_task = bridge_svc.get_task(&task.id).await.unwrap();
    }

    assert_eq!(
        dispatched.lock().unwrap().len(),
        1,
        "Allure Server 模式不应派发 aggregator 执行机"
    );
    assert_eq!(final_task.status, "completed");
    assert_eq!(final_task.result, "passed");
    assert_eq!(
        final_task.result_url,
        "http://10.0.10.121:8000/reports/uuid-allure-1"
    );

    let merged_bytes = uploaded_zip_bytes.lock().unwrap().clone();
    assert!(!merged_bytes.is_empty());
    let mut za = zip::ZipArchive::new(std::io::Cursor::new(merged_bytes)).unwrap();
    let mut env_content = String::new();
    let mut has_a = false;
    let mut has_b = false;
    for i in 0..za.len() {
        let mut f = za.by_index(i).unwrap();
        match f.name() {
            "a-result.json" => has_a = true,
            "b-result.json" => has_b = true,
            "environment.properties" => {
                f.read_to_string(&mut env_content).unwrap();
            }
            _ => {}
        }
    }
    assert!(
        has_a && has_b,
        "merged zip should contain both shard results"
    );
    assert!(env_content.contains("10.0.0.1=Win11"));
    assert!(env_content.contains("10.0.0.2=Ubuntu22"));
}

#[tokio::test]
async fn test_allure_server_failure_does_not_fail_task() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let bridge_svc = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let open_svc = Arc::new(OpenRunService::new(Arc::clone(&repo), Arc::clone(&tokens)));

    let broken_allure = common::TestServer::spawn(Router::new().route(
        "/api/result",
        post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "allure server boom") }),
    ))
    .await;

    let dispatched: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let mock_agent = common::TestServer::spawn(
        Router::new()
            .route(
                "/api/v1/agent/executions",
                post(
                    |State(log): State<Arc<Mutex<Vec<Value>>>>, Json(body): Json<Value>| async move {
                        log.lock().unwrap().push(body);
                        (StatusCode::ACCEPTED, Json(json!({"accepted": true})))
                    },
                ),
            )
            .with_state(Arc::clone(&dispatched)),
    )
    .await;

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
            name: "mr-allure-fail".to_string(),
            display_name: "MR Allure Fail".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
                report_link: true,
                case_queue_distributed: true,
                shard_artifacts: true,
                ..Default::default()
            },
            execution_spec: domain::ExecutionSpec {
                aggregate_config: domain::ReportAggregationConfig {
                    mode: "allure_server".to_string(),
                    allure_server_url: broken_allure.base_url.clone(),
                    ..Default::default()
                },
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
            name: "fail-agg-proj".to_string(),
            framework_name: "mr-allure-fail".to_string(),
            support_distributed: true,
            machine_codes: vec!["m-fail-1".to_string()],
            ..Default::default()
        })
        .await
        .unwrap();

    bridge_svc
        .register_machine(domain::Machine {
            machine_code: "m-fail-1".to_string(),
            hostname: "host-f1".to_string(),
            os_type: "linux".to_string(),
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
            name: "allure-srv-fail".to_string(),
            project_id: proj.id.clone(),
            parallelism: 1,
            ..Default::default()
        })
        .await
        .unwrap();

    disp.reconcile_once().await;
    let (w_tok_raw, w_alloc_id) = {
        let log = dispatched.lock().unwrap();
        (
            log[0]["run_token"].as_str().unwrap().to_string(),
            log[0]["execution_id"].as_str().unwrap().to_string(),
        )
    };
    let w_tok = tokens
        .verify(&format!("Bearer {w_tok_raw}"), &task.id)
        .await
        .unwrap();
    open_svc
        .register_cases(
            &w_tok,
            vec![domain::CaseResult {
                case_key: "tests/test_ok.py::test_pass".to_string(),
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
                case_key: "tests/test_ok.py::test_pass".to_string(),
                status: "passed".to_string(),
                ..Default::default()
            }],
        )
        .await
        .unwrap();
    let shard = common::build_test_zip(&[("r-result.json", r#"{"uuid":"r","status":"passed"}"#)]);
    open_svc
        .save_shard(&w_tok, "allure_results", "s.zip", "b1", &shard)
        .await
        .unwrap();

    bridge_svc
        .handle_execution_lifecycle(LifecycleInput {
            execution_id: w_alloc_id,
            task_id: task.id.clone(),
            machine_code: "m-fail-1".to_string(),
            phase: "exited".to_string(),
            stage: "run".to_string(),
            exit_code: Some(0),
            ..Default::default()
        })
        .await
        .unwrap();

    disp.reconcile_once().await;

    let mut final_task = bridge_svc.get_task(&task.id).await.unwrap();
    for _ in 0..50 {
        if domain::is_terminal_task_status(&final_task.status) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        final_task = bridge_svc.get_task(&task.id).await.unwrap();
    }

    assert_eq!(final_task.status, "completed");
    assert_eq!(final_task.result, "passed");
    assert!(final_task.result_url.is_empty());
    assert!(final_task.summary.contains("报告合并失败"));
}

#[tokio::test]
async fn test_command_aggregator_failure_does_not_fail_task() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let bridge_svc = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let open_svc = Arc::new(OpenRunService::new(Arc::clone(&repo), Arc::clone(&tokens)));

    let dispatched: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let mock_agent = common::TestServer::spawn(
        Router::new()
            .route(
                "/api/v1/agent/executions",
                post(
                    |State(log): State<Arc<Mutex<Vec<Value>>>>, Json(body): Json<Value>| async move {
                        log.lock().unwrap().push(body);
                        (StatusCode::ACCEPTED, Json(json!({"accepted": true})))
                    },
                ),
            )
            .with_state(Arc::clone(&dispatched)),
    )
    .await;

    let disp = Arc::new(Dispatcher::new(
        Arc::clone(&repo),
        Arc::clone(&tokens),
        "http://127.0.0.1:8080/api/v1/open",
        Duration::from_secs(3),
    ));
    bridge_svc.set_dispatcher(Arc::clone(&disp));
    open_svc.set_dispatcher(Arc::clone(&disp));

    fw_svc
        .register(domain::Framework {
            name: "cmd-agg-fw".to_string(),
            display_name: "Cmd Agg".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
                report_link: true,
                case_queue_distributed: true,
                shard_artifacts: true,
                ..Default::default()
            },
            execution_spec: domain::ExecutionSpec {
                aggregate_config: domain::ReportAggregationConfig {
                    mode: "command".to_string(),
                    ..Default::default()
                },
                commands: domain::StageCommands {
                    collect: domain::OSCommandSet {
                        default: "pytest --collect-only".to_string(),
                        ..Default::default()
                    },
                    run: domain::OSCommandSet {
                        default: "pytest".to_string(),
                        ..Default::default()
                    },
                    aggregate: domain::OSCommandSet {
                        default: "my-custom-merge-report".to_string(),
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
            name: "cmd-agg-proj".to_string(),
            framework_name: "cmd-agg-fw".to_string(),
            support_distributed: true,
            machine_codes: vec!["m-cmd-1".to_string()],
            ..Default::default()
        })
        .await
        .unwrap();

    bridge_svc
        .register_machine(domain::Machine {
            machine_code: "m-cmd-1".to_string(),
            hostname: "host-cmd-1".to_string(),
            os_type: "linux".to_string(),
            arch: "amd64".to_string(),
            advertise_host: mock_agent.host.clone(),
            api_port: mock_agent.port as i32,
            execution_status: "idle".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    // 场景 A：命令聚合进程非零退出 -> 任务仍为 completed + passed
    let task_a = bridge_svc
        .create_task(CreateTaskInput {
            name: "cmd-agg-exit-fail".to_string(),
            project_id: proj.id.clone(),
            parallelism: 1,
            ..Default::default()
        })
        .await
        .unwrap();
    disp.reconcile_once().await;
    let (w_tok_raw, w_alloc_id) = {
        let log = dispatched.lock().unwrap();
        let last = log.last().unwrap();
        (
            last["run_token"].as_str().unwrap().to_string(),
            last["execution_id"].as_str().unwrap().to_string(),
        )
    };
    let w_tok = tokens
        .verify(&format!("Bearer {w_tok_raw}"), &task_a.id)
        .await
        .unwrap();
    open_svc
        .register_cases(
            &w_tok,
            vec![domain::CaseResult {
                case_key: "test_a::t1".to_string(),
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
                case_key: "test_a::t1".to_string(),
                status: "passed".to_string(),
                ..Default::default()
            }],
        )
        .await
        .unwrap();
    bridge_svc
        .handle_execution_lifecycle(LifecycleInput {
            execution_id: w_alloc_id,
            task_id: task_a.id.clone(),
            machine_code: "m-cmd-1".to_string(),
            phase: "exited".to_string(),
            stage: "run".to_string(),
            exit_code: Some(0),
            ..Default::default()
        })
        .await
        .unwrap();

    disp.reconcile_once().await;
    let agg_alloc_id = {
        let log = dispatched.lock().unwrap();
        let last = log.last().unwrap();
        assert_eq!(last["role"], json!("aggregator"));
        last["execution_id"].as_str().unwrap().to_string()
    };

    bridge_svc
        .handle_execution_lifecycle(LifecycleInput {
            execution_id: agg_alloc_id.clone(),
            task_id: task_a.id.clone(),
            machine_code: "m-cmd-1".to_string(),
            phase: "exited".to_string(),
            stage: "aggregate".to_string(),
            exit_code: Some(1),
            error_message: "allure cli not found".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    let final_a = bridge_svc.get_task(&task_a.id).await.unwrap();
    assert_eq!(final_a.status, "completed");
    assert_eq!(final_a.result, "passed");
    assert!(final_a.summary.contains("报告合并失败"));
    let alloc_a = repo.get_allocation(&agg_alloc_id).await.unwrap();
    assert_eq!(alloc_a.status, "failed");

    // 场景 B：aggregator 通过 /finish 上报 status=failed -> 任务仍为 completed + passed
    let task_b = bridge_svc
        .create_task(CreateTaskInput {
            name: "cmd-agg-finish-fail".to_string(),
            project_id: proj.id.clone(),
            parallelism: 1,
            ..Default::default()
        })
        .await
        .unwrap();
    disp.reconcile_once().await;
    let (w_tok_raw, w_alloc_id) = {
        let log = dispatched.lock().unwrap();
        let last = log.last().unwrap();
        (
            last["run_token"].as_str().unwrap().to_string(),
            last["execution_id"].as_str().unwrap().to_string(),
        )
    };
    let w_tok = tokens
        .verify(&format!("Bearer {w_tok_raw}"), &task_b.id)
        .await
        .unwrap();
    open_svc
        .register_cases(
            &w_tok,
            vec![domain::CaseResult {
                case_key: "test_b::t1".to_string(),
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
                case_key: "test_b::t1".to_string(),
                status: "passed".to_string(),
                ..Default::default()
            }],
        )
        .await
        .unwrap();
    bridge_svc
        .handle_execution_lifecycle(LifecycleInput {
            execution_id: w_alloc_id,
            task_id: task_b.id.clone(),
            machine_code: "m-cmd-1".to_string(),
            phase: "exited".to_string(),
            stage: "run".to_string(),
            exit_code: Some(0),
            ..Default::default()
        })
        .await
        .unwrap();
    disp.reconcile_once().await;
    let agg_tok_raw = {
        let log = dispatched.lock().unwrap();
        let last = log.last().unwrap();
        assert_eq!(last["role"], json!("aggregator"));
        last["run_token"].as_str().unwrap().to_string()
    };
    let agg_tok = tokens
        .verify(&format!("Bearer {agg_tok_raw}"), &task_b.id)
        .await
        .unwrap();
    open_svc
        .finish_run(
            &agg_tok,
            FinishInput {
                status: "failed".to_string(),
                result: "failed".to_string(),
                error_message: "upload report timeout".to_string(),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    let final_b = bridge_svc.get_task(&task_b.id).await.unwrap();
    assert_eq!(final_b.status, "completed");
    assert_eq!(final_b.result, "passed");
    assert!(final_b.summary.contains("报告合并失败"));
}

#[tokio::test]
async fn test_rerun_modes_full_failed_selected_and_bare_process() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));

    fw_svc
        .register(domain::Framework {
            name: "pytest-rerun".to_string(),
            display_name: "Pytest Rerun".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
                case_retry: true,
                ..Default::default()
            },
            params: vec![
                domain::ParamSpec {
                    key: "-k".to_string(),
                    label: "表达式".to_string(),
                    field_type: "string".to_string(),
                    clear_on_retry: true,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "--reruns".to_string(),
                    label: "重试次数".to_string(),
                    field_type: "int".to_string(),
                    ..Default::default()
                },
            ],
            retry_config: domain::RetryConfig {
                target_param: "targets".to_string(),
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

    fw_svc
        .register(domain::Framework {
            name: "bare-script".to_string(),
            display_name: "Bare Script".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: false,
                case_retry: false,
                ..Default::default()
            },
            execution_spec: domain::ExecutionSpec {
                commands: domain::StageCommands {
                    run: domain::OSCommandSet {
                        default: "bash run.sh".to_string(),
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

    let proj_pytest = bridge
        .create_project(domain::Project {
            name: "proj-pytest".to_string(),
            framework_name: "pytest-rerun".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();
    let proj_bare = bridge
        .create_project(domain::Project {
            name: "proj-bare".to_string(),
            framework_name: "bare-script".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    // 1. 100% 通过的任务（0 失败/错误用例）：允许整任务重跑（默认 "" 或 "full"）与选中通过用例重跑
    let mut t_pass = bridge
        .create_task(CreateTaskInput {
            name: "全通过任务".to_string(),
            project_id: proj_pytest.id.clone(),
            params: common::btree_from_json(json!({"-k": "smoke", "--reruns": 2})),
            branch: "release/1.0".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();
    t_pass.status = "completed".to_string();
    t_pass.result = "passed".to_string();
    t_pass.total_cases = 1;
    t_pass.passed_cases = 1;
    repo.update_task(t_pass.clone()).await.unwrap();
    repo.batch_upsert_cases(
        &t_pass.id,
        &[domain::CaseResult {
            case_id: "c-pass".to_string(),
            case_key: "tests/test_a.py::test_pass".to_string(),
            status: "passed".to_string(),
            ..Default::default()
        }],
    )
    .await
    .unwrap();

    let rerun_full = bridge
        .retry_task(&t_pass.id, &[], "")
        .await
        .expect("whole-task rerun on 100% passed task");
    assert_eq!(rerun_full.name, "全通过任务 (重跑)");
    assert_eq!(rerun_full.params.get("-k"), Some(&json!("smoke")));
    assert_eq!(rerun_full.params.get("--reruns"), Some(&json!(2)));
    assert_eq!(rerun_full.branch, "release/1.0");
    assert!(rerun_full.retry_targets.is_empty());

    // 二次整任务重跑不重复叠加 (重跑) 后缀
    let rerun_full_again = bridge
        .retry_task(&rerun_full.id, &[], "full")
        .await
        .unwrap();
    assert_eq!(rerun_full_again.name, "全通过任务 (重跑)");

    // 仅重跑失败/错误用例在无失败用例时应返回 InvalidInput
    let err_no_failed = bridge
        .retry_task(&t_pass.id, &[], "failed")
        .await
        .unwrap_err();
    assert!(matches!(err_no_failed, ServiceError::InvalidInput(_)));

    // 选中已通过的用例仍可重跑，并清理 clear_on_retry 参数
    let rerun_selected = bridge
        .retry_task(
            &t_pass.id,
            &["tests/test_a.py::test_pass".to_string()],
            "selected",
        )
        .await
        .expect("selected passed case rerun");
    assert!(!rerun_selected.params.contains_key("-k"));
    assert_eq!(rerun_selected.params.get("--reruns"), Some(&json!(2)));
    assert_eq!(rerun_selected.retry_targets.len(), 1);
    assert_eq!(
        rerun_selected.retry_targets[0].case_key,
        "tests/test_a.py::test_pass"
    );

    // 对部分重跑任务再执行整任务重跑，应保留其 retry_targets（不意外扩成全量）
    let rerun_of_partial = bridge
        .retry_task(&rerun_selected.id, &[], "full")
        .await
        .unwrap();
    assert_eq!(rerun_of_partial.retry_targets.len(), 1);
    assert_eq!(
        rerun_of_partial.retry_targets[0].case_key,
        "tests/test_a.py::test_pass"
    );

    // 2. 含 failed + error 用例的任务：mode="failed" 仅重跑失败/错误用例
    let mut t_mixed = bridge
        .create_task(CreateTaskInput {
            name: "混合结果任务".to_string(),
            project_id: proj_pytest.id.clone(),
            params: common::btree_from_json(json!({"-k": "all"})),
            ..Default::default()
        })
        .await
        .unwrap();
    t_mixed.status = "failed".to_string();
    t_mixed.result = "failed".to_string();
    repo.update_task(t_mixed.clone()).await.unwrap();
    repo.batch_upsert_cases(
        &t_mixed.id,
        &[
            domain::CaseResult {
                case_id: "c-ok".to_string(),
                case_key: "tests/t.py::ok".to_string(),
                status: "passed".to_string(),
                ..Default::default()
            },
            domain::CaseResult {
                case_id: "c-fail".to_string(),
                case_key: "tests/t.py::fail".to_string(),
                status: "failed".to_string(),
                ..Default::default()
            },
            domain::CaseResult {
                case_id: "c-err".to_string(),
                case_key: "tests/t.py::err".to_string(),
                status: "error".to_string(),
                ..Default::default()
            },
        ],
    )
    .await
    .unwrap();

    let rerun_failed = bridge.retry_task(&t_mixed.id, &[], "failed").await.unwrap();
    assert!(!rerun_failed.params.contains_key("-k"));
    let mut keys: Vec<String> = rerun_failed
        .retry_targets
        .iter()
        .map(|t| t.case_key.clone())
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "tests/t.py::err".to_string(),
            "tests/t.py::fail".to_string()
        ]
    );

    // 3. 已取消 / 0 用例错误任务均可整任务重跑
    let mut t_cancelled = bridge
        .create_task(CreateTaskInput {
            name: "已取消任务".to_string(),
            project_id: proj_pytest.id.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    t_cancelled.status = "cancelled".to_string();
    repo.update_task(t_cancelled.clone()).await.unwrap();
    let rerun_cancelled = bridge
        .retry_task(&t_cancelled.id, &[], "full")
        .await
        .expect("rerun cancelled task");
    assert_eq!(rerun_cancelled.status, "queued");

    // 4. 未启用 case_retry 的裸进程框架：允许整任务重跑，仅拦截 failed/selected 用例级重跑
    let mut t_bare = bridge
        .create_task(CreateTaskInput {
            name: "裸进程脚本任务".to_string(),
            project_id: proj_bare.id.clone(),
            extra_cli_args: "--flag=1".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();
    t_bare.status = "completed".to_string();
    t_bare.result = "passed".to_string();
    repo.update_task(t_bare.clone()).await.unwrap();

    let rerun_bare = bridge
        .retry_task(&t_bare.id, &[], "full")
        .await
        .expect("whole-task rerun must work even when case_retry=false");
    assert_eq!(rerun_bare.extra_cli_args, "--flag=1");

    let err_bare_failed = bridge
        .retry_task(&t_bare.id, &[], "failed")
        .await
        .unwrap_err();
    assert!(matches!(err_bare_failed, ServiceError::CapabilityDisabled));
    let err_bare_sel = bridge
        .retry_task(&t_bare.id, &["case_1".to_string()], "selected")
        .await
        .unwrap_err();
    assert!(matches!(err_bare_sel, ServiceError::CapabilityDisabled));
}

#[tokio::test]
async fn test_strict_machine_project_binding_blocks_unbound_machines() {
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

    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let fw_svc = FrameworkService::new(Arc::clone(&repo));
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let bridge_svc = BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens));
    let disp = Dispatcher::new(
        Arc::clone(&repo),
        Arc::clone(&tokens),
        "http://testx.local/api/v1/open",
        Duration::from_secs(30),
    );

    fw_svc
        .register(domain::Framework {
            name: "pytest-strict".to_string(),
            display_name: "Pytest".to_string(),
            is_active: true,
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

    let proj_a = bridge_svc
        .create_project(domain::Project {
            name: "proj-a".to_string(),
            framework_name: "pytest-strict".to_string(),
            machine_codes: vec!["m-only-a".to_string()],
            ..Default::default()
        })
        .await
        .unwrap();
    let proj_b = bridge_svc
        .create_project(domain::Project {
            name: "proj-b".to_string(),
            framework_name: "pytest-strict".to_string(),
            machine_codes: vec![],
            ..Default::default()
        })
        .await
        .unwrap();

    // 注册 2 台空闲在线机器：m-unbound 未配置任何项目，m-only-a 仅关联 proj-a
    for code in ["m-unbound", "m-only-a"] {
        bridge_svc
            .register_machine(domain::Machine {
                machine_code: code.to_string(),
                hostname: code.to_string(),
                os_type: "linux".to_string(),
                arch: "amd64".to_string(),
                advertise_host: mock_agent.host.clone(),
                api_port: mock_agent.port as i32,
                execution_status: "idle".to_string(),
                ..Default::default()
            })
            .await
            .unwrap();
    }

    // 1. 项目 B 未关联任何机器，即使存在空闲的 m-unbound 且显式指定 preferred_machine_code，也绝不得派发
    let task_b = bridge_svc
        .create_task(CreateTaskInput {
            name: "task-proj-b".to_string(),
            project_id: proj_b.id.clone(),
            preferred_machine_code: "m-unbound".to_string(),
            parallelism: 1,
            ..Default::default()
        })
        .await
        .unwrap();

    disp.reconcile_once().await;
    assert_eq!(
        dispatched.lock().unwrap().len(),
        0,
        "unbound machine must NEVER receive tasks"
    );
    assert_eq!(
        bridge_svc.get_task(&task_b.id).await.unwrap().status,
        "queued"
    );

    // 2. 项目 A 仅派发给已关联的 m-only-a，绝不派发给 m-unbound
    let task_a = bridge_svc
        .create_task(CreateTaskInput {
            name: "task-proj-a".to_string(),
            project_id: proj_a.id.clone(),
            parallelism: 1,
            ..Default::default()
        })
        .await
        .unwrap();

    disp.reconcile_once().await;
    assert_eq!(dispatched.lock().unwrap().len(), 1);
    let allocs_a = bridge_svc
        .list_allocations_by_task(&task_a.id)
        .await
        .unwrap();
    assert_eq!(allocs_a.len(), 1);
    assert_eq!(allocs_a[0].machine_code, "m-only-a");
    assert!(bridge_svc
        .list_allocations_by_task(&task_b.id)
        .await
        .unwrap()
        .is_empty());

    // 3. 在机器管理中将 m-unbound 关联到项目 B 后，对账即可正常派发任务 B 到 m-unbound
    bridge_svc
        .update_machine(
            "m-unbound",
            UpdateMachineInput {
                project_ids: Some(vec![proj_b.id.clone()]),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    disp.reconcile_once().await;
    let allocs_b = bridge_svc
        .list_allocations_by_task(&task_b.id)
        .await
        .unwrap();
    assert_eq!(allocs_b.len(), 1);
    assert_eq!(allocs_b[0].machine_code, "m-unbound");
}

#[tokio::test]
async fn stale_upsert_cannot_regress_heartbeat_and_same_instance_reregister_keeps_running_task() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    fw_svc.ensure_default_frameworks().await.unwrap();
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let bridge_svc = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));

    // 1. 注册执行机并关联项目
    let registered = bridge_svc
        .register_machine(domain::Machine {
            machine_code: "m-hb-guard".to_string(),
            hostname: "hb-host".to_string(),
            os_type: "Win10".to_string(),
            advertise_host: "10.0.0.10".to_string(),
            api_port: 19700,
            agent_instance_id: "inst-alive-01".to_string(),
            mac_address: "aa:bb:cc:dd:ee:10".to_string(),
            mac_addresses: vec!["aa:bb:cc:dd:ee:10".to_string()],
            screen_available: true,
            ..Default::default()
        })
        .await
        .unwrap();

    // 模拟并发慢操作提前读出的旧快照（带 120s 前的旧心跳时间）
    let mut stale_snapshot = registered.clone();
    stale_snapshot.last_heartbeat_at = Utc::now() - chrono::Duration::seconds(120);
    stale_snapshot.agent_sync_version = 0;

    // 期间 Agent 正常上报了最新心跳
    let (after_hb, _) = bridge_svc
        .machine_heartbeat(domain::Machine {
            machine_code: "m-hb-guard".to_string(),
            hostname: "hb-host".to_string(),
            advertise_host: "10.0.0.10".to_string(),
            api_port: 19700,
            agent_instance_id: "inst-alive-01".to_string(),
            agent_sync_version: 5,
            execution_status: "idle".to_string(),
            mac_address: "aa:bb:cc:dd:ee:10".to_string(),
            mac_addresses: vec!["aa:bb:cc:dd:ee:10".to_string()],
            screen_available: true,
            ..Default::default()
        })
        .await
        .unwrap();

    // 旧快照随后整行回写 upsert_machine：不得将 last_heartbeat_at 回退为 120s 前
    let saved = repo.upsert_machine(stale_snapshot).await.unwrap();
    assert!(
        saved.last_heartbeat_at >= after_hb.last_heartbeat_at,
        "stale upsert must never regress last_heartbeat_at"
    );
    assert_eq!(saved.agent_sync_version, 5);

    // 调度器检查不应误判心跳超时
    let disp = Dispatcher::new(
        Arc::clone(&repo),
        Arc::clone(&tokens),
        "http://127.0.0.1:8080/api/v1/open",
        Duration::from_secs(30),
    );
    disp.reconcile_once().await;
    assert_eq!(
        repo.get_machine("m-hb-guard").await.unwrap().agent_status,
        "online"
    );

    // 2. 模拟执行中任务：同一存活实例因 DHCP IP 变化重注册，不得误回收活跃租约
    let default_fw = repo
        .list_frameworks()
        .await
        .unwrap()
        .into_iter()
        .next()
        .expect("default frameworks seeded");
    let proj = bridge_svc
        .create_project(domain::Project {
            name: "proj-reregister".to_string(),
            framework_name: default_fw.name,
            machine_codes: vec!["m-hb-guard".to_string()],
            ..Default::default()
        })
        .await
        .unwrap();
    let task = bridge_svc
        .create_task(CreateTaskInput {
            name: "task-reregister".to_string(),
            project_id: proj.id.clone(),
            parallelism: 1,
            ..Default::default()
        })
        .await
        .unwrap();
    let alloc = domain::Allocation {
        id: "alloc-alive-1".to_string(),
        task_id: task.id.clone(),
        machine_code: "m-hb-guard".to_string(),
        role: "standalone".to_string(),
        status: "running".to_string(),
        agent_url: "http://10.0.0.10:19700".to_string(),
        allocated_at: Utc::now(),
        ..Default::default()
    };
    repo.create_allocation(alloc).await.unwrap();
    let mut running_m = repo.get_machine("m-hb-guard").await.unwrap();
    running_m.execution_status = "running".to_string();
    running_m.current_execution_id = "alloc-alive-1".to_string();
    running_m.current_task_id = task.id.clone();
    repo.upsert_machine(running_m).await.unwrap();

    // 同一 agent_instance_id 更换 IP 后重注册
    let reregistered = bridge_svc
        .register_machine(domain::Machine {
            machine_code: "m-hb-guard".to_string(),
            hostname: "hb-host".to_string(),
            os_type: "Win10".to_string(),
            advertise_host: "10.0.0.99".to_string(),
            api_port: 19700,
            agent_instance_id: "inst-alive-01".to_string(),
            mac_address: "aa:bb:cc:dd:ee:10".to_string(),
            mac_addresses: vec!["aa:bb:cc:dd:ee:10".to_string()],
            screen_available: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(reregistered.advertise_host, "10.0.0.99");
    assert_eq!(reregistered.execution_status, "running");
    assert_eq!(reregistered.current_execution_id, "alloc-alive-1");
    assert_eq!(
        repo.get_allocation("alloc-alive-1").await.unwrap().status,
        "running",
        "same agent_instance_id re-register must NOT kill active allocation"
    );

    // 若 agent_instance_id 发生变化（进程真正重启），则必须立即回收旧活跃租约
    bridge_svc
        .register_machine(domain::Machine {
            machine_code: "m-hb-guard".to_string(),
            hostname: "hb-host".to_string(),
            os_type: "Win10".to_string(),
            advertise_host: "10.0.0.99".to_string(),
            api_port: 19700,
            agent_instance_id: "inst-restarted-02".to_string(),
            mac_address: "aa:bb:cc:dd:ee:10".to_string(),
            mac_addresses: vec!["aa:bb:cc:dd:ee:10".to_string()],
            screen_available: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        repo.get_allocation("alloc-alive-1").await.unwrap().status,
        "failed",
        "new agent_instance_id restart MUST reclaim stale allocation"
    );
}

#[tokio::test]
async fn collect_command_failure_immediately_aborts_entire_distributed_task_and_cancels_other_workers(
) {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    fw_svc.ensure_default_frameworks().await.unwrap();
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let bridge_svc = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let disp = Arc::new(Dispatcher::new(
        Arc::clone(&repo),
        Arc::clone(&tokens),
        "http://127.0.0.1:8080/api/v1/open",
        Duration::from_secs(30),
    ));
    bridge_svc.set_dispatcher(Arc::clone(&disp));

    // 启动 mock PZAgent 监听取消回调，验证其他正在执行的 Worker 会被立即下发 /cancel
    let cancelled_allocs: Arc<std::sync::Mutex<Vec<String>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let cancelled_clone = Arc::clone(&cancelled_allocs);
    let mock_app = Router::new().route(
        "/api/v1/agent/executions/{alloc_id}/cancel",
        post(
            move |axum::extract::Path(alloc_id): axum::extract::Path<String>| {
                let cancelled = Arc::clone(&cancelled_clone);
                async move {
                    cancelled.lock().unwrap().push(alloc_id);
                    Json(json!({ "ok": true }))
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = listener.local_addr().unwrap();
    let mock_server = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_app).await;
    });

    // 注册 3 台在线机器（m-1 负责收集，m-2 正在并跑，m-3 为剩余空闲候选机）
    for code in ["m-col-1", "m-col-2", "m-col-3"] {
        bridge_svc
            .register_machine(domain::Machine {
                machine_code: code.to_string(),
                hostname: code.to_string(),
                os_type: "Win10".to_string(),
                advertise_host: mock_addr.ip().to_string(),
                api_port: mock_addr.port() as i32,
                agent_instance_id: format!("inst-{code}"),
                screen_available: true,
                ..Default::default()
            })
            .await
            .unwrap();
    }

    // 创建一个支持分布式用例队列的框架与项目
    let fw = fw_svc
        .register(domain::Framework {
            name: "pytest-collect-abort".to_string(),
            display_name: "Pytest Collect Abort".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
                case_queue_distributed: true,
                ..Default::default()
            },
            execution_spec: domain::ExecutionSpec {
                commands: domain::StageCommands {
                    collect: domain::OSCommandSet {
                        default: "pytest --collect-only --testx-collect".to_string(),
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
            name: "proj-collect-abort".to_string(),
            framework_name: fw.name,
            support_distributed: true,
            machine_codes: vec![
                "m-col-1".to_string(),
                "m-col-2".to_string(),
                "m-col-3".to_string(),
            ],
            ..Default::default()
        })
        .await
        .unwrap();

    let task = bridge_svc
        .create_task(CreateTaskInput {
            name: "task-collect-abort".to_string(),
            project_id: proj.id.clone(),
            parallelism: 2,
            ..Default::default()
        })
        .await
        .unwrap();

    // 为 m-col-1（收集机）与 m-col-2（并发等待/执行机）建立活跃租约与 token
    let agent_url = format!("http://{mock_addr}");
    for (alloc_id, code) in [("alloc-col-1", "m-col-1"), ("alloc-col-2", "m-col-2")] {
        repo.create_allocation(domain::Allocation {
            id: alloc_id.to_string(),
            task_id: task.id.clone(),
            machine_code: code.to_string(),
            role: "worker".to_string(),
            status: "running".to_string(),
            agent_url: agent_url.clone(),
            allocated_at: Utc::now(),
            ..Default::default()
        })
        .await
        .unwrap();
    }
    let (tok_w2, _) = tokens
        .issue(
            &task.id,
            "alloc-col-2",
            "m-col-2",
            "worker",
            Duration::from_secs(600),
        )
        .await
        .unwrap();

    // 即使旧版插件在报错前已经把部分用例塞进队列（queue_state = ready），收集命令退出码非 0 仍必须立即中止整次任务！
    repo.register_cases(
        &task.id,
        &[domain::CaseResult {
            case_id: "c-partial".to_string(),
            case_key: "tests/test_ok.py::test_a".to_string(),
            display_name: "test_a".to_string(),
            status: "pending".to_string(),
            ..Default::default()
        }],
        true,
    )
    .await
    .unwrap();

    // m-col-1 收集阶段失败退出（典型：pytest import error -> exit_code=2）
    bridge_svc
        .handle_execution_lifecycle(LifecycleInput {
            task_id: task.id.clone(),
            execution_id: "alloc-col-1".to_string(),
            machine_code: "m-col-1".to_string(),
            phase: "exited".to_string(),
            stage: "collect".to_string(),
            exit_code: Some(2),
            batches_completed: 0,
            cancelled: false,
            timed_out: false,
            error_message: "用例收集命令执行失败 (exit_code=Some(2))".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    mock_server.abort();

    // 1. 整次任务必须立刻变为 error 终态（不得继续让 m-col-2 跑或把任务重派给 m-col-3）
    let updated_task = repo.get_task(&task.id).await.unwrap();
    assert_eq!(updated_task.status, "error");
    assert_eq!(updated_task.result, "error");
    assert!(
        updated_task.error_message.contains("用例收集命令执行失败")
            && updated_task.error_message.contains("已中止整次任务"),
        "error_message={}",
        updated_task.error_message
    );
    assert!(updated_task.completed_at.is_some());

    // 2. 其他活跃 Worker（alloc-col-2）必须立即收到取消请求，且其 run_token 已被吊销
    let cancelled = cancelled_allocs.lock().unwrap().clone();
    assert_eq!(cancelled, vec!["alloc-col-2".to_string()]);
    assert!(
        tokens.verify(&tok_w2, &task.id).await.is_err(),
        "worker 2 token must be revoked after collect failure"
    );

    // 3. 收集机 m-col-1 立即释放回 idle，且后续对账绝不再派发 m-col-3
    assert_eq!(
        repo.get_machine("m-col-1").await.unwrap().execution_status,
        "idle"
    );
    disp.reconcile_once().await;
    let final_allocs = repo.list_allocations_by_task(&task.id).await.unwrap();
    assert!(
        !final_allocs.iter().any(|a| a.machine_code == "m-col-3"),
        "aborted task must never dispatch to remaining candidate machine m-col-3"
    );
}

#[tokio::test]
async fn test_allure_server_backfills_missing_cases_and_dispatches_shard_artifact_kind() {
    use axum::extract::Multipart;
    use std::io::Read as _;

    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    let bridge_svc = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let open_svc = Arc::new(OpenRunService::new(Arc::clone(&repo), Arc::clone(&tokens)));

    let uploaded_zips: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));
    let uploaded_zips_ref = Arc::clone(&uploaded_zips);
    let mock_allure_router = Router::new()
        .route(
            "/api/result",
            post(move |mut mp: Multipart| {
                let store = Arc::clone(&uploaded_zips_ref);
                async move {
                    while let Ok(Some(field)) = mp.next_field().await {
                        if field.name() == Some("allure_results") {
                            let bytes = field.bytes().await.unwrap();
                            store.lock().unwrap().push(bytes.to_vec());
                        }
                    }
                    let idx = store.lock().unwrap().len();
                    (
                        StatusCode::OK,
                        Json(json!({ "uuid": format!("uuid-backfill-{idx}") })),
                    )
                }
            }),
        )
        .route(
            "/api/report",
            post(|Json(body): Json<Value>| async move {
                let uuid = body["uuid"].as_str().unwrap_or("unknown");
                (
                    StatusCode::OK,
                    Json(json!({ "url": format!("http://10.0.10.121:8000/reports/{uuid}") })),
                )
            }),
        );
    let mock_allure = common::TestServer::spawn(mock_allure_router).await;

    let dispatched: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let mock_agent_router = Router::new()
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
    let mock_agent = common::TestServer::spawn(mock_agent_router).await;

    let disp = Arc::new(Dispatcher::new(
        Arc::clone(&repo),
        Arc::clone(&tokens),
        "http://127.0.0.1:8080/api/v1/open",
        Duration::from_secs(30),
    ));
    bridge_svc.set_dispatcher(Arc::clone(&disp));
    open_svc.set_dispatcher(Arc::clone(&disp));

    // 刻意不填 execution_spec.shard_artifact_kind，验证旧数据库配置自动回退为 "allure_results"
    fw_svc
        .register(domain::Framework {
            name: "mr-legacy-db".to_string(),
            display_name: "Legacy MarkRunner".to_string(),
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
                aggregate_config: domain::ReportAggregationConfig {
                    mode: "allure_server".to_string(),
                    allure_server_url: mock_allure.base_url.clone(),
                    ..Default::default()
                },
                commands: domain::StageCommands {
                    collect: domain::OSCommandSet {
                        default: "markrunner run --testx-collect".to_string(),
                        ..Default::default()
                    },
                    run: domain::OSCommandSet {
                        default: "markrunner run --testx-allure-shard".to_string(),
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
            name: "backfill-demo".to_string(),
            framework_name: "mr-legacy-db".to_string(),
            support_distributed: true,
            machine_codes: vec!["m-bf-1".to_string()],
            ..Default::default()
        })
        .await
        .unwrap();

    bridge_svc
        .register_machine(domain::Machine {
            machine_code: "m-bf-1".to_string(),
            hostname: "host-bf-1".to_string(),
            os_type: "windows".to_string(),
            arch: "amd64".to_string(),
            advertise_host: mock_agent.host.clone(),
            api_port: mock_agent.port as i32,
            execution_status: "idle".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    // 场景 1：分布式任务 3 条终态用例，仅 1 条有原生分片 -> 自动补齐 2 条 synthetic result
    let task = bridge_svc
        .create_task(CreateTaskInput {
            name: "allure-backfill-dist".to_string(),
            project_id: proj.id.clone(),
            parallelism: 1,
            ..Default::default()
        })
        .await
        .unwrap();

    disp.reconcile_once().await;
    let (w_tok_raw, w_alloc_id) = {
        let log = dispatched.lock().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(
            log[0]["shard_artifact_kind"],
            json!("allure_results"),
            "worker payload must inherit shard_artifact_kind=allure_results"
        );
        (
            log[0]["run_token"].as_str().unwrap().to_string(),
            log[0]["execution_id"].as_str().unwrap().to_string(),
        )
    };
    let w_tok = tokens
        .verify(&format!("Bearer {w_tok_raw}"), &task.id)
        .await
        .unwrap();

    open_svc
        .register_cases(
            &w_tok,
            vec![
                domain::CaseResult {
                    case_key: "tests/test_mix.py::test_native_ok".to_string(),
                    ..Default::default()
                },
                domain::CaseResult {
                    case_key: "tests/test_mix.py::test_crashed_timeout".to_string(),
                    ..Default::default()
                },
                domain::CaseResult {
                    case_key: "tests/test_mix.py::TestCls::test_lost_shard_fail".to_string(),
                    ..Default::default()
                },
            ],
            true,
        )
        .await
        .unwrap();

    open_svc
        .batch_upsert_cases(
            &w_tok,
            "",
            vec![
                domain::CaseResult {
                    case_key: "tests/test_mix.py::test_native_ok".to_string(),
                    status: "passed".to_string(),
                    execution_time: Some(1.2),
                    ..Default::default()
                },
                domain::CaseResult {
                    case_key: "tests/test_mix.py::test_crashed_timeout".to_string(),
                    status: "error".to_string(),
                    error_message: "TimeoutError: exceeded 300s\nline 2 trace".to_string(),
                    execution_time: Some(300.0),
                    ..Default::default()
                },
                domain::CaseResult {
                    case_key: "tests/test_mix.py::TestCls::test_lost_shard_fail".to_string(),
                    status: "failed".to_string(),
                    error_message: "AssertionError: 1 != 2".to_string(),
                    execution_time: Some(2.5),
                    ..Default::default()
                },
            ],
        )
        .await
        .unwrap();

    // 仅上传 1 条原生 Allure 结果（模拟其余 2 条因超时强杀/分片丢失未写入 Allure JSON）
    let shard_zip = common::build_test_zip(&[(
        "native-1-result.json",
        r#"{"uuid":"native-1","name":"test_native_ok","fullName":"tests.test_mix#test_native_ok","status":"passed"}"#,
    )]);
    open_svc
        .save_shard(&w_tok, "allure_results", "b1.zip", "b1", &shard_zip)
        .await
        .unwrap();

    bridge_svc
        .handle_execution_lifecycle(LifecycleInput {
            execution_id: w_alloc_id,
            task_id: task.id.clone(),
            machine_code: "m-bf-1".to_string(),
            phase: "exited".to_string(),
            stage: "run".to_string(),
            exit_code: Some(0),
            ..Default::default()
        })
        .await
        .unwrap();

    disp.reconcile_once().await;

    let mut final_task = bridge_svc.get_task(&task.id).await.unwrap();
    for _ in 0..50 {
        if domain::is_terminal_task_status(&final_task.status) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        final_task = bridge_svc.get_task(&task.id).await.unwrap();
    }
    assert_eq!(final_task.status, "completed");
    assert_eq!(
        final_task.result_url,
        "http://10.0.10.121:8000/reports/uuid-backfill-1"
    );
    assert!(
        final_task.summary.contains("自动补写 2 条缺失用例"),
        "summary should report synthetic backfill count: {}",
        final_task.summary
    );

    let merged_bytes = uploaded_zips.lock().unwrap()[0].clone();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(merged_bytes)).unwrap();
    let mut result_files = Vec::new();
    let mut synthetic_statuses = std::collections::HashMap::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let name = entry.name().to_string();
        if name.ends_with("-result.json") {
            let mut text = String::new();
            entry.read_to_string(&mut text).unwrap();
            let v: Value = serde_json::from_str(&text).unwrap();
            result_files.push(name);
            synthetic_statuses.insert(
                v["fullName"].as_str().unwrap_or_default().to_string(),
                v["status"].as_str().unwrap_or_default().to_string(),
            );
        }
    }
    assert_eq!(
        result_files.len(),
        3,
        "merged report must contain all 3 cases"
    );
    assert_eq!(
        synthetic_statuses
            .get("tests.test_mix#test_native_ok")
            .map(String::as_str),
        Some("passed")
    );
    assert_eq!(
        synthetic_statuses
            .get("tests/test_mix.py::test_crashed_timeout")
            .map(String::as_str),
        Some("broken")
    );
    assert_eq!(
        synthetic_statuses
            .get("tests/test_mix.py::TestCls::test_lost_shard_fail")
            .map(String::as_str),
        Some("failed")
    );

    // 场景 2：纯单机框架（oneshot）在 run 阶段超时且 0 分片上传 -> 仍应通过终态用例补写生成 Allure 报告
    fw_svc
        .register(domain::Framework {
            name: "pytest-standalone-srv".to_string(),
            display_name: "Pytest Standalone Allure".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
                report_link: true,
                case_queue_distributed: false,
                shard_artifacts: true,
                ..Default::default()
            },
            execution_spec: domain::ExecutionSpec {
                aggregate_config: domain::ReportAggregationConfig {
                    mode: "allure_server".to_string(),
                    allure_server_url: mock_allure.base_url.clone(),
                    ..Default::default()
                },
                commands: domain::StageCommands {
                    run: domain::OSCommandSet {
                        default: "pytest --alluredir=allure-results".to_string(),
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
    let standalone_proj = bridge_svc
        .create_project(domain::Project {
            name: "backfill-standalone".to_string(),
            framework_name: "pytest-standalone-srv".to_string(),
            support_distributed: false,
            machine_codes: vec!["m-bf-1".to_string()],
            ..Default::default()
        })
        .await
        .unwrap();
    let task2 = bridge_svc
        .create_task(CreateTaskInput {
            name: "allure-standalone-timeout".to_string(),
            project_id: standalone_proj.id.clone(),
            parallelism: 1,
            ..Default::default()
        })
        .await
        .unwrap();

    disp.reconcile_once().await;
    let (s_tok_raw, s_alloc_id) = {
        let log = dispatched.lock().unwrap();
        let last = log.last().unwrap();
        assert_eq!(last["role"], json!("standalone"));
        assert_eq!(last["shard_artifact_kind"], json!("allure_results"));
        (
            last["run_token"].as_str().unwrap().to_string(),
            last["execution_id"].as_str().unwrap().to_string(),
        )
    };
    let s_tok = tokens
        .verify(&format!("Bearer {s_tok_raw}"), &task2.id)
        .await
        .unwrap();
    open_svc
        .batch_upsert_cases(
            &s_tok,
            "",
            vec![
                domain::CaseResult {
                    case_key: "tests/test_s.py::test_1".to_string(),
                    status: "passed".to_string(),
                    ..Default::default()
                },
                domain::CaseResult {
                    case_key: "tests/test_s.py::test_2".to_string(),
                    status: "error".to_string(),
                    error_message: "timed out".to_string(),
                    ..Default::default()
                },
            ],
        )
        .await
        .unwrap();

    // 不上传任何 shard，且 run 阶段超时退出
    bridge_svc
        .handle_execution_lifecycle(LifecycleInput {
            execution_id: s_alloc_id,
            task_id: task2.id.clone(),
            machine_code: "m-bf-1".to_string(),
            phase: "exited".to_string(),
            stage: "run".to_string(),
            exit_code: Some(124),
            timed_out: true,
            error_message: "框架执行超时 (30s)".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    let mut final_task2 = bridge_svc.get_task(&task2.id).await.unwrap();
    for _ in 0..50 {
        if domain::is_terminal_task_status(&final_task2.status) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        final_task2 = bridge_svc.get_task(&task2.id).await.unwrap();
    }
    assert_eq!(
        final_task2.result_url, "http://10.0.10.121:8000/reports/uuid-backfill-2",
        "standalone timeout task with terminal cases must still publish synthetic Allure report"
    );
    assert!(
        final_task2.summary.contains("自动补写 2 条缺失用例"),
        "summary2={}",
        final_task2.summary
    );
}

#[tokio::test]
async fn test_data_consistency_monotonic_task_partial_machine_project_and_backoff() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    fw_svc.ensure_default_frameworks().await.unwrap();
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let dispatcher = Arc::new(Dispatcher::new(
        Arc::clone(&repo),
        Arc::clone(&tokens),
        "http://127.0.0.1:18090/api/v1/open",
        Duration::from_secs(30),
    ));
    bridge.set_dispatcher(Arc::clone(&dispatcher));

    // 1) 创建项目与测试机
    let proj = bridge
        .create_project(domain::Project {
            name: "consistency-proj".to_string(),
            framework_name: "pytest".to_string(),
            support_distributed: true,
            ..Default::default()
        })
        .await
        .unwrap();

    // 绑定到一个不可达端口的在线测试机
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_port = listener.local_addr().unwrap().port() as i32;
    drop(listener);

    bridge
        .register_machine(domain::Machine {
            machine_code: "m-race-1".to_string(),
            hostname: "host-race-1".to_string(),
            os_type: "linux".to_string(),
            arch: "x86_64".to_string(),
            advertise_host: "127.0.0.1".to_string(),
            api_port: dead_port,
            agent_instance_id: "inst-1".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    // 2) update_project_fields(false) 绝不覆写并发 set_machine_projects 绑定
    repo.set_machine_projects("m-race-1", std::slice::from_ref(&proj.id))
        .await
        .unwrap();
    let mut stale_proj = proj.clone();
    stale_proj.description = "updated description".to_string();
    stale_proj.machine_codes.clear(); // 模拟旧快照缺少新绑定
    let saved_proj = bridge
        .update_project_fields(stale_proj, false)
        .await
        .unwrap();
    assert!(
        saved_proj.machine_codes.iter().any(|c| c == "m-race-1"),
        "update_project_fields(false) must preserve machine binding"
    );

    // 3) 心跳局部更新绝不抹掉 AI 排障租约、控制台租期与备注
    bridge
        .update_machine(
            "m-race-1",
            testx::service::UpdateMachineInput {
                description: Some("keep-me".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let leased = bridge
        .acquire_ai_diagnostic_lease("m-race-1", "ai-sess-1", 30)
        .await
        .unwrap();
    assert_eq!(leased.ai_diag_session_id, "ai-sess-1");
    assert_eq!(leased.execution_status, "maintenance");
    let console_until = Utc::now() + chrono::Duration::minutes(10);
    repo.update_machine_console_activity("m-race-1", Some(console_until))
        .await
        .unwrap();

    // 模拟 Agent 以 idle 上报心跳
    let (after_hb, _) = bridge
        .machine_heartbeat(domain::Machine {
            machine_code: "m-race-1".to_string(),
            hostname: "host-race-1".to_string(),
            advertise_host: "127.0.0.1".to_string(),
            api_port: dead_port,
            execution_status: "idle".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(after_hb.ai_diag_session_id, "ai-sess-1");
    assert_eq!(after_hb.execution_status, "maintenance");
    assert_eq!(after_hb.description, "keep-me");
    assert!(after_hb.hci_console_active_until.is_some());

    // 释放租约让机器回到 idle 参与不可达退避测试
    let released = bridge
        .release_ai_diagnostic_lease("m-race-1", "ai-sess-1", None)
        .await
        .unwrap();
    assert_eq!(released.execution_status, "idle");

    // 4) 不可达测试机退避测试：连续 5 次 reconcile_once 只产生 1 条取消的分配记录（且带 released_at）
    let task = bridge
        .create_task(CreateTaskInput {
            name: "backoff-task".to_string(),
            project_id: proj.id.clone(),
            parallelism: 1,
            ..Default::default()
        })
        .await
        .unwrap();
    for _ in 0..5 {
        dispatcher.reconcile_once().await;
    }
    let allocs = repo.list_allocations_by_task(&task.id).await.unwrap();
    assert_eq!(
        allocs.len(),
        1,
        "unreachable machine must enter exponential backoff after first failure"
    );
    assert_eq!(allocs[0].status, "cancelled");
    assert!(allocs[0].released_at.is_some());
    assert!(dispatcher.is_machine_backed_off("m-race-1"));

    // 5) 任务终态单调不可逆：取消后不能回退到 preparing/running，也不能新建活跃租约
    let cancelled = bridge.cancel_task(&task.id, "user abort").await.unwrap();
    assert_eq!(cancelled.status, "cancelled");
    let mut stale_task = task.clone();
    stale_task.status = "preparing".to_string();
    assert!(
        matches!(
            repo.update_task(stale_task).await,
            Err(StoreError::Conflict)
        ),
        "cancelled task must reject reversion to preparing"
    );
    let mut overwrite_terminal = cancelled.clone();
    overwrite_terminal.status = "completed".to_string();
    assert!(
        matches!(
            repo.update_task(overwrite_terminal).await,
            Err(StoreError::Conflict)
        ),
        "cancelled task must reject overwrite by another terminal status"
    );
    assert!(
        matches!(
            repo.create_allocation(domain::Allocation {
                id: "late-alloc".to_string(),
                task_id: task.id.clone(),
                machine_code: "m-race-1".to_string(),
                role: "worker".to_string(),
                status: "allocated".to_string(),
                allocated_at: Utc::now(),
                ..Default::default()
            })
            .await,
            Err(StoreError::Conflict)
        ),
        "cancelled task must reject new active allocation"
    );
    let final_t = repo.get_task(&task.id).await.unwrap();
    assert_eq!(final_t.status, "cancelled");
}

#[tokio::test]
async fn test_distributed_preferred_machine_prefers_when_ready_and_falls_back_when_unavailable() {
    let repo: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let fw_svc = Arc::new(FrameworkService::new(Arc::clone(&repo)));
    fw_svc.ensure_default_frameworks().await.unwrap();
    let tokens = Arc::new(TokenService::new(Arc::clone(&repo)));
    let bridge = Arc::new(BridgeService::new(Arc::clone(&repo), Arc::clone(&tokens)));
    let dispatcher = Arc::new(Dispatcher::new(
        Arc::clone(&repo),
        Arc::clone(&tokens),
        "http://127.0.0.1:18090/api/v1/open",
        Duration::from_secs(60),
    ));
    bridge.set_dispatcher(Arc::clone(&dispatcher));

    // 启动轻量模拟 PZAgent，记录收到的派发请求
    type DispatchLog = Arc<Mutex<Vec<(String, String, bool)>>>;
    let dispatched: DispatchLog = Arc::new(Mutex::new(Vec::new()));
    let state_dispatched = Arc::clone(&dispatched);
    let agent_router = Router::new()
        .route(
            "/api/v1/agent/executions",
            post(
                |State(log): State<DispatchLog>, Json(body): Json<Value>| async move {
                    let task_id = body["task_id"].as_str().unwrap_or("").to_string();
                    let exec_id = body["execution_id"].as_str().unwrap_or("").to_string();
                    let has_collect = !body["collect_command"]
                        .as_str()
                        .unwrap_or("")
                        .trim()
                        .is_empty();
                    log.lock().unwrap().push((task_id, exec_id, has_collect));
                    (StatusCode::ACCEPTED, Json(json!({"ok": true})))
                },
            ),
        )
        .with_state(state_dispatched);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port() as i32;
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, agent_router).await;
    });

    let proj = bridge
        .create_project(domain::Project {
            name: "dist-pref-proj".to_string(),
            framework_name: "pytest".to_string(),
            support_distributed: true,
            ..Default::default()
        })
        .await
        .unwrap();

    // 1. 场景 A：分布式任务 parallelism=3 指定了一个已关机/离线的首选主节点（如源模板机），
    //    其余 3 台在线空闲克隆机不得死锁，应立即全部派发
    repo.upsert_machine(domain::Machine {
        machine_code: "m-tpl-offline".to_string(),
        hostname: "tpl-offline".to_string(),
        os_type: "linux".to_string(),
        agent_status: "offline".to_string(),
        execution_status: "unknown".to_string(),
        hci_cluster_id: "c-1".to_string(),
        hci_vm_id: "vm-tpl".to_string(),
        hci_power_state: domain::HCI_POWER_STOPPED.to_string(),
        last_heartbeat_at: Utc::now() - ChronoDuration::minutes(10),
        ..Default::default()
    })
    .await
    .unwrap();
    repo.set_machine_projects("m-tpl-offline", std::slice::from_ref(&proj.id))
        .await
        .unwrap();

    for code in ["m-clone-1", "m-clone-2", "m-clone-3"] {
        bridge
            .register_machine(domain::Machine {
                machine_code: code.to_string(),
                hostname: code.to_string(),
                os_type: "linux".to_string(),
                advertise_host: "127.0.0.1".to_string(),
                api_port: port,
                agent_instance_id: format!("inst-{code}"),
                ..Default::default()
            })
            .await
            .unwrap();
        repo.set_machine_projects(code, std::slice::from_ref(&proj.id))
            .await
            .unwrap();
    }

    let t_fallback = bridge
        .create_task(CreateTaskInput {
            name: "dist-pref-fallback".to_string(),
            project_id: proj.id.clone(),
            parallelism: 3,
            preferred_machine_code: "m-tpl-offline".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    dispatcher.reconcile_once().await;

    let allocs_a = repo.list_allocations_by_task(&t_fallback.id).await.unwrap();
    assert_eq!(
        allocs_a.len(),
        3,
        "distributed task must fall back to all 3 online clones when preferred master is offline"
    );
    let t_a_after = repo.get_task(&t_fallback.id).await.unwrap();
    assert_eq!(t_a_after.status, "preparing");
    bridge.cancel_task(&t_fallback.id, "cleanup").await.unwrap();

    // 2. 场景 B：当首选主节点（按字母序排在最后）本身在线空闲时，分布式任务 parallelism=2 必须优先选它做首机收集者，
    //    并在同一轮内一并派发第 2 台工作机
    for code in ["m-clone-1", "m-clone-2", "m-clone-3"] {
        bridge.update_machine_status(code, "idle").await.unwrap();
    }
    bridge
        .register_machine(domain::Machine {
            machine_code: "m-z-master".to_string(),
            hostname: "m-z-master".to_string(),
            os_type: "linux".to_string(),
            advertise_host: "127.0.0.1".to_string(),
            api_port: port,
            agent_instance_id: "inst-z-master".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();
    repo.set_machine_projects("m-z-master", std::slice::from_ref(&proj.id))
        .await
        .unwrap();
    dispatched.lock().unwrap().clear();

    let t_prefer = bridge
        .create_task(CreateTaskInput {
            name: "dist-pref-ready".to_string(),
            project_id: proj.id.clone(),
            parallelism: 2,
            preferred_machine_code: "m-z-master".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    dispatcher.reconcile_once().await;

    let allocs_b = repo.list_allocations_by_task(&t_prefer.id).await.unwrap();
    assert_eq!(allocs_b.len(), 2, "expected 2 allocations in same tick");
    assert_eq!(
        allocs_b[0].machine_code, "m-z-master",
        "ready preferred master must be allocated FIRST even when alphabetically last"
    );
    let z_alloc_id = allocs_b[0].id.clone();
    assert!(
        dispatched
            .lock()
            .unwrap()
            .iter()
            .any(|(tid, eid, has_collect)| tid == &t_prefer.id
                && eid == &z_alloc_id
                && *has_collect),
        "ready preferred master must receive the collector assignment"
    );
    bridge.cancel_task(&t_prefer.id, "cleanup").await.unwrap();

    // 3. 场景 C：单机模式 parallelism=1 指定离线机器，依然保持严格等待，不得漂移到其他空闲机
    for code in ["m-clone-1", "m-clone-2", "m-clone-3", "m-z-master"] {
        bridge.update_machine_status(code, "idle").await.unwrap();
    }
    let t_single = bridge
        .create_task(CreateTaskInput {
            name: "single-strict-pref".to_string(),
            project_id: proj.id.clone(),
            parallelism: 1,
            preferred_machine_code: "m-tpl-offline".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    dispatcher.reconcile_once().await;

    let allocs_c = repo.list_allocations_by_task(&t_single.id).await.unwrap();
    assert!(
        allocs_c.is_empty(),
        "standalone parallelism=1 task must strictly wait for its preferred machine"
    );

    server_handle.abort();
}
