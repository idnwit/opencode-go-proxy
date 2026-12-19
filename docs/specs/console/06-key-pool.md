# 06 — Key pool console

Admin-only visibility and management of the upstream key pool, per `core/02-key-pool.md`.

## Page: `/admin/pool`

1. Layout L3 table-page. KPI row: active count, cooldown count, disabled count, sticky session count.
2. One row per upstream key: masked key (`oc_sk_` first four plus last four, ellipsis between), added date, state pill, sticky count, three quota-tier meters (rolling 5h, weekly, monthly) with percent and reset hint, free-models toggle, actions.
3. State pills: `active`; `cooldown` with remaining time; `disabled` with reason (manual or invalid credential). An active key whose rolling or monthly meter is rate-limited carries a secondary `rate-limited` pill.
4. Meters come from the account core's last-known pool runtime registry, populated from the proxy's pool sync reports (`core/06-account-service.md`); the page never holds or renders key material and never polls upstream. Missing meters render as `—`, never as zero. Rendered meters may lag one sync interval; a failed proxy poll never clears meters already held — they age out through the 600-second staleness rule.
5. Meter freshness is bounded by the proxy's own poll cadence plus the sync interval; page loads add no upstream traffic at all.
6. Cooldown countdowns are render-time values; the page refreshes via htmx polling every 30 seconds on the live region, plus an immediate refresh after mutations, rather than per-second live updates. Mutation responses carry the re-rendered live fragment directly (server-side truth, retargeted onto `#pool-live` with an out-of-band modal close) — never a bare client event whose dispatch depends on the swapping element surviving the swap.

## Actions

1. `Add key`: modal with a plaintext input; the key is validated for shape, stored in the console service, and never shown again. It enters the proxy's runtime pool through the next pool sync. Duplicate key material conflicts with 409: secret uniqueness is enforced atomically inside the storage write, because list-then-write pre-checks are race-prone by construction.
2. `disable` / `enable` and `free-models` toggle: persisted in the console service at once, propagated to the proxy's live pool within one sync interval, with a confirmation on disable. On boot the runtime pool seeds from the first successful sync, and stored-disabled keys seed disabled, so operator enablement and free-models settings survive restarts whenever the console service storage backend does.
3. `delete`: persisted in the console service at once with a confirmation; removes the key from storage and propagates removal to the proxy's live pool within one sync interval (sticky sessions rebind on their next request).
4. Members never see pool details; the page and its mutations are admin-guarded htmx routes like every `/admin/*` route.

## Invariants

- Key material never appears in any rendered page, response, or log; only the masked form.
- A disabled key receives no new selections within one pool sync interval.
- Meter unavailability never blocks pool management actions.

## Open questions

- ~~TBD: key detail~~ — resolved: the per-key usage screen is specified in `04-usage-views.md` (unified usage screen anatomy), including the quality panel fed by ops counters.
