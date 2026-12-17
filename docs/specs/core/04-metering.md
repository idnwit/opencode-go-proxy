# 04 — Metering

Status: draft
Owns: usage extraction, usage record schema, attribution rules

Abstract: Every inference response is metered by parsing token and cost data out of the upstream response or final stream events. The proxy extracts records and submits them to the console service as usage reports (`06-account-service.md`); the console service owns storage and aggregation. Records are attributed to internal users. Prompt and completion content is never stored. Upstream cost fields are trusted as-is; the proxy never computes pricing itself.

## Extraction points

| Protocol | Non-streaming | Streaming |
|---|---|---|
| Chat Completions | `usage` object | final usage chunk, requires `stream_options.include_usage` upstream |
| Responses | `usage` object | `response.completed` event |
| Messages | `usage` object | `message_delta` event carrying final usage |

1. Cost data comes from the `usage.opencode` extension: `cost`, `billing_source`, `allowance`, `list_cost`, `tokens`.
2. When a client omits `stream_options.include_usage` on Chat Completions, the proxy injects it and strips the synthetic usage chunk only if upstream would not have sent it otherwise. `TBD: confirm upstream behavior with and without the flag`
3. Aborted or errored streams record whatever usage was observed, flagged `incomplete`.

## Usage record schema

| Field | Source | Notes |
|---|---|---|
| `id` | generated | opaque |
| `timestamp` | proxy clock | request start, UTC |
| `user_id` | downstream key | attribution key |
| `key_id` | downstream key id | supports key rotation |
| `upstream_key_id` | pool | opaque id, never the secret |
| `session_id` | header or synthesized | |
| `protocol` | endpoint family | `messages` / `responses` / `chat-completions` |
| `model` | request body | as sent |
| `input_tokens` `output_tokens` `reasoning_tokens` `cache_read` `cache_write` | `usage` / `usage.opencode.tokens` | absent fields stay absent |
| `cost` | `usage.opencode.cost`, `usage.cost`, or `usage.opencode.list_cost` | micro-USD integer, normalized at write time from the upstream-reported dollar figure |
| `billing_source` `allowance` | `usage.opencode` | as reported upstream |
| `status` | proxy | `completed` / `incomplete` / `failed` |
| `latency_ms` | proxy clock | first byte and total |

1. Records are append-only; nothing updates or deletes them except retention.
2. Records never contain prompt text, completion text, or tool call arguments.

## Cost normalization

1. Cost comes from upstream-reported `usage.opencode.cost` (falling back to top-level `usage.cost`, then `usage.opencode.list_cost`); the proxy uses it as-is and never computes prices itself.
2. Cost is stored as integer micro-USD (1/1,000,000 dollar); floating point never enters metering or quota paths.
3. A response without upstream cost data records tokens only; cost fields stay absent.
4. TODO: if a future provider does not report per-request cost, compute it from a price list derived from its catalog. Out of scope for the opencode-go adapter.

## Shadow stream parsing

1. Metering reads a copy of each SSE event; forwarding never waits on parsing.
2. Malformed events are skipped for metering but still forwarded.
3. Missing usage data yields a record with `status` set and token fields absent.

## Aggregation

1. Stats queries group usage records by user, model, protocol, quota scope, and UTC day.
2. Aggregation happens at query time in the console service over records in its storage port; no pre-computed counters are required.
3. Quota enforcement reads the same recorded usage; in-flight and not-yet-reported consumption is invisible to validation, so enforcement lags reality by the report path delay.

### Amendments after implementation review

- Stats aggregation counts `requests` as completed + incomplete only; failed records still sum tokens/cost/allowance (upstream consumed them).
- Stats group keys: user id, model id, protocol (`messages`/`responses`/`chat-completions`), or UTC day.
- Usage history ordering is by record timestamp, newest first; insertion order is not authoritative since completion order interleaves.

## Invariants

| Invariant | Check |
|---|---|
| Every completed upstream response yields exactly one usage record, given the report eventually arrives; idempotent dedupe makes retries safe | integration test |
| Streams forward byte-identical with metering active | pass-through fixture test |
| No record field contains request or response body content | schema lint test |

## Open questions

- TBD: Should metering emit metrics (Prometheus-style) in addition to records?
