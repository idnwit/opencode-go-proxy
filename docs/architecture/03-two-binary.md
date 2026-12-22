# 03 — Two-service deployment

Status: draft
Owns: how the Rust implementation realizes the proxy / console-service separation

Abstract: The system ships as two binaries. The inference proxy is a thin routing edge with no business persistence. The console service combines the server-rendered htmx web UI, the account core, and durable SQL storage. It serves the htmx UI routes, including `/admin/*`, and the proxy-facing `/proxy/*` API. The behavior contracts live in `../specs/core/06-account-service.md`; this doc owns crate and runtime composition only.

## Decision context

Operator decision: merge the account service into the console service to minimize moving parts. The console UI calls account core use cases directly in process; no internal console REST API or trusted member header exists. The proxy-facing service API moves to `/proxy/*`; the machine admin API is removed. This supersedes `04-three-service.md`.

## Process topology

```mermaid
flowchart LR
    C[downstream clients] -->|inference| P[proxy binary]
    P -->|/proxy validate, report, sync| W[console service binary]
    B[browsers] -->|htmx UI and /admin/*| W
    W --> D[(SQLite / PostgreSQL / MySQL)]
    P -->|inference and meters| U[upstream providers]
```

1. Two binaries: `proxy` and `console`. Single-process composition with in-memory adapters remains the dev/test path — both roles in one process.
2. The proxy process holds no storage adapter at all; its only stateful runtime objects are the key pool state machine, sticky mappings, meter cache, alias table, ops counters, usage rollup accumulator, and in-flight report delivery tasks.
3. The console service owns the storage port exclusively; it is the single writer for every persisted record type. Its account core and web UI share one process.
4. Console UI handlers call console use cases in process; the composition root builds them over the account core's storage, live requests, and pool registry; no HTTP client or internal service token sits between them.

## Crate impact

| Change | Consequence |
|---|---|
| `bins/account/` removed | `crates/app/` exposes proxy and console-service compositions; `bins/console` boots UI plus account core plus SQL storage |
| `crates/account/` becomes the account core | owns validation, usage ingestion, the pool runtime registry, and `/proxy/*` handlers; no `/internal/console/` or machine admin surface |
| machine admin edge crate removed | `crates/edge/` serves inference only; all admin actions live in htmx `/admin/*` routes |
| `crates/internal-api/` + `crates/edge/client/` | carry only the proxy-facing `/proxy/*` wire types and HTTP clients |
| `crates/console/` | serves member and admin htmx routes, including `/admin/*`; calls account core in process |
| `crates/storage/` | composes into the console-service binary, not the proxy |

## Runtime loops in the proxy

1. **Validate**: synchronous call per inference request before upstream contact; failure rejects the request — fail closed.
2. **Report**: at stream end the forwarding pipeline spawns one fire-and-forget task per usage record, off the response path; each task retries delivery up to 3 attempts with 250 ms backoff. Current v1 has no shared queue bound; a bounded in-memory queue with a worker is planned hardening with no roadmap item yet (`TBD: roadmap ID`). Durable stats travel separately as periodic rollup batches over `POST /proxy/usage/rollup`; an unacknowledged batch is resent under its original batch id, so the console never counts it twice. SIGTERM or ctrl-c drains connections for at most 5 s, then flushes for at most 3 s.
3. **Pool sync**: a periodic task posts runtime pool status and meters, receives the authoritative key set, and reconciles the key pool state machine — add, remove, enable, disable; runtime cooldown is never overridden.

## Consequences

- Hot path gains one network hop per request in v1. Accepted for simplicity and correctness; caching replication is a deliberate TBD in the spec, not an accident.
- Quota and token changes are effectively immediate because validation is synchronous per request; key pool mutations lag one sync interval.
- Usage records survive retry but not proxy crash; the crash window is accepted in v1 and named in the spec.
- Key material distribution over `/proxy/pool/sync` makes the service channel security-critical: deployments must protect it (TLS termination, private network); the binaries accept any structurally valid base URL. The console UI never renders key material.
- Local development keeps the single-process composition; two processes reduce deployment surface compared with the three-service split.

## Realized composition

1. Two binaries exist: `bins/proxy` (remote-only thin edge) and `bins/console` (combined console service). Composition roots live in `crates/app/` as `compose_proxy.rs` and `compose_console.rs`; the bins are boot-only.
2. One shared HTTP transport brick: `crates/edge/client` carries only the proxy-facing `/proxy/*` clients. The wire parse-back mirrors the console-service translation inside the same crate.
3. The console service serves htmx UI routes (member pages plus `/admin/*`) and `/proxy/*` on one listener. UI routes authenticate with a verified session or dev auth; `/proxy/*` authenticates with the proxy service token.
4. The proxy owns upstream meter polling: `OCP_METER_POLL_INTERVAL_SECS`, default 60 seconds; snapshots feed selection directly and ride the sync report.
5. The console service renders every page with sycamore SSR (`05-console-rendering.md`). A two-process smoke test boots both real compositions on loopback and proves the loop: provision → token → remote-validated inference to a fake upstream → usage report → usage visible through the console.

## Durable storage realized

1. The console-service binary composes `crates/storage/sql` through `SqlStorage` (supporting SQLite, PostgreSQL, and MySQL via Toasty).
2. `OCP_DATABASE_URL` selects the database URI (`sqlite:`, `postgres://`, `postgresql://`, `mysql://`); the default is `sqlite:ocp-account.sqlite` (`OCP_ACCOUNT_DB_PATH` remains a backward-compatible SQLite file fallback). The Docker image uses `sqlite:///data/account.sqlite` on volume `/data`.
3. Usage reports feed only the in-memory ring buffer, deduplicated by record id in bounded RAM; dedupe does not survive a console restart. Durable usage is rollup rows, idempotent by batch id.
4. Single-process dev/test composition keeps `storage/inmem`; the console service is durable.
5. TBD: which retention policy should apply to persisted usage rollups?
6. TBD: how should schema evolution beyond the initial schema be applied?

## Open questions

- Resolved: single-process dev composition collapses the inter-service ports to in-process calls; the two-process smoke covers the HTTP path.
- Resolved: durable storage adapter — the console-service binary uses `storage/sql`; single-process dev/test keeps in-memory.
