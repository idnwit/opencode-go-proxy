# 08 — Provider routing and the core/provider boundary

Status: implemented
Owns: how a request picks its upstream provider, and what the proxy core vs the provider adapter each own

Abstract: The proxy is a transform pipe between client and provider; pass-through is the identity transform, not a separate mode. The pool is multi-provider. Routing is by model-name prefix: `<provider>/<model>` routes to the named provider, bare names route to the default provider. The core owns downstream auth, quota, stickiness, failover policy, and usage attribution; the provider adapter owns everything upstream of the boundary — header rewrite, session semantics, protocol translation, transport, metering extraction, cost model, and meter polling. Providers extend the system horizontally: adding one never changes core contracts.

## Routing

```mermaid
flowchart TD
    Req[request, model field] --> Split{model contains /?}
    Split -->|"deepseek/deepseek-flash"| P[provider id = deepseek, upstream model = deepseek-flash]
    Split -->|bare name| D[default provider, model unchanged]
    P --> Pool[pool partition of that provider]
    D --> Pool
```

1. The model prefix is the first `/`-separated segment of the request model name. When it exactly matches a registered provider id, the request routes to that provider and the model name forwarded upstream is the nonempty remainder after the prefix; an empty remainder fails validation. Quota validation and usage records retain the original client-visible model id, while provider metering receives the stripped upstream id.
2. Bare model names (no `/`, or prefix matching no registered provider) route to the default provider with the model unchanged. The default provider is `opencode-go` unless the operator configures otherwise. `TBD: is a configurable default needed, or is opencode-go hardcoded acceptable?`
3. Provider ids are lowercase opaque strings registered at key-pool configuration time; a key's provider id is fixed at creation and never changes.
4. A provider with zero eligible keys yields `pool_exhausted` for its traffic only; other providers are unaffected.
5. `TBD: model names containing / inside the upstream model id itself — escaping rule?`

## The core/provider boundary

| Concern | Owner |
|---|---|
| Downstream authentication, member quota enforcement | core |
| Model-prefix routing, key selection, sticky mapping, failover policy | core |
| Usage record schema and attribution | core |
| Upstream wire path, auth header style, session header semantics | provider adapter |
| Request/response rewrite rules (headers, targeted body edits) | provider adapter |
| Cross-protocol translation when the client protocol is not natively served | provider adapter |
| Metering extraction mode and cost source | provider adapter |
| Quota meter polling, model catalog, free-model derivation | provider adapter |

1. The core hands the provider adapter exactly three things per request: the downstream protocol family, the frame stream, and the selected key's credential plus its provider config. Everything upstream of that hand-off is provider behavior.
2. Provider behavior is never keyed by provider id inside core logic: the core holds no per-provider `if` branches. Capabilities are declared data on the adapter.
3. Failover stays within one provider partition. Cross-provider failover is out of scope — a model prefix pins one provider.

## Provider capabilities (declared data)

| Capability | Meaning | opencode-go | deepseek (example) |
|---|---|---|---|
| Native protocols | downstream families served without translation | all three | all three |
| Session affinity header | whether a session id is meaningful upstream | yes | no |
| Cost source | `upstream-reported` or `price-list` | upstream-reported | price-list |
| Quota meters | meter shape the key pool consumes | rolling/weekly/monthly | none |
| Catalog shape | how model catalog and free models derive | models.dev v2 | openai-standard |

1. A client protocol outside the provider's native set is translated by the provider adapter when it implements that pair; otherwise the request fails with `protocol_not_supported` before any upstream call. `TBD: exact error shape and status code`
2. Translation, when active, is simply a non-identity transform: bodies are parsed and re-serialized, so byte-identical forwarding no longer applies to that exchange. The pipe framing is uniform — pass-through exchanges are exactly those whose transform chain is the identity, and they keep the byte-identical contract of `01-downstream-api.md`. Translation behavior itself is owned by `09-protocol-translation.md`.

## Per-key provider config

1. Each provider adapter publishes a versioned JSON Schema describing the config one key carries beyond its credential (for example `base_url` override, extra headers, price list).
2. The console renders the add-key form dynamically from the selected provider's schema; the operator picks the provider first, then fills the rendered fields.
3. Config is validated against the schema at creation time and again at the proxy when pool sync delivers it. Invalid config never reaches live traffic: the key stays absent from the runtime pool.
4. The credential itself is never part of the schema-rendered config JSON; it is a separate secret field with the redaction rules of `01-downstream-api.md` and `03-accounts.md`.

## Invariants

| Invariant | Check |
|---|---|
| One model name resolves to exactly one provider for a given pool configuration | routing table test |
| Core code contains no provider-id conditional branches | architecture lint |
| Invalid provider config never enters the runtime pool | pool sync test |
| Pass-through exchanges forward byte-identical regardless of which providers are registered | passthrough corpus test |

## Open questions

- Resolved: the authenticated catalog merges the last successful poll snapshots in deterministic model-id order; non-default entries carry `<provider>/<model>`. Default-provider model ids that would be interpreted as a registered prefix are also namespaced with the default provider id. Providers with no configured keys contribute no entries. Poll failures preserve cached catalog data; discovery never polls synchronously on the inference hot path.
- TBD: should the sticky session key include the provider id implicitly through the key id, or explicitly for operator visibility?

## Priced model catalog

Each provider adapter exposes a normalized view of its model catalog for display: a list of entries `{id, name?, pricing?}` where pricing is a set of rate dimensions (input, cache-read, output) as exact decimal strings in USD per million tokens, each optionally split into peak/off-peak rates.

1. Providers whose catalog carries prices (opencode-go) derive the normalized entries from the fetched catalog bytes; the parse is adapter behavior.
2. Providers whose catalog carries no prices (DeepSeek) attach the provider's published price list hardcoded in the adapter; a key's configured price overrides replace the matching published rates for that key's display.
3. A rate the provider cannot know stays absent; the console never invents or converts prices, and never sums or averages peak with off-peak.
4. The proxy refreshes entries during the meter/catalog poll round per key and reports them in pool sync; the console renders them on the key detail screen with the same freshness semantics as meters. Entries are display data only: routing, eligibility, and cost completion never read them.

## Provider ingress capabilities

Each provider declaration carries its ingress-transform capabilities. v1 defines one: `stream_usage_injection` — whether the provider's Chat Completions streams withhold the final usage chunk unless the request asks via `stream_options.include_usage`. The proxy injects the flag only for declaring providers and only into explicitly streaming bodies (`04-metering.md` rule 2); pass-through byte-identity is otherwise untouched. DeepSeek does not declare it: its streams carry usage on the finish chunk regardless, and the real service rejects `stream_options` on non-streaming requests.
