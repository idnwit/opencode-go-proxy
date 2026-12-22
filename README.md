# opencode-go-proxy

Multi-tenant key-pool gateway in Rust for LLM inference. It rotates upstream provider keys, issues member tokens, enforces per-member and per-team quotas, meters usage, and ships a server-rendered admin/member console.

Two binaries: `opencode-go-proxy` (inference edge) and `opencode-go-console` (UI + account core + `/proxy/*` service API). They run as separate processes and share one static bearer token.

```mermaid
flowchart LR
    Agent[Coding agent] -->|Anthropic / OpenAI protocols| Proxy[opencode-go-proxy]
    Proxy -->|/proxy validate · report · rollup · pool sync| Console[opencode-go-console]
    Browser[Browser] -->|htmx UI & /admin/*| Console
    Console --> DB[(SQLite / Postgres / MySQL)]
    Proxy --> Upstream[Upstream providers]
```

## Features

### Inference edge (`opencode-go-proxy`)

| Feature | Detail |
|---|---|
| Downstream protocols | `POST /anthropic/v1/messages`, `POST /openai/v1/responses`, `POST /openai/v1/chat/completions`, `GET /openai/v1/models` |
| Auth | `Authorization: Bearer` or `x-api-key` with a member token (`ocp_…`); console routes never accept tokens |
| Model admission | Strict alias-only: every request `model` must resolve to a configured alias; `/openai/v1/models` lists exactly the alias table |
| Streaming | Byte-identical pass-through per event; no full-response buffering; exchange errors surface as stream failures |
| Errors | Upstream-shaped JSON error envelope with typed codes (`UnauthenticatedError`, `QuotaExceededError`, `PoolExhaustedError`, `ConsoleServiceUnreachableError`, `UpstreamUnreachableError`, `ValidationError`) |
| Providers | `opencode-go`, `deepseek`, `local-openai`; one key pool per provider partition, dispatched by alias target |

### Key pool

| Feature | Detail |
|---|---|
| Selection | Sticky-session round-robin; sticky mapping TTL 3600 s, synthesized per-hour session id when the client sends none |
| Eligibility | Key lifecycle, upstream meter snapshots (rate-limit and balance), 600 s meter staleness |
| Cooldowns | 300 s after `429`, 60 s after `5xx`/network failure; failover re-selects an eligible key |
| Free models | Per-key free-models toggle; `AllowRateLimitedFallback` policy keeps rate-limited keys eligible only for free models |
| Sync | Proxy pulls the authoritative key set, credentials, and alias table from the console every `OCP_POOL_SYNC_INTERVAL_SECS` (default 10 s); before the first sync the pool is empty and validation fails closed |
| Metering poll | Proxy polls upstream usage per key every `OCP_METER_POLL_INTERVAL_SECS` (default 60 s) and reports snapshots upstream |

### Accounts, tokens, quotas

| Feature | Detail |
|---|---|
| Identity | Clerk-hosted sign-in (JWKS verification, handshake redirect) or `OCP_DEV_AUTH_EMAIL` dev mode; bootstrap admin emails |
| Member tokens | Create, revoke, regenerate, per-token usage page, per-token/member trace toggles (captures request/response bodies in the live ring buffer) |
| Quotas | Per-member private policy plus team policy; dimensions cover total and per-model cost (integer micro-USD); tokens are statistics only; UTC calendar month windows |
| Teams | Create/update/delete teams, add/remove members, per-member face-value quota allocation |
| Usage metering | Token counts by class (input/output/reasoning/cache read/write), cost in integer micro-USD, upstream allowance, billing source; rollup flush every `OCP_USAGE_ROLLUP_INTERVAL_SECS` (default 60 s) |

### Console pages

| Route | Audience | Content |
|---|---|---|
| `/` | member | Dashboard with period selectors (24h, 7d, 30d, month-to-date) and usage charts |
| `/tokens`, `/tokens/new`, `/tokens/{id}` | member | Token list/create form, revoke, regenerate, trace toggle, per-token usage detail |
| `/requests`, `/requests/{id}` | member | Request log with per-request drawer |
| `/how-to-use` | member | Integration guide for agents; shows `OCP_EDGE_PUBLIC_URL` when set |
| `/admin/usage` | admin | Cross-member usage views |
| `/admin/members`, `/admin/members/{id}` | admin | Member list/detail, private quota edit, trace toggles, token revoke |
| `/admin/teams`, `/admin/teams/{id}` | admin | Team CRUD, membership, team quota, per-member usage ranking |
| `/admin/pool`, `/admin/pool/live` | admin | Key pool state and live request feed; add/enable/disable/delete keys, free-models and trace toggles, meter refresh, per-key usage detail with charts |
| `/admin/aliases`, `/admin/aliases/{id}` | admin | Alias CRUD with weighted multi-target routing (provider + model + weight; zero weight drains) |

htmx fragments for in-place updates; full-page renders otherwise. Static assets (`tokens.css`, `components.css`, htmx, uPlot) are served from `/static/*`.

