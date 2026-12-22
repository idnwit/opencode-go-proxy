# AGENTS.md

Entry point for AI agents and humans working in this repo. Read this first, then the rule files it links.

## Project

**opencode-go-proxy** — a multi-tenant key-pool gateway in Rust for LLM inference; opencode-go is the reference provider.
It rotates a pool of upstream keys, issues internal member tokens, enforces per-member and team quotas, meters usage, and ships an admin/member web console. Downstream it exposes the three agent protocols as a thin pass-through edge; protocol translation exists only inside provider adapters that need it (`docs/specs/core/09-protocol-translation.md`). Unknowns stay as `TBD:` in specs.

Repo state: implemented two-service workspace. Specs and modular boundaries lead; implementation follows.
Workflow: PR-only to `main`, rebase merge, Conventional Commits on every commit (see `.rules/engineering.md`).

## Map

| Path | What |
|---|---|
| `README.md` | Project overview, target architecture, roadmap |
| `docs/README.md` | Docs index |
| `docs/specs/` | Normative behavior contracts: `core/`, `providers/`, and `console/` |
| `docs/architecture/` | Rust implementation architecture and module boundaries |
| `.rules/` | Working rules. All apply, always |
| `BRICKIE.md` | Modular crate-graph philosophy adapted from Lattice |
| `Cargo.toml` | Rust workspace manifest |
| `brickie.toml` | Root crate graph and rules |
| `crates/` | Library crates grouped by subsystem |
| `bins/` | Boot binaries: `proxy` and `console` |
| `docs/roadmap.md` | Ordered implementation steps (`RM-id`) |

## Sources of truth

Follow the six-layer top-down hierarchy and upper-layer decision rule in [.rules/decisions.md](.rules/decisions.md):

0. Core principles (`P1..P4` in `.rules/decisions.md`, priority `P1 > P2 > P3 > P4`).
1. `docs/specs/`: behavior and interoperability contracts.
2. `docs/architecture/`: how this repo implements those contracts in Rust.
3. `README.md`: product scope and roadmap.

Conflict between them, or neither decides? Stop on the blocked work and propose an upper-layer change. Do not pick one silently.

## Rules (read all)

- [.rules/decisions.md](.rules/decisions.md) — six-layer design flow, upper-layer decision rule, agent vs human approval, two gates, traceability.
- [.rules/response-style.md](.rules/response-style.md) — how to reply in chat: terse, payload exact.
- [.rules/docs-style.md](.rules/docs-style.md) — how to write docs and specs.
- [.rules/spec-organization.md](.rules/spec-organization.md) — spec size, layering, references, reading order.
- [.rules/design-change.md](.rules/design-change.md) — process for API, behavior, config, and operator-facing design changes.
- [.rules/engineering.md](.rules/engineering.md) — code, Rust, testing, commits.
- [.rules/spec-first.md](.rules/spec-first.md) — specs before code; how to update them.
- [.rules/architecture.md](.rules/architecture.md) — module layering, forbidden edges, ownership, budgets.
- [.rules/verification.md](.rules/verification.md) — deterministic cores, invariants, RED before GREEN.
- [.rules/review.md](.rules/review.md) — fresh-context review gates.
- [.rules/final-review.md](.rules/final-review.md) — final design/architecture review, layer by layer, beside browser e2e.

## Before writing code

1. Read the relevant principles, specs, architecture docs, and RFCs.
2. Work from a scoped task (add `// roadmap: <ID>, rfc: <ID>` at the top of created/edited modules when a roadmap ID exists).
3. When choosing between two directions: follow the spec, then principles in priority order, citing the ID (for example `<- S2`).
4. If neither answers, or the task contradicts an upper layer: STOP and propose an upper-layer change; do not patch in code.
5. Do not silently change principles, specs, architecture, `brickie.toml` rules, add dependencies, loosen guardrails, or weaken tests; propose and wait for approval.
6. Run `fmt`, `clippy`, `brickie`, and `test`. Done only when gates pass; if a gate fails, report the error instead of loosening rules or tests.

## Verification (before every PR)

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
brickie check --measure --format short
cargo test --workspace --all-features --locked
```

Note: report `brickie` failures verbatim and never loosen rules or weaken tests to pass.
Later, as the workspace and dependencies land: `cargo deny check`, `cargo machete`, provider contract tests, and deterministic streaming tests.

## Agent notes

- Locally, always use `cargo gc` for `run`, `test`, and `build` commands (plain `cargo` in CI).
- These rules were adapted from `~/giangndm-wps/lattice`, then narrowed to this proxy project.
- Scratch output goes to `.generated/<slug>/` and should be removed when done.
- Do not invent provider behavior. Mark it `TBD:` and ask.
- Do not commit, push, or open PRs unless asked.

## Hard rules

- English only in repo files.
- 100% Rust in the product.
- Never commit secrets, provider tokens, or real upstream responses containing credentials.
- Never log API keys, Authorization headers, cookies, or raw prompt content by default.
- Provider-specific logic belongs in provider adapters, never in the proxy core.
- Do not add dependencies without a reason.
