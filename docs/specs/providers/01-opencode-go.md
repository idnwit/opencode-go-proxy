# 01 — opencode-go upstream

Status: draft
Owns: facts about the opencode-go upstream service the proxy depends on

Abstract: opencode-go is a hosted subscription inference service. It serves every text model through OpenAI Responses, OpenAI Chat Completions, and Anthropic Messages, translating server-side as needed. It requires session and identity headers, enforces three-layer usage quotas, and reports cost data inside every response. Sources: opencode.ai docs, fetched 2026-12-15.

## Endpoints

Base URL: `https://opencode.ai/inference/go`

| API | Path |
|---|---|
| OpenAI Responses | `/openai/v1/responses` |
| OpenAI Chat Completions | `/openai/v1/chat/completions` |
| Anthropic Messages | `/anthropic/v1/messages` |
| Model catalog | `GET /v1/models` |
| Quota meters | `GET /v1/usage` |

1. Every text model is served on every API family; the upstream translates cross-protocol.
2. Native protocol still varies per model family; translation fidelity quirks exist (reasoning round-trips).

## Required request headers

| Header | Rule |
|---|---|
| `Authorization` | `Bearer oc_sk_…` personal or service account key |
| `x-opencode-session` | stable per conversation; required for Go traffic; used for routing and prompt cache reuse |
| `User-Agent` | client-identifying, e.g. `my-coding-agent/1.0`; generic SDK agents risk blocks |

1. The upstream also recognizes native session headers of Claude Code, Codex, Hermes, Pi, and OpenClaw.
2. Decision and embedding endpoints exist but are out of proxy scope for the first milestone.

## Error shapes

| Status | Body | Meaning |
|---|---|---|
| `401` | error envelope | invalid key |
| `403` | `{"type":"error","error":{"type":"EntitlementError","message":"…"}}` | no Go subscription, or free model outside the opencode app |
| `429` | error envelope | usage limit exhausted |

## Cost reporting

1. Non-streaming responses carry `usage.opencode`: `billing_source`, `list_cost`, `allowance`, `tokens` (`input`, `output`, `reasoning`, `cache_read`, `cache_write_5m`, `cache_write_1h`), plus top-level `cost`.
2. Streams report the same on the final usage-carrying event: final usage chunk for Chat Completions with `stream_options.include_usage`, `response.completed` for Responses, `message_delta` for Messages.
3. `billing_source` is one of `free`, `balance`, `go`, `go-plus`, `byok`.

## Quota meters

`GET /v1/usage` response shape:

```json
{
  "usage": {
    "rolling": { "status": "ok", "percent": 30, "resetsAt": "2026-11-21T15:00:00.000Z" },
    "weekly": { "status": "rate-limited", "percent": 100, "resetsAt": "2026-11-23T00:00:00.000Z" },
    "monthly": { "status": "ok", "percent": 50, "resetsAt": "2026-12-01T00:00:00.000Z" }
  }
}
```

1. Rolling window: 5 hours, 20% of the monthly allowance.
2. Weekly: 50% of monthly, resets Monday 00:00 UTC.
3. Meters are per upstream key, not per session.

## Model catalog

1. `GET /v1/models` returns models.dev v2 entries: `capabilities` (tools, reasoning effort), `limit.context/output`, `cost` including cache prices, `modalities`, native `api` family.
2. The catalog changes as models come and go; the proxy must not hardcode model lists.
3. The proxy derives its price list from catalog `cost` fields: `text.input.price`, `text.input.cache.read/write`, `text.output.price` per 1M tokens.
4. A model is free when `cost.text.input.price == 0` and `cost.text.output.price == 0` (models missing `cost.text` or with positive prices are treated as paid).

## Known model quirks

| Quirk | Models |
|---|---|
| `reasoning_content` must round-trip in conversation history | DeepSeek V4 family |
| Reasoning mandatory, hidden output | Muse Spark family |
| Anthropic Messages requests with `stop_sequences` fail `400` `stop: Responses does not support stop sequences` (observed 2026-12-22) | `muse-ember-1.1`; other Responses-native models `TBD:` |
| Reasoning effort levels vary (`low`…`max`) | per catalog entry |

## Open questions

- TBD: Does the upstream send a usage chunk on Chat Completions streams without `stream_options.include_usage`?
- TBD: Rate of catalog change — is a 300 s cache appropriate?
- TBD: Behavior of `x-opencode-session` when two upstream keys share one session id?

## Adapter hardening rules (amended after implementation)

- Upstream base URLs are structurally validated only: `http` and `https` are both accepted because transport security is the deployer's concern.
- Catalog and usage meter response bodies are bounded reads (cap 4 MiB, `TBD:` tune against production catalog size); error bodies bounded at 16 KiB with a 5 s total read timeout.
- Transport error classification for key failover: connect/timeout errors are network-class (cooldown-eligible); body/decode errors are response errors, not key failures.
