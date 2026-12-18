# 04 — Usage visibility

Status: draft
Owns: what usage data members and admins can see, and at what granularity

Abstract: Members see their own usage dashboard and request history. Admins see fleet-wide aggregates and every member's usage. All data comes from metering usage records. Dollar values are estimates. Prompt content is never visible anywhere.

## Member dashboard

1. Quota progress: usage against the sum of quota sources for the current month, with reset date. Cost is the primary dimension when present, with token progress shown alongside; a breakdown lists each source (private, each team) with its formatted allocation dimensions. Zero-source members see a blocked state naming missing quota sources, distinct from an exhausted finite quota.
2. Headline stats for the selected period: requests, tokens in/out, estimated cost.
3. Usage over time: requests per day for the selected period, stacked by model.
4. Breakdown table: per model — requests, tokens in/out, estimated cost.
5. Period selector: `24h`, `7d`, `30d`, month-to-date; default month-to-date.
6. The selected period persists in the URL so views are shareable and bookmarkable.

## Member request history

| Column | Source |
|---|---|
| timestamp | record `timestamp` |
| status | completed / incomplete / failed |
| model | record `model` |
| protocol | record `protocol` |
| tokens in/out | record token fields |
| est. cost | record `cost` |
| latency | record `latency_ms` |
| token name | joining downstream key id to its name |

1. Rows are individual usage records, newest first.
2. Filters: model, status, token, date range; filter state persists in the URL. The filter bar labels its date inputs, omits empty parameters from pushed URLs, offers a clear-filters action, and distinguishes "no requests yet" from "no matches for these filters". Filtering does not depend on keyboard-only controls.
3. Row selection opens the read-only detail drawer and is keyboard accessible (Enter/Space); the drawer is reachable on every page that renders request history and fits narrow viewports.
4. History contains metadata only by default; when admin trace mode is enabled for a member, downstream token, or upstream key, the in-memory detail drawer also shows the captured full `request_body` and `response_body` (never stored on disk).
5. Retention: the console keeps only the **1000 most recent requests** in an in-memory ring buffer; older requests evict automatically and the buffer clears on restart. Durable stats come from SQLite rollups flushed every 60 seconds.

## Admin views

1. Fleet dashboard: same anatomy as the member dashboard, aggregated across all members, plus a per-member ranked table with member names and emails (falling back to id only when no member record exists) and tokens, est. cost, requests, share of total. Every clickable row link is keyboard accessible.
1. Teams views follow `05-teams.md`: teams list with per-team month burn in tokens and estimated cost, team detail with per-member grants, usage, and the editable team policy.
2. Per-member drill-down: private policy, team memberships with each team's pool state, current usage per dimension, and the member's request history — read-only except private policy editing.
3. Pool status: upstream key states, sticky session counts, and upstream quota meters from the account core's last-known pool runtime registry (`../core/06-account-service.md`), as in `06-key-pool.md`.
4. Quota editing happens on the per-member view, with current usage shown next to the input.

## Data freshness

1. Usage rollups flush every 60 seconds; the console states honestly when data may lag (`data may lag up to 60 seconds`), while `/requests` reflects the live in-memory ring buffer.
2. No real-time push: pages refresh through normal navigation or manual refresh. `TBD: htmx polling for dashboards?`

## Invariants

| Invariant | Check |
|---|---|
| A member token id never reveals another member's data | authorization integration test |
| Fleet totals equal the sum of per-member totals plus unattributed rows | consistency test |
| No console response contains upstream key material or prompt content | redaction test |

## Open questions

- TBD: export formats for finance (CSV) — first milestone?
- TBD: should members see their cache-hit rate or cache-read tokens separately?
