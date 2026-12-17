# 04 — Three-service deployment

Status: draft
Owns: how the Rust implementation realizes the proxy / account-service / console separation

Abstract: The system ships as three binaries. The inference proxy is a thin routing edge with no business persistence. The account service owns all account, quota, team, usage, and key metadata behind its storage port. The console is a thin web client of the account service. The behavior contracts live in `../specs/core/06-account-service.md`; this doc owns crate and runtime composition only.

## Decision context

Operator decision: separate the two business logic domains — account+usage versus proxy. The proxy receives only the meta it needs for correct routing and returns results; the account service processes those results into usage. This refines and supersedes `03-two-binary.md`.

## Process topology

```mermaid
flowchart LR
    C[downstream clients] -->|inference| P[proxy binary]
    P -->|validate, report, sync| A[account service binary]
    B[browsers] -->|HTML| W[console binary]
    W -->|member + admin API| A
    P -->|inference| U[upstream providers]
```

1. Three binaries: `proxy`, `account`, `console`. Single-process composition with in-memory adapters remains the dev/test path — all three roles in one process.
2. The proxy process holds no storage adapter at all; its only stateful runtime objects are the key pool state machine, sticky mappings, meter cache, and in-flight report delivery tasks.
3. The account service owns the storage port exclusively; it is the single writer for every persisted record type.
4. The console holds no storage adapter either; its ports are backed by HTTP client adapters against the account service.

## Crate impact

| Change | Consequence |
|---|---|
| `crates/storage/` moves | the storage subsystem composes into the account service binary, not the proxy |
| new `crates/svc/` adapter subsystem | HTTP client and server adapters for the inter-service API: validate client, report client with bounded retry queue, pool-sync client loop |
| `crates/kernel/` splits ownership | keypool, metering extraction stay proxy-side; quota evaluation, accounts, usage aggregation move account-side |
| `crates/console/usecases` unchanged in shape | same port traits, HTTP-backed implementations — validates the ports-and-adapters investment |
| `crates/edge/` slims | admin API handlers leave the proxy edge entirely; the proxy edge keeps inference endpoints only |
| `bins/` grows | `bins/account/`, `bins/console/` alongside `bins/proxy/`; boot-only code, wiring in `crates/app/` per service composition root |

## Runtime loops in the proxy

1. **Validate**: synchronous call per inference request before upstream contact; failure rejects the request — fail closed.
2. **Report**: at stream end the forwarding pipeline spawns one fire-and-forget task per usage record, off the response path; each task retries delivery up to 3 attempts with 250 ms backoff. Current v1 has no shared queue bound; a bounded in-memory queue with a worker is planned R10 hardening.
3. **Pool sync**: a periodic task posts runtime pool status and meters, receives the authoritative key set, and reconciles the key pool state machine — add, remove, enable, disable; runtime cooldown is never overridden.

## Consequences

- Hot path gains one network hop per request in v1. Accepted for simplicity and correctness; caching replication is a deliberate TBD in the spec, not an accident.
- Quota and token changes are effectively immediate because validation is synchronous per request; key pool mutations lag one sync interval.
- Usage records survive retry but not proxy crash; the crash window is accepted in v1 and named in the spec.
- Key material distribution over pool sync makes the inter-service channel security-critical: TLS or loopback only.
- Local development keeps the single-process composition, so e2e tests need no network namespace or service orchestration.

## Realized in wave 4

1. Three binaries exist: `bins/proxy` (remote-only thin edge), `bins/account` (storage owner), `bins/console` (thin SSR client). Composition roots live in `crates/app/` as `compose_proxy.rs`, `compose_account.rs`, `compose_console.rs`; the bins are boot-only.
2. One shared HTTP transport brick: `crates/internal-client` carries the proxy-facing clients plus the typed `ConsoleClient` of `/internal/console/`; the wire parse-back mirrors the account-side translation inside the same crate.
3. The account service serves the merged `/internal/` + `/admin/` surfaces on **one** listener — the surfaces authenticate independently, so a second listener buys no isolation on loopback.
4. The proxy owns upstream meter polling in the split: `OCP_METER_POLL_INTERVAL_SECS`, default 60 seconds; snapshots feed selection directly and ride the sync report.
5. Wave 4 shipped the member dashboard, tokens, request history, login flows incl. first-sign-in provisioning, and the admin read screens (members, member detail, fleet, teams). A later wave completed admin mutations and the admin key-pool screen over the account service's `/internal/console/admin/` endpoints; the console renders every page with sycamore SSR (`05-console-rendering.md`).
6. The three-process smoke test `crates/app/tests/split_smoke.rs` boots all three real compositions on loopback and proves the loop: provision → token → remote-validated inference to a fake upstream → usage report → usage visible through the thin console.

## Durable storage realized

1. The account-service binary composes `crates/storage/sqlite` through `SqliteStorage`.
2. `OCP_ACCOUNT_DB_PATH` selects the database file; the default is `ocp-account.sqlite`. The Docker image uses `/data/account.sqlite` on volume `/data`.
3. Storage-level unique record ids make duplicate usage reports idempotent across restarts and concurrent deliveries.
4. Single-process dev/test composition keeps `storage/inmem`; the account binary is durable.
5. TBD: which retention policy should apply to persisted usage records?
6. TBD: how should schema evolution beyond the initial schema be applied?

## Open questions

- TBD: single-process dev composition — do the inter-service ports collapse to in-process calls, or does dev still run the HTTP loopback path for fidelity? (Wave 4 keeps the in-process collapse; the split smoke covers the HTTP path.)
- Resolved: durable storage adapter — the account-service binary uses SQLite; single-process dev/test keeps in-memory.
