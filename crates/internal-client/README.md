# ocp-internal-client

HTTP client adapter for the account service internal API (`docs/specs/core/06-account-service.md`).

The proxy side of the three-service split: validates downstream keys through `POST /internal/auth/validate`, reports usage through `POST /internal/usage/report`, and syncs pool state through `POST /internal/pool/sync`. Every call carries the static bearer service token over TLS or loopback.

Validation fails closed: transport failure, timeout, or a malformed response rejects the downstream request `503 AccountServiceUnreachableError`. Usage reporting is at-least-once with bounded retry off the response path; exhaustion drops the record with a warning log, the accepted crash window of the spec.

## Interface

| Type | Role |
|---|---|
| `InternalClient` | base URL, service token, deadlines; one method per endpoint |
| `RemoteValidate` | `ValidatePort` implementation for the forwarder |
| `remote_usage_sink` | forwarder `UsageSink` posting reports with bounded retry |

## Dependencies

Depends on `ocp-internal-api` (wire contract), `ocp-edge-forward` (port traits), kernel types for conversion, and `reqwest` (rustls) for transport.

## Tested behaviors

- Validation, reporting, pool-sync, and console calls carry the bearer service token and trusted member header shape.
- The configured deadline covers response-body completion, not merely response headers: slow-body validate and console calls fail bounded.
- Malformed successful payloads fail closed instead of fabricating validation or console state.
- Console admin mutations serialize quota policies in the shared dimension/bound wire shape and map typed error bodies to console errors; the admin pool view parses rows, meters, and the `last_known` flag fail-closed.
