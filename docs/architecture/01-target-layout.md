# 01 — Target modular layout

Status: draft
Owns: target Rust workspace and brick boundaries for the proxy

Abstract: The workspace is an onion applied recursively. Pure synchronous kits own frame transforms, key selection, metering, quota, and account invariants. Feature subsystems coordinate inference and console behavior through ports. Adapter subsystems own concrete persistence, upstream, HTTP, and Clerk mechanisms. The composition root chooses adapters; each binary only boots it.

## L0 subsystem tree

```text
workspace
├─ crates/pipeline/     pure frame pipeline subsystem
│  ├─ core/            frame, action, transform, usage-observation contracts
│  ├─ frames/          sans-I/O frame reader state machines
│  └─ transforms/      ingress rewrite and egress metering transforms
├─ crates/kernel/       pure inference-control subsystem
│  ├─ keypool/         sticky upstream-key selection, cooldown, failover
│  ├─ metering/        usage normalization and append-only records
│  ├─ quota/           quota dimensions, composition, enforcement
│  └─ accounts/        member, token, team, role invariants
├─ crates/edge/         downstream inference and admin subsystem
│  ├─ api/             endpoint, handler, streaming, error contracts
│  ├─ forward/         inference forwarding lifecycle
│  ├─ admin/           machine admin operations
│  └─ http/            HTTP transport adapter
├─ crates/storage/      persistence boundary
│  ├─ contract/        account, usage, quota, upstream-key ports
│  ├─ inmem/           in-memory adapter, single-process dev/test
│  └─ sqlite/          durable SQLite adapter for the account service
├─ crates/upstream/     provider boundary
│  ├─ contract/        streaming, catalog, meter ports
│  └─ opencode-go/     first provider adapter
├─ crates/console/      operator console subsystem
│  ├─ usecases/        operations, view models, identity ports
│  ├─ web/             server-rendered htmx transport
│  └─ clerk/           Clerk identity adapter
├─ crates/internal-api/ inter-service wire contract kit
├─ crates/internal-client/ inter-service HTTP clients and console client
├─ crates/account/      account service: internal, admin, console endpoints
├─ crates/app/          composition-root library
└─ bins/
   ├─ proxy/            inference edge boot binary
   ├─ account/          account service boot binary
   └─ console/          web console boot binary
```

## Roles

| L0 brick | Role | Capability |
|---|---|---|
| `pipeline` | independent kit | turns transport frames into forwarding, rewrite, and usage actions without I/O |
| `kernel` | independent kit | decides key selection, usage meaning, quota, and membership without I/O |
| `edge` | feature | accepts downstream inference and admin requests and forwards them upstream |
| `storage` | adapter subsystem | persists accounts, usage, quota, and upstream-key records behind ports |
| `upstream` | adapter subsystem | reaches opencode-go while hiding provider transport and credentials |
| `console` | feature | serves member and admin quota, token, team, and usage pages |
| `internal-api` | independent kit | wire types for the internal service API shared by proxy, account service, and console |
| `internal-client` | adapter subsystem | HTTP clients carrying the internal API and console client contract |
| `crates/account` | feature | serves the internal service API, machine admin, and console endpoints; owns all persisted state |
| `app` | composition root | chooses adapters, wires capabilities, and exposes each runnable application |
| `bins/proxy` | binary | boots the inference edge and delegates to `app` |
| `bins/account` | binary | boots the account service and delegates to `app` |
| `bins/console` | binary | boots the console and delegates to `app` |

## Dependency rules

The normative graph, exports, links, and complexity budgets live in `brickie.toml` and the nested `crates/*/brickie.toml` files. This document explains the principles rather than copying every edge.

1. Dependencies point inward: features and adapters may use independent kits; kits never name HTTP frameworks, runtimes, sockets, or concrete adapters.
2. `pipeline` and `kernel` are synchronous pure territory. Their public decision functions take time and external facts as inputs.
3. `edge` and `console` coordinate behavior through storage, upstream, and identity ports. They do not construct concrete adapters.
4. `app` selects `storage/sqlite` for the account binary and `storage/inmem` for single-process dev/test. It also selects `upstream/opencode-go` and `console/clerk`.
5. Binaries contain process boot only. Reusable wiring never lives in `main`; each binary delegates to its `crates/app` composition root.
6. Composite exports are deliberate. In particular, storage and upstream expose both a contract and a v1 adapter because the composition root must name the adapter while features must name only the contract.
7. Peers inside `edge` and `console` do not form cycles; HTTP enters through service contracts or use-case services supplied by the composition root.

## Ownership and I/O boundaries

1. `KeyPool` is a pure mutable state machine with one runtime owner. The v1 forwarder guards it with one mutex never held across await points, as documented in `crates/edge/forward/README.md`; bounded-channel message passing remains the planned upgrade.
2. Storage traits are async ports, not permission to share mutable memory. The in-memory adapter is a single-owner handle behind one approved lock for the bootstrap path.
3. Upstream streaming is represented as ordered byte chunks. Frame decoding and metering stay outside the provider adapter.
4. Secret types redact `Debug`; plaintext downstream tokens, upstream keys, Clerk secrets, and session tokens never cross into logs or usage records.
5. SSR, htmx, Clerk, HTTP framework, TLS, clock, randomness, and process environment are details. None may appear in kernel or pipeline signatures.

## Current implementation status

1. All workspace crates compile and implement their contracts; no placeholder `todo!()` remains.
2. Contracts use native Rust `async fn` in traits where the boundary is asynchronous; pure kits stay synchronous.
3. External dependencies stay at the adapter and composition layer: axum and sycamore for HTTP/SSR, toasty for SQLite, reqwest and jsonwebtoken for HTTP and Clerk clients, tokio for runtime I/O, and serde for wire types. None enter kernel or pipeline.
4. All packages are `publish = false`; contracts are internal. The crate graph lives in `brickie.toml`.

## Open questions

- TBD: Should key-pool ownership be a distinct edge runtime actor crate when async implementation lands, or remain encapsulated inside `edge/forward`?
- TBD: Should upstream meter types and key-pool meter inputs share a vocabulary type, or is adapter mapping the correct anti-corruption boundary?
- TBD: Does the machine admin API on the account service need a separate listener or socket for network isolation?
- Resolved: axum serves HTTP and sycamore 0.9.4 renders server-only SSR templates; neither framework type enters feature contracts (see `05-console-rendering.md`).

## Deployment topology (resolved)

Three binaries exist: `bins/proxy` (routing edge only), `bins/account` (all business state and control-plane APIs), and `bins/console` (thin web client). See `04-three-service.md` and `../specs/core/06-account-service.md`. The account binary composes the durable SQLite adapter (`storage/sqlite`); in-memory single-process composition remains the dev/test path. `crates/internal-api/` owns the inter-service wire contract; `crates/internal-client/` carries the HTTP clients for proxy and console. `storage` composes into the account service rather than the proxy, `edge` serves inference only on the proxy path while `edge/admin` runs inside the account service, and each binary boots its `crates/app` composition root.
