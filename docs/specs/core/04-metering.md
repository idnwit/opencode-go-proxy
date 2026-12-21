# 04 — Metering

Status: draft
Owns: usage extraction, usage record schema, attribution rules

Abstract: Every inference response is metered by parsing token and cost data out of the upstream response or final stream events. The proxy extracts records and submits them to the console service as usage reports (`06-account-service.md`); the console service owns storage and aggregation. Records are attributed to internal users. Prompt and completion content is never stored. Upstream cost fields are trusted as-is; the proxy never computes pricing itself.

## Extraction points

| Protocol | Non-streaming | Streaming |
|---|---|---|
| Chat Completions | `usage` object | final usage chunk, requires `stream_options.include_usage` upstream |
| Responses | `usage` object | terminal `response.completed` or `response.incomplete` event |
| Messages | `usage` object | `message_delta` event carrying final usage |

1. Cost data source is provider-declared capability (`08-provider-routing.md`): `upstream-reported` providers carry cost in the response (opencode-go uses the `usage.opencode` extension: `cost`, `billing_source`, `allowance`, `list_cost`, `tokens`); `price-list` providers report tokens only and cost is computed per rule 4 of Cost normalization.
2. `stream_options.include_usage` injection is a provider-declared capability (`08-provider-routing.md`), never core behavior: a provider whose streams withhold the usage chunk unless asked (opencode-go) declares it, a provider whose streams always carry usage (DeepSeek) does not. The injection applies only to bodies explicitly carrying `"stream":true` — a missing flag means non-streaming, and live tracing confirms both providers reject `stream_options` on non-streaming requests with a 400. When injection applies, the proxy strips the synthetic usage chunk only if upstream would not have sent it otherwise.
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
| `model` | request body | as sent; alias resolution substitutes the target model id (`10-model-aliases.md`) |
| `input_tokens` `output_tokens` `reasoning_tokens` `cache_read` `cache_write` | `usage` / `usage.opencode.tokens` | absent fields stay absent |
| `cost` | `usage.opencode.cost`, `usage.cost`, or `usage.opencode.list_cost` | micro-USD integer, normalized at write time from the upstream-reported dollar figure |
| `billing_source` `allowance` | `usage.opencode` | as reported upstream |
| `status` | proxy | `completed` / `incomplete` / `failed` |
| `latency_ms` | proxy clock | first byte and total |

1. Records are append-only in concept; durable storage persists pre-aggregated rollups keyed by `(utc_day, user_id, downstream_key_id, provider, model, protocol)` flushed by the proxy every 60 seconds, while individual request events live in the console's in-memory 1000-entry ring buffer for `/requests`. Each rollup carries `requests` (completed + incomplete), `incomplete_requests`, `failed_requests`, token totals (`input`, `output`, `reasoning`, `cache_read`, `cache_write`), `cost_micro_usd`, `cost_known_requests`, `allowance`, and timing sums (`first_byte_ms_sum`, `first_byte_count`, `total_ms_sum`, `gen_ms_sum`, `gen_output_tokens`) for weighted avg TTFT and TPS.
2. Durable records and default logs never contain prompt text, completion text, or tool call arguments. Optional `request_body` and `response_body` capture for the in-memory ring buffer is off by default and only enabled when an admin activates trace mode for a specific member, downstream token, or upstream key; traced bodies stay strictly in RAM (never written to SQLite or log files) and evict with the 1000-entry ring buffer.

## Cost normalization

1. Cost comes from upstream-reported `usage.opencode.cost` (falling back to top-level `usage.cost`, then `usage.opencode.list_cost`); the proxy uses it as-is and never computes prices itself. Zero is not always truthful: under subscription billing (`billing_source` of `go` or `go-plus`) upstream reports `cost` as `0` because nothing is billed to the balance — the consumption measure then lives in `list_cost`. When `cost` resolves to zero under subscription billing and `list_cost` is non-zero, `list_cost` is the recorded cost. Under `free` or `byok` billing a zero cost is truthful and never falls back.
2. Cost is stored as integer micro-USD (1/1,000,000 dollar); floating point never enters metering or quota paths. `allowance` is upstream-reported fractional-dollar subscription consumption and normalizes to integer micro-USD by the same exact decimal conversion. `TBD: confirm upstream allowance units beyond the observed fractional-dollar shape`
3. A response without upstream cost data records tokens only; cost fields stay absent.
4. Providers whose cost source is `price-list` report no per-request cost; the proxy computes cost as `sum(tokens × price)` using the provider's declared price list (exact decimal arithmetic, integer micro-USD at write time). The price list is provider config or catalog-derived — provider behavior; the computation itself is provider-adapter behavior feeding the same record schema. Fields with unknown price stay absent: a partially priced response records only the known parts. `TBD: mixed known/unknown token-class pricing granularity`

## Shadow stream parsing

1. Metering reads a copy of each SSE event; forwarding never waits on parsing.
2. Malformed events are skipped for metering but still forwarded.
3. Missing usage data yields a record with `status` set and token fields absent.

## Attempt-level ops metering

1. Billing metering records terminal outcomes: one usage record per inference request, attributed to the upstream key that finally served it. Pool-quality metering is a separate concern and lives in **ops counters**, not in usage records.
2. The proxy maintains cumulative-since-boot per-key counters: requests served per `(key, model, status)`, upstream errors per `(key, error_class)` — closed set `rate_limited`/`upstream_5xx`/`upstream_4xx`/`network`/`invalid_credential`/`client_abort` — with `upstream_5xx` additionally broken down per model, failover events per `(key, reason)`, and ttft/generation latency observations per `(key, model)` as fixed-boundary histogram bucket counts.
3. A failover chain A -> B increments: one failover event and one error against key A (the attempt that failed), and one request-served against key B (the terminal outcome). Attempt-level errors therefore exist in ops counters even though no usage record exists for the failed attempt — this asymmetry is deliberate, since billing must never see attempts and quality must never miss them.
4. Counters reset only on proxy restart; they are never decremented or cleared on sync success or failure. Reporting rides pool sync per `06-account-service.md` sync rule 3.

## Aggregation

1. Stats queries group usage records by user, model, protocol, quota scope, and UTC day.
2. Aggregation happens on the proxy into `(utc_day, user_id, downstream_key_id, model, protocol)` rollup deltas and flushes every 60 seconds to the console service (`POST /proxy/usage/rollup`) for batch SQLite persistence.
3. Quota enforcement reads the same durable rollup usage; in-flight and not-yet-flushed consumption is invisible to validation, so enforcement lags reality by up to the 60-second flush interval.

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

- Prometheus-style time-series metrics (`counter`, `gauge`, `histogram`, multi-resolution compaction) are specified in `07-timeseries-metrics.md` (Phase 1 spec + skeleton; runtime cutover follows in Phases 2–3).
