# 05 — Console rendering

Status: draft
Owns: console HTML rendering with sycamore SSR, htmx boundary, SSR helper, typed design-system components, escaping

Abstract: The console renders HTML on the server with sycamore 0.9.4 in native SSR mode. It ships no client WASM and never hydrates; htmx remains the sole interaction model. Typed Rust components implement the design-system catalog in `docs/design/DESIGN.md`. One helper strips sycamore's hydration artifacts and relies on sycamore escaping for every dynamic value.

## Dependencies

1. `crates/console/web` pins `sycamore = "=0.9.4"` only for `view!`, `#[component]`, and `render_to_string`.
2. Builds target native server binaries; no wasm target or `hydrate` feature is enabled.
3. htmx and uPlot are vendored static assets served from `/static/*`; the shell never depends on external CDNs at runtime — the console must render and function on airgapped LAN deployments. Web fonts may degrade to fallbacks when the CDN font origin is unreachable (`TBD: vendor fonts`).

## Rendering pipeline

```mermaid
flowchart LR
    H[handler] --> V[sycamore view tree]
    V --> R[ssr::render]
    R --> S[strip hydration artifacts]
    S --> O[HTML fragment or document]
```

1. Pages and fragments build a sycamore `View` inside the render closure.
2. `ssr::render` calls `sycamore::render_to_string`, then removes hydration-only artifacts.
3. `ssr::render_document` prepends the static `<!doctype html>` line.
4. `ssr::render` must own view construction so the sycamore reactive root exists.

## Hydration artifact stripping

1. Sycamore 0.9.4 always enables its hydration registry during SSR.
2. Output carries numeric hydration keys `data-hk="{suspense}.{element}"` (for example `0.0`) and marker comments `<!--t-->`, `<!-->`, `<!--/-->`.
3. `ssr::strip_hydration_artifacts` removes them in one linear, regex-free pass.
4. The pass strips `data-hk` only inside start tags; text nodes and attribute values are copied unchanged.
5. Raw-text element bodies (`<script>`, `<style>`) are copied verbatim until their closing tag.
6. Escaping turns `<` and `>` into entities in text, so marker comments cannot occur in user data.
7. Tests prove user text shaped like `data-hk="0.0"` survives stripping and raw script bodies keep `<` and marker text.

## Escaping guarantee

1. Every dynamic value renders through sycamore text or attribute nodes; sycamore escapes it.
2. `dangerously_set_inner_html` is allowed only for the trusted static `GLOBAL_SCRIPT` constant.
3. No dynamic or user data reaches `dangerously_set_inner_html`.
4. Tests cover `</script>`, `<script>`, quotes, and ampersands in text and attributes.

## Typed component catalog

Location: `crates/console/web/src/components/` plus shell components in `crates/console/web/src/shell.rs`.
Components mirror `docs/design/DESIGN.md` names and stable class contracts.

| Component | Module | Contract |
|---|---|---|
| `StatusPill` / `PillTone` | `components/primitives.rs` | `.pill-*` tones |
| `QuotaMeter` | `components/primitives.rs` | `.quota-meter` width |
| `StatCard` | `components/primitives.rs` | `.stat-card`, optional sub/meter/warn |
| `PeriodPills` | `components/primitives.rs` | `.filter-bar` period buttons |
| `EmptyState` | `components/primitives.rs` | `.empty-state` teaching text, optional action |
| `MiniMeter` / `MeterTone` | `components/data.rs` | `.mini-meter` rows and thresholds |
| `RankRow` / `RankList` | `components/data.rs` | `.rank-row` list and empty state |
| `RequestTable` / `RequestRowView` / `RequestStatusPill` | `components/requests.rs` | Request history table and rows |
| Trace chat timeline | `components/trace_chat.rs` | Messages preview rows, tool cards, and usage foot |
| `Modal` | `components/modal.rs` | `dialog.modal` shell |
| `Sidebar` / `DocumentShell` / `MainColumn` / `SignInSplash` | `shell.rs` | Layouts L1 and L6 |
| SVG charts | `svg.rs` | server-rendered chart geometry |

Rules:

1. Components take typed props; defaults cover omitted optional fields.
2. Component output preserves design-system classes, IDs, aria labels, forms, and htmx attributes.
3. Page-specific dialogs, drawers, and fragments compose these components through `view!`.
4. `bare_marker` spreads valueless marker attributes such as `data-close-dialog` and `open`.
5. Server-rendered `dialog.modal[open]` is promoted to a native modal with `showModal()` by the shell's small global script, giving focus trapping and an inert background; `autofocus` focuses the first form field.
6. Form validation failures return a `200` htmx fragment with an inline error note so htmx swaps it visibly; non-htmx requests keep an error status and a styled error document. Successful form mutations redirect via `HX-Redirect` (or `303` without htmx) rather than swapping a full page into a modal target.
7. The htmx history cache is disabled and purged: it would write token plaintext and traced prompts to `localStorage`. Responses carrying either also send `Cache-Control: no-store`.
8. Main-content htmx swaps use `HX-Reswap: outerHTML` so response fragments replace the existing `<main>` instead of nesting it; page navigation links opt into URL updates with `hx-push-url="true"`.

## Interaction boundary

1. Console UI handlers call account core use cases in process; no HTTP API sits between web and account core.
2. All member and admin pages, including `/admin/*`, render through this htmx boundary; no JSON REST admin API exists.
3. htmx owns filter swaps, inline edits, drawer fragments, modal morph, and cursor pagination.
4. One handler serves a full page or bare fragment based on `HX-Request`; fragment responses for `main` targets carry `HX-Reswap: outerHTML`.
5. No client WASM bundle, hydration script, or client router exists. The shell ships only trusted static global script text for copy, native modal promotion, drawer dismissal, and initial focus; all data interactions remain server-rendered htmx.
6. Responsive CSS collapses dense layouts and tables at narrow viewports and keeps all controls usable without horizontal page scrolling.

## Open questions

- Resolved: htmx and uPlot are vendored under `/static/*`; only web fonts still load from a CDN (Dependencies rule 3).
