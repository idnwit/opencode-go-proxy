# Console use cases

Console member/admin operations, view models, and identity ports.

## Quick start

Construct [`ConsoleUseCases`] with storage supplied by the composition root. The public interface is a typed skeleton in this revision; behavior is intentionally unimplemented.

## Mock implementation

A session verifier that rejects every token, and an identity directory echoing the requested subject into a fixed profile; useful for testing console-adjacent adapters without Clerk.

```rust
use ocp_console_usecases::{
    ConsoleError, ConsoleIdentity, IdentityDirectory, IdentityProfile, SessionToken,
    SessionVerifier,
};

/// A verifier that finds no session valid.
pub struct RejectAll;

impl SessionVerifier for RejectAll {
    async fn verify(
        &self,
        _token: &SessionToken,
    ) -> Result<Option<ConsoleIdentity>, ConsoleError> {
        Ok(None)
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
