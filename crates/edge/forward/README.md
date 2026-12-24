# Edge forward

Coordinates inference authentication, quota, key failover, forwarding, and metering.

## Design

The forwarding lifecycle of one request:

1. **Resolve alias**: `ProviderRouter` admits only an exact alias id, selects
   one available weighted target, and rewrites the body `model`
   (docs/specs/core/10-model-aliases.md).
2. **Validate**: authentication plus the quota verdict are one port call
   through `ValidatePort` (docs/specs/core/06-account-service.md). The
   in-process adapter (`LocalValidate`) hashes the bearer token, looks it up
   in storage, and enforces the composed virtual quota against month-to-date
   usage; the remote adapter (`ocp-internal-client`) consumes
   `POST /proxy/auth/validate`. Both fail closed identically: unknown or
   disabled keys reject `401`, exhausted quota rejects `429`, and an
   unverifiable validation rejects `503 ConsoleServiceUnreachableError`.
   Upstream key material is a second port (`KeyMaterialPort`): storage-backed
   in-process, pool-sync-fed memory in the two-service proxy.
3. **Select key**: sticky session in the pure `KeyPool` state machine; sessions
   without a header synthesize `proxy-<key-id>-<hourly-bucket>`.
4. **Rewrite and open**: the pipeline `IngressRewrite` transform owns the
   upstream path and the sanctioned `stream_options.include_usage` body edit;
   the provider adapter owns session injection. Because the upstream contract is
   structured (path, headers, session, credential are fields, not a raw byte
   stream), the rewrite runs over a synthesized request-head block and the
   result is parsed back; the credential itself never travels in headers — the
   upstream adapter injects it.
5. **Probe**: error statuses classify before any body byte; success heads are
   read once eagerly, so a stream dying before its first byte still fails over.
   At most `MAX_FAILOVER_ATTEMPTS` keys are tried; failover never happens once
   bytes flow downstream.
6. **Stream**: the exchange is direct-pull — every upstream chunk forwards
   byte-identical in order while a shadow copy feeds the SSE splitter and
   `EgressMetering` transform. Metering never influences forwarding.

### Ownership and scope-local locks

- `KeyPool` needs `&mut` while `open` is shared `&self`. It is guarded by one
  `parking_lot::Mutex` used scope-locally per `.rules/architecture.md`
  §Ownership: every guard acquires and releases inside a single synchronous
  function, never across an await point or I/O. Guards never escape their
  function — access goes through closure-scoped helpers, not guard returns.
  If pool mutations ever need async I/O inside them, the upgrade is a
  key-pool owner task answering bounded-channel selection messages.
- The exchange itself is the single owner of upstream stream state: `&mut` on
  `next_chunk`, consumed by `cancel`. No pump task exists; port futures use
  `+ Send` RPITIT contracts, not generic async-trait futures.
- `pool_status` and `set_pool_enabled` are the narrow synchronous inspection
  surface used by the composition root for pool-sync and console wiring.

### Usage finalization and the usage sink

Storage and upstream port methods declare `+ Send` RPITIT futures, so storage
I/O happens inline in `open`/`next_chunk`/`cancel`, and usage records emit
through a synchronous fire-and-forget `UsageSink` closure — the one mechanism
that also works from `Drop`, when a downstream disconnect abandons the stream
without `cancel`. `spawn_usage_sink(&storage)` builds the standard
spawn-onto-the-current-runtime sink for any storage adapter. Exactly-once
emission is guarded by ownership of the live state.

### Synthesized failure responses (contract gap)

docs/specs/core/02-key-pool.md failover rule 4 says the last error passes
through unchanged, but the upstream adapter contract classifies 401/403/429/5xx
into `Err` and consumes the error body, so byte-exact pass-through is
impossible on that path. v1 synthesizes a status-mirroring response with the
upstream error envelope shape instead; when the client surfaces an error status
as a live exchange (final attempt), it does pass through byte-identical.

