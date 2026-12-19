# Console design system

Status: draft — normative once approved. Every future console screen must compose these layouts and components; introducing a new component requires adding it to the catalog first.

Abstract: Dark, dense, single-accent design for the opencode-go-proxy console, in the visual tradition of inference platforms. Server-rendered HTML with htmx fragments; no JavaScript framework. Time-series charts render server-side as SVG inside a `UPlotChart` element whose escaped `data-fe-chart` spec lets uPlot progressively enhance them for interaction; the SVG stays the no-JS fallback. Tokens live in `tokens.css`, implementations in `components.css`, the living catalog is `components.html` and `layouts.html`. Typed Rust components live in `crates/console/web/src/components/` and render through sycamore 0.9.4 server-only SSR with no WASM or hydration.

## Principles

1. One accent color; neutrals do all the work. Status colors are never decorative.
2. Dense but readable: 38px rows, 13.5px body, whitespace separates sections, never pads elements.
3. Mono for anything copyable or machine-shaped: keys, IDs, model names, JSON. Tabular numerals for every metric.
4. Page anatomy invariant: title → filter bar → KPI row → chart → table.
5. Filter state lives in the URL. Every view is server-renderable from the URL alone.
6. Empty states teach: they say what to do next, never just "No data".
7. Cost is displayed in dollars with 4 significant digits under $1 (`$0.0121`), 2 above; quota costs display as whole dollars. Cost data comes from upstream, labeled `~est.` in aggregate views.
8. Prompt content never appears anywhere; the request detail drawer footer says so.

## Layouts

Canonical page-level structures. Every screen is one of these; see `layouts.html`.

| Layout | Use | Structure |
|---|---|---|
| `L1 app-shell` | every authenticated page | sidebar 220px + content column, max-width 1200px |
| `L2 dashboard` | usage views | title-row → filter-bar → kpi-row → panel(chart) → split-grid(rankings) → panel(table) |
| `L3 table-page` | tokens, members, teams, requests | title-row with primary action → filter-bar(optional) → histogram-strip(requests only) → data-table → pagination |
| `L4 detail` | team detail, member drill-down | back-link → title-row + subtitle → kpi-row(3) → panel(table) → form panel → note panel |
| `L5 overlay` | modal or drawer over any layout | backdrop + centered dialog (create/edit) or right drawer 420px (read-only detail) |
| `L6 auth` | sign-in splash | centered column, no sidebar |

Rules:

1. Overlays never navigate; they open over the current page and close back to it.
2. Drawer is read-only; editing happens in modals or inline-edit cells.
3. Grid columns collapse to one under 900px width. Sidebar collapses to icons under 720px. `TBD: exact responsive behavior`

## Components

Canonical implementations live in `components.html` with every state. Class names are stable contracts. Typed Rust components mirror this catalog in `crates/console/web/src/components/` and `crates/console/web/src/shell.rs`.

| Component | Class | States to cover |
|---|---|---|
| sidebar nav | `.sidebar` `.nav-item` | default, hover, active |
| page title row | `.title-row` | with/without primary action |
| filter bar + period pills | `.filter-bar` `.pill-option` | active, inactive |
| stat card | `.stat-card` | plain, with delta, with quota meter, warn highlight |
| quota meter | `.quota-meter` | green <80%, amber ≥80%, red 100% |
| time-series chart | `.fe-chart.fe-uplot` `data-fe-chart` | SVG fallback always rendered; uPlot mounts over `.fe-uplot__mount` when available; `data-fe-sync` groups share cursors |
| histogram strip | `.histogram-strip` | default |
| ranked list | `.rank-row` | 1–5 rows |
| data table | `.data-table` | default, hover, selected row, dimmed/revoked row, empty |
| status pill | `.pill-*` | ok, warn, err, dim, info |
| key prefix | `.mono` masked | — |
| copy button | `[data-copy]` | default, copied |
| buttons | `.btn-primary` `.btn-outline` `.btn-ghost` `.btn-text` | default, hover, disabled; `.btn-text` danger on hover |
| inputs | `.inline-input` `.select-filter` `.search-input` | default, focus, with error |
| modal | `dialog.modal` | form state, reveal state |
| detail drawer | `.detail-drawer` | open, metadata rows |
| inline edit cell | `.quota-edit` | read state, edit state |
| policy editor | `.policy-field` `.policy-row` | token rows, cost rows, add-cap |
| banner | `.banner` | warn (quota near), err (quota exhausted) |
| empty state | `.empty-state` | teaching text + one CTA |
| form row | `.form-row` | inline add-member pattern |
| back link | `.back-link` | — |
| pagination | `.pagination-append` | load-more |
| note panel | `.chart-note` panel | dim explanatory text |

Rules:

1. Numeric columns in tables are right-aligned mono tabular-nums; text columns left.
2. Every destructive action is a `.btn-text` that turns red on hover, with `hx-confirm`.
3. Buttons: one `.btn-primary` per view maximum.
4. Cost and token caps in the policy editor use the same row pattern; cost inputs carry a `$` prefix label and accept dollars, stored as micro-USD.
5. Quota displays in tables use compact policy format: `500k total · $50 cost · 2 model caps`.
6. Charts: single accent fill by default; categorical series use `--chart-1..6` in fixed order; no gridlines except baseline. Time-series panels use `UPlotChart`: the server renders the SVG fallback and an HTML-escaped `data-fe-chart` JSON spec (never `dangerously_set_inner_html`); uPlot mounts client-side for zoom/hover when loaded, and panels sharing a `data-fe-sync` group sync cursors.

## Interaction budget

- htmx covers everything: filter swaps, inline edit, drawer fragments, modal morph, cursor pagination.
- One handler serves full page or fragment depending on the `HX-Request` header; URLs stay canonical.
- Charts re-render server-side inside swapped fragments; uPlot re-mounts on `htmx:afterSwap` from the escaped spec. The server-rendered SVG fallback is the only chart state; no client chart state is authoritative.
- No WASM islands in v1.
- Global vanilla JS covers clipboard copy, modal/drawer dismissal, and uPlot progressive enhancement (`initFeCharts` mounts from escaped `data-fe-chart` specs and syncs `data-fe-sync` cursor groups). It holds no authoritative state; every interaction re-renders server-side.

## Files

| File | What |
|---|---|
| `tokens.css` | color, type, density tokens — the only source of values |
| `components.css` | implementations of the catalog above |
| `components.html` | living component catalog with all states |
| `layouts.html` | the six layout patterns annotated |
| `index.html` `tokens.html` `requests.html` `admin-*.html` | screen samples composed from the catalog |
| `shots/` | reference screenshots |
| `crates/console/web/src/components/` | typed Rust design-system components rendered via sycamore SSR |
