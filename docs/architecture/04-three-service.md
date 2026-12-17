# 04 — Three-service deployment

Status: superseded by `03-two-binary.md`
Owns: nothing — retained as history of the intermediate design

Superseded. The operator merged the account service into the console service
to minimize moving parts. The console service now composes the server-rendered
htmx UI, account core, and durable SQLite; the machine admin API and
`/internal/console/` endpoints are removed. The proxy-facing service API is
`/proxy/*`. Read `03-two-binary.md` and `../specs/core/06-account-service.md`.
