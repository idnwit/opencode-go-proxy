# Application composition root

Chooses adapters, wires capabilities, and exposes the runnable application.

## Runtime shape

The composition root selects these v1 adapters:

- `InMemoryStorage` for account, quota, usage, and upstream-key persistence.
- `OpenCodeGoClient` for the upstream provider.
- `ClerkClient` for console identity.
- Axum transports for inference, machine admin, and the server-rendered console.

The edge listener serves inference paths and the machine-admin `/admin/` namespace.
The console uses a second listener because its operator pages also use `/admin/` paths.
Both listeners shut down gracefully after `ctrl-c`.

## Configuration

Configuration is environment-driven. Unknown environment variables are ignored.

| Variable | Required | Default | Meaning |
|---|---:|---|---|
| `OCP_EDGE_BIND` | no | `127.0.0.1:8080` | inference and machine-admin listener |
| `OCP_CONSOLE_BIND` | no | `127.0.0.1:8081` | console listener |
| `OCP_PUBLIC_BASE_URL` | no | `http://127.0.0.1:8081` | public console origin for redirects |
| `OCP_UPSTREAM_BASE_URL` | no | `https://opencode.ai/inference/go` | opencode-go service base URL |
| `OCP_UPSTREAM_KEYS` | yes | — | comma-separated upstream key material |
| `OCP_ADMIN_KEYS` | yes | — | comma-separated machine-admin bearer keys |
| `OCP_CLERK_FRONTEND_API` | yes unless dev auth | — | Clerk frontend API; JWKS is derived below it |
| `OCP_CLERK_BACKEND_API` | yes | — | Clerk backend API base URL |
| `OCP_CLERK_SECRET_KEY` | yes | — | Clerk backend secret |
| `OCP_BOOTSTRAP_ADMIN_EMAILS` | yes | — | comma-separated bootstrap admin emails |
| `OCP_CLERK_SIGN_IN_URL` | yes | — | Clerk-hosted sign-in URL |
| `OCP_USER_AGENT` | no | `opencode-go-proxy/0.1` | upstream user-agent prefix |
| `OCP_INJECT_INCLUDE_USAGE` | no | `true` | Chat Completions usage-option injection |
| `OCP_DEV_AUTH_EMAIL` | no | — | dev-mode console sign-in email; replaces all Clerk config, never combines with it |

Comma-separated values are trimmed. Empty items are invalid.
Upstream keys must have the `oc_sk_` prefix followed by at least 16 alphanumeric, `-`, or `_` characters.
Service URLs require HTTPS, except loopback HTTP for local development and tests.
The Clerk sign-in URL may carry its redirect query parameters.
Secret values never appear in `Debug` output or error messages.

## Quick start

Load [`AppConfig`] with `AppConfig::from_env`, then pass it to [`run`].
Tests and embedders can use `AppConfig::from_pairs` without mutating process state.
Use [`build`] to inspect the wired routers without serving them.

## Tested behaviors

- Missing or malformed critical configuration fails closed.
- Bad bind addresses, service URLs, booleans, and comma lists fail validation.
- Secret configuration values are redacted from debug output.
- The fully composed inference endpoint returns 401 without a downstream bearer.
- The composed console renders `/sign-in` with the configured Clerk link.
- The machine-admin endpoint returns 401 without the configured static bearer.
- The machine-admin bearer scheme matches case-insensitively; short admin keys fail boot validation.
- The machine-admin pool endpoint reports the seeded runtime key as active.
- Machine-admin key disablement propagates into the live forwarding pool.
- Boot reconciliation seeds the runtime pool from every stored upstream key, not only config keys, and stored-disabled keys seed disabled.
- Dev-auth-only configuration loads; dev auth combined with any Clerk variable fails closed; neither mode configured fails closed.
- E2E: the dev member renders the console without cookies, creates a token, and sees it masked in the listing.
- E2E: a console-created token streams Anthropic SSE byte-shape correct and meters model, tokens, and cost into admin usage rows.
- E2E: a tightened token quota rejects the next inference request with a 429 envelope naming the exhausted dimension.
- E2E: a 429-injected first key fails over transparently to the second key, proven by upstream captures.
- E2E: streaming Chat Completions injects `include_usage` upstream, delivers the usage chunk downstream, and records cost.
- E2E: admin pool and usage JSON reflect seeded keys and generated traffic.
- Pair-specific proxy/console service tokens load with the legacy single token as development fallback.
- Thin-console provisioning costs no provider directory call for existing members or sufficient claims, and falls back once when claims cannot provision a new member.
- Verified organization-role claims ride the provision wire; role refresh remains server-side.
- The meter-poll gate stays closed before the first successful pool sync and never opens if the sync loop is gone.
- Three-process split smoke uses distinct pair tokens across the full console-to-inference-to-usage loop.
- Split smoke: an admin quota edit through the thin console UI turns inference to 429; console pool add/disable persists on the account service and propagates to the proxy within the sync interval.
- Thin ops forward every admin mutation and the last-known pool view through the console client and map typed error bodies fail-closed.
