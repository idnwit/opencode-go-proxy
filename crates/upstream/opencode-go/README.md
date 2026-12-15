# opencode-go upstream

opencode-go HTTP adapter behind the upstream contract.

## Quick start

Construct [`OpenCodeGoClient`] through the composition root with an
[`OpenCodeGoConfig`] carrying the provider base URL and the proxy user-agent
prefix. The client POSTs pass-through inference requests, streams response
body bytes untouched, classifies errors for key-pool failover, and reads the
`/v1/models` catalog and `/v1/usage` quota meters per
`docs/specs/providers/01-opencode-go.md`.
