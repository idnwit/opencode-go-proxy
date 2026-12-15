# Specs

Specs are the source of truth for observable behavior. They are language-agnostic and never mention Rust crates.

| Folder | Owns |
|---|---|
| `core/` | Provider-neutral inference concepts, request lifecycle, streaming, errors, security |
| `providers/` | Provider-specific translation contracts and capabilities |
| `console/` | Operator-facing web console: identity, quota, member tokens, usage visibility |

Rules: `../../.rules/spec-first.md`, `../../.rules/spec-organization.md`, and `../../.rules/docs-style.md`.