### Providers

| Provider id | Upstream | Translation | Balance | Notes |
|---|---|---|---|---|
| `opencode-go` | `https://opencode.ai/inference/go` | None (native on all three protocols) | No | `oc_sk_…` credentials; per-key `base_url` override; usage extension parses `usage.opencode` |
| `deepseek` | `https://api.deepseek.com` | None | Yes (`/user/balance`) | `sk-…` credentials; per-key `base_url` and `prices` overrides; cost completed from price list |
| `local-openai` | `http://127.0.0.1:8009` | Anthropic Messages and OpenAI Responses translate to Chat Completions inside the adapter | No | Unauthenticated; credential is placeholder pool identity material, never sent upstream; per-key `base_url` override |

Provider key config is validated against a JSON Schema rendered in the console add-key form; unknown fields are rejected.

### Storage and ops

- Console storage: SQLite, PostgreSQL (`postgres://`, `postgresql://`), or MySQL (`mysql://`) via `OCP_DATABASE_URL`; `OCP_ACCOUNT_DB_PATH` remains a SQLite-only fallback.
- Time-series metrics engine with rolling-resolution compaction (`crates/kernel/metrics`); the console runs compaction every 300 s. Fine-tier retention is fixed by the [resolution ladder](docs/specs/core/07-timeseries-metrics.md); batch-deduplication records expire after 7 days.
- Deterministic cores: key pool, quota, metering, and translate stages are pure and unit-tested; e2e suites cover remote, deepseek, and local-openai compositions plus upstream mocks under `crates/upstream/mocks/`.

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

`OCP_DEV_AUTH_EMAIL` selects dev auth: sign-in is skipped and every request acts as that member (it defaults to bootstrap admin). Never combine it with any `OCP_CLERK_*` variable — the loader fails closed.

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
| `OCP_SERVICE_TOKEN_PROXY` | **required** (≥32 chars) | Bearer token authorizing `/proxy/*`; must match the proxy |
| `OCP_DATABASE_URL` | `sqlite:ocp-account.sqlite` (`sqlite:///data/account.sqlite` in Docker) | Database URI (`sqlite:`, `postgres://`, `postgresql://`, `mysql://`) |
| `OCP_ACCOUNT_DB_PATH` | fallback when `OCP_DATABASE_URL` unset | Legacy SQLite file path (mode `0600`) |
| `OCP_CONSOLE_BIND` | `127.0.0.1:8081` | Listen address |
| `OCP_PUBLIC_BASE_URL` | `http://127.0.0.1:8081` | Public console origin used in sign-in/handshake URLs |
| `OCP_EDGE_PUBLIC_URL` | unset | Display-only edge URL rendered on `/how-to-use` |
| `OCP_UPSTREAM_KEYS` | optional | Comma-separated `opencode-go` keys boot-seeded into the pool (`boot-key-N`) |
| `OCP_BOOTSTRAP_ADMIN_EMAILS` | required in Clerk mode; defaults to the dev email in dev mode | Comma-separated initial admin emails |
| `OCP_CLERK_PUBLISHABLE_KEY` | Clerk mode, unless `OCP_CLERK_FRONTEND_API` set | `pk_test_`/`pk_live_` key encoding the Frontend API host |
| `OCP_CLERK_SECRET_KEY` | Clerk mode | `sk_test_`/`sk_live_` key matching the publishable key environment |
| `OCP_CLERK_FRONTEND_API` | derived from publishable key | Frontend API origin override; replaces the publishable key when set |
| `OCP_CLERK_BACKEND_API` | `https://api.clerk.com/v1` | Optional Clerk Backend API override |
| `OCP_CLERK_SIGN_IN_URL` | derived from standard FAPI | Optional Account Portal sign-in URL override; required for non-standard FAPI hosts |
| `OCP_DEV_AUTH_EMAIL` | dev only | Bypass Clerk as this email; conflicts with any Clerk variable |

### `opencode-go-proxy`

| Variable | Default / Required | Purpose |
|---|---|---|
| `OCP_SERVICE_TOKEN_PROXY` | **required** (≥32 chars) | Must match console service |
| `OCP_CONSOLE_SERVICE_URL` | `http://127.0.0.1:8081` | Console base URL (any structurally valid `http`/`https` URL; see [transport protection](docs/specs/core/06-account-service.md)) |
| `OCP_EDGE_BIND` | `127.0.0.1:8080` | Listen address |
| `OCP_UPSTREAM_BASE_URL` | `https://opencode.ai/inference/go` | opencode-go provider base URL override |
| `OCP_DEEPSEEK_BASE_URL` | `https://api.deepseek.com` | DeepSeek provider base URL override |
| `OCP_LOCAL_OPENAI_BASE_URL` | `http://127.0.0.1:8009` | Local OpenAI-compatible/ninfer-rs base URL override |
| `OCP_USER_AGENT` | `opencode-go-proxy/0.1` | Upstream User-Agent prefix |
| `OCP_POOL_SYNC_INTERVAL_SECS` | `10` | Pool sync interval |
| `OCP_METER_POLL_INTERVAL_SECS` | `60` | Upstream usage & free-models poll interval |
| `OCP_USAGE_ROLLUP_INTERVAL_SECS` | `60` | Usage rollup flush interval to the console |
| `OCP_INJECT_INCLUDE_USAGE` | `true` | Inject `stream_options.include_usage` on chat completions; applies only to providers declaring stream-usage injection |

