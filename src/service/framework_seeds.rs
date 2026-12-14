use serde_json::json;
use std::collections::BTreeMap;

use crate::domain;
use crate::service::{FrameworkService, ServiceResult};
use crate::store::StoreError;

/// 返回系统启动时按名称幂等初始化的标准测试框架清单（MarkRunner 与 Pytest）。
pub fn default_framework_seeds() -> Vec<domain::Framework> {
    vec![
        domain::Framework {
            name: "markrunner".to_string(),
            display_name: "MarkRunner".to_string(),
            description: "基于 MarkRunner + pytest-testx 的分布式 Allure 测试框架".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
                case_retry: true,
                report_link: true,
                case_queue_distributed: true,
                shard_artifacts: true,
                custom_coordinator: false,
            },
            execution_spec: domain::ExecutionSpec {
                shell: "auto".to_string(),
                workdir: ".".to_string(),
                env: BTreeMap::from([("PYTHONUNBUFFERED".to_string(), "1".to_string())]),
                commands: domain::StageCommands {
                    collect: domain::OSCommandSet {
                        default:
                            "markrunner run --no-report --ignore-job-start --testx-collect {{cli_args}}"
                                .to_string(),
                        ..Default::default()
                    },
                    run: domain::OSCommandSet {
                        default:
                            "markrunner run --no-report --no-clean-alluredir --testx-allure-shard {{cli_args}}"
                                .to_string(),
                        env: BTreeMap::from([("TESTX_ENABLE_SHARDS".to_string(), "1".to_string())]),
                        ..Default::default()
                    },
                    aggregate: domain::OSCommandSet {
                        default: "pytest-testx-aggregate-allure".to_string(),
                        env: BTreeMap::from([
                            ("TESTX_REPORT_BACKEND".to_string(), "hosted".to_string()),
                            ("TESTX_REPORT_TYPE".to_string(), "allure".to_string()),
                            ("TESTX_ALLURE_SERVER_URL".to_string(), String::new()),
                            ("TESTX_ALLURE_SERVER_VERSION".to_string(), "3".to_string()),
                        ]),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            },
            params: vec![
                domain::ParamSpec {
                    key: "-k".into(),
                    label: "关键字".into(),
                    description: "按用例名称关键词筛选，支持 and/or/not 逻辑表达式".into(),
                    field_type: "string".into(),
                    apply_stage: "both".into(),
                    clear_on_retry: true,
                    sort_order: 1,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "-p".into(),
                    label: "用例路径".into(),
                    description: "指定用例文件或目录路径".into(),
                    field_type: "string".into(),
                    apply_stage: "both".into(),
                    clear_on_retry: true,
                    sort_order: 2,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "-m".into(),
                    label: "用例标签".into(),
                    description: "按标签表达式筛选用例，支持 and/or/not".into(),
                    field_type: "string".into(),
                    apply_stage: "both".into(),
                    clear_on_retry: true,
                    sort_order: 3,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "-w".into(),
                    label: "工作目录".into(),
                    description: "覆盖框架内部工作目录（默认使用项目目录）".into(),
                    field_type: "string".into(),
                    apply_stage: "both".into(),
                    sort_order: 4,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "--reruns".into(),
                    label: "失败重跑次数".into(),
                    description: "单条用例失败时的框架级自动重跑次数".into(),
                    field_type: "int".into(),
                    apply_stage: "run".into(),
                    default_value: Some(json!(0)),
                    sort_order: 5,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "--timeout".into(),
                    label: "单用例超时(秒)".into(),
                    description: "单条用例执行超时上限".into(),
                    field_type: "int".into(),
                    apply_stage: "run".into(),
                    default_value: Some(json!(300)),
                    sort_order: 6,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "-n".into(),
                    label: "本地多进程".into(),
                    description: "单机多核并行数（如 auto 或具体数字）".into(),
                    field_type: "string".into(),
                    apply_stage: "run".into(),
                    sort_order: 7,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "--job-start".into(),
                    label: "会话前钩子".into(),
                    description: "MarkRunner 会话级前置命令，与平台任务级 Setup 独立".into(),
                    field_type: "string".into(),
                    apply_stage: "run".into(),
                    sort_order: 8,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "--job-end".into(),
                    label: "会话后钩子".into(),
                    description: "MarkRunner 会话级后置命令，与平台任务级 Teardown 独立".into(),
                    field_type: "string".into(),
                    apply_stage: "run".into(),
                    sort_order: 9,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "--record-failed-num".into(),
                    label: "录屏起始次".into(),
                    description: "从第几次重跑开始录制失败视频".into(),
                    field_type: "int".into(),
                    apply_stage: "run".into(),
                    sort_order: 10,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "--cmd-only".into(),
                    label: "仅执行命令".into(),
                    description: "仅执行指定命令驱动模式".into(),
                    field_type: "string".into(),
                    apply_stage: "run".into(),
                    clear_on_retry: true,
                    sort_order: 11,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "--zentao-testtask-id".into(),
                    label: "禅道测试单 ID".into(),
                    description: "关联禅道测试单 ID 用于用例结果回填".into(),
                    field_type: "string".into(),
                    apply_stage: "run".into(),
                    clear_on_retry: true,
                    sort_order: 12,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "--backfill-mode".into(),
                    label: "测试单回填模式".into(),
                    description: "禅道结果回填策略".into(),
                    field_type: "select".into(),
                    apply_stage: "run".into(),
                    options: vec![json!("passed-only"), json!("failed-only"), json!("all")],
                    sort_order: 13,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "--force-backfill".into(),
                    label: "强制覆盖回填".into(),
                    description: "强制覆盖测试单已有用例结果".into(),
                    field_type: "boolean".into(),
                    apply_stage: "run".into(),
                    default_value: Some(json!(false)),
                    sort_order: 14,
                    ..Default::default()
                },
            ],
            ..Default::default()
        },
        domain::Framework {
            name: "pytest".to_string(),
            display_name: "Pytest".to_string(),
            description: "标准 Pytest + pytest-testx 分布式测试框架".to_string(),
            is_active: true,
            capabilities: domain::FrameworkCapabilities {
                case_results: true,
                case_retry: true,
                report_link: true,
                case_queue_distributed: true,
                shard_artifacts: true,
                custom_coordinator: false,
            },
            execution_spec: domain::ExecutionSpec {
                shell: "auto".to_string(),
                workdir: ".".to_string(),
                env: BTreeMap::from([("PYTHONUNBUFFERED".to_string(), "1".to_string())]),
                commands: domain::StageCommands {
                    collect: domain::OSCommandSet {
                        default: "pytest --collect-only --testx-collect {{cli_args}}".to_string(),
                        ..Default::default()
                    },
                    run: domain::OSCommandSet {
                        default: "pytest --alluredir=.testx-allure-shard --testx-allure-shard {{cli_args}}"
                            .to_string(),
                        env: BTreeMap::from([("TESTX_ENABLE_SHARDS".to_string(), "1".to_string())]),
                        ..Default::default()
                    },
                    aggregate: domain::OSCommandSet {
                        default: "pytest-testx-aggregate-allure".to_string(),
                        env: BTreeMap::from([
                            ("TESTX_REPORT_BACKEND".to_string(), "hosted".to_string()),
                            ("TESTX_REPORT_TYPE".to_string(), "allure".to_string()),
                        ]),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            },
            params: vec![
                domain::ParamSpec {
                    key: "-k".into(),
                    label: "关键字".into(),
                    description: "按用例名称表达式筛选（pytest -k）".into(),
                    field_type: "string".into(),
                    apply_stage: "both".into(),
                    clear_on_retry: true,
                    sort_order: 1,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "-m".into(),
                    label: "标记表达式".into(),
                    description: "按 pytest mark 标签表达式筛选（pytest -m）".into(),
                    field_type: "string".into(),
                    apply_stage: "both".into(),
                    clear_on_retry: true,
                    sort_order: 2,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "--maxfail".into(),
                    label: "最大失败数".into(),
                    description: "累计失败达到指定条数后立即中止".into(),
                    field_type: "int".into(),
                    apply_stage: "run".into(),
                    sort_order: 3,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "--reruns".into(),
                    label: "失败重跑次数".into(),
                    description: "依赖 pytest-rerunfailures 插件的重跑次数".into(),
                    field_type: "int".into(),
                    apply_stage: "run".into(),
                    default_value: Some(json!(0)),
                    sort_order: 4,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "--tb".into(),
                    label: "回溯输出风格".into(),
                    description: "失败堆栈打印格式".into(),
                    field_type: "select".into(),
                    apply_stage: "run".into(),
                    default_value: Some(json!("short")),
                    options: vec![
                        json!("auto"),
                        json!("long"),
                        json!("short"),
                        json!("line"),
                        json!("native"),
                        json!("no"),
                    ],
                    sort_order: 5,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "-v".into(),
                    label: "详细输出".into(),
                    description: "开启 pytest verbose 详细日志".into(),
                    field_type: "boolean".into(),
                    apply_stage: "run".into(),
                    default_value: Some(json!(false)),
                    sort_order: 6,
                    ..Default::default()
                },
                domain::ParamSpec {
                    key: "-s".into(),
                    label: "关闭输出捕获".into(),
                    description: "实时打印用例标准输出".into(),
                    field_type: "boolean".into(),
                    apply_stage: "run".into(),
                    default_value: Some(json!(false)),
                    sort_order: 7,
                    ..Default::default()
                },
            ],
            ..Default::default()
        },
    ]
}

impl FrameworkService {
    /// 按名称幂等初始化默认 MarkRunner 与 Pytest 框架（已存在则跳过，绝不覆盖用户配置）。
    pub async fn ensure_default_frameworks(&self) -> ServiceResult<usize> {
        let mut created = 0;
        for fw in default_framework_seeds() {
            match self.repo.get_framework(&fw.name).await {
                Ok(_) => continue,
                Err(StoreError::NotFound) => {}
                Err(err) => return Err(err.into()),
            }
            let _ = self.register(fw).await?;
            created += 1;
        }
        Ok(created)
    }
}
