# `pytest-testx` — TestX NG Open Run Protocol v1.2 标准 Pytest 插件

零第三方运行时依赖（仅依赖 `pytest>=6.0`），通过 `pytest11` entry point 自动发现，适用于原生 `pytest` 与 `markrunner` 等任意基于 `pytest` 的测试工程。

## 核心能力
- **零侵入自动启用**：本地开发运行 `pytest` 时无环境变量则静默跳过；由 `pzagent` 调度启动时自动生效。
- **平台原生 `xrun` 分布式分片**：支持 `--testx-collect` 上报用例队列、按 `TESTX_BATCH_CASES_FILE` / `TESTX_RETRY_TARGETS_FILE` 精准执行批次或选中重跑。
- **实时定责与防僵尸**：每条用例开始即报 `running`，进程硬崩溃或看门狗强杀可精准定位肇事用例；收到 `401`/`409` token 吊销自动早停。
- **Allure 多机分片汇总**：开启 `TESTX_ENABLE_SHARDS=1`（或 `--testx-allure-shard`）后在 `pytest_unconfigure` 自动打包上传分片；配合内置 CLI `pytest-testx-aggregate-allure` 完成多机报告合并与回填。

## 安装与打包

```bash
pip install pytest-testx
# 或本地构建 wheel：
pip wheel --no-deps --no-build-isolation . -w dist
```

## TestX 框架配方示例

- **Collect**：`pytest --collect-only --testx-collect`
- **Batch Worker**：`pytest --alluredir=.testx-allure-shard --testx-allure-shard`
- **Aggregate（TestX 托管，默认）**：`pytest-testx-aggregate-allure`
- **Aggregate（外部 Allure Server 或双推）**：在 `aggregate` 阶段环境变量配置 `TESTX_REPORT_BACKEND=allure-server|both`、`TESTX_ALLURE_SERVER_URL=http://<host>:5050`、`TESTX_ALLURE_SERVER_VERSION=3`
