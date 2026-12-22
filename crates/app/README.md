# Application composition root

Chooses adapters, wires capabilities, and exposes the runnable applications:
the combined console service, the inference proxy, and a single-process
dev/test composition.

## Runtime shape

The composition root selects these v1 adapters:

- `SqlStorage` for the combined console service's durable persistence; `OCP_DATABASE_URL` selects the database URI (`sqlite:`, `postgres://`, `postgresql://`, `mysql://`), default `sqlite:ocp-account.sqlite` (`OCP_ACCOUNT_DB_PATH` remains a backward-compatible SQLite file path fallback).
- `InMemoryStorage` for single-process dev/test composition; state resets on restart.
- `OpenCodeGoClient`, `DeepSeekClient`, and `LocalOpenAiClient` for the upstream providers.
- `ClerkClient` or `DevAuth` for console identity.

`build_console` serves the htmx UI, account core, and `/proxy/*` API on one
`OCP_CONSOLE_BIND` listener through `ConsoleWeb`, provisioning members in
process and resolving roles from stored records. `build_proxy` serves the
inference edge only, consumes the console service `/proxy/*` API, and polls
upstream meters. Both shut down on ctrl-c or SIGTERM after
a connection drain of at most 5 s; the proxy then flushes unreported usage for at
most 3 s.

`build` wires the single-process dev/test path: in-memory storage, in-process
validation and key material, and a console router sharing live forwarding-then
storage state. It serves inference and htmx routes only; no machine admin API
exists. This path wires only the `opencode-go` provider partition, so its console
provider catalog exposes and accepts only `opencode-go` keys; multi-provider
serving uses the two-service proxy composition. Client-facing models remain
strict aliases in every composition.

## Configuration

Configuration is environment-driven. Unknown environment variables are ignored.
Secret values never appear in `Debug` output or error messages.

### Console service (`ConsoleBinConfig`)

| Variable | Required | Default | Meaning |
|---|---:|---|---|
| `OCP_CONSOLE_BIND` | no | `127.0.0.1:8081` | combined console listener |
| `OCP_PUBLIC_BASE_URL` | no | `http://127.0.0.1:8081` | public console origin for redirects |
| `OCP_EDGE_PUBLIC_URL` | no | — | display-only edge URL rendered on `/how-to-use` |
| `OCP_SERVICE_TOKEN_PROXY` | yes | — | static bearer token guarding `/proxy/*` (at least 32 characters) |
| `OCP_DATABASE_URL` | no | `sqlite:ocp-account.sqlite` | database URI (`sqlite:`, `postgres://`, `postgresql://`, `mysql://`) |
| `OCP_ACCOUNT_DB_PATH` | no | `ocp-account.sqlite` | backward-compatible SQLite file fallback when `OCP_DATABASE_URL` is unset |
| `OCP_UPSTREAM_KEYS` | no | — | comma-separated boot-seeding keys, positional `boot-key-N` |
| `OCP_CLERK_PUBLISHABLE_KEY` | Clerk mode, unless `OCP_CLERK_FRONTEND_API` set | — | `pk_test_`/`pk_live_` key encoding the Frontend API host |
| `OCP_CLERK_SECRET_KEY` | Clerk mode | — | `sk_test_`/`sk_live_` key matching the publishable key environment |
| `OCP_CLERK_FRONTEND_API` | no | decoded from publishable key | Frontend API origin override; replaces the publishable key when set |
| `OCP_CLERK_BACKEND_API` | no | `https://api.clerk.com/v1` | Backend API base URL override |
| `OCP_CLERK_SIGN_IN_URL` | no | derived from standard FAPI | Account Portal sign-in URL override (required for non-standard FAPI hosts) |
| `OCP_BOOTSTRAP_ADMIN_EMAILS` | Clerk mode | dev email in dev mode | comma-separated bootstrap admin emails |
| `OCP_DEV_AUTH_EMAIL` | dev only | — | dev-mode sign-in email; conflicts with any Clerk variable |

### Inference proxy (`ProxyBinConfig`)

| Variable | Required | Default | Meaning |
|---|---:|---|---|
| `OCP_EDGE_BIND` | no | `127.0.0.1:8080` | inference listener |
| `OCP_CONSOLE_SERVICE_URL` | no | `http://127.0.0.1:8081` | console service base URL; `/proxy/*` is appended |
| `OCP_SERVICE_TOKEN_PROXY` | yes | — | static bearer token matching the console service |
| `OCP_UPSTREAM_BASE_URL` | no | `https://opencode.ai/inference/go` | opencode-go service base URL |
| `OCP_DEEPSEEK_BASE_URL` | no | `https://api.deepseek.com` | DeepSeek service base URL |
| `OCP_LOCAL_OPENAI_BASE_URL` | no | `http://127.0.0.1:8009` | local OpenAI-compatible base URL |
| `OCP_USER_AGENT` | no | `opencode-go-proxy/0.1` | upstream user-agent prefix |
| `OCP_INJECT_INCLUDE_USAGE` | no | `true` | Chat Completions usage-option injection |
| `OCP_POOL_SYNC_INTERVAL_SECS` | no | `10` | pool sync interval in seconds |
| `OCP_METER_POLL_INTERVAL_SECS` | no | `60` | upstream meter poll interval in seconds |
| `OCP_USAGE_ROLLUP_INTERVAL_SECS` | no | `60` | usage rollup flush interval in seconds |

