# 03 — Accounts and authentication

Status: draft
Owns: internal user identity, downstream keys, admin authentication, credential storage rules

Abstract: Internal users authenticate with downstream keys issued through the console. Admin operations authenticate with a separate admin key. Secrets are stored hashed at rest inside the account service's storage port; plaintext keys are shown once at creation. The proxy itself persists no account state — it validates callers through the account service (`06-account-service.md`).

## Principals

| Principal | Credential | Created by | Purpose |
|---|---|---|---|
| Internal user | downstream key `ocp_…` | member self-service in the console | call inference endpoints |
| Admin (human) | Clerk session | console sign-in | use the console, see `../console/01-identity.md` |
| Admin (machine) | admin key | static config only | call the admin API |

1. A user has one display name, one or more downstream keys, and an enabled flag.
2. Console users are provisioned by sign-in, not by key creation; see `../console/01-identity.md`.
3. Admin keys never come from the admin API itself; they exist only in static configuration.
4. Bootstrap requires at least one admin key in config; the account service refuses to start without one.

## Downstream keys

1. Format: `ocp_` followed by 32 lowercase alphanumeric characters. `TBD: confirm entropy target`
2. Only the SHA-256 hash of a key is persisted; plaintext is returned once at creation.
3. Authentication compares hashes in constant time.
4. Disabling a user or revoking a key rejects new requests immediately; in-flight streams finish.
5. Successful validation of an active key updates its `last_used` metadata for console display. Revoked-key lookups never count as use, and this metadata write does not weaken authentication or revocation checks.

## Storage port

```mermaid
flowchart LR
    Acct[account service core] --> Port[storage port trait]
    Port --> Mem[in-memory adapter, first and test adapter]
    Port --> Sqlite[SQLite durable adapter]
```

1. All persistence goes through a storage port interface inside the account service; neither the proxy nor the console ever reaches storage directly.
2. The in-memory adapter remains the first and test adapter: accounts, usage records, and pool metadata reset on restart.
3. The durable SQLite adapter persists accounts, tokens, quotas, teams, memberships, usage records, and key metadata across restarts.
4. Every adapter passes the same contract test suite. `TBD: suite location`
5. Retention policy remains `TBD: which policy applies to SQLite-kept usage records?`; SQLite keeps records until defined.

## Secret handling

1. Upstream keys, downstream keys, and admin keys never appear in logs, error bodies, or metrics labels.
2. Log redaction replaces any string matching a known secret shape with `<redacted>`.
3. Usage records and stats contain no key material, only opaque ids.

## Open questions

- TBD: Are per-user rate limits or budgets in scope for the first milestone?

## Amendments after implementation review

- The quota store is the single source of truth for private policies: `upsert_member` syncs a carried policy but stores the member stripped; reads merge it back. Provisioning without a policy never clears an operator-set one.
- Token authentication uses a hash-index prefilter plus constant-time digest verification.
