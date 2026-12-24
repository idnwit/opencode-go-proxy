# 08 — Model aliases console

Admin-only management of alias definitions, per `../core/10-model-aliases.md`. Aliases are the only client-facing inference models, so this page is the operator's model-support allowlist: a model unsupported by an alias is neither discoverable nor callable.

## Storage

1. Alias definitions live in console-service SQLite: one row per alias with id, targets JSON, created instant, updated instant, and an enabled flag that defaults to enabled.
2. The targets JSON is validated before every write; invalid definitions never persist. A stored target without a native-stop flag reads as on.
3. Alias ids are immutable: a rename is a delete plus a create, both audited.
4. Every create, target change, weight change, native-stop change, enable/disable change, and delete writes an audit entry with admin id, alias id, old targets, new targets, and instant. Enable/disable reuses the version-guarded update path and never touches targets; a disabled alias keeps its stored targets.
5. Aliases are global and grant no access; no per-member alias ACL exists in v1.

## Page: `/admin/aliases`

1. Layout L3 table-page. KPI row: alias count, target count, catalog-overlap count, sticky session count.
2. One row per alias: id, enabled-state pill, target pills `provider · model · weight`, availability summary, sticky session count, and edit/delete actions plus an Enable/Disable action.
3. `Create alias` opens a modal with the alias id only; targets are edited on the detail page.
4. An alias id equal to a provider catalog model id is flagged as an overlap; creation requires explicit confirmation because the alias becomes the sole public meaning of that id. This is the supported migration path for preserving an existing bare client-facing model name; slash-bearing provider-prefixed names cannot become aliases. An id equal to a registered provider id is rejected (Validation rule 2).
5. The page reads the account core's last-known pool runtime registry; it never polls upstream and may lag one sync interval.

## Page: `/admin/aliases/{id}`

1. The header shows the alias id, creation date, enabled state, and target count, with Enable/Disable and delete actions.
2. The targets table shows provider, model, weight, effective share, availability pill, sticky session count, edit weight, a `Native stop` switch, and remove. Off means the proxy applies stop sequences itself (`../core/10-model-aliases.md` Stop-sequence emulation).
3. `Add target` offers a provider select, a model select from that provider's last-known catalog, a weight input, and a `Native stop sequences` checkbox that starts checked; a duplicate `(provider, model)` is rejected inline.
4. Availability pills reuse the pool runtime registry state; missing runtime data renders `—`, never zero.
5. The delete confirmation names every overlapping catalog id that becomes unsupported when the alias is deleted.

## Validation

1. An alias id is 1..=128 printable ASCII characters, without whitespace or `/`, case-sensitive, and unique; the ids `.` and `..` are invalid.
2. Rejected for serving: an id equal to a registered provider id, every weight zero, a duplicate target, or more than 16 targets. An alias with zero targets is a draft: the console renders and edits it, and sync never sends it to the proxy.
3. A target model must exist in that provider's last-known catalog at write time.
4. A stored target that disappears from a later catalog stays stored and is flagged on the page; it is never silently removed.

## Sync

1. Every `/proxy/pool/sync` response carries the authoritative alias set as an additive optional field (`../core/06-account-service.md`).
2. The proxy replaces its whole alias table each round; a failed round leaves the last-known set in place.
3. Console mutations propagate within one sync interval; the page discloses that lag.
4. Only enabled aliases cross the channel; a disabled alias is absent from the payload, so the proxy drops it on the next round and its id rejects like any non-alias.

## Invariants

| Invariant | Check |
|---|---|
| Alias mutations reach the proxy within one sync interval | sync integration test |
| The proxy serves no alias absent from the latest successful sync | sync integration test |
| Invalid alias definitions never persist | validation test |

## Open questions

- TBD: alias count bound.
- TBD: audit retention bound and compaction policy.
