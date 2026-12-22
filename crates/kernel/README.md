# Kernel

Pure inference-control subsystem. It owns key selection, usage meaning, quota composition, account invariants, and time-series math without performing I/O.

| Child | Responsibility |
|---|---|
| `keypool` | sticky upstream-key selection and failover |
| `metering` | usage normalization and append-only records |
| `quota` | policy composition and enforcement |
| `accounts` | member, token, team, and role invariants |
| `metrics` | time-series merge, retention ladder, and compaction planning |
