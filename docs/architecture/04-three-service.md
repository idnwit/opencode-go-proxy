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
2. The proxy process holds no storage adapter at all; its only stateful runtime objects are the key pool state machine, sticky mappings, meter cache, and the report retry queue.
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
2. **Report**: at stream end the forwarding pipeline emits the usage record into a bounded in-memory queue; a worker retries delivery with backoff, off the response path.
3. **Pool sync**: a periodic task posts runtime pool status and meters, receives the authoritative key set, and reconciles the key pool state machine — add, remove, enable, disable; runtime cooldown is never overridden.

## Consequences

- Hot path gains one network hop per request in v1. Accepted for simplicity and correctness; caching replication is a deliberate TBD in the spec, not an accident.
- Quota and token changes are effectively immediate because validation is synchronous per request; key pool mutations lag one sync interval.
- Usage records survive retry but not proxy crash; the crash window is accepted in v1 and named in the spec.
- Key material distribution over pool sync makes the inter-service channel security-critical: TLS or loopback only.
- Local development keeps the single-process composition, so e2e tests need no network namespace or service orchestration.

## Open questions

- TBD: does `crates/svc/` expose one shared HTTP transport brick or per-endpoint clients?
- TBD: does the account service binary embed the member/admin HTTP surfaces in one listener or two?
- TBD: single-process dev composition — do the inter-service ports collapse to in-process calls, or does dev still run the HTTP loopback path for fidelity?
