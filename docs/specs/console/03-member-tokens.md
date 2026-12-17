# 03 — Member tokens

Status: draft
Owns: self-service downstream token lifecycle in the console

Abstract: Members create and revoke their own downstream tokens in the console. Tokens are named, shown once in plaintext, and listed by masked prefix afterwards. Storage rules come from `../core/03-accounts.md`. A token authenticates inference requests only; it never authenticates console access.

## Token shape

1. Tokens are the downstream keys defined in `../core/03-accounts.md`: `ocp_` plus 32 lowercase alphanumeric characters, stored as SHA-256 hashes.
2. Every token has a member-chosen name, 1–64 characters, unique per member.
3. A member may hold at most 20 active tokens. `TBD: confirm limit`

## Lifecycle

```mermaid
stateDiagram-v2
    [*] --> Active: created
    Active --> Revoked: member revokes
    Revoked --> [*]
    note right of Active: authenticates inference
    note right of Revoked: rejects immediately, kept in list for audit
```

1. Creation returns the plaintext exactly once in a dedicated reveal view with a copy action and a warning that it cannot be shown again.
2. The token list shows: name, masked prefix (`ocp_…` plus last 4 characters), creation date, last-used date or `Never`, status.
3. Revocation is immediate for new requests; in-flight streams finish.
4. Regeneration atomically revokes an active token and mints a replacement with the same name, returning the new plaintext once in the reveal view (self-service only; revoked tokens cannot be regenerated).
5. Revoked tokens remain visible in the list for 30 days, then are hidden. `TBD: hide or purge?`
6. Tokens have no expiry and no scopes in the first milestone: every active token has full inference access for its owner.

## Self-service rules

1. Members manage only their own tokens; admins do not create tokens for members — the member must do it, so plaintext never passes through a second party.
2. Admins may revoke any member's token; the member sees the revoked state but not which admin did it. `TBD: should the admin be named?`
3. Console access uses verified sessions only (Clerk or dev auth); tokens are never accepted on console routes.

## Security rules

1. Token plaintext is never logged, never stored, and never rendered outside the single reveal view.
2. The reveal view is served once per creation response and is not reproducible by reloading.
3. Copying guidance text in the reveal view names the environment variable agents expect: `Authorization: Bearer ocp_…` plus example config for Claude Code and Codex.

## Invariants

| Invariant | Check |
|---|---|
| Plaintext appears in exactly one HTTP response ever | creation flow test |
| Revoked tokens reject at the next request validation of revocation | cache invalidation test |
| Token routes never accept token auth | route audit test |

## Open questions

- TBD: per-token usage breakdown in the member dashboard — needed in first milestone, or aggregate per member only?
