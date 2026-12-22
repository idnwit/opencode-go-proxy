# 07 — Provider plugging

Status: draft
Owns: how provider adapters plug into the edge horizontally — registry, capabilities, transform-chain assembly, config schema

Abstract: Implements `../specs/core/08-provider-routing.md`. A provider adapter is one crate owning everything upstream of the core boundary: client transport, ingress/egress transform-chain assembly, capability declarations, and a versioned JSON config schema. The composition root holds a static registry mapping provider id to adapter factory. Adding a provider means adding one crate and one registration line — `pipeline`, `kernel`, and `edge` crates never name a provider.

## Adapter shape

```mermaid
flowchart LR
    subgraph core[edge core — provider-neutral]
        R[strict alias-target routing] --> KP[per-provider key pool]
        KP --> H[boundary hand-off:<br/>protocol family, frames,<br/>credential + config]
    end
    subgraph adapter[provider adapter crate]
        H --> IC[ingress chain:<br/>rewrite + optional encode]
        IC --> CL[upstream client]
        CL --> EC[egress chain:<br/>metering + optional decode]
    end
```

One adapter crate exposes four things:

| Export | Shape | Purpose |
|---|---|---|
| `definition()` | `ProviderDefinition` | id, name, balance support, stream-usage injection, versioned JSON Schema for the add-key form |
| `validate_key(credential, config)` | pure check | console validates at creation; proxy validates sync payloads |
| usage extension | `UsageExtension` implementation | provider-specific token, cost, and billing extraction |
| client | `UpstreamClient` implementation | transport, meter polling, catalog |

`crates/app` assembles the client and usage extension for one key's config (`ProviderAssemblyConfig::assemble`).

1. The registry is compile-time static: `crates/app` maps each provider id to its assembly function. No dynamic loading; the workspace stays 100% Rust with brickie-enforced boundaries.
2. `edge` and `kernel` depend only on the provider-neutral port types. Provider crates depend on `pipeline` primitives; nothing in `pipeline` or `kernel` depends on a provider crate.
3. Key pools are separate `KeyPool` instances per provider — the pure state machine in `kernel/keypool` is instantiated per partition unchanged, satisfying horizontal growth: multi-provider adds no logic to the machine.
4. The edge handler port carries an explicit catalog-access validation hook separate from provider catalog bytes. The provider router authenticates catalog discovery through one registered partition — every partition shares the same downstream account/quota validator — then renders only the alias table. Provider catalog payloads never fan out to downstream discovery.
5. Adapters share transport mechanics through `crates/upstream/http`: client construction, structural config checks, header pass-through, bounded reads, the raw exchange, and transport-error classes. Status classification, managed headers, credentials, paths, and timeouts stay in each adapter.

## Transform-chain assembly

1. The pipeline stops being one fixed pair of transforms. Each provider assembles its own chains from shared primitives plus provider-specific stages:

```text
ingress: [header policy] → [session injection?] → [body edits?] → [protocol encode?]
egress:  [protocol decode?] → [usage extraction] → [cost completion?]
```

2. Provider-neutral primitives live in `pipeline/transforms`: path prefixing, header-block manipulation, `stream_options.include_usage` injection, standard protocol-native usage extraction. They are reusable parts, not a fixed pipeline.
3. Provider-specific stages live in the provider crate: opencode-go owns `x-opencode-session` injection and the `usage.opencode` extension extractor; a price-list provider owns the cost-completion stage that fills `UsageObservation.cost` from its configured prices.
4. Session injection becomes a capability-gated stage: providers without session semantics (deepseek) assemble no session stage at all. The core still supplies the sticky session id at the boundary; using it is the adapter's choice.

## Transform contract extension (enables translation)

1. `Transform` will gain an end-of-stream signal (RM-B1, not implemented): `flush(&mut self, context) -> Vec<Action>`, invoked when the frame stream ends. Stateful translators need it to emit terminal frames; existing stateless transforms return empty.
2. Translation machinery is a separate crate `crates/pipeline/translate/` (Phase B). The target end-state is a canonical intermediate representation of messages and stream events plus per-protocol decode and encode stages. The first implementation is deliberately narrower because only one provider-native target exists: Chat Completions-centric request converters and streaming state machines composed inside the provider adapter. Generalizing them into the canonical IR is required before adding a second provider-native target.
3. Request-side translation buffers the whole request body before re-serializing — bounded by an explicit byte cap, since request bodies are non-streaming and finite. Response-side translation is event-by-event stateful and never buffers a whole stream; non-streaming translated responses buffer with the same explicit cap.
4. Translation stages replace frames wholesale: the passthrough invariant applies to pass-through exchanges only, per `../specs/core/08-provider-routing.md` — the corpus test runs per provider with translation disabled.

