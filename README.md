# opencode-go-proxy

Multi-tenant key-pool gateway in Rust for **opencode-go** inference. It rotates upstream subscription keys, enforces per-member and team quotas, meters usage, and ships a server-rendered admin/member console.

Downstream agents (Claude Code, Codex, OpenCode, Pi) connect unchanged over Anthropic Messages, OpenAI Responses, and OpenAI Chat Completions.

```mermaid
flowchart LR
    Agent[Coding agent] --> Proxy[opencode-go-proxy]
    Proxy -->|/proxy validate / report / rollup / sync| Console[opencode-go-console]
    Browser[Browser] -->|htmx UI & /admin/*| Console
    Console --> DB[(SQLite)]
    Proxy --> Upstream[opencode-go upstream]
```

## Quickstart (Docker)

Images: `ghcr.io/idnwit/ocp-{proxy,console}`

```sh
# 1. Console service (UI + account core + SQLite)
docker run -d --name ocp-console --network host \
  -e OCP_CONSOLE_BIND=127.0.0.1:8081 \
  -v ocp-console-data:/data \
  -e OCP_SERVICE_TOKEN_PROXY=$(openssl rand -hex 24) \
  -e OCP_UPSTREAM_KEYS=oc_sk_your-real-key-here \
  -e OCP_DEV_AUTH_EMAIL=you@example.com \
  ghcr.io/idnwit/ocp-console:latest

# 2. Inference proxy (keys arrive via /proxy/pool/sync)
docker run -d --name ocp-proxy --network host \
  -e OCP_EDGE_BIND=127.0.0.1:8080 \
  -e OCP_CONSOLE_SERVICE_URL=http://127.0.0.1:8081 \
  -e OCP_SERVICE_TOKEN_PROXY=<same-token> \
  ghcr.io/idnwit/ocp-proxy:latest
```

Create a downstream token on `http://127.0.0.1:8081/tokens`. An admin must also create at least one model alias under `/admin/aliases`; aliases are the only client-facing inference models and form the operator-controlled support list. Existing bare model names can be preserved with same-name aliases; provider-prefixed names cannot become aliases because `/` is invalid there, so those clients need alias-legal replacement names. Then point your agent at `http://127.0.0.1:8080` using one of those alias ids:

```sh
ANTHROPIC_BASE_URL=http://127.0.0.1:8080/anthropic \
ANTHROPIC_AUTH_TOKEN=ocp_your-downstream-token \
claude --model <alias> -p "hello"
```

Prebuilt binaries (`opencode-go-{proxy,console}-v*-x86_64-unknown-linux-musl.tar.gz`) are on the [releases page](https://github.com/idnwit/opencode-go-proxy/releases).

## Configuration

### `opencode-go-console`

| Variable | Default / Required | Purpose |
|---|---|---|
| `OCP_SERVICE_TOKEN_PROXY` | **required** (≥32 chars) | Bearer token authorizing `/proxy/*` |
| `OCP_UPSTREAM_KEYS` | optional | Comma-separated upstream keys (`boot-key-N` boot seeding) |
| `OCP_DATABASE_URL` | `sqlite:ocp-account.sqlite` (`sqlite:///data/account.sqlite` in Docker) | Database URI (`sqlite:`, `postgres://`, `postgresql://`, `mysql://`) |
| `OCP_ACCOUNT_DB_PATH` | fallback when `OCP_DATABASE_URL` unset | Legacy SQLite file path (mode `0600`) |
| `OCP_CONSOLE_BIND` | `127.0.0.1:8081` | Listen address |
| `OCP_PUBLIC_BASE_URL` | `http://127.0.0.1:8081` | Public console origin |
| `OCP_BOOTSTRAP_ADMIN_EMAILS` | Clerk mode | Comma-separated initial admin emails |
| `OCP_CLERK_PUBLISHABLE_KEY` | Clerk mode, unless `OCP_CLERK_FRONTEND_API` set | `pk_test_`/`pk_live_` key encoding the Frontend API host |
| `OCP_CLERK_SECRET_KEY` | Clerk mode | `sk_test_`/`sk_live_` key matching the publishable key environment |
| `OCP_CLERK_FRONTEND_API` | derived from publishable key | Frontend API origin override; replaces the publishable key when set |
| `OCP_CLERK_BACKEND_API` | `https://api.clerk.com/v1` | Optional Clerk Backend API override |
| `OCP_CLERK_SIGN_IN_URL` | derived from standard FAPI | Optional Account Portal sign-in URL override; required for non-standard FAPI hosts |
| `OCP_DEV_AUTH_EMAIL` | dev only | Bypass Clerk as this email (never use in production) |

### `opencode-go-proxy`

| Variable | Default / Required | Purpose |
|---|---|---|
| `OCP_SERVICE_TOKEN_PROXY` | **required** (≥32 chars) | Must match console service |
| `OCP_CONSOLE_SERVICE_URL` | `http://127.0.0.1:8081` | Console base URL (HTTPS or loopback HTTP) |
| `OCP_EDGE_BIND` | `127.0.0.1:8080` | Listen address |
| `OCP_UPSTREAM_BASE_URL` | opencode-go default | opencode-go provider base URL override |
| `OCP_DEEPSEEK_BASE_URL` | DeepSeek production default | DeepSeek provider base URL override |
| `OCP_LOCAL_OPENAI_BASE_URL` | `http://127.0.0.1:8009` | Local OpenAI-compatible/ninfer-rs base URL override |
| `OCP_USER_AGENT` | `opencode-go-proxy/0.1` | Upstream User-Agent prefix |
| `OCP_POOL_SYNC_INTERVAL_SECS` | `10` | Pool sync interval |
| `OCP_METER_POLL_INTERVAL_SECS` | `60` | Upstream usage & free-models poll interval |
| `OCP_INJECT_INCLUDE_USAGE` | `true` | Inject `stream_options.include_usage` on chat completions |

## Local OpenAI-compatible provider

The `local-openai` provider targets an unauthenticated ninfer-rs/OpenAI-compatible server. Add it in the console key pool with any non-empty printable placeholder credential (it is only local pool identity material and is never sent upstream) and optional JSON config such as:

```json
{"base_url":"http://10.10.0.116:8009"}
```

When `base_url` is omitted the proxy uses `OCP_LOCAL_OPENAI_BASE_URL`. Provider catalog ids stay internal; expose the desired catalog id by creating an alias whose target provider is `local-openai`. Chat Completions is native, while Anthropic Messages and OpenAI Responses are translated inside the provider adapter. Slash-bearing upstream ids are valid targets because clients never write provider-prefix routing syntax.

## Development

Locally use `cargo gc` for `run`, `test`, and `build` (plain `cargo` in CI):

```sh
cargo fmt --all --check
cargo gc clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo gc test --workspace --all-features --locked
```

Specs live in `docs/specs/`, architecture in `docs/architecture/`, and crate rules in [AGENTS.md](AGENTS.md) and [BRICKIE.md](BRICKIE.md).
