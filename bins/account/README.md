# opencode-go-account binary

Boots the account-service process: the single owner of the storage port,
serving the merged `/internal/` (proxy-facing plus console endpoints) and
`/admin/` machine-admin surfaces on one listener.

The binary owns process boot only; reusable wiring lives in `ocp-app`.
Configuration is environment-only:

- `OCP_ACCOUNT_BIND` — listener, default `127.0.0.1:8082`
- `OCP_ACCOUNT_DB_PATH` — SQLite database path, default `ocp-account.sqlite`; image defaults to `/data/account.sqlite` on volume `/data`
- `OCP_SERVICE_TOKEN_PROXY` + `OCP_SERVICE_TOKEN_CONSOLE` — distinct inter-service bearer tokens (required in production, 32+ chars each); legacy single `OCP_SERVICE_TOKEN` is a development fallback
- `OCP_ADMIN_KEYS` — comma-separated machine admin keys (required)
- `OCP_UPSTREAM_KEYS` — optional comma-separated positional boot seeding under reserved ids `boot-key-1..N`
- `OCP_BOOTSTRAP_ADMIN_EMAILS` — optional; first-sign-in role resolution

The binary composes the durable SQLite storage adapter. Accounts, tokens,
quotas, teams, memberships, usage records, and key metadata survive restarts.
Disabling a key persists across restart, including boot-seeded keys, with the
disable cause (manual or invalid credential) preserved.
Boot seeding is positional and never destructive: entry `N` maps to reserved
id `boot-key-N`; re-seeding refreshes secret material while preserving stored
enablement and disable cause. Removing an entry leaves its stored key intact;
disable keys through the admin or console API instead of editing the env list.
Boot validates the whole plan before writing: duplicate entries, reordered
entries, or a secret already stored under another id fail closed with no
mutation. Valid plans apply as one atomic batch.
Schema evolution beyond the initial schema remains `TBD:`; toasty 0.7
migrations are not applied automatically.
An absent `OCP_ACCOUNT_DB_PATH` creates a new file with mode `0600` on Unix.
An existing database file must deny group and other permission bits; open fails
closed otherwise. Run `chmod 600 <path>` to fix permissions.
