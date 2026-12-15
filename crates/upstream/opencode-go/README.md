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
- HTTPS base URLs and loopback-only HTTP test URLs validate; non-loopback HTTP and empty user agents reject.
- Trailing slashes normalize out of configured base URLs.
- RFC3339 `...Z` meter timestamps convert exactly and reject malformed dates, offsets, and invalid leap days.

Exchange streaming:
- Inference requests carry authorization, session, composed user-agent, custom headers, and path upstream.
- Response chunks stream incrementally without buffering.
- Cancellation releases stalled streams promptly.
- Connection refusal and mid-stream disconnects surface as unreachable errors.

Error mapping:
- 401/403/429/5xx statuses classify for failover, including entitlement envelopes; malformed bodies fall back to status.
- Non-failover 4xx responses pass through with status and body intact.

Catalog and usage:
- Model catalog payloads pass byte-identically, and non-JSON payloads reject as malformed.
- Usage fixtures parse rolling/weekly/monthly status, percent, and reset times; malformed meters reject.
- Usage endpoint error statuses classify, while ordinary pass-through statuses are not errors.
