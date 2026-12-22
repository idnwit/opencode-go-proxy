# Console specs

Console specs compose `../core/` contracts. They own the operator-facing console service behavior: identity, quota, member token self-service, usage visibility, teams, and the key pool page.

The console service (`../core/06-account-service.md`) combines the server-rendered htmx UI with the account core and durable SQLite storage. UI handlers call account core use cases in process; the service exposes only the htmx UI routes, including `/admin/*`, and the proxy-facing `/proxy/*` API.

## Reading order

1. `01-identity.md` — sign-in, session verification, roles, in-process provisioning
2. `02-quota.md` — per-member quota model and enforcement
3. `03-member-tokens.md` — self-service downstream token lifecycle
4. `04-usage-views.md` — what members and admins can see
5. `05-teams.md` — teams, memberships, uniform per-member team allocation, summed quota enforcement
6. `06-key-pool.md` — admin key pool visibility and management
7. `07-integration-guide.md` — the member-facing "How to use" page
8. `08-model-aliases.md` — admin alias management and sync
