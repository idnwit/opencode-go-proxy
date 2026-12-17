# opencode-go-proxy

A multi-tenant key-pool gateway for coding inference. It fronts a pool of
**opencode-go** subscription keys, rotates them across company members,
enforces per-member quota, and meters usage — without storing prompt content.

Coding agents (Claude Code, Codex, Pi) connect unchanged through pass-through
Anthropic Messages, OpenAI Responses, and OpenAI Chat Completions endpoints.

## What it does

- **Key pool**: sticky round-robin over upstream keys, failover on 429/5xx
  before the first downstream byte, cooldowns, invalid-credential latching,
  quota-tier awareness from upstream meters.
- **Accounts and quota**: members mint their own downstream tokens. Admins set
  multi-dimensional quota (cost in micro-USD as the primary dimension, token
  caps as hard ceilings, optional per-model caps) privately or via teams.
  Exhaustion rejects with `429` naming the dimension and reset date.
- **Metering**: exact cost extraction from upstream `usage.opencode`
  extensions on streaming and non-streaming responses; byte-identical
  forwarding — metering never touches the stream.
- **Console**: server-rendered dark UI (Clerk sign-in or dev mode) — member
  dashboard, token self-service, request history; admin members, teams, key
  pool, fleet usage through htmx routes under `/admin/*`.
- **Two services**: the inference proxy is a thin routing edge; the console
  service combines the htmx web UI, account core, and durable SQLite storage.
  The only service API is `/proxy/*`.

```mermaid
flowchart LR
    Agent[Coding agent] --> Proxy[opencode-go-proxy]
    Proxy -->|/proxy validate / report / sync| Console[opencode-go-console]
    Browser[Browser] -->|htmx UI and /admin/*| Console
    Console --> DB[(SQLite /data/account.sqlite)]
    Proxy --> Upstream[opencode-go upstream]
```

## Quickstart with Docker

Images publish to `ghcr.io/idnwit/ocp-{proxy,console}` on release.

```sh
# Local quickstart: both containers share loopback networking so the proxy can
# reach the console over http://127.0.0.1:8081. Outside loopback, inter-service
# traffic requires HTTPS; set OCP_CONSOLE_SERVICE_URL=https://... there.

# 1. console service — htmx UI, account core, durable SQLite under /data
docker run -d --name ocp-console --network host \
  -e OCP_CONSOLE_BIND=127.0.0.1:8081 \
  -v ocp-console-data:/data \
  -e OCP_SERVICE_TOKEN_PROXY=$(openssl rand -hex 24) \
  -e OCP_UPSTREAM_KEYS=oc_sk_your-real-key-here \
  -e OCP_DEV_AUTH_EMAIL=you@example.com \
  ghcr.io/idnwit/ocp-console:latest

# 2. inference proxy — no key material in its config; keys arrive via sync
docker run -d --name ocp-proxy --network host \
  -e OCP_EDGE_BIND=127.0.0.1:8080 \
  -e OCP_CONSOLE_SERVICE_URL=http://127.0.0.1:8081 \
  -e OCP_SERVICE_TOKEN_PROXY=<same as above> \
  ghcr.io/idnwit/ocp-proxy:latest
```

`--network host` is the local-development setup (Linux, or Docker Desktop with
host networking enabled). The console container needs the `/data` volume and
`OCP_SERVICE_TOKEN_PROXY`; dev mode defaults bootstrap admins to the dev email.
The images bind `0.0.0.0` by default so port publishing works when you set an
HTTPS console URL or run behind a TLS proxy.

Open `http://localhost:8081`, create a downstream token on the Tokens page,
then point your agent at the proxy:

```sh
ANTHROPIC_BASE_URL=http://localhost:8080/anthropic \
ANTHROPIC_AUTH_TOKEN=ocp_your-downstream-token \
claude -p "hello"
```

## Quickstart with binaries

