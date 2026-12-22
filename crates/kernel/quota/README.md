# Kernel quota

Cost quota dimensions, policies, virtual composition, and enforcement. Tokens are never limited.

## Quick start

Compose source policies with [`virtual_quota`], then call [`enforce`] at request start. Periods are aligned UTC calendar months via [`QuotaPeriod::containing`]; a member with zero quota sources is fully blocked, while sources carrying no finite dimension leave the member unmetered.

## Tested behaviors

Composition:
- Finite limits sum dimension-wise across sources, saturating rather than overflowing.
- Unlimited in any source dominates finite limits independent of source order.
- Absent dimensions contribute nothing.
- Composed quota iteration order is deterministic.

Enforcement:
- Usage below finite limits allows; usage at or above a limit exhausts that dimension.
- Exhaustion reports dimension, limit, used amount, and monthly reset timestamp.
- Dimension wire keys match the quota-policy serialization (`cost.total`, `cost.models.<id>`).
- Model-scoped limits block matching exhausted models and ignore other models.
- Per-model costs sum into the total and each exact model, saturating; usage without a model counts toward the total only.
- Unlimited or empty sourced policies allow unmetered use.
- Zero quota sources return the no-quota-sources decision.

Periods and validation:
- Calendar-month periods resolve leap years, year rollover, and month-boundary instants.
- Misaligned, inverted, zero-length, or multi-month periods reject.
- Model IDs reject whitespace/control forms while exact valid upstream IDs round-trip.
