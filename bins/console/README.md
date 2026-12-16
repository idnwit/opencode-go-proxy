# opencode-go-console binary

Boots the thin server-rendered console: no storage adapter, no business
logic. Identity verification (Clerk or dev-mode) stays local; every business
read and mutation crosses the account service `/internal/console/` endpoints
with the service token and the trusted member header.

Configuration is environment-only:

- `OCP_CONSOLE_BIND` — listener, default `127.0.0.1:8081`
- `OCP_PUBLIC_BASE_URL` — public origin for redirects
- `OCP_ACCOUNT_SERVICE_URL` + `OCP_SERVICE_TOKEN_CONSOLE` — required service pair (`OCP_SERVICE_TOKEN` is a development-only legacy fallback)
- Clerk: `OCP_CLERK_FRONTEND_API`, `OCP_CLERK_BACKEND_API`,
  `OCP_CLERK_SECRET_KEY`, `OCP_CLERK_SIGN_IN_URL`,
  `OCP_BOOTSTRAP_ADMIN_EMAILS`
- Dev mode: `OCP_DEV_AUTH_EMAIL` + `OCP_BOOTSTRAP_ADMIN_EMAILS` (never
  combined with Clerk config)

Thin in wave 4: member dashboard, tokens, request history, login flows, and
the admin read screens. Deferred (screens degrade to an error page): admin
mutations and the admin key-pool screen.
