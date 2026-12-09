# pytest 对接 TestX Open Run Protocol v1.1.0 参考示例

本示例展示原生 `pytest` 如何在**零第三方依赖**（仅使用 Python 标准库 `urllib.request`）下，以不到 160 行代码完整对接 TestX NG 开放 HTTP 协议：

- **形态 A（零插件裸跑）**：不加载 `pytest_testx`，直接运行 `pytest`，由 `pzagent` 采集实时日志并按退出码自动兜底收敛任务终态。
- **形态 B（单机完整能力）**：加载 `-p pytest_testx`，自动上报 `case_results`（收集 `pending` + 增量终态 `cases:batch`）、支持 `case_retry`（自动读取 `TESTX_RETRY_TARGETS_FILE`）与主动 `/finish`。
- **形态 C（平台原生 `xrun` 多机分布式）**：
  - `collect` 阶段运行 `pytest --collect-only -p pytest_testx --testx-collect` 调用 `/cases:register` 建队列；
  - `execute` 阶段由 `pzagent` 以 `batch_worker` 模式自动认领批次并注入 `TESTX_BATCH_CASES_FILE` / `TESTX_BATCH_ID`，每次只跑领到的一小批用例并上报结果。
  - 若任务被取消导致平台吊销 `run_token`（返回 HTTP `409`），插件立刻触发 `session.shouldstop` 优雅停跑。
