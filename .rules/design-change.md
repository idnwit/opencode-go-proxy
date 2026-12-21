# Design change process

Design means operator-facing or client-facing behavior: API shape, configuration, error semantics, streaming behavior, observability, and compatibility guarantees. See `decisions.md` for the proposal format, decision escalation, and two-gate workflow.

## Any design change

1. **Discuss it first.** Write the proposal in chat or an issue. Wait for agreement.
2. **Update the owning spec** in `docs/specs/` before code.
3. **Update architecture docs** if ownership, module boundaries, or dependency direction changes.
4. **Update README** if scope, roadmap, setup, or operator-facing behavior changes.
5. **Done** only when tests or a written verification plan cover the changed contract.

## Design invariants

- Provider-specific behavior is isolated in provider adapters.
- The downstream contract changes deliberately and versioned compatibility is explicit.
- Errors are stable, actionable, and redacted.
- Streaming cancellation propagates downstream-to-upstream without leaking tasks.
- Every timeout, retry count, buffer bound, and concurrency limit is explicit.
- Secret redaction is part of every design touching auth, headers, prompts, responses, or logs.
- Backpressure is explicit. Unbounded buffering is a design defect.

## Open design questions

- Resolved: downstream compatibility is pass-through of Anthropic Messages, OpenAI Responses, and OpenAI Chat Completions (`docs/specs/core/01-downstream-api.md`).
- Resolved: failover happens across upstream keys inside one provider partition, before the first response byte (`docs/specs/core/02-key-pool.md`); cross-provider failover is out of scope.
- Amended: the pool is multi-provider; provider adapters own all upstream behavior including optional cross-protocol translation (`docs/specs/core/08-provider-routing.md`, `docs/architecture/07-provider-plugging.md`). Pass-through remains the default exchange; translation is per-provider opt-in.
- Amended: client-facing inference and discovery are strict alias-only; direct upstream ids and provider-prefix routes are not valid downstream model names (`docs/specs/core/10-model-aliases.md`).
- Resolved: a model alias may re-resolve to another provider between requests; this is routing, not failover, and one request never crosses providers (`docs/specs/core/10-model-aliases.md`).
