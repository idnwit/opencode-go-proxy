# 06 — Key pool console

Admin-only visibility and management of the upstream key pool, per `core/02-key-pool.md`.

## Page: `/admin/pool`

1. Layout L3 table-page. KPI row: active count, cooldown count, disabled count, sticky session count.
2. One row per upstream key: masked key (`oc_sk_` prefix plus last four), added date, state pill, sticky count, three quota-tier meters (rolling 5h, weekly, monthly) with percent and reset hint, actions.
3. State pills: `active`; `cooldown` with remaining time; `disabled` with reason (manual or invalid credential). An active key whose rolling or monthly meter is rate-limited carries a secondary `rate-limited skip` pill.
4. Meters come from the latest successful upstream `/v1/usage` poll per key; missing meters render as `—`, never as zero.
5. Meter refresh is on page load with a 60-second per-key cache — never one upstream call per row per view without bound. Polls run with bounded concurrency (4 at a time); the upstream adapter enforces the meter-endpoint timeout.
6. Cooldown countdowns are render-time values; the page refreshes via htmx polling every 30 seconds on the live region, plus an immediate refresh event after mutations, rather than per-second live updates.

## Actions

1. `Add key`: modal with a plaintext input; the key is validated for shape, stored, enters the pool active, and is never shown again. Adding requires a runtime pool mutation — not only storage.
2. `disable` / `enable`: immediate effect on selection (no restart), with a confirmation on disable.
3. Members never see pool details; the page and its mutations are admin-guarded like every `/admin` route.

## Invariants

- Key material never appears in any rendered page, response, or log; only the masked form.
- A disabled key receives no new selections within one page refresh cycle.
- Meter unavailability never blocks pool management actions.

## Open questions

- `TBD:` key detail drawer (meter history, recent requests per key) — deferred from v1.
