# In-memory storage

In-memory adapter for bootstrap and storage contract tests.

## Quick start

Construct [`InMemoryStorage`] through the composition root.

## Tested behaviors

Accounts and tokens:
- Hash lookup returns token/member pairs only for existing, enabled owners.
- Revocation changes stored token status to revoked.
- Token listings include only requested owner tokens.

Upstream keys:
- Key listings use deterministic ID order.
- Enable toggles persist.

Quota:
- Private policy writes round-trip, replace, and clear.
- Membership determines team policies in deterministic team order.
- Removing membership drops policy access.

Usage:
- Member usage returns exact records newest-first within requested limits.
- Aggregation filters by user and half-open time ranges.
- Aggregation groups and sums rows by user, exact model, or UTC day.
- Concurrent appends retain every record.
