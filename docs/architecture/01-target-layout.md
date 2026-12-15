# 01 — Target modular layout

Status: draft
Owns: target Rust module boundaries for the proxy

Abstract: The proxy splits transport, core logic, provider translation, configuration, and the binary composition root. Contracts sit lower than mechanisms. Provider-specific code stays inside provider adapters.

## Target shape

```text
crates/
├─ downstream-api/       provider-neutral request, response, stream, and error types
├─ proxy-core/           routing, validation, cancellation, normalization, bounded buffering
├─ provider-contract/    provider adapter traits, capabilities, health, and error taxonomy
├─ provider-opencode-go/ first upstream adapter
├─ http-ingress/         HTTP server adapter
└─ config/               static config schema, loading, validation, redaction
bins/
└─ opencode-go-proxy/    thin composition root
```

Create crates lazily. The current `src/main.rs` remains the bootstrap composition root until real contracts land.

## Dependency direction

```mermaid
flowchart TD
    Bin[binary] --> Ingress[http-ingress]
    Bin --> Config[config]
    Bin --> OpenCodeGo[provider-opencode-go]
    Ingress --> Core[proxy-core]
    OpenCodeGo --> ProviderContract[provider-contract]
    Core --> Api[downstream-api]
    Core --> ProviderContract
    ProviderContract --> Api
```

Forbidden edges:

- Contracts must not depend on adapters, HTTP frameworks, or concrete providers.
- `proxy-core` must not depend on `provider-opencode-go`.
- Provider adapters must not depend on `http-ingress`.
- The binary must not implement business logic.

## Ownership

- Every mutable runtime component has one owner task.
- Components communicate through bounded channels.
- Shared mutable memory is forbidden in project code.
- Concrete network and clock I/O belong in adapters and the binary.

## Open questions

- TBD: Which HTTP framework should serve the downstream API?
- TBD: Should the core expose a sans-IO engine, or is async ownership with injected traits enough for this proxy?
