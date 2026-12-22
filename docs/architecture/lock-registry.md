# Lock registry

Status: normative — exhaustive inventory of every lock in production code, per `.rules/architecture.md` §Ownership rule 8.

Abstract: Every lock in production (non-test) code is registered here with the state it protects, its call sites, why a scope-local lock is the correct mechanism, and why no simpler alternative fits. A lock in code without an entry, or an entry without a lock, fails review. Locks in `#[cfg(test)]` code and test doubles are out of scope: test harnesses are single-owner or trivially sequential, and `crates/upstream/opencode-go/src/mock.rs` is a test double exempted by owner decision (2026-12-19).

All locks are `parking_lot` types per `.rules/architecture.md` §Ownership rule 4: smaller, faster, non-poisoning — there is no poison state, so no poisoning failure mode exists anywhere below. Read-mostly/write-rare state uses `RwLock`; write-frequent or atomic check-and-set state uses `Mutex`.

## Entries

### 1. `KeyPool` selection state machine — `crates/edge/forward/src/service/mod.rs`

- **Lock**: one `parking_lot::Mutex<KeyPool>` (write-frequent: selection mutates per request).
- **State protected**: sticky session map, round-robin cursor, per-key status, cooldowns, meter snapshots.
- **Call sites**: `select_key`, `failover` (per inference request); `set_pool_enabled`, `add_pool_key`, `remove_pool_key`, `update_pool_meters`, `pool_status(es)`, `apply_pool_sync` (sync/meter loops).
- **Why a lock**: selection and failover are atomic check-and-set mutations on `&mut` state that must be synchronous — the forwarder's `open` path cannot tolerate a scheduling hop per key probe before first byte. All operations are CPU-only, nanosecond-scale.
- **Why nothing simpler**: a `watch` snapshot cannot perform atomic mutation. An owner actor would be correct but serializes the same operations through a bounded channel plus a dedicated task, adding a channel round-trip to the hottest path in the system (P2) for zero behavioral gain: the operations are trivially non-blocking, so there is no cross-await hazard to remove. If pool mutation ever requires async I/O, the actor upgrade documented in the crate README becomes mandatory.

### 2. Pool flags — `crates/edge/forward/src/service/mod.rs`

- **Locks**: `parking_lot::RwLock<HashSet<String>>` (`free_models`), `parking_lot::RwLock<HashSet<KeyId>>` (`traced_upstream_keys`) — read-mostly.
- **State protected**: the cached free-model set from the upstream catalog; the set of upstream keys with trace mode active.
- **Call sites**: read per inference request (`meter_policy_for_model`, `is_upstream_key_traced`); rewritten wholesale by pool-sync and meter-poll loops.
- **Why a lock**: reads are a single `contains` check; writes are rare full replacements. Both trivially non-blocking.
- **Why nothing simpler**: a `watch` snapshot is equivalent here, not simpler — same read cost, same write shape, plus receiver-clone plumbing. `RwLock` already expresses the read-heavy/write-rare split directly.

### 3. Shared upstream key material — `crates/edge/forward/src/material.rs`

- **Lock**: one `parking_lot::RwLock<HashMap<String, String>>` inside `SharedKeyMaterial` — read-mostly: snapshot per request, replace per sync round.
- **State protected**: key id → plaintext upstream secret, held RAM-only on the edge.
- **Call sites**: `replace_all` by the pool-sync loop (~every 10 s); `snapshot` per inference request through `KeyMaterialPort::secrets`.
- **Why a lock**: both operations are trivially non-blocking CPU work; the snapshot clone is required at the port boundary regardless of sharing mechanism.
- **Why nothing simpler**: `watch` would avoid lock acquisition but not the per-request clone the port contract demands, so it yields no real simplification. An actor would force every inference request through a channel hop to read secrets — worse for P2 with no safety gain, since no mutation performs I/O.

### 4. Usage report dedupe — `crates/account/src/report.rs`

- **Lock**: one `parking_lot::Mutex` over the combined dedupe state (id set plus eviction order) — atomic check-and-insert.
- **State protected**: bounded 100k-entry window of ingested usage-record ids.
- **Call sites**: `contains`/`insert` inside `POST /proxy/usage/report` handling.
- **Why a lock**: idempotent ingestion requires atomic check-and-insert; the operation is pure CPU.
- **Why nothing simpler**: an actor adds a task, a channel, and a reply round-trip per report for a microsecond set operation; `watch` cannot mutate atomically.

