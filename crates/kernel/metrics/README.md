# Metrics engine

Pure, deterministic Prometheus-style time-series metrics machinery: validated series types, merge math, the rolling retention resolution ladder (`1m/15 -> 5m/12 -> 30m/48 -> 1h/720 -> 1d/accumulating` buckets), compaction scheduling, range-query planning and reduction, and the `MetricsStorage` persistence boundary trait. Zero I/O, zero async, zero external dependencies.

## Tested behaviors

- Metric names, label limits, and canonical series keys validate.
- Counter, gauge, and histogram samples merge; counter merges are associative and saturating, and cross-kind merges reject.
- Quantiles interpolate linearly inside histogram buckets.
- Compaction covers the full ladder, cascades within one pass, and never touches open buckets.
- Fixed tiers never exceed their bucket budget after compaction.
- Coarse bucket boundaries coincide with fine boundaries at every ratio.
- Range planning selects the resolution from the span and validates query bounds.
- Ingest points of one minute fold deterministically.
- Range reduction gives each metric kind one documented meaning per aggregation, rejects mixed kinds, and keeps only `group_by` labels.
