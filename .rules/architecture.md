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

## Ownership: scope-local locks

1. Every piece of mutable state has exactly one owner: one task or thread that reaches it through `&mut`, or one scope-local lock.
2. A scope-local lock is used in exactly one way: the guard is acquired and released inside a single synchronous function body. Since the guard must drop when the function returns, it inherently may never:
   - be held across an `.await` point,
   - be held across I/O or network calls,
   - escape the function: no returning guards, no storing guards in structs or collections, no passing guards to other functions. Guard-returning helpers are forbidden; expose closure-scoped access (`with_x(|x| ...)`) instead.
3. Scope-local locks suit trivially non-blocking state — in-memory data structures, small caches. When the owner must perform async I/O inside a mutation, use message passing instead.
4. Lock implementation: `parking_lot` types only — never `std::sync::{Mutex, RwLock}`. `parking_lot` is smaller, faster, and non-poisoning, so no poison-handling noise. Choose the type by access pattern: read-mostly/write-rare state uses `RwLock`; write-frequent or atomic check-and-set state uses `Mutex`. `parking_lot::{Condvar, ReentrantMutex}` are forbidden.
5. Forbidden in production (non-test) code: `std::sync::{Mutex, RwLock, Condvar, Barrier}`, `tokio::sync::{Mutex, RwLock}` (their purpose is cross-await holding), `RefCell`, `UnsafeCell` in shared state, lock-free shared mutable maps, and unbounded channels.
6. Allowed sharing: scope-local `parking_lot::{Mutex, RwLock}` per rule 2, and bounded `tokio::sync::mpsc`, `oneshot`, `watch`, and `broadcast` channels when the semantics fit.
7. `Arc<T>` is allowed only for immutable `T`, or for `T` shared solely through scope-local locks per rule 2.
8. Dependencies may lock internally. Wrap them behind narrow interfaces when they cross our ownership boundaries.
9. Every lock in production code must be registered in `docs/architecture/lock-registry.md` in the same commit that introduces it. Each entry records: the state protected, the call sites, why a lock is the correct mechanism, and why no simpler alternative (single owner, message passing, `watch` snapshot, immutable `Arc`) fits. An entry removed from the registry means the lock is removed too — the registry is exhaustive, never aspirational.
10. Enforcement: clippy `await_holding_lock` and `await_holding_invalid_type` (configured for `parking_lot` guard types) in workspace lints, plus review for guard escape and cross-I/O holding (no lint covers those). Review also checks the registry stays exhaustive: any lock in code without an entry, or any entry without a lock, fails review.

## Budgets

| Budget | Limit | Enforced by |
|---|---|---|
| Function | ≤ 60 lines | review; clippy when configured |
| File | target ≤ 300 production lines, hard ceiling 500, tests excluded | review |
| Cognitive complexity | ≤ 15 | review; brickie when configured |
| Spec file | ≤ 120 lines | `.rules/spec-organization.md` |

A module that outgrows its responsibility splits by capability or mechanism rather than raising budgets silently.

## Splitting a large file

Split by layer first, then by concept. This applies to every crate; a layer that does not exist in a crate is skipped.

| Layer | Holds | Never holds | Console example |
|---|---|---|---|
| UI kit | Reusable components that turn typed props into markup | Parsing, I/O, routing | `components/trace_chat.rs` |
| Logic | Protocol, provider, codec, and reconciliation rules as pure functions | I/O, markup | `trace_messages/`, `admin_teams/quota_format.rs` |
| Wiring | Pages, routes, `impl` of ports, transactions; calls the other two | Rules another layer could own | `pages/requests/trace_dialog.rs` |

1. Wiring may use logic and the UI kit; the UI kit may use only view types from logic; logic uses neither.
2. Provider-specific logic stays in `crates/upstream/<provider>`.
3. Contract and wire-type crates have no layers, so they split by concept.
4. A split is a pure move: behavior, public paths, and tests stay unchanged.

## Brickie

Design philosophy: [BRICKIE.md](../BRICKIE.md).

- Use brickie when the workspace becomes a multi-crate graph.
- Default growth is horizontal: adding a feature adds a sibling module or adapter without changing the core; needing core edits signals an architectural or principle gap.
- Gate command: `brickie check --measure --format short`. Never loosen `brickie.toml` rules or guardrails to pass a check — report the error code and propose a fix.
- A topology change needs a design note and owner approval before code.
- Implement bottom-up: contracts, core engines, adapters, binary.
- Do not hand-edit an established brickie graph outside the documented workflow.

TBD: brickie version and CI gate for this repo; reconcile pre-existing stale `.brickie/` entries.
