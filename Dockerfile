# ==============================================================================
# TestX NG 生产多阶段镜像（Go 执行内核 + M2 能力驱动 Web 控制台，单镜像 ~25MB）
# ==============================================================================

FROM node:22-alpine AS web-builder
ARG NPM_REGISTRY=https://registry.npmmirror.com
WORKDIR /web
COPY web/package.json web/package-lock.json* ./
RUN npm config set registry "${NPM_REGISTRY}" && npm install --no-audit --no-fund
COPY web/ ./
RUN npm run build

FROM golang:1.24-alpine AS go-builder
ARG GOPROXY=https://goproxy.cn,direct
ENV GOPROXY=${GOPROXY} \
    CGO_ENABLED=0
WORKDIR /src
COPY go.mod go.sum ./
RUN go mod download
COPY cmd ./cmd
COPY internal ./internal
COPY migrations ./migrations
RUN go build -trimpath -ldflags="-s -w" -o /out/testx ./cmd/server

FROM alpine:3.21
RUN apk add --no-cache ca-certificates tzdata wget && \
    cp /usr/share/zoneinfo/Asia/Shanghai /etc/localtime && \
    echo "Asia/Shanghai" > /etc/timezone
WORKDIR /app
COPY --from=go-builder /out/testx /app/testx
COPY --from=web-builder /web/dist /app/web/dist

ENV TESTX_SERVER_ADDR=:8080 \
    TESTX_WEB_DIST_DIR=/app/web/dist \
    TZ=Asia/Shanghai

EXPOSE 8080

HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=3 \
    CMD wget -qO- http://127.0.0.1:8080/healthz >/dev/null 2>&1 || exit 1

ENTRYPOINT ["/app/testx"]
