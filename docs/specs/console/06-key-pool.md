# 06 — Key pool console

Admin-only visibility and management of the upstream key pool, per `core/02-key-pool.md`.

## Page: `/admin/pool`

1. Layout L3 table-page. KPI row: active count, cooldown count, disabled count, sticky session count.
2. One row per upstream key: masked key (`oc_sk_` first four plus last four, ellipsis between), added date, state pill, sticky count, three quota-tier meters (rolling 5h, weekly, monthly) with percent and reset hint, actions.
3. State pills: `active`; `cooldown` with remaining time; `disabled` with reason (manual or invalid credential). An active key whose rolling or monthly meter is rate-limited carries a secondary `rate-limited skip` pill.
4. Meters come from the account service, which aggregates the proxy's pool sync reports (`core/06-account-service.md`); the console never holds key material and never polls upstream. Missing meters render as `—`, never as zero. Rendered meters may lag one sync interval; a failed proxy poll never clears meters already held — they age out through the 600-second staleness rule.
5. Meter freshness is bounded by the proxy's own poll cadence plus the sync interval; page loads add no upstream traffic at all.
6. Cooldown countdowns are render-time values; the page refreshes via htmx polling every 30 seconds on the live region, plus an immediate refresh after mutations, rather than per-second live updates. Mutation responses carry the re-rendered live fragment directly (server-side truth, retargeted onto `#pool-live` with an out-of-band modal close) — never a bare client event whose dispatch depends on the swapping element surviving the swap.

## Actions

1. `Add key`: modal with a plaintext input; the key is validated for shape, stored in the account service, and never shown again. It enters the proxy's runtime pool through the next pool sync. Duplicate key material conflicts with 409: secret uniqueness is enforced atomically inside the storage write, identically in the console and the machine admin API, because list-then-write pre-checks are race-prone by construction.
2. `disable` / `enable`: persisted in the account service at once, propagated to the proxy's live pool within one sync interval, with a confirmation on disable. On boot the runtime pool seeds from the first successful sync, and stored-disabled keys seed disabled, so operator enablement survives restarts whenever the account service storage backend does.
3. Members never see pool details; the page and its mutations are admin-guarded like every `/admin` route.

## Invariants

- Key material never appears in any rendered page, response, or log; only the masked form.
- A disabled key receives no new selections within one pool sync interval.
- Meter unavailability never blocks pool management actions.

## Open questions

- `TBD:` key detail drawer (meter history, recent requests per key) — deferred from v1.
