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
5. The full-screen trace dialog offers two preview modes: Raw, which pretty-prints the captured `request_body` and `response_body` as before, and Messages, which reassembles request and response into a chat timeline showing roles, tool calls and tool results as cards, and collapsed thinking. Messages is the default when at least one side reassembles; Raw is the default otherwise, and the mode toggle is hidden when neither side reassembles. Reassembly is display-only: capture, retention, and in-memory-only storage are unchanged, and Copy always copies the raw formatted body. Messages mode never renders raw bodies — a body that cannot be reassembled (unparseable or non-conversation) shows a notice pointing to Raw mode instead; raw inspection is only in Raw mode. Messages mode shows every message in the request, the full system prompt, and all tool definitions (name, description, schema).
6. Retention: the console keeps only the **1000 most recent requests** in an in-memory ring buffer; older requests evict automatically and the buffer clears on restart. Durable stats come from SQLite rollups flushed every 60 seconds.

## Unified usage screen anatomy

One screen anatomy serves every usage subject — member, downstream token, team, upstream pool key — mounted at `/` (member self), `/tokens/{id}`, `/admin/members/{id}`, `/admin/teams/{id}`, and `/admin/pool/keys/{id}`. The anatomy is shared; the data is not unified: billing subjects (member, token, team) read billing metrics, the pool key reads ops metrics, and the two axes never mix (`../core/07-timeseries-metrics.md` pool-key ops rule 1).

1. Shared sections, in order:
   - subject header: name, kind badge, period selector (`24h`/`7d`/`30d`/month-to-date, default month-to-date, URL-persisted);
   - filters: model (catalog-bounded), applying to traffic, breakdown, and quality charts;
   - KPI row: requests, tokens in/out, cache-read share, estimated cost where meaningful;
   - traffic over time: stacked per model, toggleable requests/tokens/cost, resolution selected by the rolling ladder of `../core/07-timeseries-metrics.md`;
   - model breakdown table: requests, tokens in/out, cache-read tokens with hit share, estimated cost, share of total;
   - a subject-specific panel (below);
   - recent requests linking to the request history filtered by the subject's matchers.
2. Derived numbers — rates, cache-hit ratio, error rate, tokens-per-second, failover rate — are computed at query time from stored counters and histograms, never stored as their own series.
3. Teams are honest about derivation: every aggregate on the team screen carries the `derived · current members` label because membership is mutable and no team id is stamped on usage records; removing a member retroactively changes team burn.
4. Token screens deliberately omit quota progress — quota belongs to the member, not the credential; the token screen answers "which machine or harness is burning the owner's quota" and shows the token's share of the owner's usage.

## Pool-key quality panel

The pool-key subject panel renders provider-unit quality — the operator questions are "is this key flaky", "is it about to rate-limit", and "is failover masking a sick key".

1. KPI additions over the shared row: lifecycle state, error rate versus pool median, 429 incidents, failover events, share of fleet traffic.
2. Charts: errors by `error_class` over time; ttft/duration quantiles against the pool median; upstream quota window levels (`rolling`/`weekly`/`monthly`) from `ocp_upstream_quota_remaining`. Serviceability renders as the provider-neutral "Upstream status" panel: quota meters when the provider reports rolling windows, balance amounts with availability and observation freshness when the provider is balance-based, both when both exist, an honest empty state when neither is reported, and the refresh action of `../core/06-account-service.md` refresh-on-demand covering quota and balance alike.
3. Lifecycle facts: state, sticky session count, last-known cooldown and disable cause from the pool runtime registry.
4. Error rate is `ocp_upstream_errors_total / ocp_upstream_requests_total` per key; failover rate likewise. `TBD: the shared anatomy's requests/tokens traffic toggle has no honest tokens side for pool keys — the ops axis meters no per-key token counters, so the pool-key screen renders requests only and says so; adding per-key token counters is a spec change in ../core/07-timeseries-metrics.md, not a UI derivation.` Model-filtered quality charts use the `model` label that exists only on `ocp_upstream_5xx_errors_total` and the latency histograms — rate-limit and invalid-credential series are key-level and do not respond to the model filter; the UI states this rather than implying a breakdown that does not exist.
5. Cooldown and failover history before the first ops-counter report is simply absent; restart behavior follows `../core/02-key-pool.md` (runtime-only) and the UI never fabricates history.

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
- ~~TBD: cache-hit visibility~~ — resolved: cache-read tokens and hit share are first-class in the unified anatomy (coding-agent traffic is cache-dominated; hiding them misrepresents cost structure).
