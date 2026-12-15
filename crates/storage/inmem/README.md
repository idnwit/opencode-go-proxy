# In-memory storage

In-memory adapter for bootstrap and storage contract tests.

## Quick start

Construct [`InMemoryStorage`] through the composition root.

## Tested behaviors

Accounts and tokens:
- Hash lookup returns token/member pairs only for existing, enabled owners.
- Member reads round-trip every field and include disabled members.
- Member listings cover all members in deterministic id order.
- Revocation changes stored token status to revoked.
- Token listings include only requested owner tokens.

Upstream keys:
- Key listings use deterministic ID order.
- Enable toggles persist.

Quota:
- Private policy writes round-trip, replace, and clear.
- Team reads round-trip name, policy, and creation time; listings use deterministic id order.
- Membership listings per member and per team use deterministic order and round-trip creation time.
- Membership determines team policies in deterministic team order.
- Removing membership drops policy access and listing rows.

Usage:
- Member usage returns exact records newest-first within requested limits.
- Aggregation filters by user and half-open time ranges.
- Aggregation groups and sums rows by user, exact model, or UTC day.
- Concurrent appends retain every record.
