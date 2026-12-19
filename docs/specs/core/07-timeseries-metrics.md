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

The resolution ladder is a rolling budget: every tier except the coarsest holds a fixed number of buckets per series, so per-series storage is constant regardless of traffic or age. Only the `1d` tier accumulates — one point per series per day, forever.

| Resolution | Bucket alignment (UTC) | Covers age | Fixed buckets per series | Source for compaction |
|---|---|---|---|---|
| `1m` | `floor(ts / 60) * 60` | `<= 15m` | 15 | raw ingested points |
| `5m` | `floor(ts / 300) * 300` | `<= 1h` | 12 | closed `1m` buckets (5:1) |
| `30m` | `floor(ts / 1800) * 1800` | `<= 24h` | 48 | closed `5m` buckets (6:1) |
| `1h` | `floor(ts / 3600) * 3600` | `<= 30d` | 720 | closed `30m` buckets (2:1) |
| `1d` | `floor(ts / 86400) * 86400` | unlimited | accumulating (`365`/year) | closed `1h` buckets (24:1) |

1. Compaction ratios are integer-aligned: every coarse bucket boundary coincides with fine bucket boundaries, so compaction never splits a source bucket.
2. Only **closed** buckets (`bucket_end <= compaction_cutoff`) are compacted upward into the next coarser resolution; once compacted, the expired fine buckets are pruned.
3. Retention is a fixed consequence of the ladder, not a configurable policy: an operator who needs longer fine-grained history changes this spec, not a config file. `TBD: whether any deployment ever needs a config escape.`
4. There is no monthly tier: queries longer than 30 days read `1d` points, which at self-hosted series counts is cheap enough that a coarse monthly tier would only add machinery.

## Compaction and merge rules

1. Periodic compaction executes `1m -> 5m -> 30m -> 1h -> 1d` over closed buckets, then prunes expired buckets per resolution and expired `batch_id` rows older than `batch_ttl_s`.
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
   - `resolution`: optional override; when absent, automatically selected from `span = to_unix_s - from_unix_s` as the finest resolution covering the whole span: `<= 15m -> 1m`, `<= 1h -> 5m`, `<= 24h -> 30m`, `<= 30d -> 1h`, `> 30d -> 1d`.
   - `group_by`: optional label keys for cross-series aggregation.
   - `aggregation`: `sum`, `avg`, `min`, `max`, `rate` (per second over bucket duration), or `quantile(q)` (`0.0 <= q <= 1.0`, linear interpolation inside histogram buckets).
2. Queries return ordered `TimeSeriesStream` items (`metric`, `labels`, time-ordered `points` of `(timestamp_unix_s, value: f64)`).

## Standard inference metrics

| Metric | Kind | Typical labels | Unit |
|---|---|---|---|
| `ocp_requests_total` | `counter` | `user_id`, `downstream_key_id`, `provider`, `model`, `protocol`, `status` | requests |
| `ocp_tokens_total` | `counter` | `user_id`, `provider`, `model`, `token_kind` (`input`/`output`/`reasoning`/`cache_read`/`cache_write`) | tokens |
| `ocp_cost_micro_usd_total` | `counter` | `user_id`, `provider`, `model`, `billing_source` | micro-USD |
| `ocp_ttft_ms` | `histogram` | `provider`, `model`, `protocol`, `upstream_key_id` (present on ops-ingested observations) | milliseconds |
| `ocp_request_duration_ms` | `histogram` | `provider`, `model`, `protocol`, `status` | milliseconds |
| `ocp_upstream_pool_keys` | `gauge` | `provider`, `state` (`ready`/`rate_limited`/`disabled`) | keys |
| `ocp_upstream_requests_total` | `counter` | `upstream_key_id`, `provider`, `model`, `status` | requests |
| `ocp_upstream_errors_total` | `counter` | `upstream_key_id`, `provider`, `error_class` | errors |
| `ocp_upstream_5xx_errors_total` | `counter` | `upstream_key_id`, `provider`, `model` | errors |
| `ocp_failover_events_total` | `counter` | `upstream_key_id`, `provider`, `reason` (`rate_limited`/`upstream_5xx`/`network`/`invalid_credential`) | events |
| `ocp_upstream_quota_remaining` | `gauge` | `upstream_key_id`, `provider`, `window` (`rolling`/`weekly`/`monthly`) | fraction 0..1 |
| `ocp_sticky_sessions` | `gauge` | `upstream_key_id` | sessions |
| `ocp_generation_ms` | `histogram` | `provider`, `model`, `upstream_key_id` | milliseconds |

