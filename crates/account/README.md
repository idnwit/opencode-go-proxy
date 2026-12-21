# ocp-account

Account core library for the console service: members, tokens, quotas, teams,
usage records, key-pool metadata, and the last-known pool runtime registry
behind the storage port, per `docs/specs/core/06-account-service.md`.

## Interface

| Surface | Purpose |
|---|---|
| `proxy_router` | `/proxy/*` axum router guarded by the static proxy service token |
| `AccountCore` | storage-backed core over one storage port; owns use cases, report dedupe, runtime registry, and clock |
| `provision_member` / `resolve_member` | in-process lazy member provisioning/refresh and stored-role resolution used by the console UI |
| `AccountOperations` | static generic port implemented by `AccountCore` for the `/proxy/*` handlers |

`/proxy/*` endpoints:

- `POST /proxy/auth/validate` — downstream-key validation plus quota verdict for the proxy hot path.
- `POST /proxy/usage/report` — idempotent usage-record ingestion, deduplicated by record id.
- `POST /proxy/pool/sync` — runtime pool reports in, authoritative key set (with material) out.

## Boundary rules

- The account core is provider-neutral: no provider adapter is wired here.
- Every `/proxy/` route requires the static bearer proxy service token (constant-time comparison, at least 32 characters); only matched `/proxy/` routes are guarded, so removed or unknown paths answer 404.
- There is no `/internal/*` surface, no console JSON API, and no machine admin API in this crate.
- Console UI handlers call core use cases in process; there is no trusted member header between UI and core.
- Key material crosses only the pool-sync response and only over TLS or loopback; it is never logged.

## Tested behaviors

- Invalid-credential latches recover through the full cycle: runtime failure, operator re-enable, sync clear signal, and restored service.
- Pool sync latches only failures newer than stored enablement atomically in storage; repeated stale reports retire the clear signal only after the proxy is clean, and continuing invalid reports never overwrite a manual disable cause.
- Usage-report dedupe appends each record once, makes duplicates success no-ops across dedupe resets and storage conflicts, and lets a retry through after a failed append.
- Validation touches `last_used_at_unix` for active tokens and never for revoked tokens.
- `/proxy/` rejects missing or wrong bearer tokens, accepts the bearer scheme case-insensitively, and removed `/internal/*` and `/admin/*` paths return 404.
- Provisioning resolves the admin role from bootstrap email or verified organization-role input case-insensitively and refreshes stored role changes without restart; disabled members fail stored-role resolution.
- The runtime registry records proxy sync reports as last-known pool status and renders console pool state without polling upstream.
- Pool sync returns the authoritative alias set, skips empty drafts, and carries the empty set after removals so the proxy stops serving deleted aliases.
