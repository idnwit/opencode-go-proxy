# Console web

Server-rendered htmx console HTTP adapter.

## Quick start

Composition roots construct a concrete service implementing
[`ConsoleOperations`] — [`ConsoleWeb`] in every composition — and pass it to
[`console_router`] or [`serve_console`].
[`ConsoleOperations`] extends the narrower [`ConsoleAliasOperations`] capability
so alias operations can live in `src/ops_aliases.rs` without partial-impl macros.
Pages and fragments render with sycamore 0.9.4 server-only
SSR and typed design-system components in `src/components/` and `shell.rs`;
`src/ssr.rs` strips hydration artifacts and relies on sycamore escaping. htmx
and uPlot are vendored under `/static/*`, and every handler serves full pages or
fragments depending on the `HX-Request` header.

## Tested behaviors

Auth wiring:

- missing or invalid sessions redirect to `/sign-in`; sessions the identity adapter can refresh redirect `307` with a return URL preserving the query string; a returning callback sets the provider's cookies and lands on its cleaned URL
- no page renders unverified; `/admin` routes 403 members and render admins; sidebar shows verified email; sign-out clears every provider cookie with attributes
- htmx requests receive bare main fragments carrying `HX-Reswap: outerHTML`; plain navigation receives the full shell; form success returns `HX-Redirect` for htmx and `303` for plain posts; validation errors keep htmx inline with a `200` fragment and entered values while plain posts get a styled error document; dev-auth verifies missing cookies as the dev member

Page structure:

- dashboard renders shell, KPI row, quota card, SVG chart, rank rows, recent table; zero-source members see a blocked banner naming missing quota sources, distinct from the finite-limit exhaustion banner
- tokens list masks prefixes and never re-renders plaintext; reveal modal carries plaintext once with copy action; creation refreshes the table out of band, duplicate-name errors stay inline preserving the name, and revocation swaps the dimmed revoked row in place
- requests page renders a labelled filter bar with a Clear filters action, canonical `HX-Push-Url`, histogram strip, table skeleton, keyboard-reachable rows, and a reachable detail drawer container; unfiltered and no-match empty copy are distinct
- admin pages render fleet KPIs and rankings with member names and emails; member drill-down shows cost progress, a prefilled cost policy field, inline edit errors and saves that preserve request history; teams list shows cost-primary burn and allocation in dollars/tokens; team detail edits name and policy, picks members by display name/email instead of raw ids, refreshes the members panel with its empty state on removal, and deletes with confirmation

Key pool page:

- `/admin/pool` renders KPI cards, state pills with cooldowns and reasons, tier meters with reset hints, table note, and Pool nav item
- key material never renders beyond the masked form; absent meters render as `—`, never fabricated `0%`
- live region polls every 30s and `poolkeyschanged`; add-key keeps htmx validation inline with the modal intact while plain posts get 422/409 status; empty pool offers an Add key action; reset hints read `resets in …`
- disable/enable posts return the refreshed live fragment retargeted onto `#pool-live` with runtime propagation; all pool routes forbid members including mutations

Authentication and roles:

- every verified session re-provisions the member through in-process account operations and authorizes with the stored role, so role changes take effect on the next request
- disabled stored members are rejected with 401 before any page or mutation runs

Rendering:

- rendered pages and fragments carry no sycamore hydration markers; user text and attributes escape tags, quotes, and ampersands; typed components cover stat cards, period pills, ranks, meters, status pills, request tables, modals, and shell
- responsive stylesheet breakpoints and focus-visible treatments ship from the web crate; modal promotion script and shell script budget stay in the document shell
- alias list and detail pages render drafts, target pills, availability, pinned counts, and audit history behind the admin guard; create, add, weight, remove, and delete round-trip through the htmx routes; overlap confirmation is bound to the exact displayed alias id
- the integration guide renders configuration for every named agent, Claude Code auto mode, and troubleshooting, with the edge placeholder when unconfigured
- the native-stop switch persists per target through its own audited route and keeps the weight
- the htmx history cache is disabled and purged; token plaintext and request detail responses are `no-store`
- revoking any owned token reports success, and minted plaintext survives a failed list refresh
