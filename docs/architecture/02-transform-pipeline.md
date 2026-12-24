# 02 — Transform pipeline

Status: draft
Owns: the forwarding mechanism of the proxy core — how bytes become frames, frames become actions

Abstract: The proxy core is a transform pipeline over byte frames in both directions. Every frame passes through a synchronous pure function that may rewrite it, partially parse it for metering, or forward it untouched. Parsers exist only for message types the proxy cares about; everything else passes through as bytes. The pipeline never buffers whole responses and never blocks on parsing. The chain is not fixed: each provider adapter assembles its own ingress and egress chains from shared primitives plus provider-specific stages (`07-provider-plugging.md`); this document owns the mechanism, not the chain contents.

## Model

```mermaid
flowchart LR
    C[client] -->|bytes| FR1[frame reader]
    FR1 --> T1[transform: rewrite + auth inject]
    T1 -->|bytes| U[upstream]
    U -->|bytes| FR2[frame reader]
    FR2 --> T2[transform: parse-for-metering + pass]
    T2 -->|bytes, original| C
    T2 -.->|metering events| M[metering sink]
```

1. A frame is one transport unit: headers block, body chunk, or one SSE event.
2. The transform is a synchronous pure function: `(frame, context) → actions`. No async, no I/O inside. A planned end-of-stream `flush` signal (RM-B1, `07-provider-plugging.md`) will let stateful transforms emit terminal frames; stateless transforms will return empty.
3. Actions: `forward(bytes)`, `replace(bytes)`, `emit(metering event)`, `drop`. `TBD: is drop ever valid downstream?`
4. I/O lives at the pipeline edges only: frame readers, socket writers, metering sink.

## Rewrite stage (upstream direction)

1. URL rewrite: downstream path suffix maps to the upstream base URL.
2. Header rewrite: `Authorization` replaced and `User-Agent` rewritten — per `../specs/core/01-downstream-api.md`. Session injection is a provider-adapter stage (`07-provider-plugging.md`).
3. Optional body edit: injecting `stream_options.include_usage` is the one known case; implemented as a targeted JSON field edit, not a full parse. It applies only to providers declaring `stream_usage_injection` (`../specs/core/08-provider-routing.md`).

## Parse-for-metering stage (downstream direction)

1. The parser registry covers only usage-carrying types per protocol: final usage chunk (Chat Completions), `response.completed` (Responses), `message_delta` with usage (Messages), plus non-streaming `usage` objects.
2. Parsing is partial and tolerant: extract only the fields in the metering schema; everything unparsed still forwards byte-identical.
3. Malformed or unknown frames forward untouched and emit nothing — forwarding never depends on parse success.
4. Parsed output feeds usage extraction in `../specs/core/04-metering.md`.

## Stop-emulation stage (downstream direction)

1. `StopSequenceEmulation` implements `../specs/core/10-model-aliases.md` §Stop-sequence emulation. It is an editing stage, active only when the selected alias target has native stop off.
2. The provider router owns it because only the router knows the selected target. It wraps the provider partition's exchange, so metering and traces see upstream bytes and the stage cannot affect usage.

## Why sync and pure

1. Deterministic tests: every transform is table-driven — bytes in, actions out — no async harness needed.
2. The pipeline never awaits inside a transform, so backpressure is a transport concern only.
3. Editing stays optional: parse-only mode is the default; transforms that edit are explicit per protocol.

## Invariants

| Invariant | Check |
|---|---|
| Unrecognized frames forward byte-identical on pass-through exchanges | passthrough corpus test |
| Metering output never changes forwarded bytes | shadow-copy property test |
| Transforms are sync: no async in their signatures | compile-time lint |

The byte-identical invariant scopes to pass-through exchanges: translated exchanges (cross-protocol, `07-provider-plugging.md`) replace frames wholesale by design. Stop-emulated exchanges replace only the frames the match affects.

## Open questions

- Resolved: one SSE frame is one full event block, terminated by a blank line (`crates/pipeline/frames`).
- TBD: does gzip/sse interaction require a decompression stage at the frame reader?
