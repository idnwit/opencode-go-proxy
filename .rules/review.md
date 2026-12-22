# Review

Fresh-context review before decisions and merges. Final design/architecture review: [final-review.md](final-review.md). Browser e2e runtime checks run beside it, never instead of it.

- **Main agent** holds the context, drafts, and coordinates.
- **Reviewer** is stateless and read-only, with a fresh context. It never sees chat history or the author's conclusion.

## Gates

| Gate | Runs on | Reviewer input |
|---|---|---|
| Design | New or changed `stable` spec, target architecture change, provider-contract change | Owning spec or architecture doc, the proposed change |
| Code | PRs in `verification.md` scope, security-sensitive changes, or over ~200 changed lines | Owning spec, PR description, diff |

Code gate also checks `verification.md`: RED evidence, cancellation coverage, independent oracles, and secret-redaction tests.

## Findings

- Severity: `Blocker`, `Major`, `Nit`. Each with `file:line` and the rule it breaks.
- Fix every `Blocker` before moving on. `Nit` informs, never blocks.
- Escalate to the user when a `Blocker` is disputed, reviewers disagree, or fixes pass 2 rounds.
- No subagents available? Say so. A same-context review is not a fresh-context review.

## Structure lint (advisory)

Review module shape from first principles:

- Which layer owns this behavior?
- Can it hide behind a narrower interface?
- Does provider-specific logic leak into core?
- Does the binary contain business logic?

Fixes go in a separate `refactor:` PR unless the structural defect is part of the current bug.
