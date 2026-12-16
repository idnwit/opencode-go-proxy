# Console web

Server-rendered htmx console HTTP adapter.

## Quick start

Composition roots construct a concrete [`ConsoleWeb`], erase it through
`erase_console!`, and pass the operations to [`console_router`] or
[`serve_console`]. Pages are hand-rolled string templates with centralized
escaping, reproducing the design-system markup; htmx loads from the CDN in
the shell and every handler serves full pages or fragments depending on the
`HX-Request` header.

## Tested behaviors

Auth wiring:

- missing sessions redirect to `/sign-in`; invalid sessions fail closed the same way
- absent sessions with Clerk client cookies and expired sessions redirect `307` to the FAPI handshake with an encoded `redirect_url` that preserves the query string
- the sidebar shows the verified email claim instead of the opaque user id
- sign-out clears every Clerk cookie with `Secure`, `HttpOnly`, and `SameSite=Lax`
- no console page renders for an unverified session across every route
- `/admin` routes return 403 for members and render for admins
- htmx requests receive bare fragments; plain navigation receives the full shell
- dev-auth mode passes requests without a session cookie to the identity adapter, which verifies them as the dev member

Page structure:

- the dashboard reproduces the shell, sidebar, kpi row, quota card, server-rendered SVG chart, rank rows, and data table; zero-source members see the blocked teaching state
- the tokens page lists store data with masked prefixes and never re-renders plaintext; the reveal modal carries plaintext exactly once with copy action and warning
- token revocation round-trips to dimmed rows with revoked pills
- the requests page renders filter bar, histogram strip, and table skeleton
- admin pages render fleet KPIs, rankings, member drill-down quota editor, and team semantics notes
- quota editing through the HTTP surface updates the effective limit display

Key pool page:

- `/admin/pool` reproduces the design structure: KPI cards, state pills with cooldown countdowns and disable reasons, mini-meters with reset hints, the table note, and a Pool nav item
- key material never renders beyond the masked form
- the live region self-refreshes through a 30-second htmx poll and `poolkeyschanged` events
- add-key validates shape (422) and duplicates (409); the success response carries the re-rendered live fragment retargeted onto `#pool-live` plus the out-of-band modal close — no dependence on the client event reaching a listener
- absent meters render as `—` in every tier, never as a fabricated `0%`
- disable and enable posts return re-rendered row fragments with runtime propagation
- all pool routes forbid members, including enable and disable posts
