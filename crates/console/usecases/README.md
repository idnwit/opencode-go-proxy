# Console use cases

Console member/admin operations, view models, and identity ports.

## Quick start

Construct [`ConsoleUseCases`] with storage, upstream, injected randomness, and
injected clock supplied by the composition root. All view assemblies are
pure-ish functions over the storage ports; time and randomness are never read
directly.

## Mock implementation

A session verifier rejecting every token, and an identity directory echoing
the requested subject into a fixed profile; useful for testing
console-adjacent adapters without Clerk.

```rust
use ocp_console_usecases::{
    ConsoleError, ConsoleIdentity, IdentityDirectory, IdentityProfile, SessionToken,
    SessionVerdict, SessionVerifier,
};

/// A verifier that finds no session valid.
pub struct RejectAll;

impl SessionVerifier for RejectAll {
    async fn verify(
        &self,
        _token: &SessionToken,
    ) -> Result<SessionVerdict, ConsoleError> {
        Ok(SessionVerdict::Invalid)
    }
}

/// A directory returning a fixed profile for any subject and accepting revocations.
pub struct StubDirectory;

impl IdentityDirectory for StubDirectory {
    async fn profile(&self, subject: &str) -> Result<IdentityProfile, ConsoleError> {
        Ok(IdentityProfile::new(
            subject.to_string(),
            "stub@example.com".to_string(),
            "Stub User".to_string(),
        ))
    }

    async fn revoke_session(&self, _session_id: &str) -> Result<(), ConsoleError> {
        Ok(())
    }
}
```

## Tested behaviors

Quota composition and enforcement-adjacent logic:

- virtual quota composition cross-checked against the kernel `virtual_quota` oracle, including unlimited-dominates and finite-sums cases
- zero-source members surface as blocked in dashboard summaries
- cache-read tokens count toward token dimensions at face value in usage totals
- quota meter thresholds: green under 80%, amber from 80%, red at 100%

Teams, memberships, and history filters:

- duplicate team names conflict on create and rename; updates preserve the team id and creation time
- team deletion removes memberships atomically and rejects unknown teams with not found
- team detail lists active non-member roster candidates by display name/email and excludes current or disabled members
- team month burn and member rows sum estimated cost micro-USD alongside tokens
- memberships referencing unknown members or teams are rejected
- request-history filters for model, token, and date range exclude non-matching rows end-to-end

Token lifecycle:

- token creation returns shaped plaintext once and listings never contain it
- the 20-active-token bound rejects the 21st creation
- duplicate active names conflict per member
- revocation is ownership-checked: foreign members get not-found
- admins may revoke any member's token through the same ownership-checked path; members cannot use the admin path
- lazy provisioning fetches the identity-backend profile only for a new member whose claims carry no valid email; admin comes only from the bootstrap email list, never from the claimed role
- revoked tokens stay visible inside the 30-day window, dimmed

History and pagination:

- cursor pagination walks pages without overlap and ends cursor-less
- malformed cursors restart from the newest record
- model, status, token, and date filters apply to every row

Admin flows:

- fleet views rank members by tokens with shares summing to fleet totals and resolve roster display names/emails with id fallback
- member detail and member list expose cost-total progress including cost caps
- admin endpoints forbid members with `console_forbidden`
- team add/remove moves effective quota immediately, including remove-twice not-found
- private policy editing round-trips through storage and requires admin

Key pool:

- pool assembly joins stored metadata, runtime state, and upstream meters into rows
- meter polls cache per key for 60 seconds; a second load within the TTL does not refetch
- failed meter polls degrade to absent meters, never fabricated zeros
- stale meter snapshots age out of both live and last-known rendering at the 600-second staleness boundary
- disabled keys are not polled; cooldown rows carry remaining seconds
- masked forms show the `oc_sk_` prefix with body fragments, never full material
- add-key validates shape, rejects duplicate material, and propagates to the runtime pool
- concurrent duplicate additions of one secret resolve to exactly one success and one conflict through atomic storage enforcement
- enablement persists first, then propagates to the runtime pool; propagation failures surface instead of pretending success
- polled rate-limited meters land in the real kernel pool: selection exhausts a single rate-limited key and releases it after the 600-second staleness window
- a failed re-poll never clears meters already pushed into the runtime pool
- every pool operation requires the admin role
- existing-member provisioning refreshes role changes from freshly verified inputs without another identity-directory call
- alias views renormalize effective shares over last-known availability and render `—` (never zero) when runtime data is missing
- alias mutations reject invalid ids, provider-id collisions, unknown catalog models, duplicate targets, and more than 16 targets; every change appends an audit entry
- one target edit replaces the weight or the native-stop flag and leaves the rest of the target unchanged
- admin upgrade changes only the stored role
- pool-key error rate and traffic share stay key-level under a model filter, and a just-disabled key shows disabled before the next sync
