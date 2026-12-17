# testx-ng — 中心化测试框架编排内核与能力驱动控制台（Rust + React）

新一代 `testx` 是语言无关、契约驱动的中心化测试执行平台内核与 Web 控制台：

- **技术栈**：Rust（`Axum 0.8` + `utoipa` OpenAPI 3.1 / Scalar UI + `sqlx 0.8` PostgreSQL 16 + `casbin` RBAC + `rustls`）+ React 19 / TypeScript / Vite / Tailwind CSS v4。
- **权威 OpenAPI 3.1 契约**：
  - [`api/openapi/open-run-v1.yaml`](./api/openapi/open-run-v1.yaml)（v1.2.0）：开放给任意测试框架直连的 HTTP 协议（Core、平台原生 `xrun` 用例队列 `cases:register` / `batches:claim` / `heartbeat` / `settle`、`cases:batch`、多机 `shards` 分片产物、`custom_coordinator`）。
  - [`api/openapi/agent-bridge-v1.yaml`](./api/openapi/agent-bridge-v1.yaml)（v1.2.0）：与 [jeremyyang0/pzagent-ng](https://github.com/jeremyyang0/pzagent-ng) 之间的单机桥接协议。
- **核心能力**：
  - **中心化框架管理与能力驱动 UI**：框架声明能力清单、跨 OS 阶段命令配方（`setup`/`collect`/`run`/`aggregate`）与参数 Schema；任务创建时冻结能力快照，驱动项目约束、创建表单与任务详情展示（支持零插件裸跑退出码兜底）。
  - **平台原生 `xrun` 分布式引擎**：PostgreSQL `FOR UPDATE SKIP LOCKED` 动态抢占、自适应尾部批次衰减、三层无进展服务端看门狗、进程崩溃/强杀精准定责与同批未跑用例无损续跑、失败用例免收集重跑。
  - **全链路运维与质量治理**：执行模板与 Cron 定时调度、AES-256-GCM 私有 Git 凭据与 Webhook 通知、托管静态报告直开、测试机运维控制面（维护模式 / NDJSON 远程调试 / 流式文件管理 / 原子自升级）、失败分析归因工作流与 14 天质量趋势 / Flaky 用例统计。
  - **标准框架插件与多语言示例**：[`plugins/pytest-testx`](./plugins/pytest-testx)（独立可发布的 Python `pytest` 插件）、[`examples/pytest-open-run`](./examples/pytest-open-run) 与 [`examples/playwright-open-run`](./examples/playwright-open-run)（Node.js `@playwright/test` + Blob 分片合并）。

> 关联项目：[jeremyyang0/pzproc](https://github.com/jeremyyang0/pzproc)（Rust 进程树底座 & Python SDK） · [jeremyyang0/pzagent-ng](https://github.com/jeremyyang0/pzagent-ng)（Rust 单机桥接端）
> 生产切流与旧架构下线指南：[`docs/MIGRATION_CUTOVER.md`](./docs/MIGRATION_CUTOVER.md)

## Docker Compose 一键启动（Rust 内核 + React 控制台 + PostgreSQL 16 + Allure 3 Sidecar）

```bash
docker compose up -d --build
# Web 控制台:       http://127.0.0.1:18090/
# OpenAPI 3.1 文档: http://127.0.0.1:18090/docs
# Allure 3 Sidecar: http://127.0.0.1:18091/healthz（容器内地址 http://allure-server:8000）
```

## 本地开发

```bash
# 1. 运行 Rust 后端单元与集成测试 & 启动（未配 TESTX_DATABASE_URL 时自动使用内存存储）
cargo test
cargo run --bin testx

# 2. 启动前端开发服务
cd web && npm install && npm run dev
```
