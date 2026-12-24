# 10 — Model aliases

Status: draft
Owns: the alias namespace, its weighted targets, client model admission, and alias resolution behavior

Abstract: A model alias is the only client-facing inference model id. An alias resolves to one of several `(provider id, upstream model id)` targets; targets carry relative integer weights, resolution skips unavailable targets, and selection is deterministic per session affinity so an established session keeps one target for KV-cache reuse. Resolution rewrites the request model to the selected target's upstream model id, so quota validation, usage attribution, and the upstream call all carry the resolved model identity and never the alias. Aliases are the operator-controlled support list: upstream model ids are never implicit client-facing routes, and provider-prefixed ids are never valid downstream model names. The console stores alias definitions and syncs them to the proxy.

## Vocabulary

| Term | Meaning |
|---|---|
| Alias | Client-facing model id admitted for inference |
| Target | One `(provider id, upstream model id)` pair an alias can resolve to |
| Target weight | Relative integer weight of one target within an alias |
| Affinity key | Stable per-session input to deterministic target selection |
| Native stop | Per-target flag: the target's upstream route accepts custom stop sequences |
| Effective share | Target weight divided by the weight sum of available targets |

## Resolution order

```mermaid
flowchart TD
    Req[request model] --> A{alias exact match?}
    A -->|yes| F[filter available targets]
    F --> W[weighted selection by affinity key]
    W --> R[rewrite model to target model]
    R --> P[route to target provider partition]
    A -->|no| X[reject ValidationError]
```

1. An exact alias id match is the only admissible inference model, case-sensitively.
2. A missing, non-string, unknown, unaliased upstream, or provider-prefixed model id rejects `ValidationError` before downstream credential validation and before any upstream call. There is no direct provider-prefix or default-provider client routing.
3. Resolution rewrites the body `model` field to the selected target's upstream model id before the request enters the provider partition. This surgical rewrite preserves every unrelated request byte exactly — whitespace, key order, escapes, nested fields, and numeric lexemes — because byte-identical pass-through remains the default outside the declared model-field transform and stop-sequence emulation below.
4. The resolved model id is the routed model identity: quota validation and usage records carry it, never the alias.
5. The alias never crosses the upstream boundary; upstream sees only the target model id.
6. A legacy or corrupt alias whose id equals a registered provider id is ignored, so that id also rejects as a non-alias.

## Targets and weights

1. An alias carries 1..N targets, unique by `(provider id, upstream model id)` within the alias.
2. Weights are unsigned integers; zero drains a target and positive weights are relative, never percentages.
3. At least one target carries a positive weight, else the alias is invalid at configuration time.
4. Selection renormalizes over available targets only; a zero-weight target is excluded even when available.
5. The console shows weight and effective share; effective share uses last-known runtime availability and is labeled as such.

## Stop-sequence emulation

Some upstream routes reject custom stop sequences (`../providers/01-opencode-go.md` Known model quirks). A target with native stop off makes the proxy apply them itself.

1. Native stop is on by default; a target without the flag has it on. Emulation runs only when the selected target has native stop off, the request is Anthropic Messages, and its `stop_sequences` is an array of strings with at least one non-empty entry. Every other exchange is unchanged, including malformed `stop_sequences`, which upstream rejects as today.
2. The request loses its top-level `stop_sequences` member and nothing else; every remaining byte is preserved.
3. Matching covers visible text blocks only, never thinking or tool input. The match that completes first wins; if several complete at the same character, the longest wins. The result never depends on how upstream splits its deltas.
4. The matched sequence and everything after it are withheld. The response ends with `stop_reason: "stop_sequence"` and the matched `stop_sequence`, both truthful because the proxy performed the stop.
5. Streaming holds back only text that may still begin a match. After a match the proxy closes the open block, drops later content, and reads upstream to its end, because the terminal event carries usage. Tokens generated past the stop are therefore metered and billed.
6. A non-streaming body buffers up to 1 MiB; a larger one fails `UpstreamUnreachableError` rather than returning text past the stop.
7. Without a match, a non-streaming body and every stream event that held nothing back forward byte-identical. Upstream error responses always do.
8. Usage extraction and traces read the upstream bytes, before emulation.

