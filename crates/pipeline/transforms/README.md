# Pipeline transforms

Pure ingress rewrite and egress metering transform implementations.

## Quick start

Construct [`IngressRewrite`] or [`EgressMetering`] and use them through the pipeline core transform contract. `IngressRewrite` applies upstream-direction URL, `Authorization`, `x-opencode-session`, and `User-Agent` rewrites plus targeted `stream_options.include_usage` injection. `EgressMetering` forwards every frame byte-identical and emits at most one usage observation per stream; malformed frames emit nothing.

## Tested behaviors

Ingress rewrite:
- URL paths gain the upstream prefix; an empty prefix leaves paths unchanged.
- Authorization replacement or injection uses the upstream credential without leaking downstream secrets.
- Session headers forward when present and synthesize when absent; user agents become proxy plus client.
- Unrelated headers preserve content and order; malformed heads and downstream-direction frames forward untouched.
- Chat-completions bodies gain usage injection only when enabled; other protocols and partial bodies stay unchanged.

Usage edit:
- Injection adds or merges top-level `stream_options.include_usage` without overriding explicit values.
- The scanner ignores prompt text and preserves valid JSON fields; non-object or partial JSON yields no edit.

Egress metering:
- Anthropic, Responses, and Chat Completions terminal usage events emit protocol-correct observations.
- Forwarded frames remain byte-identical while malformed, unrecognized, upstream-direction, and non-usage frames emit nothing.
- Terminal usage emits at most once; non-streaming bodies yield observations only for complete valid shapes.
- opencode token fallbacks fill gaps and sum cache writes; absent cost yields token-only observations.
- Cost decimal lexemes pass through without reformatting.