## Config schema flow

```mermaid
sequenceDiagram
    participant UI as console web
    participant CS as console service
    participant P as proxy
    UI->>CS: select provider id
    CS-->>UI: config schema (JSON Schema, versioned)
    UI->>CS: submit credential + config JSON
    CS->>CS: validate against schema
    CS->>P: pool sync: key record + provider id + config JSON
    P->>P: re-validate; invalid → key never enters runtime pool
```

1. Key records gain two fields: `provider` (id, immutable) and `config` (validated JSON document). Usage rollups already carry `provider` (`storage/contract`); the same vocabulary extends to key metadata.
2. The initial renderable subset is an object with named string properties (including URI format) and object properties edited as JSON. Provider adapters publish only this subset; serde-based typed config parsers enforce the same shape, reject unknown properties, and validate URL and exact-decimal constraints. The credential is a separate password input, never a schema property.
3. Schema documents are published by the adapter with a versioned `$id` (`<provider>/v1`). Missing config means the initial schema's empty object and provider defaults. `TBD: migration mechanism before a provider introduces an incompatible schema version`
4. The Phase A registry is `StaticProviderCatalog` plus the exhaustive `SharedUpstream` dispatch in `crates/app`; `ProviderCatalog` is the console's neutral metadata/validation port. Sync assembles validated clients and usage extensions per key, then reconciles one forwarder-owned pool per provider. Invalid configs are excluded before material enters the pool.
5. The pool also consumes timestamped neutral availability snapshots. Adapters translate quota/balance semantics; fresh unavailable evidence skips selection, while unknown/stale evidence permits attempts. Console balance strings retain currency and observation age. Runtime snapshots use scope-local locks inventoried in `lock-registry.md`.

## Migration of existing opencode-go behavior

Status: done (RM-A3), except where a row says otherwise.

| Was in | Now in |
|---|---|
| `IngressRewrite` session injection (`pipeline/transforms`) | `upstream/opencode-go` ingress stage |
| `usage.opencode` extraction (`pipeline/transforms/usage.rs`) | `upstream/opencode-go` egress stage |
| `UpstreamRequest.session_id` as mandatory field | still a mandatory field; adapters without session semantics ignore it |
| `UpstreamUsage` rolling/weekly/monthly shape | stays — meters are optional per key already; meter-less providers simply never produce them |

1. The migration is a move, not a rewrite: opencode-go behavior becomes the reference adapter proving the boundary.
2. `free_models` and catalog derivation stay per-adapter. Cached provider snapshots remain internal availability/display data; the authenticated downstream catalog is the strict alias list of `../specs/core/10-model-aliases.md`.

## Open questions

- TBD: does `translate/` need a streaming JSON incremental parser for large non-streaming translated responses, or is the bounded full-body buffer sufficient?
- Resolved: the registry is a static match on provider id in `crates/app`, dispatching through the workspace-local `SharedUpstream` type (Config schema flow rule 4).

## Mock provider servers

Every provider adapter has a sibling mock crate under `crates/upstream/mocks/<provider>/`: an axum server whose wire shapes mirror the provider spec — event sequences, usage objects, catalog and meter/balance endpoints — with per-key behavior scripting keyed on the exact credential when the provider has one — unauthenticated providers use their honest wire identity, or a global behavior control when no request identity exists — plus a request capture log for boundary assertions and a control surface for availability lifecycles. One implementation serves two consumers, so the shapes can never drift apart:

1. In-process end-to-end tests spawn it on an ephemeral loopback port and drive the full remote proxy composition against it (see `crates/app/tests/e2e_deepseek.rs`); no docker or network beyond loopback is needed.
2. A thin binary target (`cargo run -p ocp-mock-<provider>`) binds a fixed port for containerized dev deployments, replacing hand-written scratch mocks.

A mock never reports provider cost extensions the real provider does not report: cost completion is the adapter's job, and its absence in the mock is part of the contract under test. Captured headers are retained in full only where the test's purpose is boundary hygiene assertions.
