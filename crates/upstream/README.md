# Upstream

Provider subsystem. The contract hides streaming, catalog, and meter I/O; concrete provider adapters implement it.

| Child | Responsibility |
|---|---|
| `contract` | provider-neutral upstream ports |
| `http` | HTTP transport mechanics shared by the adapters; not exported |
| `opencode-go` | opencode-go HTTP adapter |
| `deepseek` | DeepSeek HTTP adapter with price-list cost completion |
| `local-openai` | local OpenAI-compatible HTTP adapter with protocol translation |
| `mocks` | one mock provider server crate per adapter |
