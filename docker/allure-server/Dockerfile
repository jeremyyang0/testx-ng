# ==============================================================================
# TestX NG Allure 3 报告生成 Sidecar（Node.js 22 Alpine + 官方 Allure 3 CLI）
# 兼容接口：POST /api/result、POST /api/report、GET /reports/<uuid>/、GET /healthz
# ==============================================================================

ARG NODE_IMAGE=mirror.gcr.io/library/node:22-alpine
FROM ${NODE_IMAGE}

ARG NPM_REGISTRY=https://registry.npmmirror.com

WORKDIR /app

COPY package.json package-lock.json* ./
RUN npm config set registry "${NPM_REGISTRY}" && \
    npm install --omit=dev --no-audit --no-fund && \
    npm cache clean --force

COPY server.mjs ./

ENV ALLURE_SERVER_HOST=0.0.0.0 \
    ALLURE_SERVER_PORT=8000 \
    ALLURE_RESULTS_DIR=/data/results \
    ALLURE_REPORTS_DIR=/data/reports \
    ALLURE_MAX_CONCURRENCY=2 \
    ALLURE_GENERATE_TIMEOUT_SECS=600 \
    ALLURE_MAX_UPLOAD_MB=4096 \
    ALLURE_MAX_EXTRACTED_MB=8192 \
    ALLURE_NODE_MAX_OLD_SPACE_MB=4096 \
    ALLURE_REPORT_TTL_DAYS=30 \
    TZ=Asia/Shanghai

RUN mkdir -p /data/results /data/reports

EXPOSE 8000

HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=3 \
    CMD node -e "fetch('http://127.0.0.1:8000/healthz').then(r=>process.exit(r.ok?0:1)).catch(()=>process.exit(1))"

ENTRYPOINT ["node", "/app/server.mjs"]
