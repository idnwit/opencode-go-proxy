# Pipeline transforms

Pure ingress rewrite and egress metering transform implementations.

## Quick start

Construct [`IngressRewrite`] or [`EgressMetering`] and use them through the pipeline core transform contract. `IngressRewrite` applies upstream-direction URL, `Authorization`, `x-opencode-session`, and `User-Agent` rewrites plus targeted `stream_options.include_usage` injection. `EgressMetering` forwards every frame byte-identical and emits at most one usage observation per stream; malformed frames emit nothing.
