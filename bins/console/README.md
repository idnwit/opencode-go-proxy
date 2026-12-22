# opencode-go-console binary

Boots the combined console service: htmx UI, account core, durable SQL
storage (SQLite, PostgreSQL, or MySQL), and the proxy-facing `/proxy/*` API on one listener. Identity
verification (Clerk or dev-mode) stays local, and every authenticated request
provisions or refreshes the member in process and resolves the role from the
stored record.

Configuration is environment-only:

- `OCP_CONSOLE_BIND` — listener, default `127.0.0.1:8081`
- `OCP_PUBLIC_BASE_URL` — public origin for redirects, default `http://127.0.0.1:8081`
- `OCP_EDGE_PUBLIC_URL` — optional display-only edge URL rendered on `/how-to-use`
- `OCP_SERVICE_TOKEN_PROXY` — required bearer token guarding `/proxy/*` (at least 32 characters)
- `OCP_DATABASE_URL` — database URI (`sqlite:`, `postgres://`, `postgresql://`, `mysql://`), default `sqlite:ocp-account.sqlite`; the container image uses `sqlite:///data/account.sqlite`
- `OCP_ACCOUNT_DB_PATH` — backward-compatible SQLite file path fallback when `OCP_DATABASE_URL` is unset
- `OCP_UPSTREAM_KEYS` — optional boot-seeding keys, positional `boot-key-N`, atomic and non-destructive
- Clerk: `OCP_CLERK_SECRET_KEY`, `OCP_BOOTSTRAP_ADMIN_EMAILS`, and either
  `OCP_CLERK_PUBLISHABLE_KEY` or `OCP_CLERK_FRONTEND_API` are required.
  Publishable and secret keys must share the `test`/`live` environment.
  `OCP_CLERK_FRONTEND_API` defaults to `https://<host>` decoded from the
  publishable key. `OCP_CLERK_BACKEND_API` defaults to
  `https://api.clerk.com/v1`. `OCP_CLERK_SIGN_IN_URL` derives from standard
  `clerk.<domain>` or `<slug>.clerk.accounts.dev` hosts; non-standard hosts
  require it explicitly.
- Dev mode: `OCP_DEV_AUTH_EMAIL`; `OCP_BOOTSTRAP_ADMIN_EMAILS` defaults to
  the dev email when unset, and combining dev mode with any Clerk variable is
  a config error. Dev mode logs a loud startup warning and never activates silently.
