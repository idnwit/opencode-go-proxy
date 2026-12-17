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

1. Teams list: name, member count, per-member allocation summary, aggregate member usage this month — informational only.
2. Team detail: one policy editor for the team's per-member allocation, member list with add/remove only — bare membership, no per-member overrides in v1. `TBD: per-member override inside a team`
3. Only admins manage teams.

## Invariants

| Invariant | Check |
|---|---|
| Enforced limit always equals private policy plus face values of active team policies | enforcement consistency test |
| One member's usage never changes another member's effective limit | isolation property test |
| Editing a team policy applies uniformly to all members | propagation test |

## Open questions

- TBD: per-member override inside a team (e.g. senior gets 2x) — v1 keeps allocation uniform.
- TBD: should the teams list warn when one member dominates the aggregate usage? Informational only.
