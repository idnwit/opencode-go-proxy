# 03 — local OpenAI-compatible upstream

Status: draft
Owns: facts about a local ninfer-rs OpenAI-compatible upstream the proxy depends on

Abstract: ninfer-rs is an unauthenticated local inference server exposing OpenAI Chat Completions, prompt completions, audio/image input, spoken replies, speculative decoding, an exact prefix cache, a model catalog, health, metrics, and extraction jobs. Proxy scope uses only the OpenAI Chat Completions and model-catalog endpoints. The server has no authentication, session semantics, quota meters, balance, or cost reporting. Source: `GET /llms.txt` at the operator-supplied base URL, fetched 2026-12-20.

## Endpoints

Base URL: operator-configured local HTTP(S) origin, for example `http://HOST:8009`.

| API | Path |
|---|---|
| OpenAI Chat Completions | `POST /v1/chat/completions` |
| Model catalog | `GET /v1/models` |
| Server health | `GET /health` |

1. Downstream `/openai/v1/chat/completions` maps to upstream `/v1/chat/completions`. Adapter-internal catalog polling uses `GET /v1/models`; the public downstream `/openai/v1/models` endpoint is never proxied because strict alias-only discovery is owned by `../core/10-model-aliases.md`.
2. The provider natively serves only OpenAI Chat Completions. The adapter implements the Responses/Anthropic → Chat Completions translation of `../core/09-protocol-translation.md`, so all three downstream families are served through that translated non-identity exchange.
3. Prompt completions, chat rendering, extraction jobs, health, metrics, and operator web pages exist upstream but are outside the downstream proxy contract.

## Headers and authentication

1. The server requires no authentication. The adapter never injects `Authorization` or `x-api-key`, and strips both headers plus `x-opencode-session` if they arrive in the pass-through set.
2. Pool key material still identifies one configured upstream entry inside the proxy, but it is placeholder material for this provider and never crosses the upstream boundary.
3. There is no session-header concept; the exact prefix cache is automatic and relies on resending prior assistant messages verbatim.

## Chat Completions behavior

1. `POST /v1/chat/completions` accepts OpenAI messages, text or content parts, tool definitions and tool results, audio input parts, inline data-URL image input when supported, sampling fields, `stop`, `reasoning_effort`, drafter fields, and audio-output fields.
2. `stream: true` returns SSE `chat.completion.chunk` frames followed by `data: [DONE]`; after stream start, upstream errors are error frames and the stream ends.
3. `stream_options.include_usage: true` produces usage on the finish chunk and a final usage chunk with empty `choices` (observed live 2026-12-20); without it streams do not carry final usage. The provider therefore declares stream-usage injection (`../core/08-provider-routing.md`).
4. Non-streaming responses carry `usage` with `prompt_tokens_details.cached_tokens`; extra top-level `timings`, `speculation`, and `stats` fields pass through unmetered.
5. Unknown request fields are ignored upstream. `n`, `logprobs`, and `response_format` are not implemented by the server. OpenAI `stop` as a string or an array of strings is implemented; generation ends before the matched sequence, the sequence is excluded from visible content, and matching applies across generated token and SSE chunk boundaries.

## Model catalog

1. `GET /v1/models` returns the OpenAI-list shape. Entries may carry local extensions such as `context_length`, `max_draft_depth`, `reasoning_efforts`, `input_modalities`, `audio_enhance`, `extract`, and `tts`.
2. The catalog carries no pricing fields. The provider has no free-model tier distinction and no priced-model rates; normalized priced-model entries carry absent pricing.
3. Model ids can themselves contain `/` (the deployment observed while implementing this spec serves `meta-models/Muse-Glimmer-1.5-30B-NVFP4`). They are opaque alias-target text and are never split or re-parsed; client-facing routing syntax is defined by `../core/10-model-aliases.md`.

## Errors, quota, and cost

1. Error bodies use `{"error":{"message":"...","type":"invalid_request_error"}}`. Documented statuses are `400` for invalid input, `404` for an unknown model, and `500`/`503` for worker failure or unavailability.
2. There are no quota-meter or balance endpoints. The usage port returns a meterless snapshot and `GET /health` is operational health, not billing availability evidence.
3. Responses never carry cost, allowance, or billing-source fields, and this adapter defines no price list: cost fields stay absent rather than being invented.

## Configuration

Per-key config schema (`../core/08-provider-routing.md` config rule): optional `base_url` override. Missing `base_url` uses the deployment's provider default. Unknown fields reject. The credential field required by the generic pool form is non-empty printable placeholder material, unique across pool keys by the generic duplicate-material rule, and never sent upstream.

## Invariants

| Invariant | Check |
|---|---|
| No credential or downstream session header crosses to the unauthenticated upstream | mock boundary test |
| Responses/Anthropic requests reach only `/v1/chat/completions` after translation | mock boundary test |
| Native chat streaming usage meters through the injected final usage chunk while bytes pass through unchanged | deterministic stream test |
| Translated Responses/Anthropic streams preserve event ordering and terminal usage | translation stream tests |
