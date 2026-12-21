# 03 — Accounts and authentication

Status: draft
Owns: internal user identity, downstream keys, admin authentication, credential storage rules

Abstract: Internal users authenticate with downstream keys issued through the console. Admin operations authenticate with a console session and stored admin role. Secrets are stored hashed at rest inside the console service's storage port; plaintext keys are shown once at creation. The proxy itself persists no account state — it validates callers through the console service (`06-account-service.md`).

## Principals

| Principal | Credential | Created by | Purpose |
|---|---|---|---|
| Internal user | downstream key `ocp_…` | member self-service in the console | call inference endpoints |
| Admin (human) | Clerk session or dev auth | console sign-in | use `/admin/*` console pages, see `../console/01-identity.md` |

1. A user has one display name, one or more downstream keys, and an enabled flag.
2. Console users are provisioned by sign-in, not by key creation; see `../console/01-identity.md`.
3. There is no machine admin credential and no admin REST API; admin operations use role-guarded htmx pages.
4. Admins grant or revoke the admin role and enable or disable members through `/admin/*` console pages; both flags live on the member record and gate console access and inference together. See `../console/01-identity.md`.

## Downstream keys

1. Format: `ocp_` followed by 32 lowercase alphanumeric characters. `TBD: confirm entropy target`
2. Only the SHA-256 hash of a key is persisted; plaintext is returned once at creation.
3. Authentication compares hashes in constant time.
4. Disabling a user or revoking a key rejects new requests immediately; in-flight streams finish.
5. Successful validation of an active key updates its `last_used` metadata for console display. Revoked-key lookups never count as use, and this metadata write does not weaken authentication or revocation checks.

## Storage port

```mermaid
flowchart LR
    Core[console service account core] --> Port[storage port trait]
    Port --> Mem[in-memory adapter, first and test adapter]
    Port --> Sqlite[SQLite durable adapter]
```

1. All persistence goes through a storage port inside the console service; the proxy never reaches storage directly.
2. The in-memory adapter remains the first and test adapter: accounts, usage records, and pool metadata reset on restart.
3. The durable SQLite adapter persists accounts, tokens, quotas, teams, memberships, usage records, and key metadata across restarts.
4. Every adapter passes the same contract test suite. `TBD: suite location`
5. Retention policy remains `TBD: which policy applies to SQLite-kept usage records?`; SQLite keeps records until defined.

## Secret handling

1. Upstream keys and downstream keys never appear in logs, error bodies, or metrics labels.
2. Log redaction replaces any string matching a known secret shape with `<redacted>`.
3. Usage records and stats contain no key material, only opaque ids.

## Open questions

- TBD: Are per-user rate limits or budgets in scope for the first milestone?

## Amendments after implementation review

- The quota store is the single source of truth for private policies: `upsert_member` syncs a carried policy but stores the member stripped; reads merge it back. Provisioning without a policy never clears an operator-set one.
- Token authentication uses a hash-index prefilter plus constant-time digest verification.
