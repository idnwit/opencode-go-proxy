# 05 — Teams

Status: draft
Owns: team entity, per-member allocation through teams, membership lifecycle semantics

Abstract: A team is a configuration convenience: the admin configures one quota policy on the team, and every member is individually allocated that policy. There is no shared pool and no collective consumption. A member's effective quota is the plain sum of their private policy plus the face value of every team they belong to — enforcement never looks at other members.

## Model

| Entity | Fields | Notes |
|---|---|---|
| Team | `id`, `name`, `policy`, `created_at` | `policy` is the quota policy from `02-quota.md`, allocated per member |
| TeamMembership | `team_id`, `user_id`, `created_at` | no quota fields — membership is bare |

1. Teams exist only inside the console; Clerk knows nothing about them.
2. A membership is unique per (team, user) pair.
3. Team names are unique, 1–64 characters, enforced atomically by storage upserts.
4. Editing a team's policy changes the allocation of every member at once — that is the point of teams.
5. A team policy is a full `02-quota.md` policy, not token-only: cost caps (`cost.total`) are the preferred primary quota, with optional token caps (`tokens.total`) as hard ceilings. A blank field leaves that dimension absent from the policy; a policy with both fields blank has no finite allocation.

## Effective limit

```
effective(user, dim) = private_policy(user)[dim] + Σ team_policy[dim] over memberships
```

1. Face values sum; consumption of teammates never enters the computation.
2. Enforcement follows `02-quota.md`: member's own month usage against every finite dimension, at request start.
3. A member of several teams simply sums all of them — no double-counting problem exists because nothing is shared.
4. A `null` (unlimited) dimension in any source makes that dimension unlimited.

## Lifecycle edge cases

| Case | Behavior |
|---|---|
| member added to team | allocation counts toward their effective limit at once |
| member removed from team | allocation stops counting immediately; usage history unaffected |
| team policy edited | all members' effective limits move together, within the propagation budget |
| team deleted | memberships cascade; admin must confirm |
| member with no private policy and no team | a member with zero sources is fully blocked with a message naming the cause |

## Team management UI

1. Teams list: name, member count, per-member allocation summary (cost and token caps), aggregate member usage this month in both tokens and estimated cost — informational only. Empty list includes a create action.
2. Team detail: one quota editor for the team's editable name and per-member allocation — dollar cost cap input first, optional token cap second, prefilled from the current policy — plus member list with add/remove only. Members are picked from the real member roster by display name and email; raw internal user ids are never requested from operators. Bare membership only, no per-member overrides in v1. `TBD: per-member override inside a team`
3. Teams can be deleted from the team detail; deletion cascades memberships and requires confirmation.
4. Create and edit forms validate server-side and show inline errors; invalid numbers never silently become an unlimited or empty policy.
5. Only admins manage teams.

## Invariants

| Invariant | Check |
|---|---|
| Enforced limit always equals private policy plus face values of active team policies | enforcement consistency test |
| One member's usage never changes another member's effective limit | isolation property test |
| Editing a team policy applies uniformly to all members | propagation test |

## Open questions

- TBD: per-member override inside a team (e.g. senior gets 2x) — v1 keeps allocation uniform.
- TBD: should the teams list warn when one member dominates the aggregate usage? Informational only.
