# Console specs

Console specs compose `../core/` contracts. They own the operator-facing web console behavior: identity, quota, member token self-service, and usage visibility.

The console is a thin client of the account service (`../core/06-account-service.md`); it holds no business state and never reaches storage or the upstream provider directly. Machine-facing operator behavior stays in `../core/05-admin-api.md`.

## Reading order

1. `01-identity.md` — sign-in, session verification, roles, provisioning
2. `02-quota.md` — per-member quota model and enforcement
3. `03-member-tokens.md` — self-service downstream token lifecycle
4. `04-usage-views.md` — what members and admins can see
5. `05-teams.md` — teams, memberships, per-(member,team) grants, summed quota enforcement
6. `06-key-pool.md` — admin key pool visibility and management
