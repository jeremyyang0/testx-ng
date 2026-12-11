import type { Framework } from '@/lib/types'

export const MARKRUNNER_PRESET: Framework = {
  name: 'markrunner',
  display_name: 'MarkRunner',
  description: '基于 MarkRunner + pytest-testx 的分布式 Allure 测试框架',
  is_active: true,
  capabilities: {
    case_results: true,
    case_retry: true,
    report_link: true,
    case_queue_distributed: true,
    shard_artifacts: true,
    custom_coordinator: false,
  },
  execution_spec: {
    shell: 'auto',
    workdir: '.',
    env: { PYTHONUNBUFFERED: '1' },
    commands: {
      collect: {
        default: 'markrunner run --no-report --ignore-job-start --testx-collect {{cli_args}}',
      },
      run: {
        default: 'markrunner run --no-report --no-clean-alluredir --testx-allure-shard {{cli_args}}',
        env: { TESTX_ENABLE_SHARDS: '1' },
      },
      aggregate: {
        default: 'pytest-testx-aggregate-allure',
        env: {
          TESTX_REPORT_BACKEND: 'hosted',
          TESTX_REPORT_TYPE: 'allure',
          TESTX_ALLURE_SERVER_URL: '',
          TESTX_ALLURE_SERVER_VERSION: '3',
        },
      },
    },
  },
  params: [
    { key: '-k', label: '关键字', description: '按用例名称关键词筛选，支持 and/or/not 逻辑表达式', field_type: 'string', apply_stage: 'both', clear_on_retry: true, sort_order: 1 },
    { key: '-p', label: '用例路径', description: '指定用例文件或目录路径', field_type: 'string', apply_stage: 'both', clear_on_retry: true, sort_order: 2 },
    { key: '-m', label: '用例标签', description: '按标签表达式筛选用例，支持 and/or/not', field_type: 'string', apply_stage: 'both', clear_on_retry: true, sort_order: 3 },
    { key: '-w', label: '工作目录', description: '覆盖框架内部工作目录（默认使用项目目录）', field_type: 'string', apply_stage: 'both', sort_order: 4 },
    { key: '--reruns', label: '失败重跑次数', description: '单条用例失败时的框架级自动重跑次数', field_type: 'int', apply_stage: 'run', default_value: 0, sort_order: 5 },
    { key: '--timeout', label: '单用例超时(秒)', description: '单条用例执行超时上限', field_type: 'int', apply_stage: 'run', default_value: 300, sort_order: 6 },
    { key: '-n', label: '本地多进程', description: '单机多核并行数（如 auto 或具体数字）', field_type: 'string', apply_stage: 'run', sort_order: 7 },
    { key: '--job-start', label: '会话前钩子', description: 'MarkRunner 会话级前置命令，与平台任务级 Setup 独立', field_type: 'string', apply_stage: 'run', sort_order: 8 },
    { key: '--job-end', label: '会话后钩子', description: 'MarkRunner 会话级后置命令，与平台任务级 Teardown 独立', field_type: 'string', apply_stage: 'run', sort_order: 9 },
    { key: '--record-failed-num', label: '录屏起始次', description: '从第几次重跑开始录制失败视频', field_type: 'int', apply_stage: 'run', sort_order: 10 },
    { key: '--cmd-only', label: '仅执行命令', description: '仅执行指定命令驱动模式', field_type: 'string', apply_stage: 'run', clear_on_retry: true, sort_order: 11 },
    { key: '--zentao-testtask-id', label: '禅道测试单 ID', description: '关联禅道测试单 ID 用于用例结果回填', field_type: 'string', apply_stage: 'run', clear_on_retry: true, sort_order: 12 },
    { key: '--backfill-mode', label: '测试单回填模式', description: '禅道结果回填策略', field_type: 'select', apply_stage: 'run', options: ['passed-only', 'failed-only', 'all'], sort_order: 13 },
    { key: '--force-backfill', label: '强制覆盖回填', description: '强制覆盖测试单已有用例结果', field_type: 'boolean', apply_stage: 'run', default_value: false, sort_order: 14 },
  ],
}

export const PYTEST_PRESET: Framework = {
  name: 'pytest',
  display_name: 'Pytest',
  description: '标准 Pytest + pytest-testx 分布式测试框架',
  is_active: true,
  capabilities: {
    case_results: true,
    case_retry: true,
    report_link: true,
    case_queue_distributed: true,
    shard_artifacts: true,
    custom_coordinator: false,
  },
  execution_spec: {
    shell: 'auto',
    workdir: '.',
    env: { PYTHONUNBUFFERED: '1' },
    commands: {
      collect: {
        default: 'pytest --collect-only --testx-collect {{cli_args}}',
      },
      run: {
        default: 'pytest --alluredir=.testx-allure-shard --testx-allure-shard {{cli_args}}',
        env: { TESTX_ENABLE_SHARDS: '1' },
      },
      aggregate: {
        default: 'pytest-testx-aggregate-allure',
        env: {
          TESTX_REPORT_BACKEND: 'hosted',
          TESTX_REPORT_TYPE: 'allure',
        },
      },
    },
  },
  params: [
    { key: '-k', label: '关键字', description: '按用例名称表达式筛选（pytest -k）', field_type: 'string', apply_stage: 'both', clear_on_retry: true, sort_order: 1 },
    { key: '-m', label: '标记表达式', description: '按 pytest mark 标签表达式筛选（pytest -m）', field_type: 'string', apply_stage: 'both', clear_on_retry: true, sort_order: 2 },
    { key: '--maxfail', label: '最大失败数', description: '累计失败达到指定条数后立即中止', field_type: 'int', apply_stage: 'run', sort_order: 3 },
    { key: '--reruns', label: '失败重跑次数', description: '依赖 pytest-rerunfailures 插件的重跑次数', field_type: 'int', apply_stage: 'run', default_value: 0, sort_order: 4 },
    { key: '--tb', label: '回溯输出风格', description: '失败堆栈打印格式', field_type: 'select', apply_stage: 'run', default_value: 'short', options: ['auto', 'long', 'short', 'line', 'native', 'no'], sort_order: 5 },
    { key: '-v', label: '详细输出', description: '开启 pytest verbose 详细日志', field_type: 'boolean', apply_stage: 'run', default_value: false, sort_order: 6 },
    { key: '-s', label: '关闭输出捕获', description: '实时打印用例标准输出', field_type: 'boolean', apply_stage: 'run', default_value: false, sort_order: 7 },
  ],
}
