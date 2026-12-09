# TestX 平台与 PZAgent 生产切流与旧架构下线手册

本手册用于指导从历史 `Platform/TestX`（Python/FastAPI + RabbitMQ，默认端口 `13100`）与 `MiddleWare/pzagent`（Python Agent）平滑切流至新一代 `testx-ng`（Go + PostgreSQL 16 + React，默认端口 `18090`）与 `pzagent-ng`（Rust + `pzproc-core`），并在双跑验收完成后安全归档旧服务。

> [!IMPORTANT]
> 切流期间旧集群（端口 `13100`）与新集群（端口 `18090`）保持物理端口、数据库与容器完全隔离，支持按项目、按机池灰度并行双跑，随时可零风险回退。

---

## 一、生产切流前提条件

在启动切流前，确认以下组件均已就绪：

1. **进程底座（`pzproc`）**：
   - Release：`https://github.com/jeremyyang0/pzproc/releases/tag/v0.1.0`
   - 已包含 Windows 7 SP1 x64+（`win_amd64`）与 Linux glibc 2.17+（`manylinux2014_x86_64`）双平台 `cp38-abi3` Python Wheel。
   - 现有 `markrunner` 无需立即改造框架架构，即可通过可选依赖享受 Rust 进程树防孤儿管理。
2. **单机执行端（`pzagent-ng`）**：
   - Release：`https://github.com/jeremyyang0/pzagent-ng/releases/tag/v0.1.0`
   - 已包含 `pzagent-0.1.0-windows-x86_64.exe`（Windows 7 SP1 / 10 / 11 x64）与 `pzagent-0.1.0-linux-x86_64`（glibc 2.17+，覆盖 CentOS 7 / Kylin V10 / UOS 20 / Ubuntu / Debian）。
3. **编排平台与控制台（`testx-ng`）**：
   - 通过 `NG/testx/docker-compose.yml` 启动（单二进制 Go 服务内置 React 控制台 + PostgreSQL 16，无需 RabbitMQ/Celery/Redis）。
   - 生产环境建议配置以下环境变量：
     - `TESTX_AUTH_ENABLED=true`
     - `TESTX_ADMIN_USERNAME` / `TESTX_ADMIN_PASSWORD` / `TESTX_JWT_SECRET`
     - `TESTX_CREDENTIAL_KEY`（32 字节密钥，用于 AES-256-GCM 加密 Git 凭据）
     - `TESTX_OPEN_API_BASE_URL` / `TESTX_PUBLIC_BASE_URL`（对外可达地址，确保测试机与托管报告直连访问）
     - `TESTX_ARTIFACT_TTL_DAYS=30`（分片与报告保留周期）
4. **标准框架插件（`pytest-testx`）**：
   - 源码位于 `NG/testx/plugins/pytest-testx/`，可打为纯 Python Wheel（`pytest_testx-0.1.0-py3-none-any.whl`）发布至内网 PyPI，支持 Python 3.8+。

---

## 二、分阶段切流清单

### 阶段 1：测试机池双端共存与灰度接入

Rust `pzagent` 默认监听端口 `19710`（可通过 `--listen` 自定义），不与旧 Python Agent 端口冲突，可在同一台测试机并行运行：

1. **Windows 7 / 10 / 11 测试机**：
   - 下载 `pzagent-0.1.0-windows-x86_64.exe` 至 `C:\pzagent\pzagent.exe`。
   - 使用 `NG/pzagent/deploy/install-windows-service.ps1` 注册为系统服务或计划任务，指向新平台：
     ```powershell
     .\install-windows-service.ps1 `
       -BinaryPath "C:\pzagent\pzagent.exe" `
       -PlatformUrl "http://<testx-ng-host>:18090" `
       -AdvertiseHost "<machine-lan-ip>" `
       -Port 19710
     ```
