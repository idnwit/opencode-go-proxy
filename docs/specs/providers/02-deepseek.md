# 02 — DeepSeek upstream

Status: implemented
Owns: facts about the DeepSeek hosted API the proxy depends on

Abstract: DeepSeek is a pay-as-you-go inference service billed against a topped-up balance. It serves its models through OpenAI Chat Completions, OpenAI Responses, and Anthropic Messages, translating server-side as needed. It has no session-header concept, no rolling quota meters, and never reports cost inside responses — the proxy computes cost from a configured price list instead. Sources: api-docs.deepseek.com, fetched 2026-12-19.

## Endpoints

Base URL: `https://api.deepseek.com`

| API | Path |
|---|---|
| OpenAI Chat Completions | `POST /chat/completions` (no `/v1` prefix) |
| OpenAI Responses | `POST /responses` |
| Anthropic Messages | `POST /anthropic/v1/messages` |
| Model catalog | `GET /models` |
| Balance | `GET /user/balance` |

1. Every model is served on every API family; the upstream translates cross-protocol.
2. An Anthropic-compatible alias path `/anthropic/messages` also exists; the canonical `/anthropic/v1/messages` is what the SDKs use.

## Required request headers

| Header | Rule |
|---|---|
| `Authorization` | `Bearer <api-key>` on every endpoint; the Anthropic family alternatively accepts `x-api-key`, with `Authorization` winning when both are present |
| `anthropic-version` | optional on the Anthropic family and ignored by the service |

1. There is no session, routing, or prompt-cache header concept: context caching on disk is automatic and prefix-based, needing no client cooperation.
2. The provider adapter never injects an upstream session header and strips `x-opencode-session`. Other unrecognized headers retain the ordinary pass-through behavior.

## Path mapping

Downstream paths never match upstream paths one-to-one, so the provider ingress chain rewrites them:

| Downstream path | Upstream path |
|---|---|
| `/openai/v1/chat/completions` | `/chat/completions` |
| `/openai/v1/responses` | `/responses` |
| `/anthropic/v1/messages` | `/anthropic/v1/messages` |
| adapter-internal catalog request `/openai/v1/models` | `/models` |

1. Rewriting applies to the exact endpoint paths only; unrecognized suffixes pass through unchanged and fail upstream as they would anywhere. The catalog row is internal meter/availability polling only: public downstream `/openai/v1/models` serves the strict alias list of `../core/10-model-aliases.md`, never this upstream catalog.
2. DeepSeek accepts `stream_options.include_usage` on Chat Completions exactly like the OpenAI baseline, so the sanctioned body edit carries over unchanged.

## Streaming usage shapes

1. Chat Completions streams always carry the full usage on the final chunk — the one whose `choices` array holds exactly one element with a non-null `finish_reason` and no new content. There is never a separate usage-only chunk. With `stream_options.include_usage`, every chunk carries `usage`, `null` except the last.
2. The usage object carries `prompt_tokens`, `completion_tokens`, `total_tokens`, plus the DeepSeek-specific top-level `prompt_cache_hit_tokens` and `prompt_cache_miss_tokens` (summing to `prompt_tokens`). It also mirrors the OpenAI-standard `prompt_tokens_details.cached_tokens` (equal to the hit count) and `completion_tokens_details.reasoning_tokens`, so the protocol-native extraction of `docs/specs/core/04-metering.md` reads cache-read and reasoning tokens without provider help.
3. Anthropic streams follow the baseline `message_start` → blocks → `message_delta` → `message_stop` order with no `data: [DONE]`; usage rides `message_delta` with `input_tokens`, `output_tokens`, `cache_read_input_tokens`, `cache_creation_input_tokens`.

## Cost reporting

