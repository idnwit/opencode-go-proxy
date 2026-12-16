# Edge admin

Coordinates machine admin operations over accounts, usage, and pool state.

## Quick start

Construct [`AdminService`] with storage, a [`PoolInspector`], an injected
randomness closure, and an injected clock. The service never invokes a
randomness crate or reads a wall clock itself: production wiring must supply
a cryptographically secure byte source.

```rust,ignore
let service = AdminService::new(storage, pool, randomness, clock);
```

The service implements `AdminHandler` from `ocp-edge-api`: machine admin
requests inside `/admin/` route to typed operations. Because the edge-api
request type carries no HTTP method, routes are methodless — each spec path
shape maps to exactly one operation, and where one path serves both a read
and a mutation the presence of a request body selects the mutation.

## Behavior notes

- Downstream tokens are generated as `ocp_` plus 32 lowercase alphanumeric
  characters from injected randomness, stored as SHA-256 hashes only, and
  returned in plaintext exactly once (`docs/specs/core/03-accounts.md`).
- The 20-active-token member bound comes from
  `docs/specs/console/03-member-tokens.md`.
- Upstream keys are validated for the `oc_sk_` shape at the boundary; the
  exact upstream length is unspecified, so bodies of at least 16 alphanumeric
  characters are accepted. Plaintext is stored, never returned.
- Operator enablement persists in storage and propagates to the live pool
  through the [`PoolInspector`] port.
- Admin bearer authentication is enforced outside this crate: admin keys live
  in static configuration (`docs/specs/core/03-accounts.md` rule 3), so the
  transport validates the credential before dispatching here.

## Tested behaviors

Key provisioning:

- created plaintext matches the `ocp_` plus 32 lowercase alnum spec shape
- stored hash equals SHA-256 of the plaintext; wrong plaintext never verifies
- creation is findable by hash through the real storage adapter
- listings carry masked metadata only, never plaintext material
- revocation surfaces `Revoked` status to hash lookups immediately
- revoking an unknown key fails with 404 `admin_not_found`
- the 20-active-token limit rejects overflow and frees slots on revocation

Upstream keys:

- malformed `oc_sk_` shapes reject with 400 at the boundary
- add, list, disable, enable roundtrip through real storage
- duplicate key material conflicts with 409 `admin_conflict`, identical semantics to the console path
- toggling an unknown key fails with 404
- enablement propagates to the live pool inspector in order
- mutations the runtime pool rejects after persistence surface `admin_runtime_propagation_failed` with 500 — never silent success
- pool status JSON carries meters once they land in the runtime pool, null before any poll
- key material never appears in add or list responses

Members and teams:

- member listing returns provisioned members sorted by id with enabled flags
- member detail reads one member with their team ids; unknown members 404
- disable and enable persist, and toggling an unknown member fails with 404
- a disabled member stops authenticating by token hash; re-enable restores it
- team listing carries policy and member counts; detail lists member ids
- team replacement applies the new policy while preserving creation time
- identity-provider internals stay out of every member response

Quota and teams:

- private policy set, get, and clear roundtrip
- effective quota equals an independent recomputation of private plus team
  face values, including unlimited-source dominance
- team policy edits apply to members without membership changes
- membership removal stops allocation immediately; unknown removals 404
- zero-source members compose to no quota sources

Usage stats:

- fleet queries cover every member; member queries isolate one user
- the `[from, to)` window excludes out-of-range records exactly
- inverted windows reject with 400
- the default window is the current UTC month of the injected clock

Wire mapping:

- unknown routes return the upstream-shaped error envelope with 404
- malformed JSON bodies and bad query parameters return 400
- plaintext appears in exactly one response ever, never in listings
- pool status serializes state, sticky counts, and meters per spec
- routing never panics on arbitrary path bytes
- known paths reject wrong methods with 405; GET never fires a mutation
- `PUT /admin/users/<id>/quota` sets and clears the private policy; GET reads
  the effective quota
- bare `POST`/`DELETE` at `teams/<id>/members/<user>` add and remove members
