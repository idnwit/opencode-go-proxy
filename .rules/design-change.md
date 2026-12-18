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

- TBD: Is downstream compatibility OpenAI-style, opencode-native, or custom?
- TBD: Does the proxy support failover between providers in the first release?
- TBD: Which provider capabilities form the first portable subset?
