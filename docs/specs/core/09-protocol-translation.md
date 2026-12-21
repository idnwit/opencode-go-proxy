# 09 — Protocol translation

Status: draft
Owns: behavior when a provider adapter converts between downstream protocol families

Abstract: Translation lets a provider whose native wire is one protocol family serve another downstream family through a canonical conversion owned by the provider adapter. The first implementation translates OpenAI Responses and Anthropic Messages onto OpenAI Chat Completions for `local-openai`. Translation covers ordinary text messages, system instructions, tool definitions/results/calls, image/audio input parts that have a direct Chat Completions representation, sampling controls, and usage. Features without a truthful mapping are omitted or rejected explicitly; translation never fabricates provider capabilities.

## Boundary and ordering

1. Translation is provider behavior inside the core/provider boundary (`08-provider-routing.md`). Core routing, authentication, quota, key selection, failover, and metering stay provider-neutral.
2. Request-side translation happens before the upstream call and may buffer the finite request body within the downstream edge's existing body-size reality. Response-side streaming translation is event-by-event and never buffers a whole stream.
3. Non-streaming translated responses may buffer the complete body only up to the metering shadow cap; larger bodies fail as malformed upstream responses rather than growing memory without bound.
4. Metering reads the translated downstream-shaped bytes, so usage extraction remains the protocol-native extraction of `04-metering.md`.
5. Direct native-protocol exchanges remain pass-through and byte-identical. Only translated exchanges may reorder or reserialize JSON.

## Chat Completions as the provider-native target

1. Anthropic `system` input becomes leading system messages; Responses `instructions` becomes one leading system message. Responses `developer` messages map to Chat Completions `system` messages, because the local Chat template accepts no `developer` role (observed from ninfer-rs: `template: unsupported message role: developer`).
2. Text content maps to text. Anthropic `image` blocks with base64 sources and Responses `input_image` parts map to data-url `image_url` parts when the media encoding is already inline. Non-inline image references reject for ninfer-rs because the server accepts inline data URLs only.
3. Responses `input_audio` parts and Anthropic audio equivalents map only when a Chat Completions `input_audio` representation exists; otherwise translation rejects the request.
4. Anthropic `tool_use` blocks and Responses `function_call` items map to Chat Completions assistant `tool_calls`; Anthropic `tool_result` blocks and Responses `function_call_output` items map to tool messages keyed by their call id.
5. Anthropic and Responses function tool definitions map to Chat Completions function tools. Responses `namespace` declarations expand each nested function into a deterministic collision-free flat Chat tool name; the namespace description is prepended to nested function descriptions, and translated output restores the official Responses `namespace` plus nested `name` pair. Tool-choice values map only when an equivalent exists.
6. `max_tokens`/`max_output_tokens`, `temperature`, `top_p`, `top_k`, `seed`, parallel-tool flags, stream flags, and provider-specific extension fields with identical names copy. Anthropic `stop_sequences` arrays map to Chat Completions `stop`; a Responses top-level `stop` string or array of strings copies as `stop`. Within translated Anthropic/Responses requests, null or absent stop values are omitted, and malformed stop shapes are invalid requests; native Chat Completions remains byte-identical pass-through under Boundary and ordering rule 5. Unknown downstream fields are omitted rather than forwarded blindly. Stateful Responses references (`previous_response_id`, `conversation`), non-function/hosted tools (including custom/freeform tools), Responses deferred/asynchronous/caller-restricted/output-schema function features, and structured-output formats reject as unsupported because ninfer-rs cannot honor those semantics.
7. Translated streaming Chat Completions requests always carry `stream_options.include_usage: true`; response translation uses the terminal usage to complete the downstream protocol's usage event.

## Response event ordering

1. Anthropic translation emits `message_start` before content, ordered `content_block_*` events while deltas arrive, exactly one terminal `message_delta`, and `message_stop`; it never emits `data: [DONE]`.
2. Responses translation emits `response.created`, output-item and content-part lifecycle events before their deltas, completion events in reverse nesting order, monotonic `sequence_number` fields, and exactly one terminal `response.completed` or `response.incomplete` carrying usage when upstream provided it.
3. Text deltas preserve upstream chunk order and are never concatenated across tool-call boundaries in a way that changes order. Because parallel Chat Completions tool fragments may interleave while Anthropic blocks and Responses items are sequential, tool-call events are serialized when each call is complete; within each call, argument bytes preserve fragment order.
4. Partial or malformed upstream SSE frames never emit corrupt downstream events. A transport-terminated partial stream ends without inventing terminal success events.
5. Chat `finish_reason` maps conservatively: stop/end-turn-like values map to the downstream normal stop form, length to max-token form, tool calls to tool-use form, and unknown values to the downstream normal stop form.

## Semantic gaps

1. Chat `reasoning_content` maps to Anthropic thinking blocks and Responses reasoning summary items because it is already visible upstream output. Anthropic signatures and Responses encrypted reasoning have no local cryptographic counterpart: v1 emits an empty signature and no encrypted content. Encrypted-only reasoning input is not decipherable and contributes no reasoning text; plaintext summary/content parts do contribute. This is an explicit compatibility approximation, never presented as provider-signed reasoning.
2. Anthropic enabled thinking maps to local `reasoning_effort: high`; token budgets are not enforceable, and disabled thinking rejects because the local server advertises no off level. Anthropic `adaptive` thinking (sent by current Claude Code by default) also maps to `high`: the model-decides-when nuance has no local equivalent beyond effort levels, so this is the same documented approximation, never presented as adaptive behavior. `output_config.effort` maps exactly for `low`/`medium`/`high`; stronger levels reject because ninfer advertises no equivalent.
3. Strict Responses schema fields with no upstream evidence use explicit compatibility values: empty `logprobs` and zero absent usage-detail counts. These values satisfy the downstream shape but are not measurements beyond the observed cache-read/reasoning counts.
4. Anthropic cache-control, citations, redacted thinking, server tools, Responses annotations, hosted tools, reasoning item identities, and audio output have no v1 mapping. Declared non-function tools and explicit audio-output requests reject; ancillary annotations are omitted when ignorable, but required semantics are never emulated. Responses namespaces are not hosted tools and are translated as in rule 5.
5. Upstream error statuses and failover semantics never change. For translated exchanges the adapter makes a best-effort outer-envelope conversion (notably Anthropic's top-level `type: "error"`) while preserving the provider error message/type and status; malformed error bodies pass through unchanged.
6. Anthropic `message_start` carries zero-valued usage placeholders because the downstream shape requires usage before upstream can know final token counts; the terminal `message_delta` is authoritative. Generated Responses/Anthropic success shapes were checked against official SDK models during implementation; encrypted/signed thinking behavior remains the approximation above.
7. Chat Completions `finish_reason: "stop"` does not distinguish natural end-of-turn from a custom stop match and does not report which sequence matched. Translated downstream responses therefore keep the conservative normal-stop mapping of Response event ordering rule 5; the adapter never fabricates Anthropic `stop_reason: "stop_sequence"` or a `stop_sequence` value. The truncation itself is truthful because upstream applies `stop` before emitting content.

## Invariants

| Invariant | Check |
|---|---|
| Valid text/tool round trips preserve message order, call ids, and argument bytes | golden translation tests |
| Streaming output events start before deltas and close exactly once | deterministic stream harness |
| Terminal usage appears exactly once in the translated downstream protocol | metering integration test |
| Malformed partial frames never panic and never emit invented success completions | malformed-frame corpus |
