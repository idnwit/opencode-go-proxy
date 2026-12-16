# ocp-account

The account service library: members, tokens, quotas, teams, usage records,
and key-pool metadata behind the storage port, per
`docs/specs/core/06-account-service.md`.

## Surfaces

- `POST /internal/auth/validate` — downstream-key validation plus quota verdict for the proxy hot path.
- `POST /internal/usage/report` — idempotent usage-record ingestion, deduplicated by record id.
- `POST /internal/pool/sync` — runtime pool reports in, authoritative key set (with material) out.
- `/internal/console/` — use-case-scoped JSON endpoints backing the server-rendered console.
- `/admin/` — the machine admin API of `docs/specs/core/05-admin-api.md`, unchanged in shape and auth.

## Boundary rules

- The account service is provider-neutral: no provider adapter is ever wired here.
- Every `/internal/` route requires the static bearer service token (constant-time comparison, at least 32 characters).
- Machine admin routes keep static machine keys, never the service token.
- Key material crosses only the pool-sync response and only over TLS or loopback; it is never logged.
- Composition exposes a router factory and config; binaries are wired by the composition root in a later wave.
