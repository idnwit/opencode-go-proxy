# 06 — Time-Series Metrics and Console Charts

Status: draft
Owns: Rust realization of `../specs/core/07-timeseries-metrics.md` and Grafana-style console time-series charts

Abstract: Time-series normalization, bucketing, compaction math, and columnar chart alignment live in a dependency-free kernel kit. Persistence runs behind a hexagonal port (`TimeSeriesStore`) implemented by the SQL and in-memory adapters. The console renders charts with `uPlot` hydrated from server-escaped JSON script payloads without breaking sycamore SSR escaping.

## Crate responsibilities

```mermaid
flowchart LR
    K[ocp-kernel-timeseries] --> SC[ocp-storage-contract]
    SC --> INMEM[ocp-storage-inmem]
    SC --> SQL[ocp-storage-sql]
    SC --> CON[console / account]
    K --> WEB[ocp-console-web + uPlot]
```

1. `crates/kernel/timeseries` (`ocp-kernel-timeseries`, `kit`, `independent = true`, zero I/O, zero external deps):
   - Validated `MetricName`, `LabelSet`, `SeriesKey`, `MetricKind`, `SampleValue`, `Resolution`, `RetentionPolicy`.
   - UTC bucket alignment (including integer calendar `Month` alignment), `auto_resolution`, `merge_sample`, `estimate_quantile`.
   - `RangeQuery`, `TimeSeriesStream`, `IngestPoint`, `CompactionReport`, and `to_columnar` alignment for charting.
2. `crates/storage/contract` (`TimeSeriesStore` trait):
   - `ingest_batch(batch_id, now_unix_s, points) -> Result<bool, StorageError>` (idempotent by `batch_id`).
   - `query_range(query) -> Result<Vec<TimeSeriesStream>, StorageError>`.
   - `compact_and_prune(now_unix_s, policy, batch_ttl_s) -> Result<CompactionReport, StorageError>`.
3. `crates/storage/sql` (Toasty over SQLite, PostgreSQL, MySQL):
   - Phase 1: stubbed `TimeSeriesStore` implementation (`StorageError::Unavailable`).
   - Phase 2: durable `ts_series` (canonical series dictionary), `ts_samples` (bucketed resolution rows keyed by `(resolution, bucket_ts, series_id)`), and `ts_batches` (TTL-bounded dedupe table), plus background `compact_and_prune` execution.
4. `crates/storage/inmem`:
   - Phase 1: stubbed `TimeSeriesStore` implementation (`StorageError::Unavailable`).
   - Phase 2: in-memory mirror matching SQL semantics for fast tests and dev mode.

## Console charting (`uPlot`)

1. The console adopts `uPlot` (~50 KB Canvas 2D time-series library) loaded via static `<script>` alongside `htmx.org` (`05-console-rendering.md`) or vendored static asset.
2. Chart data never uses `dangerously_set_inner_html`:
   - Server handlers convert `Vec<TimeSeriesStream>` into `ColumnarTable` (`[timestamps, ...series]`) and serialize into an HTML-escaped `<script type="application/json" data-fe-chart="...">` node or `data-chart` attribute.
   - A small static initializer script reads JSON nodes after initial load and `htmx:afterSwap`, mounts `uPlot` instances sized to `.fe-panel` width, and syncs cursors (`uPlot.sync`) across panels sharing the same `data-fe-sync` group.
3. Existing SVG sparklines/histograms remain valid during Phase 1–2; Phase 3 swaps dashboard time-series panels to `uPlot`.
