# Kernel keypool

Sticky upstream-key selection, cooldown, and failover state machine.

## Quick start

Create a [`KeyPool`], call selection for a session, and report failures as pure inputs.

## Tested behaviors

Selection and stickiness:
- New sessions rotate round-robin in order and distribute selections evenly.
- Sticky sessions reuse their key without advancing rotation.
- A session maps to at most one key at a time.
- Sticky mappings refresh on requests, expire after the TTL, and rebind off cooling keys.

Failover and lifecycle:
- Failover immediately moves a session to the next active key and reports the failover flag.
- Rate limits cool keys for 300 seconds; server and network failures cool them for 60 seconds.
- Cooling and admin-disabled keys receive no traffic until eligible again.
- Invalid credentials disable keys until explicit admin re-enable.
- Exhausted pools report pool exhaustion while still recording the failure state.

Meters and status:
- Fresh rate-limited meters exclude keys; stale meters and healthy meters do not.
- Unknown-key operations return unknown-key errors; error codes remain stable.
- Status reports lifecycle and live sticky-session counts.

Runtime addition and operator detail:
- Runtime-added keys enter the pool active and join round-robin immediately.
- Duplicate key addition is rejected with a stable error code.
- Added keys receive no traffic once disabled.
- Statuses expose the disable reason (manual versus invalid credential) and the live cooldown expiry instant.
- `clear_invalid_credential` is idempotent and scoped: it clears only invalid-credential latches while manual disablement and cooldown state remain intact.
- `has_eligible` mirrors selection's search space without binding a session: empty pools, disabled and cooling keys, rate-limited meters, free-model fallback, and cooldown expiry agree with `select_with_policy`.
- Late failures never shorten a cooldown and never revive or relabel a disabled key.
