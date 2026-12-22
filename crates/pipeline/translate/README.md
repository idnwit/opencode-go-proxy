# Pipeline translate

Sans-I/O protocol translation between downstream OpenAI Responses / Anthropic Messages and provider-native OpenAI Chat Completions.

Owns the canonical request conversion and deterministic response event machines of `docs/specs/core/09-protocol-translation.md`. The crate performs no I/O and names no provider: adapters compose these machines when a downstream family is outside the provider-native set.

## Tested behaviors

- Anthropic requests convert system, text, image, tool-use, and tool-result content into Chat Completions messages with stable call ids and argument bytes.
- Anthropic `stop_sequences` and Responses `stop` map to native Chat Completions `stop`; malformed stop shapes reject before upstream contact.
- Responses requests convert instructions, message items, function calls/outputs, and function tool definitions into Chat Completions.
- Anthropic streaming translation starts a message before deltas, orders text and tool-use blocks, closes blocks exactly once, and emits terminal usage in `message_delta`.
- Responses streaming translation emits item/part lifecycle before deltas, serializes parallel tool calls into valid sequential items while preserving argument byte order, and completes with terminal usage.
- Non-streaming responses convert text, tool calls, cache-token details, and finish reasons; absent upstream usage stays absent while strict Responses detail fields use documented compatibility zeros.
- Malformed partial upstream frames never panic and never emit invented success completion events.
- Anthropic remote images, audio, documents, and unknown content blocks reject; ancillary blocks are omitted.
