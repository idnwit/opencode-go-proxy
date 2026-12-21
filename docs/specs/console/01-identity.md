# 01 — Identity

Status: draft
Owns: console sign-in, session verification, roles, user provisioning

Abstract: Console users sign in with Clerk using Google or GitHub OAuth through Clerk-hosted pages; the console itself is server-rendered Rust with no JavaScript auth components. Sessions are Clerk JWTs verified against cached JWKS. The console service owns member records and provisions users lazily on first sign-in through its in-process account core.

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
3. When a request carries a `__clerk_db_jwt` query parameter (Clerk development-instance redirect) or active Clerk client cookies (`__client_uat` non-zero, `__session`, or `__clerk_db_jwt` without `__client_uat=0`) with no valid `__session`, the console returns `307` with `Cache-Control: no-store` to `<fapi>/v1/client/handshake` passing `redirect_url` (stripped of Clerk handshake parameters), `suffixed_cookies=false`, and `__clerk_db_jwt` when present.
4. When Clerk returns `__clerk_handshake` (query parameter or cookie), the console verifies its RS256 signature against cached JWKS (rejecting non-session JWT header `cat` values other than `cl_B7d4PD111AAA`), emits its sanitized Clerk `Set-Cookie` directives with `Cache-Control: no-store`, and redirects `303` to the cleaned return URL when a non-empty `__session` cookie was issued (or `/sign-in` otherwise).
5. Multi-session account switching is out of scope.

## Session verification

1. Verify RS256 signature against JWKS from `<fapi>/.well-known/jwks.json`; cache keys and refetch on unknown `kid`.
2. Accept clock leeway of 30 seconds on `nbf` and `exp`.
3. Required claims: `sub` (user id), `sid` (session id), and `exp` — a token without expiry is invalid. The `iss` claim must be present and match the configured Clerk frontend API origin exactly after trailing-slash normalization; Clerk issues `iss` as the frontend API origin. The algorithm stays pinned to RS256 with a `kid` present.
4. Every authenticated console request carries identity derived only from the verified JWT, never from request parameters.

## Users and roles

| Role | Capabilities |
|---|---|
| member | manage own tokens, view own usage and request history |
| admin | all member capabilities, plus member list, member role and enablement management, quota editing, team management, fleet usage, key pool management |

1. Role sources are the static bootstrap admin email list and admin-set role changes in the console. The Clerk organization-role claim (`o.rol`) is not consulted and never grants local admin.
2. Bootstrap: the static config lists at least one admin email; a user whose verified email matches becomes admin regardless of Clerk role state.
3. In Clerk mode, the console refuses to start without `OCP_CLERK_SECRET_KEY`, at least one email in `OCP_BOOTSTRAP_ADMIN_EMAILS`, and either `OCP_CLERK_PUBLISHABLE_KEY` or an explicit `OCP_CLERK_FRONTEND_API` override. Publishable and secret keys must share the `test`/`live` environment. `OCP_CLERK_FRONTEND_API` defaults to `https://<host>` decoded from the publishable key. `OCP_CLERK_BACKEND_API` defaults to `https://api.clerk.com/v1`. `OCP_CLERK_SIGN_IN_URL` defaults to the Account Portal URL derived from standard `clerk.<domain>` or `<slug>.clerk.accounts.dev` hosts with `?redirect_url=<OCP_PUBLIC_BASE_URL>`. Non-standard Frontend API hosts require `OCP_CLERK_SIGN_IN_URL` explicitly.
4. Provisioning is lazy: on first verified sign-in, the console service upserts the user through its account core keyed by Clerk `sub`. Claim-derived identity arrives first; a verified email claim is sufficient, with the email as display-name fallback. The Clerk backend profile lookup happens only when a new member's claims are insufficient. Existing members therefore do not cost a Clerk directory call on every dashboard load.
5. Role resolution refreshes on provisioning: a bootstrap-listed email upgrades a stored member role to admin, and provisioning never demotes a stored admin, so admin-granted roles persist until an admin revokes them in the console. Other member profile fields and enablement are not mutated by provisioning.
6. After provisioning, every request resolves the effective role from the stored member record; a verified claim, header, or request parameter never grants local admin on its own.
7. Disabled members are rejected before any console page or htmx action runs.
8. Admin operations use htmx routes under `/admin/*`, guarded by the stored admin role; no machine admin API exists.
9. No webhook is required for correctness; `user.updated` sync is optional hardening. `TBD: in scope for first milestone?`
10. First provisioning enables the member only when the verified email is bootstrap-listed; every other new member starts disabled. A disabled member is rejected before any console page or htmx action runs (rule 7) and before any inference request (`../core/03-accounts.md` downstream keys rule 4).
11. Admins grant or revoke the admin role and enable or disable any member from `/admin/members/{id}`. An admin cannot demote or deactivate their own account, and cannot demote or deactivate the last active admin.

## Sign-out

1. Sign-out revokes the session through the Clerk backend API using `sid`, clears `__session`, and redirects to `/sign-in`.
2. Token exposure after revocation is bounded by the ~60 second JWT lifetime.

## Invariants

| Invariant | Check |
|---|---|
| No console page renders for an unverified session | auth middleware test |
| A member never sees another member's data | authorization integration test |
| Role changes take effect without console restart | role refresh test |
| Disabled members never render a console page | auth integration test |
| `/admin/*` requires the stored admin role | authorization integration test |
| Admin role and enablement changes persist across sign-in | role refresh test |
| The last active admin cannot be demoted or deactivated | guard integration test |

## Open questions

- TBD: exact session refresh policy for long-lived tabs (full-page navigation refreshes naturally; is that enough)?
- TBD: does quota data need org-level (not just user-level) attribution later?

## Dev-mode sign-in (non-production)

1. When `OCP_DEV_AUTH_EMAIL` is set in the process environment, the console skips Clerk verification entirely: every request is treated as a verified session of the member with that email, auto-provisioned on first access.
2. Dev mode logs a loud startup warning and never activates silently: the variable must be non-empty and well-formed.
3. Dev mode exists for local development and end-to-end tests. Production deployments must not set it; combining it with any Clerk variable is a config error (fail closed).
4. Dev mode resolves roles by the same rules as Clerk mode: the dev user is admin when their email matches a bootstrap admin email, and later requests use the stored role. If `OCP_BOOTSTRAP_ADMIN_EMAILS` is unset, it defaults to the dev email.
5. Dev mode has no additional loopback-bind restriction.
