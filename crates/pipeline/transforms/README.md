# Pipeline transforms

Pure ingress rewrite and egress metering transform implementations.

## Quick start

Construct [`IngressRewrite`] or [`EgressMetering`] and use them through the pipeline core transform contract. `IngressRewrite` applies upstream-direction URL, `Authorization`, and `User-Agent` rewrites plus targeted `stream_options.include_usage` injection. Session injection belongs to the provider adapter. `EgressMetering` forwards every frame byte-identical and emits at most one usage observation per stream; malformed frames emit nothing. [`StopSequenceEmulation`] ends Anthropic Messages text at the client's stop sequence for upstream routes that cannot.

## Tested behaviors

Ingress rewrite:
- URL paths gain the upstream prefix; an empty prefix leaves paths unchanged.
- Authorization replacement or injection uses the upstream credential without leaking downstream secrets.
- Client session headers pass through as ordinary headers; user agents become proxy plus client.
- Unrelated headers preserve content and order; malformed heads and downstream-direction frames forward untouched.
- Chat-completions bodies gain usage injection only when enabled; other protocols and partial bodies stay unchanged.

Usage edit:
- Injection adds or merges top-level `stream_options.include_usage` without overriding explicit values.
- The scanner ignores prompt text and preserves valid JSON fields; non-object or partial JSON yields no edit.

Egress metering:
- Anthropic, Responses, and Chat Completions terminal usage events emit protocol-correct observations.
- Forwarded frames remain byte-identical while malformed, unrecognized, upstream-direction, and non-usage frames emit nothing.
- Terminal usage emits at most once; non-streaming bodies yield observations only for complete valid shapes.
- Absent cost yields token-only observations; provider token fallbacks and cost fields come from the injected usage extension.
- Cost decimal lexemes pass through without reformatting.
- Body observations are identical at every split point; an over-cap body frees its buffer.

Stop-sequence emulation:
- Every split of the same text yields the same truncated output, one block close, and unchanged usage.
- The first completed match wins; ties go to the longest sequence.
- Thinking and tool input never match; content after the match drops while errors still pass.
- Unmatched streams and documents forward byte-identical; a held tail is released before its block closes.
