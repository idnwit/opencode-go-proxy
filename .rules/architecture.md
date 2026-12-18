# Architecture rules

Module layering, forbidden edges, ownership, and size budgets. `BRICKIE.md` owns the zoomable-map philosophy. This file owns proxy-specific application of that philosophy.

## Prime directive

**Simple contracts, bounded complexity.** Encapsulate each hard problem inside one bounded domain behind the smallest honest contract. Complexity may move inward or downward into an implementation box, never outward or upward into callers, shared contracts, or neighbouring boxes.

## Capability tree

1. Domain roots expose **what** the system can do, not **how** it is implemented.
2. Capability contracts live at the visible root of their domain.
3. Implementations live below provider- or mechanism-specific leaves.
4. Leaf names name concrete mechanisms: `provider-opencode-go`, `http-ingress`, `config-file`.
5. The folder tree is the architecture tree.
6. Composition roots choose implementation leaves. Contracts do not change when production and tests choose different leaves.

Target proxy shape:

```text
crates/
├─ downstream-api/       neutral inference types
├─ proxy-core/           routing, normalization, cancellation, buffering
├─ provider-contract/    adapter interface and capability taxonomy
├─ provider-opencode-go/ opencode-go wire translation
├─ http-ingress/         HTTP transport adapter
└─ config/               configuration schema and validation
bins/
└─ opencode-go-proxy/    thin composition root
```

Create crates lazily. Do not create empty architecture.

## Leaf crate shape

Leaf crates follow [BRICKIE.md](../BRICKIE.md) › Leaf crate shape. Crate roots are indexes, modules are private by default, one file carries one responsibility, and the README owns design plus entry-point usage. Contract READMEs include minimal compiling mock implementations of central traits once real traits exist.

## Dependencies

1. Dependencies point from mechanism toward contract or independent library:

   ```text
   impl ──▶ contract/lib
   contract ─╴not──▶ impl
   lib ─╴not──▶ proxy domain
   ```

2. No cycles at any zoom level.
3. Trust boundaries are missing edges. If a crate must not see credentials or provider wire types, it has no dependency path to them.
4. Contract crates contain semantics, types, traits, and errors only. They do not depend on HTTP frameworks, runtimes, sockets, or provider SDKs.
5. `proxy-core` must not depend on `provider-opencode-go` or any other concrete provider.
6. Provider adapters must not depend on `http-ingress`.
7. Add a trait only at a real I/O, ownership, or protocol boundary. No god-traits and no pass-through wrappers.
8. A shared crate needs more than one real user. Never create dumping-ground crates named `common`, `core-utils`, or `utils`.
9. Create crates lazily: a crate appears when its first real code lands.

## I/O and composition

1. Concrete I/O lives in adapters and binaries: HTTP servers, provider clients, filesystems, clocks, environment variables.
2. Core logic receives time, randomness, and I/O results through explicit inputs where practical.
3. Adapters are thin: translate transport events into core inputs; perform core outputs.
4. Binaries are thin composition roots: configuration, wiring, and lifecycle only.
5. Features are additive. `--all-features` must build.
6. Name implementations after their mechanism: `provider-opencode-go`, not `provider-impl`.

## Ownership: no locks

1. Every piece of mutable state has exactly one owner: one task or thread that reaches it through `&mut`.
2. Others reach state only by message: a bounded channel to the owner, a `oneshot` for the reply.
3. Forbidden in project code unless explicitly approved: `std::sync::{Mutex, RwLock, Condvar, Barrier}`, `tokio::sync::{Mutex, RwLock}`, `RefCell`, `UnsafeCell`, lock-free shared mutable maps, and unbounded channels.
4. Allowed channels: bounded `tokio::sync::mpsc`, `oneshot`, `watch`, and `broadcast` when the semantics fit.
5. `Arc<T>` is allowed only for immutable `T`.
6. Dependencies may lock internally. Wrap them behind narrow interfaces when they cross our ownership boundaries.

## Budgets

| Budget | Limit | Enforced by |
|---|---|---|
| Function | ≤ 60 lines | review; clippy when configured |
| File | ≤ 400 production lines, tests excluded | review |
| Cognitive complexity | ≤ 15 | review; brickie when configured |
| Spec file | ≤ 120 lines | `.rules/spec-organization.md` |

A module that outgrows its responsibility splits by capability or mechanism rather than raising budgets silently.

## Brickie

Design philosophy: [BRICKIE.md](../BRICKIE.md).

- Use brickie when the workspace becomes a multi-crate graph.
- Default growth is horizontal: adding a feature adds a sibling module or adapter without changing the core; needing core edits signals an architectural or principle gap.
- Gate command: `brickie check --measure --format short`. Never loosen `brickie.toml` rules or guardrails to pass a check — report the error code and propose a fix.
- A topology change needs a design note and owner approval before code.
- Implement bottom-up: contracts, core engines, adapters, binary.
- Do not hand-edit an established brickie graph outside the documented workflow.

TBD: brickie version and CI gate for this repo; reconcile pre-existing stale `.brickie/` entries.