## Console sign-in (Clerk)

The console supports two auth modes; pick exactly one.

| Mode | Activation | Behavior |
|---|---|---|
| Dev auth | `OCP_DEV_AUTH_EMAIL` set | Skips Clerk; every request acts as the member with that email. Local development and e2e only; conflicts with any `OCP_CLERK_*` variable. |
| Clerk | `OCP_CLERK_SECRET_KEY` + `OCP_BOOTSTRAP_ADMIN_EMAILS` + `OCP_CLERK_PUBLISHABLE_KEY` (or `OCP_CLERK_FRONTEND_API`) | Clerk-hosted sign-in pages (Google/GitHub OAuth); the console verifies session JWTs against cached JWKS. |

### Clerk setup

1. Create a Clerk application and copy its `pk_test_`/`sk_test_` (development instance) or `pk_live_`/`sk_live_` (production instance) keys. Publishable and secret keys must share the same `test`/`live` environment.
2. Enable the Google and/or GitHub OAuth connections in the Clerk Dashboard.
3. Set `OCP_PUBLIC_BASE_URL` to the exact public origin users open, including scheme, host, and port (for example `https://console.example.com` or `https://10.0.0.5:8443`). For standard Frontend API hosts (`<slug>.clerk.accounts.dev`, `clerk.<domain>`) the console derives the Account Portal sign-in URL with `?redirect_url=<OCP_PUBLIC_BASE_URL>`; set `OCP_CLERK_SIGN_IN_URL` explicitly for non-standard hosts.
4. Allow the console origin on the Clerk instance. Without it, sign-in falls back to Clerk's `default-redirect` page instead of returning to the console.
   - Development instances cannot edit allowed origins in the Dashboard. PATCH the instance instead, using the secret key:

     ```sh
     curl -X PATCH https://api.clerk.com/v1/instance \
       -H "Authorization: Bearer $OCP_CLERK_SECRET_KEY" \
       -H "Content-Type: application/json" \
       -d '{"development_origin": "https://<host>:<port>"}'
     ```

     `development_origin` holds a single origin; re-run the PATCH when the public origin changes. It also drives the instance `home_url` and `after_sign_in_url`.
   - Production instances: add the origin under Dashboard → Domains.
5. Set `OCP_BOOTSTRAP_ADMIN_EMAILS` to comma-separated emails. A user whose verified email matches becomes admin on first sign-in. Members are provisioned lazily on first verified sign-in; effective roles always resolve from the stored member record.
6. Serve the console over HTTPS unless `OCP_PUBLIC_BASE_URL` is a localhost origin — Clerk session cookies are `Secure` and browsers drop them over plaintext HTTP elsewhere. The `dev-compose/` stack terminates TLS with Caddy for this reason.

## Local OpenAI-compatible provider

The `local-openai` provider targets an unauthenticated ninfer-rs/OpenAI-compatible server. Add it in the console key pool with any non-empty printable placeholder credential (it is only local pool identity material and is never sent upstream) and optional JSON config such as:

```json
{"base_url":"http://10.10.0.116:8009"}
```

When `base_url` is omitted the proxy uses `OCP_LOCAL_OPENAI_BASE_URL`. Provider catalog ids stay internal; expose the desired catalog id by creating an alias whose target provider is `local-openai`. Chat Completions is native, while Anthropic Messages and OpenAI Responses are translated inside the provider adapter. Slash-bearing upstream ids are valid targets because clients never write provider-prefix routing syntax.

## DeepSeek provider

The `deepseek` provider is a pass-through adapter for all three downstream protocols. Credentials use the `sk-…` shape (16–4096 printable chars). Per-key JSON config accepts `base_url` and a `prices` map of model → peak/off-peak input/output rates in USD per million tokens; unset prices fall back to the published DeepSeek rate card. Balance snapshots (`/user/balance`, `supports_balance`) surface on the console pool-key detail page. A fresh unavailable balance excludes the key from selection without disabling it; unknown or stale balances do not.

## Development

Locally use `cargo gc` for `run`, `test`, and `build` (plain `cargo` in CI):

```sh
cargo fmt --all --check
cargo gc clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo gc test --workspace --all-features --locked
```

A dev deployment with PostgreSQL and Caddy TLS lives in `dev-compose/` (see its `docker-compose.yml` header for steps). Upstream mocks for offline e2e runs are binaries under `crates/upstream/mocks/`.

Specs live in `docs/specs/`, architecture in `docs/architecture/`, and crate rules in [AGENTS.md](AGENTS.md) and [BRICKIE.md](BRICKIE.md).
