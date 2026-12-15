# Spec organization

Specs exist so a human product owner can review them, and so coding agents have ground truth to implement and verify against. A spec the owner cannot review in minutes is a failed spec.

## Specs vs architecture

- `docs/specs/` owns **protocols and behavior contracts** — wire compatibility, state machines, errors, invariants, security semantics.
- `docs/architecture/` owns **how this project implements those contracts in Rust** — crate boundaries, runtime ownership, module dependencies, data paths.
- A mechanism gap is a spec problem only when clients or providers can observe it. Internal concurrency and module wiring are architecture material.

## Rules

1. **One file, one concern.** The `Owns:` line names exactly one contract. Two concerns in one file split into two files.
2. **Two A4 pages maximum.** Total file including diagrams and tables fits ≤ 120 lines. Past the budget, split into child files.
3. **Abstract first.** Every spec opens with an abstract of at most 5 sentences.
4. **Define once, reference forever.** An enum, constant, state machine, error code, or wire format lives normatively in exactly one file. Everywhere else links.
5. **References point downward only.** `core` is the bottom layer; `providers` composes `core`; operations docs may compose both. A layer never links upward.
6. **Numbered reading order.** Files in each spec folder carry a two-digit prefix (`01-…`, `02-…`) in reading order.
7. **Written for human review.** Structural diagrams are Mermaid. Reviewers never decode prose walls.
8. **Simplest form that is complete.** Do not drop load-bearing rules to fit the budget. When undecided, write `TBD: <question>`.
9. **Constants live in code.** Specs own constraints between values when interoperability depends on them, not arbitrary tuning values.

## Machine enforcement

Add a docs-density script when specs grow beyond the initial skeleton. It should enforce:

- ≤ 120 lines per spec file
- no reverse links between spec layers
- numbered prefix on every spec file except `README.md`

A rule that cannot be machine-checked eventually dies.