Download `opencode-go-{proxy,console}-v*-x86_64-unknown-linux-musl.tar.gz`
from the [releases page](https://github.com/idnwit/opencode-go-proxy/releases),
extract, and run the two binaries with the same environment variables as
above. Default binds: proxy `127.0.0.1:8080`, console `127.0.0.1:8081`.

## Configuration

### Console service

| Variable | Required | Meaning |
|---|---|---|
| `OCP_SERVICE_TOKEN_PROXY` | yes | bearer token authorizing the proxy `/proxy/*` API (≥32 chars) |
| `OCP_UPSTREAM_KEYS` | no | comma-separated upstream key material, atomic positional `boot-key-N` boot seeding; conflicts fail closed, removal leaves stored keys |
| `OCP_ACCOUNT_DB_PATH` | no | SQLite path; default `ocp-account.sqlite`, image uses `/data/account.sqlite` |
| `OCP_CONSOLE_BIND` | no | listen address, default `127.0.0.1:8081` |
| `OCP_PUBLIC_BASE_URL` | no | public console origin for redirects, default `http://127.0.0.1:8081` |
| `OCP_BOOTSTRAP_ADMIN_EMAILS` | Clerk mode | comma-separated emails granted admin at provisioning; required in Clerk mode, defaults to the dev email when unset in dev mode |
| `OCP_CLERK_FRONTEND_API` / `OCP_CLERK_BACKEND_API` / `OCP_CLERK_SECRET_KEY` / `OCP_CLERK_SIGN_IN_URL` | Clerk mode | all four required together in Clerk mode |
| `OCP_DEV_AUTH_EMAIL` | dev only | bypass Clerk, sign in as this email; combining it with any Clerk variable fails closed. Never set in production |

The console image declares `VOLUME /data`; attach a volume to keep state across container replacement.
Accounts, tokens, quotas, teams, memberships, usage records, and key metadata survive restarts.
New SQLite files are created mode `0600`; existing files with group/other permissions fail closed on Unix.

### Inference proxy

| Variable | Required | Meaning |
|---|---|---|
| `OCP_CONSOLE_SERVICE_URL` | no | console service base URL, default `http://127.0.0.1:8081`; HTTPS or loopback HTTP, `/proxy/*` appended |
| `OCP_SERVICE_TOKEN_PROXY` | yes | only required service secret (≥32 chars); must match the console service |
| `OCP_UPSTREAM_BASE_URL` | no | upstream provider base URL override |
| `OCP_USER_AGENT` | no | upstream user-agent prefix, default `opencode-go-proxy/0.1` |
| `OCP_EDGE_BIND` | no | listen address, default `127.0.0.1:8080` |
| `OCP_POOL_SYNC_INTERVAL_SECS` | no | pool sync interval, default 10 |
| `OCP_METER_POLL_INTERVAL_SECS` | no | upstream meter poll interval, default 60 |
| `OCP_INJECT_INCLUDE_USAGE` | no | inject `stream_options.include_usage` on chat completions, default true |

## Roadmap

| Step | Scope | Status |
|---|---|---|
| R0 | Rules and architecture skeleton | done |
| R1 | Core specs (downstream, key pool, accounts, metering) | done |
| R2 | Key pool and pass-through core | done — byte-identical streaming, failover, sticky sessions |
| R3 | Metering and usage records | done — exact cost extraction, micro-USD |
| R4 | Quota enforcement | done — multi-dimensional virtual quota |
| R5 | Console (Clerk/dev auth, tokens, usage, teams, key pool UI) | done — incl. runtime key management |
| R6 | End-to-end proof | done — harness plus real Claude Code, Codex, and Pi clients |
| R7 | Service split | done — later consolidated into two services |
| R8 | Thin console completion | done — admin mutations and key-pool view via htmx |
| R9 | Durable storage adapter | done — SQLite landed; retention and schema migration TBD |
| R10 | Hardening | planned — bounded report queue, audit log, meter concurrency |
| R11 | Console/account merge | in progress — two-service runtime, `/proxy/*` API, htmx-only admin UI |

## Development

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
```

Specs lead behavior: see [AGENTS.md](AGENTS.md) and `docs/specs/`. Crate
boundaries follow [BRICKIE.md](BRICKIE.md).

## Security baseline

- Provider tokens live only in configuration or environment variables.
- Secrets never enter logs, panic messages, error bodies, snapshots, or tests.
- Key material crosses service boundaries only over TLS or loopback.
- Raw prompts and completions are never stored; usage records carry counts
  and cost only.
