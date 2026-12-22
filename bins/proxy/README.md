# opencode-go-proxy binary

Boots the inference proxy process of the two-service composition: a thin
routing edge with no storage adapter and no upstream key material in
configuration. Validation, usage reporting, and the authoritative key pool
all cross the console service `/proxy/*` API.

The single-process in-process composition remains the dev/test path inside
`ocp-app` — it is what the e2e test suite boots.

Configuration is environment-only:

- `OCP_EDGE_BIND` — inference listener, default `127.0.0.1:8080`
- `OCP_CONSOLE_SERVICE_URL` — console service base URL, default `http://127.0.0.1:8081`; any structurally valid `http`/`https` URL. Transport protection is the deployer's responsibility (`docs/specs/core/06-account-service.md`)
- `OCP_SERVICE_TOKEN_PROXY` — required bearer token matching the console service (at least 32 characters)
- `OCP_UPSTREAM_BASE_URL` — opencode-go base URL, default `https://opencode.ai/inference/go`
- `OCP_DEEPSEEK_BASE_URL` — DeepSeek base URL, default `https://api.deepseek.com`
- `OCP_LOCAL_OPENAI_BASE_URL` — local OpenAI-compatible base URL, default `http://127.0.0.1:8009`
- `OCP_USER_AGENT` — upstream user-agent prefix
- `OCP_INJECT_INCLUDE_USAGE` — usage-injection toggle, default true
- `OCP_POOL_SYNC_INTERVAL_SECS` — pool sync interval, default 10
- `OCP_METER_POLL_INTERVAL_SECS` — upstream meter poll interval, default 60
- `OCP_USAGE_ROLLUP_INTERVAL_SECS` — usage rollup flush interval, default 60

Boot behavior: the runtime pool is empty until the first successful pool
sync round (spec rule 0) — inference rejects fail-closed for at most one
sync round-trip after boot. The edge serves inference routes only; admin
actions live in the console htmx UI under `/admin/*`.
