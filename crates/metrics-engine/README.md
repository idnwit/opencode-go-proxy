# Metrics engine

Pure, deterministic Prometheus-style time-series metrics machinery: validated series types, merge math, the rolling retention resolution ladder (`1m/15 -> 5m/12 -> 30m/48 -> 1h/720 -> 1d/accumulating` buckets), compaction scheduling, range-query planning, and the `MetricsStorage` persistence boundary trait. Zero I/O, zero async, zero external dependencies.
