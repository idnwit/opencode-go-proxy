# 01 — Downstream API

Status: draft
Owns: the HTTP contract downstream clients observe

Abstract: The proxy exposes three pass-through protocol families so existing coding agents connect unchanged. The proxy never rewrites request or response bodies. It authenticates callers, injects upstream credentials and identity headers, and streams responses event by event.

## Endpoints

| Protocol | Path | Clients |
|---|---|---|
| Anthropic Messages | `POST /anthropic/v1/messages` | Claude Code (`ANTHROPIC_BASE_URL=<proxy>/anthropic`) |
| OpenAI Responses | `POST /openai/v1/responses` | Codex (`wire_api = "responses"`) |
| OpenAI Chat Completions | `POST /openai/v1/chat/completions` | Pi, Hermes, generic tooling |
| Model catalog | `GET /openai/v1/models` | any client discovery |

1. Every inference path forwards to the same path suffix on the upstream Go base URL. The query string is part of that suffix and forwards unchanged. See `../providers/01-opencode-go.md`.
2. Any other path returns `404` without contacting upstream.
3. The catalog response may be cached for at most 300 seconds.

## Authentication

1. Inference endpoints require `Authorization: Bearer <downstream key>`.
2. Missing or unknown keys return `401` with no upstream call.
3. The downstream key never appears in logs or upstream traffic.

## Header handling

| Header | Rule |
|---|---|
| `Authorization` | replaced with the selected upstream key |
| `x-opencode-session` | forwarded if present; synthesized if absent (see `02-key-pool.md`) |
| Native client session headers | forwarded unchanged |
| `User-Agent` | replaced with `opencode-go-proxy/<version>` plus the client's agent when known |
| Request body | forwarded byte-for-byte, uncompressed or as received |
| Response body | forwarded byte-for-byte |

1. `TBD: exact User-Agent format` pending upstream guidance on chained proxies.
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

## Open questions

- TBD: Should `GET /anthropic/v1/models` and `/openai/v1/models` both serve the catalog?
- TBD: Exact downstream key prefix and length?
