# ocp-internal-client

HTTP client adapter for the proxy-facing `/proxy/*` service API (`docs/specs/core/06-account-service.md`).

The proxy side of the two-service composition: validates downstream keys
through `POST /proxy/auth/validate`, reports usage through
`POST /proxy/usage/report` and `POST /proxy/usage/rollup`, and syncs pool state through
`POST /proxy/pool/sync`. Every call carries the static bearer proxy service
token. The client accepts any structurally valid base URL; transport protection
is the deployer's responsibility.

Validation fails closed: transport failure, timeout, or a malformed response rejects the downstream request `503 ConsoleServiceUnreachableError`. Usage reporting is at-least-once with bounded retry off the response path; exhaustion drops the record with a warning log, the accepted crash window of the spec.

## Interface

| Type | Role |
|---|---|
| `InternalClient` | base URL, service token, deadlines; one method per endpoint |
| `RemoteValidate` | `ValidatePort` implementation for the forwarder |
| `UsageRollupFlusher` | rollup delivery; resends an unacknowledged batch under its original id |
| `remote_usage_sink` | forwarder `UsageSink` posting reports with bounded retry |

## Dependencies

Depends on `ocp-internal-api` (wire contract), `ocp-edge-forward` (port traits), kernel types for conversion, and `reqwest` (rustls) for transport.

## Tested behaviors

- Validation sends the SHA-256 key hash, model, and bearer service token to `/proxy/auth/validate`.
- Unknown or disabled keys and deny verdicts map fail-closed to `401` and `429` envelopes naming the exhausted dimension.
- Unreachable services, wrong bearer tokens, and non-success statuses fail closed with `503 ConsoleServiceUnreachableError`.
- Usage reports retry until success, and retry exhaustion drops the record without panicking.
- Pool sync round-trips the authoritative key set with bearer authentication.
- The configured deadline covers response-body completion, not merely response headers: a stalled body fails bounded as unreachable.
- A rollup batch that was committed but not acknowledged is resent under its original id and never double-counts.
