# Spec first

Specs in `docs/specs/` own behavior. Code implements them. Tests prove them.

## Flow

1. Find the owning spec (`Owns:` line at the top of each file).
2. Behavior missing or wrong? Edit the spec first, in the same change as the code.
3. New concept? Add it to the glossary in `docs/specs/core/00-glossary.md`.
4. Client-facing, operator-facing, or config change? Follow `design-change.md` too.
5. Crate topology change? Follow `architecture.md` too.
6. Undecided choice or upper-layer conflict? Follow `decisions.md` (upper-layer decision rule and "agent proposes, human approves").

## Rules

- A spec rule is numbered and testable. "Fast" is not a rule. "Cancel upstream within 500 ms" is.
- Every spec is one flat document: abstract, then topic sections.
- Mark open points as `TBD: <question>`. Do not code past a `TBD` without asking.
- Fix design defects at the owning upper layer first, then walk back down; never patch an upper-layer gap in code.
- Status `draft` may change freely. Status `stable` changes need a note in the PR description.
- Specs for components in `verification.md` scope get an Invariants section. Each invariant names its check.
- Specs say *what happens*. Architecture docs say *how Rust modules implement it*.
