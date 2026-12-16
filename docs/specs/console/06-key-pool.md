# 06 — Key pool console

Admin-only visibility and management of the upstream key pool, per `core/02-key-pool.md`.

## Page: `/admin/pool`

1. Layout L3 table-page. KPI row: active count, cooldown count, disabled count, sticky session count.
2. One row per upstream key: masked key (`oc_sk_` first four plus last four, ellipsis between), added date, state pill, sticky count, three quota-tier meters (rolling 5h, weekly, monthly) with percent and reset hint, actions.
3. State pills: `active`; `cooldown` with remaining time; `disabled` with reason (manual or invalid credential). An active key whose rolling or monthly meter is rate-limited carries a secondary `rate-limited skip` pill.
4. Meters come from the latest successful upstream `/v1/usage` poll per key; missing meters render as `—`, never as zero. A successful poll also feeds the runtime key pool's quota awareness (`core/02-key-pool.md` rule 2): the same snapshot that renders is pushed into selection, so a rate-limited key is skipped for new sessions within the same page load. A failed poll never clears meters already in the pool — they age out through the 600-second staleness rule.
5. Meter refresh is on page load with a 60-second per-key cache — never one upstream call per row per view without bound. Polls run with bounded concurrency (4 at a time); the upstream adapter enforces the meter-endpoint timeout.
6. Cooldown countdowns are render-time values; the page refreshes via htmx polling every 30 seconds on the live region, plus an immediate refresh after mutations, rather than per-second live updates. Mutation responses carry the re-rendered live fragment directly (server-side truth, retargeted onto `#pool-live` with an out-of-band modal close) — never a bare client event whose dispatch depends on the swapping element surviving the swap.

## Actions

1. `Add key`: modal with a plaintext input; the key is validated for shape, stored, enters the pool active, and is never shown again. Adding requires a runtime pool mutation — not only storage. Duplicate key material conflicts with 409: secret uniqueness is enforced atomically inside the storage write (single storage owner), identically in the console and the machine admin API, because list-then-write pre-checks are race-prone by construction.
2. `disable` / `enable`: immediate effect on selection (no restart), with a confirmation on disable. Persistence is written first, then the change propagates to the live pool; a propagation failure (e.g. `UnknownKey` after storage/runtime divergence) surfaces as an error rather than pretending the invariant holds. On boot the runtime pool seeds from every stored key — not only config keys — and stored-disabled keys seed disabled, so operator enablement and runtime-added keys survive restarts whenever the storage backend does.
3. Members never see pool details; the page and its mutations are admin-guarded like every `/admin` route.

## Invariants

- Key material never appears in any rendered page, response, or log; only the masked form.
- A disabled key receives no new selections within one page refresh cycle.
- Meter unavailability never blocks pool management actions.

## Open questions

- `TBD:` key detail drawer (meter history, recent requests per key) — deferred from v1.
