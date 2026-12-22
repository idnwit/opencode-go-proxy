# opencode-go upstream

opencode-go HTTP adapter behind the upstream contract.

## Quick start

Construct [`OpenCodeGoClient`] through the composition root with an
[`OpenCodeGoConfig`] carrying the provider base URL and the proxy user-agent
prefix. The client POSTs pass-through inference requests, streams response
body bytes untouched, classifies errors for key-pool failover, and reads the
`/v1/models` catalog and `/v1/usage` quota meters per
`docs/specs/providers/01-opencode-go.md`.

## Tested behaviors

Configuration and time:
- Base URLs validate structurally: `http` and `https` are both accepted, because transport protection is the deployer's responsibility (`docs/specs/core/06-account-service.md`).
- Base URLs carrying userinfo, query, or fragment components reject.
- Trailing slashes normalize out of configured base URLs; empty user agents reject.
- RFC3339 `...Z` meter timestamps convert exactly and reject malformed dates, offsets, invalid leap days, pre-epoch years, and non-ASCII input without panicking.

Exchange streaming:
- Inference requests carry authorization, session, composed user-agent, custom headers, and path upstream; request bodies pass through byte-identical, including binary payloads.
- Response chunks stream incrementally without buffering.
- Cancellation releases stalled streams promptly and the upstream connection itself closes, which the fake server observes.
- Connection refusals surface as unreachable network errors; mid-stream body failures surface as malformed-response errors, never key failures.
- Hop-by-hop response headers strip, including `proxy-connection` and headers nominated by the `connection` header.

Error mapping:
- 401/403/429/5xx statuses classify for failover, including entitlement envelopes; malformed bodies fall back to status.
- Error-body reads are byte-bounded and time-bounded: a stalled error body still classifies promptly from its status alone.
- Non-failover 4xx responses pass through with status and body intact.

Catalog and usage:
- Model catalog payloads pass byte-identically, and non-JSON payloads reject as malformed.
- Successful catalog and usage bodies are byte-bounded; oversized payloads reject as malformed.
- Usage fixtures parse rolling/weekly/monthly status, percent, and reset times; malformed meters reject.
- Usage endpoint error statuses classify, while ordinary pass-through statuses are not errors.
- The usage extension fills token gaps from `usage.opencode.tokens`, sums cache writes, and records `list_cost` when subscription billing reports zero cost.
- Requests always ask for `identity` encoding, so metering reads plain bytes.
