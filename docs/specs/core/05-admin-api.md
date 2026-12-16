# 05 — Admin API

Status: draft
Owns: operator-facing management endpoints for users, keys, stats, and pool inspection

Abstract: The admin API provisions users and upstream keys and exposes usage statistics and pool status. It is served by the account service (`06-account-service.md`), never by the inference proxy. It requires an admin key. It lives on a separate path namespace, never on inference paths.

## Authentication and namespace

1. All admin endpoints require `Authorization: Bearer <admin key>`; failures return `401`. The scheme keyword is case-insensitive per RFC 9110, and key comparison is constant-time.
2. Static admin keys are at least 16 characters; the process refuses to start with a shorter key.
3. Every admin path starts with `/admin/`; inference paths never accept admin keys.
4. Admin traffic follows the same redaction rules as inference traffic.

## Endpoints

| Method | Path | Purpose |
|---|---|---|
| `GET` | `/admin/users` | list users with enabled flags (users themselves provision via console sign-in) |
| `DELETE` | `/admin/keys/<id>` | revoke a downstream key |
| `POST` | `/admin/users/<id>/disable` / `enable` | toggle user |
| `POST` | `/admin/pool/keys` | add upstream key; plaintext stored, never returned |
| `GET` | `/admin/pool` | pool status (below) |
| `POST` | `/admin/pool/keys/<id>/disable` / `enable` | toggle upstream key |
| `GET` | `/admin/usage` | usage aggregates (below) |
| `GET` | `/admin/users/<id>` | member detail including team memberships |
| `GET` | `/admin/teams` | list teams with policy summary and member count |
| `GET` | `/admin/teams/<id>` | team detail with member ids |
| `PUT` | `/admin/teams/<id>` | create or replace a team (name plus quota policy) |
| `POST` | `/admin/teams/<id>/members/<user>` / `DELETE` same | bare membership add/remove |
| `PUT` | `/admin/users/<id>/quota` | set or clear the member's private quota policy |

1. List and stats endpoints are read-only and idempotent.
2. Validation failures return `400` with the error envelope from `01-downstream-api.md`. Duplicate upstream key material returns `409`: secret uniqueness is enforced atomically inside the storage write. Mutations are acknowledged once persisted in the account service; propagation into the proxy's runtime key pool happens through pool sync within one sync interval — the admin read model reflects persisted state plus the last reported runtime state.

## Usage stats query

`GET /admin/usage?from=<date>&to=<date>&group=user|model|day`

| Response field | Meaning |
|---|---|
| `group` | group key: user id, model id, or UTC date |
| `requests` | completed + incomplete count |
| `input_tokens` `output_tokens` `cache_read` | summed when present |
| `cost` | summed `usage.opencode.cost` as reported upstream |
| `allowance` | summed Go allowance consumed |

1. Default grouping: `user` for the current UTC month.
2. `TBD: pagination shape` once record volume is known.

## Pool status

`GET /admin/pool` returns one entry per upstream key:

| Field | Meaning |
|---|---|
| `id` | opaque key id |
| `state` | `active` / `cooldown` / `disabled` — runtime state as last reported through pool sync |
| `sticky_sessions` | count of live sticky mappings, as last reported |
| `meters` | last reported upstream `rolling` / `weekly` / `monthly` percent and `resetsAt`, when known |
| `last_error` | sanitized error class and timestamp, never secrets |

1. Runtime fields reflect the proxy's last pool sync report and may lag one sync interval; the account service never invents runtime state for a key the proxy has not yet reported.

## Open questions

- TBD: Should the admin API live on a separate listener or unix socket for network isolation?
- TBD: Export format for finance reporting (CSV, JSON lines)?
