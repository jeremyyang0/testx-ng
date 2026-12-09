# Playwright (`@playwright/test`) 对接 TestX Open Run Protocol v1.2.0 参考示例

本示例在**零改动 `NG/testx`（Go）与 `NG/pzagent`（Rust）代码**的前提下，展示标准 Node.js/TypeScript Playwright 测试工程如何通过不到 180 行零依赖 JS Reporter 完整接入 TestX NG：

- **零插件裸跑**：直接运行 `npx playwright test`，由 `pzagent` 采集实时日志并按退出码自动兜底收敛。
- **平台原生 `xrun` 多机分布式真浏览器测试**：
  - `collect` 阶段：`playwright test --list` 经 `testx-reporter.mjs` 调用 `POST /cases:register` 注册全量 `file:line` 用例；
  - `execute` 阶段：多台 Rust `pzagent` 以 `batch_worker` 模式动态抢占批次，通过 `testx-driver.mjs` 将 `TESTX_BATCH_CASES_FILE` 直接喂给 `playwright test` 执行，并实时上报 `running` / 终态；
  - **多机报告分片聚合（`shard_artifacts`）**：每批同时启用 Playwright 原生 `blob` Reporter，并在 `onEnd` 中流式上传至 `POST /runs/{task_id}/shards`，最终经 `playwright merge-reports --reporter=html` 合并成单份完整 HTML 报告；
  - **防挂死与同批无损续跑**：浏览器用例挂死时由平台看门狗吊销批次，`pzproc-core` 的 Job Object 同步清空 Node + Chromium 整棵进程树，同批后续用例无损续跑。
