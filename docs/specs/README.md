# Specs

Specs are the source of truth for observable behavior. They are language-agnostic and never mention Rust crates.

| Folder | Owns |
|---|---|
| `core/` | Provider-neutral inference concepts, request lifecycle, streaming, errors, security, two-service topology |
| `providers/` | Provider-specific translation contracts and capabilities |
| `console/` | Operator-facing console service: identity, quota, member tokens, usage visibility, teams, key pool |

`core/05-admin-api.md` is retired; admin operations use the console htmx UI under `/admin/*`.

Rules: `../../.rules/spec-first.md`, `../../.rules/spec-organization.md`, and `../../.rules/docs-style.md`.
