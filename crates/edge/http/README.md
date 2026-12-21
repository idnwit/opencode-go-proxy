# Edge HTTP

HTTP transport adapter for inference endpoints.

## Design

Thin transport per `.rules/architecture.md`: handlers translate axum events
into edge-api contract inputs and perform contract outputs — no routing logic
lives here.

- Routes implement docs/specs/core/01-downstream-api.md:
  `POST /anthropic/v1/messages`, `POST /openai/v1/responses`,
  `POST /openai/v1/chat/completions`, and `GET /openai/v1/models`. Any other
  path is the default `404`, which never contacts upstream. The transport only
  delegates catalog behavior to the composed edge handler; strict alias-only
  discovery is owned by `edge/forward`'s provider router.
- Admin and `/proxy/*` routes are not served here; admin operations are htmx
  routes on the console service and `/proxy/*` lives with the account core.
- Bearer extraction and hop-by-hop removal happen at the boundary; everything
  else passes through as contract headers.
- Responses stream with `Body::from_stream`: every upstream chunk becomes one
  body frame as it arrives — no full-response buffering.
- Proxy errors map to statuses (`401`/`429`/`503`/`502`/`400`) with the
  upstream-shaped error envelope; the spec names envelope codes but not
  statuses, so the mapping is documented here.

### Static handler wiring

The transport is generic over a concrete inference handler
(`H: InferenceHandler + Send + Sync + 'static`,
`H::Exchange: InferenceExchange + Send + 'static`). The edge-api contracts
declare `+ Send` RPITIT futures, so axum proves handler futures `Send` without
a type-erased closure. `inference_router` owns the handler in router state,
and the response stream unfolds the live exchange directly. Dropping the
stream (downstream disconnect) drops the exchange and cancels upstream;
exchange errors surface as one terminal stream error.

## Quick start

```rust,ignore
let server = HttpServer::inference_only(config, Arc::new(edge_handler));
server.serve().await?;
```

## Tested behaviors

- unknown or missing bearer token yields `401` with the
  `UnauthenticatedError` envelope shape
- quota exhaustion yields `429` with the `QuotaExceededError` envelope
- validation failures fail closed with `503 ConsoleServiceUnreachableError`
- SSE streaming arrives incrementally before upstream completion, proving no
  full-response buffering
- downstream client disconnect aborts the upstream exchange through stream drop
- the Anthropic Messages route streams with session headers forwarded
- invalid bind addresses are rejected at configuration time
- `Connection`-nominated request headers never reach upstream; nominated
  response headers never reach downstream
- exchange errors surface as terminal stream errors, never silent EOF
- the default model-catalog contract validates access before returning an empty list
