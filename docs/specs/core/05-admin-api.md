# 05 — Admin API

Status: retired — superseded by `06-account-service.md` and `../console/01-identity.md`
Owns: nothing — retained as history of the removed machine admin API

The machine admin REST API and static admin keys no longer exist. Admin
operations happen through the server-rendered htmx UI under `/admin/*` on the
console service, guarded by the stored member role. The proxy-facing service
API lives under `/proxy/` in `06-account-service.md`.
