# Console web

Server-rendered htmx console HTTP adapter.

## Quick start

Composition roots construct a concrete service implementing
[`ConsoleOperations`] — [`ConsoleWeb`] in-process, or the thin client service
in the split binary — and pass it to [`console_router`] or [`serve_console`].
Pages and fragments render with sycamore 0.9.4 server-only
SSR and typed design-system components in `src/components/` and `shell.rs`;
`src/ssr.rs` strips hydration artifacts and relies on sycamore escaping. htmx
loads from the CDN in the shell and every handler serves full pages or
fragments depending on the `HX-Request` header.

## Tested behaviors

Auth wiring:

- missing or invalid sessions redirect to `/sign-in`; expired or absent sessions with Clerk cookies handshake `307` with an encoded redirect preserving the query string
- no page renders unverified; `/admin` routes 403 members and render admins; sidebar shows verified email; sign-out clears every Clerk cookie with attributes
- htmx requests receive bare main fragments; plain navigation receives the full shell; dev-auth verifies missing cookies as the dev member

Page structure:

- dashboard renders shell, KPI row, quota card, SVG chart, rank rows, recent table; zero-source members see the blocked teaching state
- tokens list masks prefixes and never re-renders plaintext; reveal modal carries plaintext once with copy action; revocation round-trips to dimmed revoked rows
- requests page renders filter bar with URL-persisted filters, histogram strip, table skeleton, and detail drawer fragments
- admin pages render fleet KPIs and rankings, member drill-down quota editor, team notes, and live quota edits

Key pool page:

- `/admin/pool` renders KPI cards, state pills with cooldowns and reasons, tier meters with reset hints, table note, and Pool nav item
- key material never renders beyond the masked form; absent meters render as `—`, never fabricated `0%`
- live region polls every 30s and `poolkeyschanged`; add-key validates 422/409 and returns the refreshed live fragment plus out-of-band modal close
- disable/enable posts return re-rendered rows with runtime propagation; all pool routes forbid members including mutations

Rendering:

- rendered pages and fragments carry no sycamore hydration markers; user text and attributes escape tags, quotes, and ampersands; typed components cover stat cards, period pills, ranks, meters, status pills, request tables, modals, and shell
