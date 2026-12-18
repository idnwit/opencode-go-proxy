# Kernel

Pure inference-control subsystem. It owns key selection, usage meaning, quota composition, and account invariants without performing I/O.

| Child | Responsibility |
|---|---|
| `keypool` | sticky upstream-key selection and failover |
| `metering` | usage normalization and append-only records |
| `quota` | policy composition and enforcement |
| `accounts` | member, token, team, and role invariants |
| `timeseries` | Prometheus-style time-series types, bucketing, compaction math, and query contracts |
