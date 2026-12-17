# Storage

Persistence subsystem. The contract is the hexagonal port; adapters are replaceable persistence mechanisms.

| Child | Responsibility |
|---|---|
| `contract` | account, usage, quota, and upstream-key storage ports |
| `inmem` | in-memory adapter for bootstrap and contract tests |
| `sqlite` | durable SQLite adapter for the console service's accounts, usage, quota, and upstream keys |
