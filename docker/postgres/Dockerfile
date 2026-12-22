# 基于 postgres:16-alpine 原位集成 pgvector v0.8.0（保持与现有 testx_ng_pgdata 卷 100% 一致的 PG16 musl locale）
FROM postgres:16-alpine

ARG PGVECTOR_VERSION=0.8.0

RUN sed -i 's|dl-cdn.alpinelinux.org|mirrors.aliyun.com|g' /etc/apk/repositories && \
    apk add --no-cache --virtual .build-deps \
        build-base \
        curl \
        tar && \
    curl -fsSL "https://github.com/pgvector/pgvector/archive/refs/tags/v${PGVECTOR_VERSION}.tar.gz" -o /tmp/pgvector.tar.gz && \
    tar -xzf /tmp/pgvector.tar.gz -C /tmp && \
    cd "/tmp/pgvector-${PGVECTOR_VERSION}" && \
    make OPTFLAGS="" with_llvm=no && \
    make with_llvm=no install && \
    cd / && \
    rm -rf /tmp/pgvector.tar.gz "/tmp/pgvector-${PGVECTOR_VERSION}" && \
    apk del .build-deps
