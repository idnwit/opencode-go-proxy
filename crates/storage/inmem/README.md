# In-memory storage

In-memory adapter for bootstrap and storage contract tests.

## Quick start

Construct [`InMemoryStorage`] through the composition root.

## Tested behaviors

Accounts and tokens:
- Hash lookup returns token/member pairs only for existing, enabled owners, verifying the stored digest in constant time after the index prefilter.
- Member reads round-trip every field and include disabled members.
- Member listings cover all members in deterministic id order.
- Revocation changes stored token status to revoked.
- Token listings include only requested owner tokens.

Upstream keys:
- Key listings use deterministic ID order.
- Enable toggles persist.
- Key material uniqueness is enforced atomically inside the write: one secret under a second id conflicts and stores nothing, while same-id re-upserts stay idempotent.

Quota:
- Private policy writes round-trip, replace, and clear.
- Private policies have one source of truth: member upserts sync a carried policy into the policy store, provisioning upserts never clear operator-set policies, and member reads always reflect the latest policy write.
- Team reads round-trip name, policy, and creation time; listings use deterministic id order.
- Membership listings per member and per team use deterministic order and round-trip creation time.
- Membership determines team policies in deterministic team order.
- Removing membership drops policy access and listing rows.

Usage:
- Member usage returns exact records newest-first within requested limits, ordered by record timestamp even when completion order inverts it.
- Aggregation filters by user and half-open time ranges.
- Aggregation groups and sums rows by user, exact model, protocol family, or UTC day.
- Request counts include completed and incomplete exchanges only; failed exchanges still contribute consumed tokens, cost, and allowance.
- Concurrent appends retain every record.
