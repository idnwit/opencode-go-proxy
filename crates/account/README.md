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

## Tested behaviors

- Invalid-credential latches recover through the full cycle: runtime failure, admin re-enable, sync clear signal, and restored service.
- Pool sync latches only failures newer than stored enablement atomically in storage; repeated stale reports retire the clear signal only after the proxy is clean, and continuing invalid reports never overwrite a manual disable cause.
- Usage-report dedupe appends each record once, makes duplicates success no-ops across dedupe resets and storage conflicts, and lets a retry through after a failed append.
- Validation touches `last_used_at_unix` for active tokens and never for revoked tokens.
- Distinct proxy and console service tokens never cross-authenticate; neither service token authenticates machine admin.
- Organization-role and bootstrap provisioning resolve admin server-side, case-insensitively for bootstrap email, and refresh stored role changes without restart.
- Console request history rejects invalid status filters and limits outside `1..=200`; valid bounds pass.
- Console admin endpoints (policy replace, token revocation, team lifecycle, key pool) resolve the admin role server-side and reject member callers with 403 and unknown members with 401.
- Malformed wire policies reject the whole mutation closed; duplicate or misshapen upstream keys conflict or fail validation.
- The console key-pool view renders last-known sync state with reported meters and the `last_known` flag; pool mutations write storage and appear in the next authoritative sync response.
