# ==============================================================================
# TestX NG 生产多阶段镜像（Rust + Axum 执行内核 + 能力驱动 Web 控制台）
# ==============================================================================

ARG NODE_IMAGE=mirror.gcr.io/library/node:22-alpine
ARG RUST_BUILDER_IMAGE=ghcr.io/pyo3/maturin:latest
ARG RUNTIME_IMAGE=mirror.gcr.io/library/debian:bookworm-slim

FROM ${NODE_IMAGE} AS web-builder
ARG NPM_REGISTRY=https://registry.npmmirror.com
WORKDIR /web
COPY web/package.json web/package-lock.json* ./
RUN npm config set registry "${NPM_REGISTRY}" && npm install --no-audit --no-fund
COPY web/ ./
RUN npm run build

FROM ${RUST_BUILDER_IMAGE} AS rust-builder
WORKDIR /src
ENV CARGO_REGISTRIES_CRATES_IO_PROTOCOL=sparse

COPY Cargo.toml Cargo.lock ./
COPY assets ./assets
COPY migrations ./migrations
COPY src ./src

RUN --mount=type=cache,id=testx-cargo-registry,target=/root/.cargo/registry \
    --mount=type=cache,id=testx-cargo-git,target=/root/.cargo/git \
    --mount=type=cache,id=testx-cargo-target,target=/src/target \
    cargo build --release --locked --bin testx && \
    cp /src/target/release/testx /out_testx

FROM ${RUNTIME_IMAGE}
RUN apt-get update && \
    apt-get install -y --no-install-recommends ca-certificates tzdata curl git && \
    ln -snf /usr/share/zoneinfo/Asia/Shanghai /etc/localtime && \
    echo "Asia/Shanghai" > /etc/timezone && \
    rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=rust-builder /out_testx /app/testx
COPY --from=web-builder /web/dist /app/web/dist

ENV TESTX_SERVER_ADDR=:8080 \
    TESTX_WEB_DIST_DIR=/app/web/dist \
    TZ=Asia/Shanghai

EXPOSE 8080

HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8080/healthz >/dev/null 2>&1 || exit 1

ENTRYPOINT ["/app/testx"]
