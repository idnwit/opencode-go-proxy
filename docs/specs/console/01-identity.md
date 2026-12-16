# 01 — Identity

Status: draft
Owns: console sign-in, session verification, roles, user provisioning

Abstract: Console users sign in with Clerk using Google or GitHub OAuth through Clerk-hosted pages; the console itself is server-rendered Rust with no JavaScript auth components. Sessions are Clerk JWTs verified against cached JWKS. The first admin is the email in static config. Users are provisioned lazily on first sign-in.

## Sign-in flow

```mermaid
sequenceDiagram
    participant B as Browser
    participant C as Console (Rust)
    participant A as Clerk Account Portal
    participant F as Clerk FAPI
    B->>C: GET /console
    C-->>B: no session → redirect /sign-in
    B->>A: accounts.<domain>/sign-in?redirect_url=<console>
    A-->>B: Google/GitHub OAuth, redirect back with __session cookie
    B->>C: GET /console with __session
    C->>C: verify JWT against cached JWKS
```

1. Sign-in and sign-up happen entirely on Clerk-hosted pages; the console only redirects.
2. The session cookie `__session` is a short-lived JWT (about 60 seconds).
3. When the token is expired or absent but Clerk client cookies exist, the console returns `307` to the Clerk handshake endpoint `<fapi>/v1/client/handshake` with the current URL as `redirect_url`; the handshake sets a fresh cookie and redirects back. Source: Clerk handshake documentation, verified 2026-12-15.
4. Multi-session account switching is out of scope.

## Session verification

1. Verify RS256 signature against JWKS from `<fapi>/.well-known/jwks.json`; cache keys and refetch on unknown `kid`.
2. Accept clock leeway of 30 seconds on `nbf` and `exp`.
3. Required claims: `sub` (user id), `sid` (session id), and `exp` — a token without expiry is invalid. The `iss` claim must be present and match the configured Clerk frontend API origin exactly after trailing-slash normalization; Clerk issues `iss` as the frontend API origin. The algorithm stays pinned to RS256 with a `kid` present.
4. Every authenticated console request carries identity derived only from the verified JWT, never from request parameters.

## Users and roles

| Role | Capabilities |
|---|---|
| member | manage own tokens, view own usage and request history |
| admin | all member capabilities, plus member list, quota editing, total usage, pool status |

1. Role assignment: one Clerk Organization with `admin`/`member` roles, surfaced as the `o.rol` session claim. `TBD: fallback when org features are unavailable on the free tier — privateMetadata?`
2. Bootstrap: the static config lists at least one admin email; a user whose verified email matches becomes admin regardless of Clerk role state.
3. The console refuses to start without at least one bootstrap admin email in config.
4. Provisioning is lazy: on first verified sign-in, the console upserts the user through the account service member API keyed by Clerk `sub`. In the split deployment the provision call first carries claim-derived identity; when a verified email claim is present it is sufficient, with the email as display-name fallback. The Clerk backend profile lookup happens only when a new member's claims are insufficient. Existing members therefore do not cost a Clerk directory call on every dashboard load. The console holds no user records itself.
5. Role resolution refreshes on provisioning: bootstrap admin emails and the verified organization-role claim are reapplied, and the stored role changes when those inputs now resolve differently. Other member profile fields and enablement are not mutated by provisioning.
6. No webhook is required for correctness; `user.updated` sync is optional hardening. `TBD: in scope for first milestone?`

## Sign-out

1. Sign-out revokes the session through the Clerk backend API using `sid`, clears `__session`, and redirects to `/sign-in`.
2. Token exposure after revocation is bounded by the ~60 second JWT lifetime.

## Invariants

| Invariant | Check |
|---|---|
| No console page renders for an unverified session | auth middleware test |
| A member never sees another member's data | authorization integration test |
| Role changes take effect without console restart | role refresh test |

## Open questions

- TBD: exact session refresh policy for long-lived tabs (full-page navigation refreshes naturally; is that enough)?
- TBD: does quota data need org-level (not just user-level) attribution later?

## Dev-mode sign-in (non-production)

1. When `OCP_DEV_AUTH_EMAIL` is set in the process environment, the console skips Clerk verification entirely: every request is treated as a verified session of the member with that email, auto-provisioned on first access.
2. Dev mode logs a loud startup warning and never activates silently: the variable must be non-empty and well-formed.
3. Dev mode exists for local development and end-to-end tests. Production deployments must not set it; combining it with real Clerk config is a config error (fail closed).
4. Dev mode resolves roles by the same rules as Clerk mode: the dev user is admin when their email matches a bootstrap admin email.