Pool-key ops metric rules:

1. **Axis separation is normative**: billing metrics (`ocp_requests_total`, `ocp_tokens_total`, `ocp_cost_micro_usd_total`) never carry `upstream_key_id`; ops metrics (`ocp_upstream_*`) never carry `user_id` or `downstream_key_id`. The two axes join only at query-render time inside the console. Rationale: crossing the axes multiplies series by the product of both entity sets for zero additional information — per-key-per-member usage is not an operator question.
2. `error_class` is a closed set: `rate_limited` (upstream 429), `upstream_5xx`, `upstream_4xx`, `network`, `invalid_credential`, `client_abort`.
3. Only `upstream_5xx` errors additionally emit into `ocp_upstream_5xx_errors_total` with a `model` label: rate limits and invalid credentials are key-level properties independent of model, while 5xx attribution per model answers "is one model broken upstream or is the key weak". All other classes stay model-free.
4. Ops counters derive from cumulative-since-boot per-key counters reported on pool sync (`06-account-service.md`); the console computes deltas between successive reports and emits counter points bucketed at the report minute. A proxy restart resets counters to zero — detected by `boot_id` change — and the delta for that round is the post-restart value itself.
5. `ocp_upstream_quota_remaining` derives from the upstream meter snapshots already crossing pool sync; one gauge point per meter poll per window.

## Migration plan

- **Phase 1 (done):** Normative contract (`07-timeseries-metrics.md`), pure metric/bucket math, and storage port stubs. Existing `usage_rollups` behavior stays unchanged.
- **Phase 2 (done):** Multi-dialect SQL and in-memory time-series backends, 5-minute background compaction loop, and contract tests.
- **Phase 3 (active):** Dual-write `POST /proxy/usage/rollup` into the time-series store and hydrate progressive-enhancement `uPlot` charts with SVG fallback. `usage_rollups` stays the read and quota source until a dedicated deprecation change removes it.
- **Phase 4:** Rolling retention ladder (`1m/15m -> 5m/1h -> 30m/24h -> 1h/30d -> 1d/unlimited`) replaces the original fixed retention table; minute-grain dual-write replaces day-midnight timestamps. Pool-key ops metrics land via cumulative counters on pool sync, feeding the unified usage screens of `../console/04-usage-views.md`.

## Invariants

| Invariant | Check |
|---|---|
| Durable storage size is independent of request count for fixed active series | compaction & retention test |
| Counter and histogram merges are associative and saturating | kernel unit test |
| Same-kind merge mismatches (`bounds_ms` or `MetricKind`) fail closed | kernel unit test |
| Every coarse bucket boundary coincides with fine bucket boundaries at all ladder ratios (5:1, 6:1, 2:1, 24:1) | bucket alignment test |
| Fixed tiers (`1m`/`5m`/`30m`/`1h`) hold at most their fixed bucket count per series after compaction | rolling retention test |

## Open questions

- TBD: single-resolution range queries have a cascading coverage hole — the rolling ladder compacts buckets out of each fine tier as data ages (`1m` holds ~15m, `5m` ~1h, `30m` ~24h), so the span-auto-selected tier never holds the most recent data younger than its compaction horizon. Console callers currently union every finer-or-equal tier at query time and regrid counters onto the span grid (exact because compaction prunes what it rolls up and ratios are integer-aligned); whether the query contract should instead union resolutions inside the store is undecided.

- Should `ocp_upstream_pool_keys` capture periodic gauges per proxy instance or cluster-deduplicated snapshots? `TBD` — single-proxy deployments make this moot until multi-proxy exists; when it does, ops metrics gain a `proxy_instance` label as a new parallel series set rather than a migration.
- What finite retention cap (if any) should the accumulating `1d` tier use? `TBD` — at one point per series per day, a year costs ~365 points per series, so the question is storage-cosmetic rather than structural.