### Single-process dev/test composition (`AppConfig`)

`AppConfig` reads the edge, console, upstream, Clerk/dev identity, user-agent,
usage-injection variables, and requires `OCP_UPSTREAM_KEYS`. Comma-separated
values are trimmed and empty items are invalid. Upstream keys must have the
`oc_sk_` prefix followed by at least 16 alphanumeric, `-`, or `_` characters.
Service URLs accept any structurally valid `http` or `https` URL without
userinfo, query, or fragment. Transport protection is the deployer's
responsibility (`docs/specs/core/06-account-service.md`). The Clerk sign-in URL may carry its redirect query parameters.

Boot seeding is positional and never destructive: entry `N` maps to reserved
id `boot-key-N`, re-seeding preserves enablement and disable cause, removing
an entry leaves its stored key intact, and the whole plan validates before one
atomic batch write. Duplicate entries, reordering, or a secret stored under
another id fail closed with no mutation. Operators disable or change keys
through the console `/admin/pool` page, never by removing env entries.

## Quick start

Load `ConsoleBinConfig::from_env` / `ProxyBinConfig::from_env` and pass them
to `run_console` / `run_proxy`. Tests and embedders can use `from_pairs`
without mutating process state, or `build_console` / `build_proxy` to inspect
the wired services without serving them.

## Tested behaviors

- Console and proxy binary configuration defaults, required token checks, legacy variable rejection, bind/URL/interval validation, SQLite path checks, optional upstream-key validation, and dev/Clerk auth rules fail closed.
- Single-process `AppConfig` validation covers malformed values, dev/Clerk conflicts, bootstrap defaults, and secret redaction in `Debug`.
- Dev-auth-only configuration loads; dev auth combined with any Clerk variable fails closed; neither mode configured fails closed.
- The fully composed inference endpoint returns 401 without a downstream bearer; the composed console renders `/sign-in` with the configured Clerk link.
- Two-service smoke boots the real console service over temporary SQLite and the real proxy against it: provisioning, quota edits, token creation, inference, usage reporting, 429 enforcement, pool sync/actions, and `/proxy/*` bearer protection work end to end.
- Removed `/internal/console/*`, machine-admin routes, and proxy admin/proxy-API paths answer 404.
- Console persistence survives restart of the real combined composition: members, admin-added keys, disabled key state, and disable causes remain; re-seeding preserves disabled boot keys.
- The combined console composition rejects disabled stored members with 401 on page loads and mutations without changing enablement.
- The composed console returns the stored role, rejects disabled members, falls back to the identity directory when claims carry no email, shows reported requests live, and renders last-known pool state whose mutations wait for the next sync.
- Boot key seeding is positional: removed env keys stay stored, duplicate or reordered entries fail seeding closed without mutating records, and insertion plus removal plans validate atomically.
- E2E: the dev member renders the console without cookies, creates a token, and sees it masked in the listing.
- E2E: a console-created token streams Anthropic SSE byte-shape correct and meters model, tokens, and cost into admin usage rows.
- E2E: pool keys added and disabled through the console propagate to the proxy runtime pool, proven by real inference and upstream captures.
- E2E: a tightened cost quota rejects the next inference request with a 429 envelope naming the exhausted dimension.
- E2E: a 429-injected first key fails over transparently to the second key, proven by upstream captures.
- E2E: streaming Chat Completions injects `include_usage` upstream, delivers the usage chunk downstream, and records cost.
- Remote e2e: the proxy fails closed when console validation fails, syncs the key pool, reports usage, and leaves the last-known pool serving after a failed sync round.
- The meter-poll gate stays closed before the first successful pool sync and never opens if the sync loop is gone.
- Real Claude Code, Codex, and Pi CLI round trips pass through the proxy when the binaries are installed, each configured with an operator-created alias.
- Pool sync installs the authoritative alias table by whole-table replacement only after a successful round; a failed round leaves the last-known aliases in place.
- Two-service e2e: a console-created alias with a weighted target reaches the proxy on the next sync, and the upstream request body carries the target model id, never the alias. Deleting the alias makes the same public id reject `ValidationError` with no provider contact.
- Strict alias-only e2e: the authenticated downstream catalog contains exactly the operator aliases, rejects invalid catalog credentials, and provider-prefixed or unknown inference models return `400 ValidationError` without upstream contact.
- SIGTERM flushes unreported usage before exit; a stalled connection cannot outlast the drain deadline, nor a hung console the flush deadline.
- Pool sync reuses a key's upstream client until its provider, material, or config changes; a hung meter refresh never blocks sync.
