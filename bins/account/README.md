# opencode-go-account binary

Boots the account-service process: the single owner of the storage port,
serving the merged `/internal/` (proxy-facing plus console endpoints) and
`/admin/` machine-admin surfaces on one listener.

The binary owns process boot only; reusable wiring lives in `ocp-app`.
Configuration is environment-only:

- `OCP_ACCOUNT_BIND` — listener, default `127.0.0.1:8082`
- `OCP_SERVICE_TOKEN_PROXY` + `OCP_SERVICE_TOKEN_CONSOLE` — distinct inter-service bearer tokens (required in production, 32+ chars each); legacy single `OCP_SERVICE_TOKEN` is a development fallback
- `OCP_ADMIN_KEYS` — comma-separated machine admin keys (required)
- `OCP_UPSTREAM_KEYS` — optional comma-separated boot-time upstream key seeding
- `OCP_BOOTSTRAP_ADMIN_EMAILS` — optional; first-sign-in role resolution

v1 composes the in-memory storage adapter: restart-lossy, deployment-shape
proof rather than production persistence.
