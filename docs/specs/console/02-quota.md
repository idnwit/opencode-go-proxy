# 02 — Member quota

Status: draft
Owns: the quota model, per-member virtual quota composition, enforcement behavior, exhausted-quota experience

Abstract: Quota is a multi-dimensional policy: a total token cap plus optional per-model caps. Admins configure policies once — privately per member, or per membership inside a team. A member's virtual quota is the sum of all their quota sources, dimension by dimension. Enforcement is a hard block at the proxy edge. Cost is the primary enforced dimension: it inherently weights input, output, and cached tokens by price. Token dimensions exist for hard ceilings, but operators should prefer cost.

## Quota policy

One policy is a set of dimensions, each optional:

| Dimension | Meaning |
|---|---|
| `tokens.total` | all tokens (input + output) per calendar month, any model |
| `tokens.models.<id>` | tokens per calendar month on one exact model id |
| `cost.total` | micro-USD per calendar month, any model, by computed cost |
| `cost.models.<id>` | micro-USD per calendar month on one exact model id, by computed cost |

1. A dimension absent from a policy contributes nothing.
2. A dimension set to `null` inside a policy means unlimited for that dimension.
3. Per-model dimensions use exact upstream model ids only; no patterns in v1. `TBD: wildcard patterns like kimi-*`
4. The quota period is the UTC calendar month, matching the upstream reset cadence.
5. New dimensions (request counts, per-protocol caps) may be added later; unknown dimensions must not break older readers.

## Virtual quota composition

Quota sources: the member's private policy, plus the face-value policy of every team they belong to. Teams allocate their policy to each member individually — nothing is shared:

```
virtual[dim] = private_policy[dim] + Σ team_policy[dim] over memberships
```

Dimension-wise, for each of `tokens.total`, `tokens.models.<id>`, `cost.total`, `cost.models.<id>`. A `null` (unlimited) dimension in any source makes that dimension unlimited. Team allocation semantics live in `05-teams.md`.

Cost dimensions measure the upstream-reported cost normalized to micro-USD — see `../../core/04-metering.md`. opencode-go reports cost on every response, so no proxy-side price computation exists in v1.

1. Composition is additive over face values; there are no overrides, and other members' usage never enters the computation.
2. A member with zero quota sources is fully blocked — every request rejects. A member with sources that carry no finite dimension (all unlimited or empty) is unmetered for enforcement but still metered for stats.
3. The virtual quota is derived, never stored; it is recomputed from sources on every check. with synchronous per-request validation there is no enforcement cache; quota edits apply at the next request

## Enforcement

```mermaid
flowchart TD
    Req[Inference request model m] --> Key{downstream key valid?}
    Key -->|no| Reject401[401]
    Key -->|yes| Dims{any finite dimension exhausted?}
    Dims -->|yes| Reject429[429 QuotaExceededError]
    Dims -->|no| Proxy[proxy normally]
```

1. Every finite dimension is checked — token and cost, total and per-model — at request start only; in-flight requests and streams finish.
2. The verdict is computed by the console service inside auth validation (`../core/06-account-service.md`); the proxy edge only enforces it.
3. Rejection returns `429` with the error envelope from `../core/01-downstream-api.md`, type `QuotaExceededError`, naming the exhausted dimension and the reset date.
4. Concurrent requests may cross a limit slightly; no compensation logic. Usage not yet reported back also evades enforcement — see `../core/04-metering.md`.
5. Cache-read tokens count toward every dimension at face value. `TBD: confirm — they cost less upstream`

## Member-facing behavior

1. The dashboard shows total progress as one bar; per-model caps appear as separate bars only for models that have them.
2. At 80% of any dimension the console shows a warning state; at 100% a blocked state naming that dimension. A member with zero quota sources sees a blocked state naming missing quota sources rather than an exhausted-until-reset message.
3. `QuotaExceededError` in the agent and the console state explain the same cause.

## Admin management

1. Admins edit the private policy on the member view and the uniform per-member team policy on the team detail view (`05-teams.md`); the editor offers a dollar cost cap first and an optional token cap, matching the cost-primary policy model.
2. Changes apply to enforcement at the next request validation and are audit-logged with admin id, old and new value.
3. Model ids offered in the editor come from the upstream catalog, never hardcoded.
4. Quota displays format cost dimensions as dollars and token dimensions as compact tokens; the two dimensions are never formatted through each other's unit.

## Invariants

| Invariant | Check |
|---|---|
| A request passing enforcement never violates any finite dimension at request start | enforcement integration test |
| Virtual quota always equals the dimension-wise sum of active sources | composition property test |
| Policy changes never require proxy restart | live-update test |

## Open questions

- TBD: dimension combination alternative — `max` instead of sum per dimension — rejected for inconsistency with the sum philosophy; revisit only with a concrete case.
- TBD: should per-model exhaustion degrade to a cheaper model instead of blocking? Out of scope: the proxy never rewrites the model.
