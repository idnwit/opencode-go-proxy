# Console Clerk

Clerk session verification and identity-directory adapter.

## Quick start

Construct [`ClerkClient`] through the composition root with a validated
[`ClerkConfig`]. Session verification fetches and caches Clerk JWKS; the
backend directory implements lazy-provisioning profile lookup and sign-out
session revocation.

## Tested behaviors

- valid RS256 tokens verify against a mock JWKS server with generated RSA keys, producing identity from `sub` and `sid` only
- expired tokens classify as expired for the handshake path, inside and outside the 30-second leeway
- unknown key ids, tampered signatures, and garbage input fail closed as invalid
- the verifier port maps detailed outcomes to `SessionVerdict` correctly
- bootstrap admin emails resolve admin case-insensitively; the organization-role claim is carried but never grants admin
- tokens without `exp`, without `iss`, or with an issuer other than the configured frontend API origin fail closed; a trailing-slash issuer normalizes
- config refuses missing bootstrap admins and invalid URLs; plaintext HTTP is accepted because transport protection is the deployer's responsibility (`docs/specs/core/06-account-service.md`)
- browser state: expired/absent sessions with Clerk cookies handshake, fresh and signed-out visitors go to sign-in without looping, the development-browser token rides along
- handshake callbacks: sanitized cookies, a cleaned return URL, and an explicit clear when the token came from a cookie
- dev-mode: every request verifies as the configured dev member regardless of token content, with bootstrap-email admin resolution
- dev-mode: config rejects empty or malformed emails and missing bootstrap admins; the directory serves only the dev member
- verified organization-role claims survive into console identity so the split provision path can forward verified evidence
- publishable key decoding (`pk_test_`/`pk_live_` base64 `<host>$`), secret key environment matching, and Account Portal sign-in URL derivation from standard Frontend API hosts
- directory profiles accept only a verified primary email
- a JWKS outage costs one fetch per failure cooldown