2. **Linux / 麒麟 Kylin / 统信 UOS 测试机**：
   - 下载 `pzagent-0.1.0-linux-x86_64` 至 `/usr/local/bin/pzagent` 并 `chmod +x`。
   - 复制 `NG/pzagent/deploy/pzagent.service` 至 `/etc/systemd/system/`，配置 `TESTX_PLATFORM_URL` 后执行 `systemctl enable --now pzagent`。
3. **验证上线**：
   - 在新控制台 `/test/machines` 确认机器状态为 `空闲`、OS/MAC/IP/分辨率/CPU/内存/磁盘指标正常刷新。
   - 对每台机器抽检「维护模式开关」「NDJSON 远程调试」「文件浏览」，确认平台直连控制面链路畅通。

### 阶段 2：基础配置与测试项目迁移

1. **凭据与通知（`/system/settings`）**：
   - 录入私有 Git 仓库 HTTPS Token 或用户名密码凭据（AES-256-GCM 落库加密）。
   - 配置企业微信 / 钉钉 / 飞书 / 通用 Webhook 通知并点击「测试发送」验证。
2. **框架管理（`/test/framework`）**：
   - 确认预置框架（`pytest`、`playwright`、`shell`）或自定义框架的跨 OS 命令配方（`setup` / `collect` / `run` / `aggregate`）与能力开关。
   - 若项目使用 `pytest` 分布式执行，安装 `pytest-testx` 并在 `run` 配方中开启 `--testx`。
3. **项目与执行模板（`/project/management` & `/test/templates`）**：
   - 创建对应项目、绑定框架、仓库地址、Git 凭据与默认并发度。
   - 将旧平台的定时回归任务按 Cron 表达式迁移至 `/test/templates`（先关闭 Cron，手动触发一次验收后再开启）。

### 阶段 3：双跑验收（建议 1～2 个回归周期）

逐项目完成以下验收项后再关闭旧平台对应定时任务：

- [ ] **单机与多机分布式**：并发度 `>= 2` 任务各节点均正确抢占批次，无用例遗漏或重复执行。
- [ ] **崩溃自愈**：人为强杀单节点测试进程后，平台看门狗能精准归责当前用例并将同批剩余用例自动转交其他节点续跑。
- [ ] **产物与报告**：分片打包下载与聚合后的托管 HTML 报告（`/reports/{task_id}/index.html`）可在浏览器直接打开。
- [ ] **免收集重跑**：在失败任务详情页勾选失败用例触发重跑，无需重新执行 `collect` 阶段。
- [ ] **质量趋势与失败归因**：`/workbench` 正确展示 14 天趋势与 Flaky 用例统计；`/test/failures` 归因并标记「已解决」后待处理失败数准确更新。
- [ ] **Agent 在线升级**：在 `/test/machines` 验证单机 SHA-256 校验与无中断原子自升级。

---

## 三、旧架构安全下线与归档步骤

当全部业务项目在 `testx-ng` 连续稳定运行满 1～2 个完整回归周期后，按以下顺序执行旧架构下线：

1. **冻结旧平台入口**：
   - 关闭旧平台（端口 `13100`）中的所有定时调度任务，将旧控制台置为只读公告期（保留历史报告查询 30 天）。
2. **备份旧数据库与历史报告**：
   - 对旧 PostgreSQL（`testx-qa-*-postgres-1`）执行 `pg_dump` 归档，并将历史报告目录打包冷备至对象存储或归档盘。
3. **停用测试机上的旧 Python Agent**：
   - 确认无旧平台在途任务后，在各测试机停止并卸载旧 `MiddleWare/pzagent` 进程/服务，仅保留 Rust `pzagent`。
4. **停止旧服务容器并归档仓库**：
   - 仅在确认公告期满且备份可恢复后，于旧部署目录执行 `docker compose down` 停止旧服务栈（包含旧 backend、frontend、worker、relay、scheduler、rabbitmq）。
   - 将原仓库中 `Platform/TestX` 与 `MiddleWare/pzagent` 标记为只读归档状态，后续迭代统一在 `jeremyyang0/testx-ng`、`jeremyyang0/pzagent-ng`、`jeremyyang0/pzproc` 三个独立仓库推进。
