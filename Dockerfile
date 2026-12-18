# Two-service build: produces one image per binary via --target.
#   docker build --target proxy   -t ocp-proxy .
#   docker build --target console -t ocp-console .

FROM --platform=$BUILDPLATFORM rust:1.95.0-bookworm AS chef
WORKDIR /app
RUN cargo install cargo-chef --locked --version 0.1.71
COPY . .

FROM chef AS planner
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
ARG BIN
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json
COPY . .
RUN cargo build --release --locked --bin "$BIN" \
    && cp "target/release/$BIN" /app/bin

FROM debian:bookworm-slim AS base
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -r -u 10001 ocp
USER ocp

FROM base AS proxy
# Containers must listen on all interfaces for `docker run -p` port publishing.
ENV OCP_EDGE_BIND=0.0.0.0:8080
COPY --from=builder /app/bin /usr/local/bin/opencode-go-proxy
ENTRYPOINT ["opencode-go-proxy"]

FROM base AS console
USER root
RUN mkdir -p /data && chown 10001:10001 /data
USER ocp
ENV OCP_CONSOLE_BIND=0.0.0.0:8081
ENV OCP_DATABASE_URL=sqlite:///data/account.sqlite
VOLUME ["/data"]
COPY --from=builder /app/bin /usr/local/bin/opencode-go-console
ENTRYPOINT ["opencode-go-console"]