## Availability

```text
available(target) =
     provider registered
  && (catalog unknown || target model listed in the provider's last successful catalog)
  && pool has an eligible key for the target model
```

1. Key eligibility is exactly `02-key-pool.md`; no alias-specific health state exists.
2. A target whose keys are all cooling is unavailable, so its sessions resolve elsewhere on the next request; cooldown expiry restores it.
3. An unknown catalog never excludes a target; a known catalog excludes an id it no longer lists.
4. Protocol support is not an availability input: an incapable target fails `protocol_not_supported` as today.
5. No available target rejects `PoolExhaustedError` before any upstream call, like an exhausted pool.
6. Alias admission and availability resolution happen before downstream credential validation. Resolution uses only the in-memory routing table, never key material or upstream I/O; aliases are operator-published client-facing capabilities, so this ordering never exposes target weights, target mappings, or whether a presented credential is valid.

## Session affinity

1. The affinity key is the client-supplied session id when present, else an in-memory digest of the presented downstream credential; the digest is never persisted or logged, and a supplied session id persists only as the ordinary usage-record field.
2. Selection is weighted rendezvous hashing over sorted available target ids, keyed by the affinity key: a pure deterministic function of its inputs.
3. A session stays on one target while that target stays available; availability, weight, or target edits may move it.
4. Selection happens once per request before key selection; the per-partition sticky mapping still pins the upstream key inside the selected target.
5. Selection frequency over many affinity keys approximates effective shares; the distribution unit is a session, not a request.

## Provider identity

1. Targets name provider ids; one provider id selects one adapter and its declared capabilities (`08-provider-routing.md`).
2. Provider type is never a routing input; distinct upstream behavior requires a distinct provider id.
3. The upstream model id in a target is opaque text and may contain `/`; it is never split or re-parsed because the client cannot write provider-prefix routing syntax.

## Catalog

1. The downstream model list contains only installed aliases — valid, enabled, non-draft definitions received through sync or local runtime seeding — each as `{id: <alias>, object: "model", owned_by: "alias"}`.
2. Alias entries carry no pricing and expose no target mapping. Provider catalog entries are never merged into the downstream list; when an alias deliberately reuses a bare upstream id, that string appears solely as the operator-created alias entry.
3. Entries are ordered deterministically by alias id.
4. After a sync removes an alias, the proxy never serves or lists it again.
5. Runtime target availability never hides an installed alias from the catalog: the catalog answers operator-supported names, while availability failures surface at inference time. Empty drafts never install and therefore never list.
6. An empty alias set yields an empty catalog and rejects every inference model as a non-alias.
7. An operator can preserve an existing bare public model id through a migration by creating an alias with that same id and pointing it at the desired upstream target. Provider-prefixed public ids cannot be preserved because `/` remains invalid in alias ids; those clients must move to an alias-legal name.
8. Only enabled aliases install into the proxy table: a disabled alias is absent from the downstream model list, and its id rejects like any non-alias.

## Invariants

| Invariant | Check |
|---|---|
| One request streams from at most one provider | integration test |
| A non-alias model never enters a provider partition | routing table test |
| The downstream catalog contains only alias entries and no provider-catalog entries | catalog test |
| An alias never reaches an upstream request | passthrough corpus test |
| Quota validation and usage records carry the resolved model id | integration test |
| Zero-weight targets are never selected | property test |
| Selection is deterministic for a fixed affinity key, target set, and weights | property test |
| Emulated output is identical for every split of the same upstream text | exhaustive split test |
| Emulation never changes metered usage | integration test |
| Selection frequency over many affinity keys approximates effective shares | property test |

## Open questions

- TBD: should alias-scoped quota dimensions (`alias.<id>`) exist later, separate from resolved-model caps?
