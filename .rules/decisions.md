# Decisions and top-down flow

Design flows from abstract to concrete: never review or build a lower layer before its upper layer is settled.

## Six layers (abstract to concrete)

| Layer | Prefix | Owns | Gate / review check |
|---|---|---|---|
| Principles | `P-id` | Core beliefs and conflict priority order | Resolves choices when specs are silent |
| Spec | `S-id` | Product behavior (concise, visual) | Matches principles; human and bot read the same product |
| Architecture | `A-id` | System shape, module boundaries, horizontal growth | Adding a feature leaves core unchanged |
| RFC | `RFC-id` | Reusable crates, libraries, boundaries | Clear boundary and API |
| Roadmap | `RM-id` | Ordered steps pointing to `S-id` and `RFC-id` | Covers specs and RFCs with no untraceable work |
| Code | — | Implementation pointing to `RM-id` / `RFC-id` | `fmt`, `clippy`, `brickie`, and `test` pass |

- Review top-down. Do not review architecture before spec, or code before architecture.
- Fix defects at the layer where they originated, then walk back down. Never patch a design defect in code.

## Upper-layer decision rule

When a lower layer must choose between `A` and `B`, do not guess:

1. Check the owning **Spec** (`docs/specs/`). If decided, pick it and cite the ID (for example `<- S2`).
2. Otherwise check **Principles** in recorded priority order. If decided, pick it and cite the ID (for example `<- P1`).
3. If neither decides, or the task contradicts an upper layer: **stop on the blocked work** and propose updating the upper layer. Do not invent a choice in code.

## Agent autonomy vs human approval

Principle: **agent proposes, human approves.**

- **Agent does autonomously:** read relevant principles, specs, architecture docs, and RFCs before coding; implement scoped tasks (annotating `// roadmap: RM-xx, rfc: RFC-xx` at the top of created/edited modules when a roadmap ID exists); run verify gates and fix code errors; report untraced tasks or gate errors verbatim.
- **Agent proposes only (human approves):** changing principles or specs; changing architecture or `brickie.toml` rules; adding dependencies or creating/splitting RFCs; loosening guardrails or weakening tests (deleting, ignoring, or altering expected assertions) to pass a gate.

## Decision proposals and non-blocking work

1. Raise **one decision at a time**: concise problem statement, 2–3 concrete options with short trade-offs, and one recommended option (citing `P-id` / `S-id` when applicable).
2. Stop on the blocked task or branch and never code past an unresolved decision.
3. If an async inbox (such as Plannotator Inbox) is active and strictly independent tasks exist, send the `:::question` proposal there and continue only those strictly independent tasks.
4. Once approved, record the decision by updating the owning spec or architecture doc (replacing `TBD:`), or in `docs/decisions/` if a standalone decision note is needed.

## Two gates

1. **Review gate (after Architecture, before RFC/Code):** owner reviews abstract layers first; if rejected, rethink from Principles.
2. **Verify gate (after Code):** all four must pass without loosening rules or tests:
   - `cargo fmt --all --check`
   - `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`
   - `brickie check --measure --format short` *(pre-existing `.brickie/` stale state is tracked separately; report brickie errors verbatim rather than loosening rules until reconciled)*
   - `cargo test --workspace --all-features --locked`

## Bidirectional traceability and critiques

- Every lower artifact traces up to an upper requirement (`RM-xx`, `RFC-xx`, `S-xx`, `P-xx`). Untraceable items are surplus or signal a missing upper rule; spec items without implementation steps signal a missed item.
- Design critiques must name a principle/rule and a specific brick or edge; critiques without a principle are preference only.

## Core principles (priority order)

When two principles conflict, the lower-numbered principle wins (`P1 > P2 > P3 > P4`):

- **`P1` — Stability and reliability:** Fail closed on invalid state, isolate upstream faults (failover, explicit timeouts, bounded backpressure), and never let metering, telemetry, or console hiccups block or crash live inference.
- **`P2` — Speed on the hot path:** Keep inference forwarding thin, low-latency, and streaming pass-through; avoid synchronous blocking I/O or unnecessary buffering on the request path.
- **`P3` — Centralized console, stateless DB-less edge nodes:** The console service owns durable state, auth, quotas, and UI. Edge proxy nodes serve real inference traffic with no database access, syncing config/pool state and flushing rollups asynchronously to the console.
- **`P4` — Bounded storage growth (never by request count):** Durable storage scales only with users, member tokens, and time (via fixed-window rollups, compaction, and TTL pruning), never with unbounded request count. Per-request history and optional traces stay strictly in bounded RAM.
