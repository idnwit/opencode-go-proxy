# Storage

Persistence subsystem. The contract is the hexagonal port; adapters are replaceable persistence mechanisms.

| Child | Responsibility |
|---|---|
| `contract` | account, usage, quota, upstream-key, model-alias, and time-series storage ports |
| `inmem` | in-memory adapter for bootstrap and contract tests |
| `sql` | durable SQL adapter (SQLite, PostgreSQL, MySQL) for the console service's persistence |
