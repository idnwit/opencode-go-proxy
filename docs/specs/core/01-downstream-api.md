# 01 — Downstream API

Status: draft
Owns: the HTTP contract downstream clients observe

Abstract: The proxy exposes three pass-through protocol families so existing coding agents connect unchanged. Pass-through exchanges never rewrite request or response bodies; the only declared exceptions are the surgical alias model-field rewrite of `10-model-aliases.md`, provider protocol translation of `08-provider-routing.md`, and targeted stream-usage injection of `04-metering.md`. The proxy authenticates callers, injects upstream credentials and identity headers, and streams responses event by event.

## Endpoints

| Protocol | Path | Clients |
|---|---|---|
| Anthropic Messages | `POST /anthropic/v1/messages` | Claude Code (`ANTHROPIC_BASE_URL=<proxy>/anthropic`) |
| OpenAI Responses | `POST /openai/v1/responses` | Codex (`wire_api = "responses"`) |
| OpenAI Chat Completions | `POST /openai/v1/chat/completions` | Pi, Hermes, generic tooling |
| Model catalog | `GET /openai/v1/models` | any client discovery |

1. Every inference path forwards to the provider selected by strict alias resolution (`10-model-aliases.md`); the path suffix mapping onto the upstream base URL is provider behavior. The query string is part of that suffix and forwards unchanged. The model catalog is the operator-controlled alias list, never the raw upstream provider catalogs.
2. Any other path returns `404` without contacting upstream.
3. The catalog response may be cached for at most 300 seconds.

## Authentication

1. Inference and model-catalog endpoints require `Authorization: Bearer <downstream key>`. Anthropic SDK shaped clients may present the same downstream key in `x-api-key`; `Authorization` wins when both exist.
2. Missing or unknown keys return `401` with no upstream call.
3. The downstream key never appears in logs or upstream traffic.

## Header handling

| Header | Rule |
|---|---|
| `Authorization`, `x-api-key` | the downstream credential never crosses the boundary; what replaces it is provider behavior |
| Session headers | forwarding, synthesis, and upstream injection are provider behavior (the core supplies the sticky session id; see `02-key-pool.md`) |
| `User-Agent` | chaining rules are provider behavior |
| Request body | forwarded byte-for-byte except the declared surgical alias model-field rewrite, provider translation, targeted stream-usage injection named in the abstract, and stop-sequence emulation (`10-model-aliases.md`) |
| Response body | forwarded byte-for-byte on pass-through exchanges; stop-sequence emulation truncates at a match (`10-model-aliases.md`) |

1. The core guarantees exactly two things for every provider: downstream credentials never leak upstream, and pass-through exchanges forward byte-identical outside the declared exceptions named in the abstract and the header table. Every other header and rewrite rule is owned by the provider adapter (`08-provider-routing.md` boundary table).
2. Hop-by-hop headers (`Connection`, `Transfer-Encoding`, `Content-Length`) are recomputed per leg.

## Streaming

```mermaid
sequenceDiagram
    participant C as Downstream client
    participant P as Proxy
    participant U as opencode-go
    C->>P: POST /anthropic/v1/messages (stream)
    P->>U: same body, upstream key injected
    U-->>P: SSE event 1
    P-->>C: SSE event 1 (immediately)
    U-->>P: SSE event n (usage)
    P-->>C: SSE event n
    Note over P: metering extracted, never blocking
```

1. Each upstream stream event is forwarded before the next is read; no full-response buffering.
2. Client disconnect cancels the upstream request.
3. The proxy parses a shadow copy of events for metering; parse failure never breaks the stream.

## Errors

1. Upstream error status codes and bodies pass through unchanged after failover rules in `02-key-pool.md`.
2. Proxy-generated errors use the upstream error envelope shape: `{"type":"error","error":{"type":"<code>","message":"<text>"}}`.

| Code | When |
|---|---|
| `UnauthenticatedError` | missing or unknown downstream key |
| `PoolExhaustedError` | no upstream key eligible after failover |
| `UpstreamUnreachableError` | network failure on every attempted key |
| `QuotaExceededError` | a finite quota dimension is exhausted; the message names the dimension and reset date |
| `ConsoleServiceUnreachableError` | the console service cannot be reached for validation |
| `ValidationError` | the request is malformed or its model is not a configured alias |

## Open questions

- TBD: Should `GET /anthropic/v1/models` and `/openai/v1/models` both serve the catalog?
- TBD: Exact downstream key prefix and length?
