# Upstream

Provider subsystem. The contract hides streaming, catalog, and meter I/O; concrete provider adapters implement it.

| Child | Responsibility |
|---|---|
| `contract` | provider-neutral upstream ports |
| `opencode-go` | opencode-go HTTP adapter |
