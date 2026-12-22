# 06 — Time-Series Metrics and Console Charts

Status: draft
Owns: Rust realization of `../specs/core/07-timeseries-metrics.md` and Grafana-style console time-series charts

Abstract: Time-series normalization, bucketing, compaction math, and columnar chart alignment live in a dependency-free kit. Persistence runs behind a hexagonal port (`TimeSeriesStore`) implemented by the SQL and in-memory adapters. The console renders charts with `uPlot` hydrated from HTML-escaped `data-fe-chart` attributes without breaking sycamore SSR escaping.

## Crate responsibilities

```mermaid
flowchart LR
    K[ocp-metrics-engine] --> SC[ocp-storage-contract]
    SC --> INMEM[ocp-storage-inmem]
    SC --> SQL[ocp-storage-sql]
    SC --> CON[console / account]
    K --> WEB[ocp-console-web + uPlot]
```

1. `crates/kernel/metrics` (`ocp-metrics-engine`, `kit`, `independent = true`, zero I/O, zero async, zero external deps):
   - Validated `MetricName`, `LabelSet`, `SeriesKey`, `SampleValue`.
   - Rolling retention resolution ladder (`resolution.rs`): `1m`/15 buckets -> `5m`/12 -> `30m`/48 -> `1h`/720 -> `1d` accumulating, integer-aligned compaction ratios (5:1, 6:1, 2:1, 24:1), fixed-width UTC bucket alignment, `auto_resolution` span selection, `retention_cutoff` scheduling.
   - Merge math (`merge.rs`): `merge_sample` (saturating, kind-checked), `estimate_quantile`.
   - Compaction scheduling (`compaction.rs`): `plan_compaction(now)` yields the ordered `1m -> 5m -> 30m -> 1h -> 1d` steps with per-tier cutoffs as a pure function of time.
   - Query contract (`query.rs`): `RangeQuery`, `TimeSeriesStream`, `IngestPoint`, `CompactionReport`, `plan_range_query`, and `to_columnar` alignment for charting.
   - Range reduction (`reduce.rs`): `RangeFold` owns label matching, `group_by` projection, and per-kind bucket reduction. Storage adapters only select samples, so every backend answers a query identically.
   - Persistence boundary (`storage.rs`): the `MetricsStorage` trait (batch dedupe, series catalog, merge-upsert, compaction scan/delete, window scan) that future toasty ORM persistence implements; the engine owns all merge/alignment/scheduling decisions so implementations only store and retrieve rows.
2. `crates/storage/contract` (`TimeSeriesStore` trait — current hexagonal port, to be adapted onto `MetricsStorage`):
   - `ingest_batch(batch_id, now_unix_s, points) -> Result<bool, StorageError>` (idempotent by `batch_id`).
   - `query_range(query) -> Result<Vec<TimeSeriesStream>, StorageError>`.
   - `compact_and_prune(now_unix_s, batch_ttl_s) -> Result<CompactionReport, StorageError>` (retention is the fixed ladder, not a configurable policy).
3. `crates/storage/sql` (Toasty over SQLite, PostgreSQL, MySQL):
   - Phase 1: stubbed `TimeSeriesStore` implementation (`StorageError::Unavailable`).
   - Phase 2 (done): durable `ts_series` (canonical series dictionary), `ts_samples` (bucketed resolution rows keyed by `(resolution, bucket_ts, series_id)`), and `ts_batches` (TTL-bounded dedupe table), plus a 5-minute (`300s`) background `compact_and_prune` loop in `crates/app`.
4. `crates/storage/inmem`:
   - Phase 1: stubbed `TimeSeriesStore` implementation (`StorageError::Unavailable`).
   - Phase 2 (done): in-memory mirror matching SQL semantics for fast tests and dev mode.
5. `crates/account` and `crates/app`:
   - Phase 3 (active): `POST /proxy/usage/rollup` dual-writes each rollup batch idempotently into `UsageStore` (`usage_rollups`) and `TimeSeriesStore` (`ts_samples`, keyed by `batch_id` for `ocp_requests_total`, `ocp_tokens_total`, and `ocp_cost_micro_usd_total`). `usage_rollups` remains the source for totals, breakdowns, and quota enforcement until a dedicated deprecation PR removes it.

## Console charting (`uPlot`)

1. The console adopts `uPlot` (~50 KB Canvas 2D time-series library) vendored as a static asset alongside htmx (`05-console-rendering.md`).
2. Chart data never uses `dangerously_set_inner_html`:
   - Server handlers convert `Vec<TimeSeriesStream>` into `ColumnarTable` (`[timestamps, ...series]`) and serialize into HTML-escaped `data-fe-chart` attributes on chart container nodes, keeping server-rendered inline SVG sparklines/histograms as the no-JS fallback.
   - A small static initializer script reads `[data-fe-chart]` nodes on `DOMContentLoaded` and `htmx:afterSwap`, mounts `uPlot` instances sized to `.fe-panel` width (replacing the SVG fallback), and syncs cursors (`uPlot.sync`) across panels sharing the same `data-fe-sync` group.
3. Per-model traffic charts on the unified usage screens and the pool-key charts read `TimeSeriesStore`. The member dashboard falls back to rollup rows; totals, breakdown tables, and quota enforcement still read `usage_rollups`.