### 5. Live request ring buffer — `crates/account/src/ring_buffer.rs`

- **Lock**: one `parking_lot::Mutex<VecDeque<LiveRequestEntry>>` — write-frequent: one push per usage report.
- **State protected**: the 1000-entry in-memory ring buffer behind `/requests`.
- **Call sites**: `push` per usage report; `recent_all`/`recent_for_user`/`get` per console page render.
- **Why a lock**: bounded FIFO with eviction is trivially non-blocking CPU work; entries are independent clones.
- **Why nothing simpler**: same reasoning as the dedupe window — an actor solves a cross-await problem this state does not have.

### 6. Pool runtime registry — `crates/account/src/sync.rs`

- **Locks**: four `parking_lot::RwLock`s inside `RuntimeRegistry` (runtime statuses, pending meter-refresh key ids, invalid-credential latches, authoritative entries) — write-rare (one sync round per interval), read per page render.
- **State protected**: last-known proxy-reported pool state used for console rendering and recovery signalling, plus the at-most-once operator meter-refresh queue riding one sync response.
- **Call sites**: written inside `POST /proxy/pool/sync` handling (~every 10 s); read by `/admin/pool` and member drill-down renders.
- **Why a lock**: writes and reads are small map operations with no I/O inside. The latch clear/set interleavings stay inside single synchronous functions of the sync handler.
- **Why nothing simpler**: a `watch` snapshot fits the read side, but the sync handler performs interdependent multi-field mutations (latch vs authoritative vs report) that must not be observable half-applied; scoped locks keep each mutation atomic without rebuilding and republishing a combined snapshot in the middle of response construction. An actor would serialize sync handling against page renders with no behavioral benefit.

### 7. Clerk JWKS cache — `crates/console/clerk/src/jwks.rs`

- **Lock**: one `parking_lot::RwLock<CacheState>` (key set plus last-success and last-failure instants) — read-mostly: lookup per authenticated request, rewrite on rotation.
- **State protected**: cached JWKS keys, last successful fetch, and last failed fetch.
- **Call sites**: `key_for` per authenticated console request; `refetch` on unknown `kid` bounded by a 30 s cooldown after success and 5 s after failure.
- **Why a lock**: the mutation itself — replacing the key vector — is trivially non-blocking. Crucially, the network fetch completes *before* the lock is ever acquired, so no guard is held across I/O.
- **Why nothing simpler**: an actor would own the fetch and serialize single-flight naturally, but adds a task and a reply round-trip to every authenticated console request; the cooldown already bounds duplicate fetches adequately. If thundering-herd on key rotation becomes measurable, the actor upgrade is the documented next step.

### 8. Pool meter cache — `crates/console/usecases/src/pool_meters.rs`

- **Lock**: one `parking_lot::RwLock<HashMap<KeyId, CachedUsage>>` — read-mostly.
- **State protected**: latest successful upstream meter poll per key.
- **Call sites**: `insert` from the on-load meter refresh of the single-process composition; `get`/`fresh` during `/admin/pool` renders. The console service renders last-known sync state and never polls, so its cache stays empty.
- **Why a lock**: per-key inserts and lookups are trivially non-blocking.
- **Why nothing simpler**: `watch` would require rebuilding the whole map per key insert or holding a mutable sender — neither is simpler than fine-grained scoped inserts.

### 9. Usage rollup accumulator — `crates/internal-client/src/report.rs`

- **Lock**: one `parking_lot::Mutex<HashMap<RollupKey, RollupCounters>>` — write-frequent: one record per completed request.
- **State protected**: pre-aggregated 60-second rollup buckets on the proxy edge.
- **Call sites**: `record` inside the synchronous fire-and-forget `UsageSink` closure (including from `Drop` paths); `drain_batch` from `UsageRollupFlusher::flush`, driven by the app's rollup loop and its final shutdown flush. An unacknowledged batch waits in the flusher's loop-owned pending slot, outside this lock.
- **Why a lock**: `record` must be callable from synchronous, possibly non-async contexts — the usage sink runs at stream finalization where no `.await` is available. A channel `send().await` is impossible there, and `try_send` would silently drop usage data under burst load, violating metering durability expectations.
- **Why nothing simpler**: this is the one site where message passing is structurally impossible without changing the sink contract; the lock is the only correct mechanism. All operations are saturating-add CPU work.

