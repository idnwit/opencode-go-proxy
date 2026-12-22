# local-openai upstream

Local ninfer-rs/OpenAI-compatible HTTP adapter behind the upstream contract.

Owns unauthenticated HTTP transport for native Chat Completions, Responses/Anthropic translation through `ocp-pipeline-translate`, byte-identical catalog pass-through, meterless usage answers, and credential/session hygiene of `docs/specs/providers/03-local-openai.md`.

## Quick start

The composition root constructs [`LocalOpenAiClient`] with a validated base URL and proxy user-agent prefix. Per-key config may override `base_url`; the generic pool credential is placeholder identity material and is never sent upstream.

## Tested behaviors

- Config rejects unknown fields, malformed base URLs, userinfo/query/fragment components, empty credentials, and control bytes.
- Downstream Responses and Anthropic bodies translate into one `/v1/chat/completions` upstream call carrying `stream_options.include_usage` for streams.
- Anthropic `stop_sequences` reaches the upstream wire as native `stop` without leaking the Anthropic field name.
- Authorization, `x-api-key`, downstream `x-opencode-session`, and placeholder key material never reach the upstream wire.
- Native Chat Completions requests and catalog payloads pass through without provider-specific mutation.
- Translated streaming responses emit Anthropic/Responses lifecycle events incrementally and preserve terminal usage for metering.
- Usage answers are meterless; free-model and priced-rate sets stay empty rather than invented.
- Requests always ask for `identity` encoding, so metering reads plain bytes.
