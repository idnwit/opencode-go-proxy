# Roadmap

Status: active
Owns: ordered implementation steps traced to specs and architecture docs

Abstract: Phase A lands multi-provider with identity pipes (no protocol translation), using opencode-go as the reference adapter and deepseek as the second provider. Phase B adds cross-protocol translation as a separate sub-project. Steps are ordered; each names its upper-layer trace.

## Phase A — multi-provider, identity pipes

| ID | Step | Traces to |
|---|---|---|
| RM-A{i} ✔ | Freeze provider-routing specs and amends (done in docs; verify rules pass) | `specs/core/08-provider-routing.md` |
| RM-A{i} ✔ | Key records gain immutable `provider` id + validated `config_json`; pool sync carries both; usage vocabulary unchanged | `specs/core/08-provider-routing.md` §Per-key provider config, `architecture/07-provider-plugging.md` §Config schema flow |
| RM-A{i} ✔ | Refactor opencode-go into the reference adapter: move `x-opencode-session` injection and `usage.opencode` extraction from `pipeline/transforms` into `upstream/opencode-go`; behavior byte-identical | `architecture/07-provider-plugging.md` §Migration |
| RM-A{i} ✔ | Provider registry in `crates/app` + alias-target dispatch in `edge/forward` + one `KeyPool` instance per provider partition | `specs/core/08-provider-routing.md` §Routing, `architecture/07-provider-plugging.md` §Adapter shape |
| RM-A{i} ✔ | Console add-key flow: pick provider first, form renders from the provider's JSON Schema, validate at creation | `architecture/07-provider-plugging.md` §Config schema flow |
| RM-A{i} ✔ | deepseek adapter: client, identity pipe, no session stage, cost completion from configured price list | `specs/providers/02-deepseek.md` (to be written as part of the step) |

1. Pass-through invariants hold unchanged throughout Phase A; every step keeps all four verify gates green.
2. RM-A3 is a pure move: no behavior change, proven by the existing passthrough corpus and shadow-copy tests.

Phase A verified on the parallel dev2 deployment (2026-12): per-partition routing, byte-identical pass-through on all three protocols (streamed and not), strict alias-only downstream discovery, balance fresh/exhausted/replenished eligibility lifecycle, partition isolation, exact-decimal cost completion, and the schema-rendered console add-key flow.

## Phase B — cross-protocol translation

| ID | Step | Traces to |
|---|---|---|
| RM-B1 | `Transform` contract gains `flush()` end-of-stream signal | `architecture/07-provider-plugging.md` §Transform contract extension |
| RM-B2 | `crates/pipeline/translate/`: canonical IR for messages and stream events | same |
| RM-B3 | Decode/encode stages per protocol pair, Anthropic ↔ ChatCompletions first | same |
| RM-B4 | First translation-using provider adapter + per-provider corpus tests | `specs/core/08-provider-routing.md` §Provider capabilities |

1. Phase B starts only when a concrete provider need exists (a key type that does not natively serve all three downstream protocols).

### Amendments after local-openai implementation review

- The concrete ninfer-rs need arrived before the generalized IR sub-project. `local-openai` therefore lands the Chat Completions-centric slice of RM-B3/RM-B4 first: provider-contained request conversion and streaming state machines, proven by mock and remote-composition e2e tests. RM-B1/RM-B2 remain open and become mandatory before a second provider-native target or a non-Chat source/target pair is added.