### 10. In-memory storage adapter — `crates/storage/inmem/src/lib.rs`

- **Lock**: one `parking_lot::RwLock<State>` — read-mostly per port mix.
- **State protected**: the entire dev/test storage state (accounts, tokens, quotas, teams, usage, upstream keys, time-series).
- **Call sites**: every port method of the four storage traits.
- **Why a lock**: the adapter backs single-process dev/test composition behind async port traits; every operation is trivially non-blocking in-memory work, so no guard ever crosses an await point inside the implementation.
- **Why nothing simpler**: an owner-actor per store would mean rewriting all four port traits as command enums with oneshot plumbing — a large mechanical cost borne by a dev/test adapter whose production counterpart (SQL) is already lock-free. The exception is time-bounded: it expires if in-memory state ever grows operations that are not trivially non-blocking.

### 11. Per-key ops counters — `crates/edge/forward/src/ops.rs`

- **Lock**: one `parking_lot::Mutex<HashMap<KeyId, KeyOps>>` inside `OpsCounters` — write-frequent: a few bounded increments per request.
- **State protected**: the cumulative-since-boot per-key ops counters of `docs/specs/core/04-metering.md` (requests served, errors, failover events, latency histogram bucket counts).
- **Call sites**: `record_error`/`record_failover` in the failover loop, `record_ttft` at first-byte observation, `record_served`/`record_generation` inside the synchronous usage `finalize` fan-in (including `Drop` paths), `snapshot` per pool-sync round.
- **Why a lock**: recording must be callable from synchronous, possibly non-async contexts — stream finalization runs from `Drop` where no `.await` exists, the exact constraint of entry 9. Every operation is a bounded CPU increment; key cardinality is bounded by pool size.
- **Why nothing simpler**: a channel `send().await` is impossible in `Drop` and `try_send` would silently drop quality data under burst load; a `watch` snapshot cannot perform atomic multi-field increments. No mutation performs I/O, so no cross-await hazard exists to justify an owner actor.

### 12. Provider runtime snapshots — `crates/app/src/shared_upstream.rs`, `crates/edge/forward/src/service/mod.rs`

- **Locks**: per-provider `parking_lot::RwLock` maps for credential-bound clients and per-key usage extensions; one `RwLock<Option<BTreeSet<String>>>` for the model ids parsed from the last successful catalog, and one `RwLock<HashMap<String, Vec<PricedModel>>>` for the last-known priced-model entries per key.
- **State protected**: validated, RAM-only client assemblies, immutable usage-extension handles, the last-known model-id availability snapshot, and priced-model display entries.
- **Call sites**: `replace_clients` and `update_key_extensions` during pool sync; `client_for` and usage-fact construction during inference; `refresh_free_models` rewrites parsed model ids after I/O; alias target-availability filtering reads them per request; meter/catalog polls rewrite priced-model snapshots and pool-sync reports read them.
- **Why a lock**: sync and inference run concurrently; reads clone immutable handles and release guards before any I/O. Writes replace bounded snapshots assembled outside the lock.
- **Why nothing simpler**: immutable `Arc` alone cannot replace snapshots after configuration changes; an actor adds a request-path round trip, while `watch` requires equivalent snapshot plumbing without simplifying these synchronous lookups.

### 13. Shared model-alias table — `crates/edge/forward/src/aliases.rs`

- **Lock**: one `parking_lot::RwLock<BTreeMap<String, AliasDefinition>>` inside `SharedAliases` — read-mostly: one lookup per request, wholesale replacement per sync round.
- **State protected**: the installed alias namespace the provider router uses for strict client model admission.
- **Call sites**: `replace_all` from the pool-sync loop (every sync interval); `replace_definitions` from boot seeding and single-process console alias mutations; `get` per inference request during strict alias resolution; `definitions` per downstream catalog render.
- **Why a lock**: lookups clone one immutable definition and replacement swaps the whole map; both are trivially non-blocking CPU work with no I/O inside.
- **Why nothing simpler**: `watch` offers the same snapshot semantics with no simpler read path, while an actor would add a channel round-trip to the routing hot path (P2) without removing a cross-await hazard — no mutation performs I/O.

## Review checklist

When a PR touches any entry's file:

1. Guards still acquire and release inside single synchronous functions — no `.await`, no I/O, no escape.
2. The entry text still matches reality; update both in the same commit.
3. New lock? It has no place in the diff without a new entry here.
