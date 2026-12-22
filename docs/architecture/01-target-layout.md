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
│  ├─ transforms/      provider-neutral reusable transform primitives
│  └─ translate/       Responses/Messages to Chat Completions translation (canonical IR is Phase B, `07-provider-plugging.md`)
├─ crates/kernel/       pure inference-control subsystem
│  ├─ keypool/         sticky upstream-key selection, cooldown, failover
│  ├─ metering/        usage normalization and append-only records
│  ├─ quota/           quota dimensions, composition, enforcement
│  └─ accounts/        member, token, team, role invariants
├─ crates/metrics-engine/ pure time-series merge, ladder, compaction, and query math
├─ crates/edge/         downstream inference subsystem
│  ├─ api/             endpoint, handler, streaming, error contracts
│  ├─ forward/         inference forwarding lifecycle
│  └─ http/            HTTP transport adapter
├─ crates/storage/      persistence boundary
│  ├─ contract/        account, usage, quota, upstream-key, alias, time-series ports
│  ├─ inmem/           in-memory adapter, single-process dev/test
│  └─ sql/             durable SQLite/PostgreSQL/MySQL adapter for the console service
├─ crates/upstream/     provider boundary
│  ├─ contract/        streaming, catalog, meter ports
│  ├─ opencode-go/     first provider adapter — reference implementation of `07-provider-plugging.md`
│  ├─ deepseek/        DeepSeek adapter with price-list cost completion
│  ├─ local-openai/    local OpenAI-compatible adapter with protocol translation
│  ├─ <provider>/      one crate per additional provider; horizontal growth
│  └─ mocks/           one reusable mock server crate per provider — in-process
│                      for cargo e2e tests, standalone binary for dev containers
├─ crates/console/      console UI subsystem
│  ├─ usecases/        operations, view models, identity ports
│  ├─ web/             server-rendered htmx transport, including /admin/*
│  └─ clerk/           Clerk identity adapter
├─ crates/internal-api/ proxy-facing wire contract kit
├─ crates/internal-client/ proxy-facing HTTP clients
├─ crates/account/      account core: business state, sync registry, /proxy API
├─ crates/app/          composition-root library
└─ bins/
   ├─ proxy/            inference edge boot binary
   └─ console/          combined console service boot binary
```

## Roles

| L0 brick | Role | Capability |
|---|---|---|
| `pipeline` | independent kit | turns transport frames into forwarding, rewrite, and usage actions without I/O |
| `kernel` | independent kit | decides key selection, usage meaning, quota, and membership without I/O |
| `metrics-engine` | independent kit | owns time-series merge, resolution, compaction, and query math without I/O |
| `edge` | feature | accepts downstream inference requests and forwards them upstream |
| `storage` | adapter subsystem | persists accounts, usage, quota, upstream-key, model-alias, and time-series records behind ports |
| `upstream` | adapter subsystem | reaches upstream providers while hiding provider transport and credentials |
| `console` | feature | serves member and admin htmx pages, including `/admin/*` |
| `internal-api` | independent kit | wire types for the `/proxy/*` service API between proxy and console service |
| `internal-client` | adapter subsystem | HTTP clients carrying the `/proxy/*` contract |
| `crates/account` | feature | account core for members, tokens, quotas, teams, usage, key metadata, and pool runtime registry; owns `/proxy/*` handlers |
| `app` | composition root | chooses adapters, wires capabilities, and exposes the proxy and console-service applications |
| `bins/proxy` | binary | boots the inference edge and delegates to `app` |
| `bins/console` | binary | boots the console service and delegates to `app` |

## Dependency rules

The normative graph, exports, links, and complexity budgets live in `brickie.toml` and the nested `crates/*/brickie.toml` files. This document explains the principles rather than copying every edge.

1. Dependencies point inward: features and adapters may use independent kits; kits never name HTTP frameworks, runtimes, sockets, or concrete adapters.
2. `pipeline` and `kernel` are synchronous pure territory. Their public decision functions take time and external facts as inputs.
3. `edge` coordinates behavior through storage, upstream, and identity ports. `console` calls account core use cases in process. Neither constructs concrete adapters.
4. `app` selects `storage/sql` for the console-service binary and `storage/inmem` for single-process dev/test. It also selects `console/clerk` and owns the static provider registry (`07-provider-plugging.md`): one factory per `upstream/<provider>` crate, keyed by provider id.
5. Binaries contain process boot only. Reusable wiring never lives in `main`; each binary delegates to its `crates/app` composition root.
6. Composite exports are deliberate. In particular, storage and upstream expose both a contract and their adapters because the composition root must name the adapter while features must name only the contract.
7. Peers inside `edge` and `console` do not form cycles; HTTP enters through service contracts or in-process use-case services supplied by the composition root.

## Ownership and I/O boundaries

1. `KeyPool` is a pure mutable state machine with one runtime owner. The forwarder guards it with one `parking_lot::Mutex` used scope-locally: every guard acquires and releases inside a single synchronous function, never across an await point or I/O — the compliant use per `.rules/architecture.md` §Ownership.
2. Storage traits are async ports, not permission to share mutable memory. The in-memory adapter uses one scope-local `RwLock`; every port method is trivially non-blocking, so no guard ever crosses an await point.
3. Upstream streaming is represented as ordered byte chunks. Frame decoding and metering stay outside the provider adapter.
4. Secret types redact `Debug`; plaintext downstream tokens, upstream keys, Clerk secrets, and session tokens never cross into logs or usage records. Upstream key material is stored in the console service's database and sent to the proxy only over `/proxy/pool/sync`; the console UI never renders it.
5. SSR, htmx, Clerk, HTTP framework, TLS, clock, randomness, and process environment are details. None may appear in kernel or pipeline signatures.

## Implementation status

1. Two binaries exist (`bins/proxy`, `bins/console`); the console service composes account core, durable SQL storage, and console web.
2. Contracts use native Rust `async fn` in traits where the boundary is asynchronous; pure kits stay synchronous.
3. External dependencies stay at the adapter and composition layer: axum and sycamore for HTTP/SSR, toasty for SQL storage, reqwest and jsonwebtoken for HTTP and Clerk clients, tokio for runtime I/O, and serde for wire types. None enter kernel or pipeline.
4. All packages are `publish = false`; contracts are internal. The crate graph lives in `brickie.toml`.

## Open questions

- Resolved: key-pool ownership stays inside `edge/forward` behind one scope-local lock (`lock-registry.md` entry 1).
- TBD: Should upstream meter types and key-pool meter inputs share a vocabulary type, or is adapter mapping the correct anti-corruption boundary?
- Resolved: axum serves HTTP and sycamore 0.9.4 renders server-only SSR templates; neither framework type enters feature contracts (see `05-console-rendering.md`).

## Deployment topology (resolved)

Two binaries exist: `bins/proxy` (routing edge only) and `bins/console` (console web UI plus account core plus durable storage plus the `/proxy/*` service API). See `03-two-binary.md` and `../specs/core/06-account-service.md`. The console binary composes the durable SQL adapter (`storage/sql`); in-memory single-process composition remains the dev/test path. `crates/internal-api/` owns the `/proxy/` wire contract; `crates/internal-client/` carries the proxy HTTP clients only. `storage` composes into the console service rather than the proxy, `edge` serves inference only, the machine admin edge crate is removed, and each binary boots its `crates/app` composition root.
