# TestX NG Allure 3 Report Sidecar

基于 `node:22-alpine` 与官方 Allure 3 CLI 的轻量报告聚合生成 Sidecar，无需 Java/JRE。

## 接口协议

- `GET /healthz`：健康检查（返回引擎版本、当前并发与队列状态）
- `POST /api/result`：`multipart/form-data` 上传 Allure 结果压缩包（兼容字段名 `allure_results` 与 `allureResults`），返回 `{"uuid": "..."}`
- `POST /api/report`：JSON 请求体 `{"uuid": "..."}`（兼容 Allure2 `{"results": ["..."]}`），排队调用 `allure generate` 生成 HTML 报告，返回 `{"uuid": "...", "url": "..."}`
- `GET /reports/<uuid>/`：直接访问生成的静态 HTML 报告（在 Docker Compose 场景下也通过共享卷 `testx_ng_reports` 由 `testx` 主服务同端口 `/reports/<uuid>/index.html` 直接提供）

## 环境变量

| 变量 | 默认值 | 说明 |
| :--- | :--- | :--- |
| `ALLURE_SERVER_PORT` | `8000` | 监听端口 |
| `ALLURE_RESULTS_DIR` | `/data/results` | 临时解压的结果目录（生成后自动清理） |
| `ALLURE_REPORTS_DIR` | `/data/reports` | 生成的 HTML 报告目录（与 `testx` 共享卷） |
| `ALLURE_PUBLIC_BASE_URL` | 空（自动按 Host 推导） | 报告访问基础 URL；Compose 中默认继承 `TESTX_PUBLIC_BASE_URL` |
| `ALLURE_MAX_CONCURRENCY` | `2` | 并发 `allure generate` 上限（防止多任务并发 OOM） |
| `ALLURE_GENERATE_TIMEOUT_SECS` | `180` | 单次报告生成超时（秒） |
| `ALLURE_REPORT_TTL_DAYS` | `30` | 报告保留天数（`0` 表示由 `testx` 统一清理共享卷） |
| `ALLURE_KEEP_RESULTS` | `false` | 生成后是否保留原始解压结果目录 |
