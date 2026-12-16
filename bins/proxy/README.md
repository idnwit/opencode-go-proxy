# opencode-go-proxy binary

Boots the inference proxy process of the three-service composition: a thin
routing edge with no storage adapter and no upstream key material in
configuration. Validation, usage reporting, and the authoritative key pool
all cross the account service internal API.

Remote mode only: `OCP_ACCOUNT_SERVICE_URL` + `OCP_SERVICE_TOKEN_PROXY` are
required (`OCP_SERVICE_TOKEN` is a development-only legacy fallback). The single-process in-process composition (all roles in one
binary) remains the dev/test path inside `ocp-app` — it is what the e2e
test suite boots.

Configuration is environment-only:

- `OCP_EDGE_BIND` — inference listener, default `127.0.0.1:8080`
- `OCP_UPSTREAM_BASE_URL` — upstream provider base URL
- `OCP_USER_AGENT` — upstream user-agent prefix
- `OCP_INJECT_INCLUDE_USAGE` — usage-injection toggle, default true
- `OCP_ACCOUNT_SERVICE_URL` + `OCP_SERVICE_TOKEN_PROXY` — required service pair
- `OCP_POOL_SYNC_INTERVAL_SECS` — pool sync interval, default 10
- `OCP_METER_POLL_INTERVAL_SECS` — upstream meter poll interval, default 60

Boot behavior: the runtime pool is empty until the first successful pool
sync round (spec rule 0) — inference rejects fail-closed for at most one
sync round-trip after boot.
