# 07 — Time-Series Metrics

Status: draft
Owns: Prometheus-style metric stream model, bounded bucket compaction, retention, and range query contract

Abstract: Durable metric storage must scale with time windows and active metric series, never with request volume. Proxy nodes aggregate completed inference traffic into time-series points and submit periodic batches; durable storage compacts finer windows into coarser windows and prunes expired buckets and deduplication records on a fixed schedule.

## Storage-bound invariant

1. Durable metric storage scales strictly as `O(total_buckets * active_series)`, independent of total inference request count.
2. Per-request inspection logs (`1000` newest entries) stay strictly in console RAM (`04-metering.md`) and never enter durable metric tables.
3. Batch-deduplication records (`batch_id`) carry a finite TTL (default `7d`) and are pruned alongside expired sample buckets so deduplication state cannot grow unbounded.

## Stream model

1. Every time series is identified by `SeriesKey(metric, labels)`:
   - `metric`: ASCII identifier matching `[a-z_:][a-z0-9_:]*`, length `1..=128`.
   - `labels`: canonically sorted map of `key -> value`, at most `12` pairs; keys length `1..=64`, values length `0..=128`.
2. Canonical series identity is formatted deterministically (`metric{k1="v1",k2="v2"}` or `metric` when empty).
3. High-cardinality per-request values (`request_id`, `session_id`, timestamps, error strings) are forbidden in `labels`.
4. Closed set of metric kinds (`MetricKind`):
   - `counter`: monotonic additive integer delta (`u64`), accumulated with saturating addition.
   - `gauge`: point-in-time observation summarized per bucket as `{ count: u64, sum: f64, min: f64, max: f64, last: f64, last_ts_unix_s: u64 }`.
   - `histogram`: cumulative observation count per fixed ascending latency bucket boundary (`bounds_ms`), plus explicit `+Inf` overflow count, total `sum: u64`, and total `count: u64`.

## Resolutions and default retention

| Resolution | Bucket alignment (UTC) | Default retention | Source for compaction |
|---|---|---|---|
| `1m` | `floor(ts / 60) * 60` | `48h` (`172_800s`) | raw ingested points |
| `1h` | `floor(ts / 3600) * 3600` | `90d` (`7_776_000s`) | closed `1m` buckets |
| `1d` | `floor(ts / 86400) * 86400` | `730d` (`63_072_000s`) | closed `1h` buckets |
| `1mo` | UTC calendar month start (`YYYY-MM-01T00:00:00Z`) | unlimited (`TBD:` optional cap) | closed `1d` buckets |

1. Retention is configurable via policy; defaults above apply when unconfigured.
2. Only **closed** buckets (`bucket_end <= compaction_cutoff`) are compacted upward into the next coarser resolution.

## Compaction and merge rules

1. Periodic compaction executes `1m -> 1h -> 1d -> 1mo` over closed buckets, then prunes expired buckets per resolution and expired `batch_id` rows older than `batch_ttl_s`.
2. Merge rules when combining `(existing, incoming)` samples of the same series and bucket:
   - `counter`: `existing.saturating_add(incoming)`.
   - `gauge`: `count` sums saturatingly, `sum` sums, `min = min(a, b)`, `max = max(a, b)`, and `last` comes from whichever sample has the greater `last_ts_unix_s` (tie breaks to `incoming`).
   - `histogram`: requires identical `bounds_ms` (mismatch is an error); `counts` add element-wise saturatingly, `sum` and `count` add saturatingly.
3. Merging samples of different `MetricKind` values is rejected as `IncompatibleMerge`.

## Query contract

1. `RangeQuery` specifies:
   - `metric`: required `MetricName`.
   - `matchers`: zero or more label filters (`Eq(key, value)` or `In(key, values)`).
   - `from_unix_s`, `to_unix_s`: strict half-open time window (`from_unix_s < to_unix_s`).
   - `resolution`: optional override; when absent, automatically selected from `span = to_unix_s - from_unix_s`: `<= 48h -> 1m`, `<= 90d -> 1h`, `<= 730d -> 1d`, `> 730d -> 1mo`.
   - `group_by`: optional label keys for cross-series aggregation.
   - `aggregation`: `sum`, `avg`, `min`, `max`, `rate` (per second over bucket duration), or `quantile(q)` (`0.0 <= q <= 1.0`, linear interpolation inside histogram buckets).
2. Queries return ordered `TimeSeriesStream` items (`metric`, `labels`, time-ordered `points` of `(timestamp_unix_s, value: f64)`).

## Standard inference metrics

| Metric | Kind | Typical labels | Unit |
|---|---|---|---|
| `ocp_requests_total` | `counter` | `user_id`, `downstream_key_id`, `provider`, `model`, `protocol`, `status` | requests |
| `ocp_tokens_total` | `counter` | `user_id`, `provider`, `model`, `token_kind` (`input`/`output`/`reasoning`/`cache_read`/`cache_write`) | tokens |
| `ocp_cost_micro_usd_total` | `counter` | `user_id`, `provider`, `model`, `billing_source` | micro-USD |
| `ocp_ttft_ms` | `histogram` | `provider`, `model`, `protocol` | milliseconds |
| `ocp_request_duration_ms` | `histogram` | `provider`, `model`, `protocol`, `status` | milliseconds |
| `ocp_upstream_pool_keys` | `gauge` | `provider`, `state` (`ready`/`rate_limited`/`disabled`) | keys |

## Migration plan

- **Phase 1 (done):** Normative contract (`07-timeseries-metrics.md`), pure metric/bucket math, and storage port stubs. Existing `usage_rollups` behavior stays unchanged.
- **Phase 2 (done):** Multi-dialect SQL and in-memory time-series backends, 5-minute background compaction loop, and contract tests.
- **Phase 3 (active):** Dual-write `POST /proxy/usage/rollup` into the time-series store and hydrate progressive-enhancement `uPlot` charts with SVG fallback. `usage_rollups` stays the read and quota source until a dedicated deprecation change removes it.

## Invariants

| Invariant | Check |
|---|---|
| Durable storage size is independent of request count for fixed active series | compaction & retention test |
| Counter and histogram merges are associative and saturating | kernel unit test |
| Same-kind merge mismatches (`bounds_ms` or `MetricKind`) fail closed | kernel unit test |
| `1mo` bucket alignment always lands on UTC month boundaries, including leap years | calendar alignment test |

## Open questions

- Should `ocp_upstream_pool_keys` capture periodic gauges per proxy instance or cluster-deduplicated snapshots? `TBD`
- What finite retention cap (if any) should `1mo` use in hosted deployments? `TBD`