1. Responses never carry any cost field, allowance, or billing-source vocabulary.
2. The proxy computes cost from the provider's configured price list (`docs/specs/core/04-metering.md` cost-source rule): exact decimal arithmetic, per-model prices for input cache-hit, input cache-miss, and output tokens.
3. DeepSeek bills peak and off-peak rates: peak is 01:00–04:00 and 06:00–10:00 UTC Monday–Friday excluding Chinese public holidays, off-peak is half price everywhere else. The price list is configured per rate and the adapter picks by UTC time at metering; Chinese holidays are not modeled, so cost is an estimate within the peak/off-peak uncertainty. `TBD:` whether holiday calendars are worth modeling.
4. Cache pricing uses the hit/miss split: `prompt_cache_hit_tokens` bill at the hit rate, `prompt_cache_miss_tokens` at the miss rate. The adapter reads the hit count from `prompt_cache_hit_tokens` (falling back to `prompt_tokens_details.cached_tokens`) and derives miss as `prompt_tokens` minus hit.
5. `billing_source` and `allowance` are always absent for this provider.

## Balance, not quota meters

`GET /user/balance` response shape:

```json
{
  "is_available": true,
  "balance_infos": [
    { "currency": "CNY", "total_balance": "110.00", "granted_balance": "10.00", "topped_up_balance": "100.00" }
  ]
}
```

1. There are no rolling, weekly, or monthly quota meters. The adapter polls `/user/balance` and maps `is_available` to the neutral availability signal of `../core/02-key-pool.md`.
2. Fresh `is_available: false` excludes the key without disabling it; later positive observations restore eligibility. Unknown or stale observations allow attempts, and failed polls preserve the last successful snapshot.
3. Balance strings retain their upstream currency for display. The adapter never sums CNY and USD or infers eligibility from converted amounts; `is_available` is authoritative.

## Model catalog

`GET /models` returns the OpenAI-list shape: `{ "object": "list", "data": [ { "id", "object": "model", "owned_by", "name", "context_window", "max_output_tokens", "input_modalities", "output_modalities", "effort", "api_capabilities" } ] }`.

1. No pricing or cost fields exist in the catalog, so free-model detection never applies: this provider has no free tier. Its catalog remains provider-internal availability/display data and can be exposed downstream only through aliases (`docs/specs/core/10-model-aliases.md`).
2. Known models at fetch time: `deepseek-flash` (text+image input, vision-capable) and `deepseek-v4-pro` (text-only); both 1M context, thinking-capable.

## Error shapes

DeepSeek follows the OpenAI error envelope. Rate limiting is per-user concurrency isolation rather than hard request caps; over-concurrency and balance exhaustion surface as standard `429`/`402`-class failures the proxy treats as ordinary upstream errors. `TBD:` confirm exact status codes for balance exhaustion on first live integration.

## Published price list

For the priced-model display of `../core/08-provider-routing.md` the adapter hardcodes the published rates (USD per million tokens) and merges per-key configured overrides on top. Published at fetch time (api-docs.deepseek.com, 2026-12-20), peak/off-peak per million tokens: `deepseek-flash` hit 0.006/0.003, miss 0.30/0.15, output 1.20/0.60; `deepseek-v4-pro` hit 0.044/0.022, miss 1.32/0.66, output 3.96/1.98. They are display data, never metering input; cost completion reads only the key's configured price list.

## Configuration

Per-key config schema (`docs/specs/core/08-provider-routing.md` config rule): the provider accepts an optional base URL override (default `https://api.deepseek.com`) and the price list used for cost computation — per-model exact-decimal dollar prices per million tokens for `input_cache_hit`, `input_cache_miss`, and `output`, each as a peak/off-peak pair. Prices default to the published rate card of fetch time and operators override them without a proxy upgrade.

Published rates at fetch time (USD per 1M tokens, peak / off-peak):

| Model | Input cache hit | Input cache miss | Output |
|---|---|---|---|
| `deepseek-flash` | 0.006 / 0.003 | 0.30 / 0.15 | 1.20 / 0.60 |
| `deepseek-v4-pro` | 0.044 / 0.022 | 1.32 / 0.66 | 3.96 / 1.98 |