## Quick start

Construct [`Forwarder`] with upstream, validation port, key-material port, key
pool, rewrite config, clock, id generator, and usage sink supplied by the
composition root:

```rust,ignore
let storage = Arc::new(InMemoryStorage::new());
let validator = LocalValidate::new(Arc::clone(&storage));
let key_material = StorageKeyMaterial::new(Arc::clone(&storage));
let sink = ocp_edge_forward::spawn_usage_sink(&storage);
let forwarder = Forwarder::new(
    upstream_client,
    validator,
    key_material,
    keypool,
    rewrite_config,
    clock,
    ids,
    sink,
);
```

## Tested behaviors

Authentication and quota:

- unknown bearer token rejects `UnauthenticatedError` with zero upstream calls
- zero-limit quota rejects `QuotaExceededError` before any upstream call
- month-to-date usage cost counts toward quota enforcement

Forwarding and metering:

- non-streaming response forwards byte-identical; usage record carries tokens,
  micro-USD cost, allowance, billing source, and full attribution
- SSE chunks forward incrementally and byte-identical across partial event
  boundaries; usage extracts from the final usage event
- `stream_options.include_usage` injected into Chat Completions upstream bodies

Failover:

- pre-first-byte 429 fails over transparently to the next key; downstream sees
  only success, both credentials attempted in order
- mid-stream failure after bytes sent never retries; stream ends, record
  flagged `failed`
- network failure on every key rejects `UpstreamUnreachableError`

Cancellation and stickiness:

- downstream drop aborts the upstream exchange (observed drop) and emits an
  `incomplete` record through the sink
- explicit cancel cancels the upstream exchange
- cancel and drop flush the metering shadow: usage observed before termination
  survives in the `incomplete` record
- same session id reuses the same key; new sessions round-robin

Meter-fed quota awareness:

- a rate-limited meter snapshot pushed into the pool skips the key for new
  sessions even when the round-robin cursor points at it
- pushed meters are operator-visible through runtime pool statuses
- meter pushes for unknown keys drop without panicking

Timeouts, exhaustion, and response shape:

- a stalled upstream hits the first-byte deadline, fails over, and ends in
  `UpstreamUnreachableError` instead of hanging forever
- network exhaustion after upstream contact emits exactly one `failed` record;
  pool exhaustion before any contact emits none
- Anthropic SSE streams record the request model though no event carries one
- `Connection`-nominated and static hop-by-hop headers never reach the
  downstream response head
- synthesized failover failures carry a JSON `content-type` head
- authoritative clear-invalid-credential sync operations remove only the invalid-credential latch, preserving manual disablement and cooldowns, and recovery is proven through runtime reports
- an authoritative manual disable cause replaces a local invalid-credential latch reason on the runtime pool

Model aliases (`docs/specs/core/10-model-aliases.md`):

- aliases are the only admitted downstream models; unaliased upstream ids, provider-prefixed strings, unknown names, and missing models reject `ValidationError` before provider contact, while the surgical rewrite preserves every unrelated request byte and the upstream body carries only the selected target model id, never the alias
- stop-sequence emulation removes only the `stop_sequences` member, truncates streamed and complete Anthropic responses at the match, leaves metered usage unchanged, passes errors through, and fails closed on oversized bodies; native targets stay byte-identical.
- quota validation and usage records carry the resolved model id
- unavailable targets (missing provider, known catalog without the model, no eligible key) are filtered; a session re-resolves when its target's keys all cool
- zero-weight targets are never selected; selection is deterministic per affinity key and its frequency over many keys approximates the weights
- the downstream catalog lists aliases only in deterministic order, keeps unavailable aliases discoverable while inference fails closed, and authenticates through the explicit catalog-access validation hook before any alias data is revealed
- failures on every attempt, including the last, cool or disable the key from the instant they are observed
- a key removed by pool sync mid-request fails over to a healthy key within the attempt cap
