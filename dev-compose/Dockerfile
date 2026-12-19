# Dev images built from locally compiled release binaries — no Rust toolchain.
# Build the binaries first at the repo root:
#   cargo gc build --release --locked --bins
# then compose copies them straight out of target/release/ (the build context
# is the repo root; Dockerfile.dockerignore strips everything else).
#
#   docker compose --env-file .env.stage up --build   (see docker-compose.yml)

FROM debian:bookworm-slim AS base
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -r -u 10001 ocp

FROM base AS proxy
USER ocp
COPY --chmod=755 target/release/opencode-go-proxy /usr/local/bin/opencode-go-proxy
# Containers listen on all interfaces for port publishing; the compose
# network already restricts reachability.
ENV OCP_EDGE_BIND=0.0.0.0:8080
EXPOSE 8080
ENTRYPOINT ["opencode-go-proxy"]

FROM base AS console
USER ocp
COPY --chmod=755 target/release/opencode-go-console /usr/local/bin/opencode-go-console
ENV OCP_CONSOLE_BIND=0.0.0.0:8081
EXPOSE 8081
ENTRYPOINT ["opencode-go-console"]
