# Edge HTTP

HTTP transport adapter for inference endpoints.

## Design

Thin transport per `.rules/architecture.md`: handlers translate axum events
into edge-api contract inputs and perform contract outputs — no routing logic
lives here.

- Routes implement docs/specs/core/01-downstream-api.md:
  `POST /anthropic/v1/messages`, `POST /openai/v1/responses`,
  `POST /openai/v1/chat/completions`. Any other path is the default `404`,
  which never contacts upstream. The model-catalog endpoint is a contract gap
  (`TBD:` no catalog method exists in the edge-api inference contract).
- Bearer extraction and hop-by-hop removal happen at the boundary; everything
  else passes through as contract headers.
- Responses stream with `Body::from_stream`: every upstream chunk becomes one
  body frame as it arrives — no full-response buffering.
- Proxy errors map to statuses (`401`/`429`/`503`/`502`/`400`) with the
  upstream-shaped error envelope; the spec names envelope codes but not
  statuses, so the mapping is documented here.

### Type erasure at the composition boundary

`async fn` in the edge-api contracts yields futures whose `Send`ness is
provable only for concrete implementations, and axum requires `Send` handler
futures. The transport therefore drives a type-erased open operation
(`InferenceOpen` + `ErasedExchange`) built in concrete composition code with
the `erase_inference!` macro — macro expansion happens at the call site, where
the concrete types make the futures provably `Send`. The erased stream owns
the exchange: dropping it (downstream disconnect) cancels upstream.

### Admin merging

Admin routes are deliberately not wired here. Composition roots merge routers:

```rust,ignore
let router = inference_router(open).merge(admin_router(admin));
let server = HttpServer::new(config, router);
server.serve().await?;
```

## Quick start

```rust,ignore
let forwarder = Arc::new(forwarder);
let open = ocp_edge_http::erase_inference!(forwarder);
let server = HttpServer::inference_only(config, open);
server.serve().await?;
```

## Tested behaviors

- unknown or missing bearer token yields `401` with the
  `UnauthenticatedError` envelope shape
- quota exhaustion yields `429` with the `QuotaExceededError` envelope
- SSE streaming arrives incrementally before upstream completion, proving no
  full-response buffering
- downstream client disconnect aborts the upstream exchange through stream drop
- the Anthropic Messages route streams with session headers forwarded
- invalid bind addresses are rejected at configuration time
- `Connection`-nominated request headers never reach upstream; nominated
  response headers never reach downstream
- exchange errors surface as terminal stream errors, never silent EOF
