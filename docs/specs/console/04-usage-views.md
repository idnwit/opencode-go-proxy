# 04 — Usage visibility

Status: draft
Owns: what usage data members and admins can see, and at what granularity

Abstract: Members see their own usage dashboard and request history. Admins see fleet-wide aggregates and every member's usage. All data comes from metering usage records. Dollar values are estimates. Prompt content is never visible anywhere.

## Member dashboard

1. Quota progress: tokens used against the sum of quota sources for the current month, with reset date; a collapsible breakdown lists each source (private, each team) with its own used/limit.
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
2. Filters: model, status, token, date range; filter state persists in the URL.
3. Row detail expands in place and shows every field of the usage record except ids of upstream keys.
4. History contains metadata only; there is no prompt or completion content anywhere in the console.
5. `TBD: retention window?` — durable SQLite history persists across restarts; no automated eviction exists yet.

## Admin views

1. Fleet dashboard: same anatomy as the member dashboard, aggregated across all members, plus a per-member ranked table (tokens, est. cost, requests, share of total).
1. Teams views follow `05-teams.md`: teams list with per-team month burn, team detail with per-member grants and usage bars.
2. Per-member drill-down: private policy, team memberships with each team's pool state, current usage per dimension, and the member's request history — read-only except private policy editing.
3. Pool status: upstream key states, sticky session counts, upstream quota meters, as in `../core/05-admin-api.md`.
4. Quota editing happens on the per-member view, with current usage shown next to the input.

## Data freshness

1. Usage data reflects completed metering writes; the console states honestly when data may lag, with the message `data may lag a few seconds`.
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
