# ocp-account

Account core library for the console service: members, tokens, quotas, teams,
usage records, key-pool metadata, and the last-known pool runtime registry
behind the storage port, per `docs/specs/core/06-account-service.md`.

## Interface

| Surface | Purpose |
|---|---|
| `proxy_router` | `/proxy/*` axum router guarded by the static proxy service token |
| `AccountCore` | storage-backed core over one storage port; owns report dedupe, live requests, runtime registry, and clock |
| `RuntimeRegistry` | last-known key statuses, priced models, and free-model ids for the console pool runtime |
| `AccountOperations` | static generic port implemented by `AccountCore` for the `/proxy/*` handlers |

`/proxy/*` endpoints:

- `POST /proxy/auth/validate` — downstream-key validation plus quota verdict for the proxy hot path.
- `POST /proxy/usage/report` — live request ingestion into the in-memory ring buffer, deduplicated by record id in bounded RAM.
- `POST /proxy/usage/rollup` — idempotent durable rollup persistence, keyed by batch id.
- `POST /proxy/pool/sync` — runtime pool reports in, authoritative key set (with material) out.

## Boundary rules

- The account core is provider-neutral: no provider adapter is wired here.
- Every `/proxy/` route requires the static bearer proxy service token (constant-time comparison, at least 32 characters); only matched `/proxy/` routes are guarded, so removed or unknown paths answer 404.
- There is no `/internal/*` surface, no console JSON API, and no machine admin API in this crate.
- The crate does not know the console: the composition root builds console use cases over the same storage and registry.
- Key material crosses only the pool-sync response; it is never logged. This crate does not enforce TLS: transport protection is the deployer's responsibility (`docs/specs/core/06-account-service.md`).

## Tested behaviors

- Invalid-credential latches recover through the full cycle: runtime failure, operator re-enable, sync clear signal, and restored service.
- Pool sync latches only failures newer than stored enablement atomically in storage; repeated stale reports retire the clear signal only after the proxy is clean, and continuing invalid reports never overwrite a manual disable cause.
- Usage-report ingestion pushes each record id into the ring buffer once; duplicates inside the bounded RAM window are success no-ops.
- Validation touches `last_used_at_unix` for active tokens and never for revoked tokens.
- `/proxy/` rejects missing or wrong bearer tokens, accepts the bearer scheme case-insensitively, and removed `/internal/*` and `/admin/*` paths return 404.
- The runtime registry records proxy sync reports as last-known pool status and renders console pool state without polling upstream.
- Pool sync returns the authoritative alias set, skips empty drafts, and carries the empty set after removals so the proxy stops serving deleted aliases.
- Only cost consumes quota: token usage without cost never denies.
- A failed last-used write never rejects inference, and failed ops ingestion never blocks the authoritative sync; authentication and quota reads stay fail-closed.
- Ops metrics carry the stored key's provider, or `unknown` once the key is deleted.
