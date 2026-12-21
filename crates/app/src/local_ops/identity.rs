//! `identity` area of the local console operations.

use super::LocalConsole;
use ocp_account::{provision_member, resolve_member};
use ocp_console_usecases::{
    ConsoleError, ConsoleIdentity, IdentityDirectory, SessionToken, SessionVerdict, SessionVerifier,
};
use ocp_storage_contract::{
    AccountStore, AliasStore, KeyPoolStore, QuotaStore, TimeSeriesStore, UsageStore,
};

impl<S, V> LocalConsole<S, V>
where
    S: AccountStore
        + UsageStore
        + QuotaStore
        + KeyPoolStore
        + AliasStore
        + TimeSeriesStore
        + Clone
        + Send
        + Sync
        + 'static,
    V: SessionVerifier + IdentityDirectory + Send + Sync + 'static,
{
    pub(super) async fn op_verify(
        &self,
        token: SessionToken,
    ) -> Result<SessionVerdict, ConsoleError> {
        SessionVerifier::verify(&self.identity, &token).await
    }

    pub(super) async fn op_resolve_handshake(
        &self,
        token: String,
    ) -> Result<Vec<String>, ConsoleError> {
        SessionVerifier::resolve_handshake(&self.identity, &token).await
    }

    pub(super) async fn op_provision(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<ConsoleIdentity, ConsoleError> {
        let user = identity.user_id().clone();
        let org_role = identity.org_role().map(str::to_owned);
        // Cheap path first: an existing member returns before profile shape
        // is validated, so existing members cost no directory call. A
        // verified email claim is sufficient for a new member too; display
        // name falls back to it per `01-identity.md`.
        let email = identity.email().unwrap_or("");
        let first = provision_member(
            &self.account,
            user.as_str(),
            user.as_str(),
            email,
            email,
            org_role.as_deref(),
        )
        .await;
        match first {
            Ok(()) => {}
            Err(ConsoleError::InvalidInput) => {
                let profile = IdentityDirectory::profile(&self.identity, user.as_str()).await?;
                provision_member(
                    &self.account,
                    user.as_str(),
                    profile.subject(),
                    profile.email(),
                    profile.display_name(),
                    org_role.as_deref(),
                )
                .await?;
            }
            Err(error) => return Err(error),
        }
        let resolved = resolve_member(&self.account, user.as_str()).await?;
        Ok(
            ConsoleIdentity::new(user, resolved.role(), identity.session_id().to_owned())
                .with_email(identity.email().map(str::to_owned))
                .with_org_role(identity.org_role().map(str::to_owned)),
        )
    }

    pub(super) async fn op_revoke_session(&self, session_id: String) -> Result<(), ConsoleError> {
        IdentityDirectory::revoke_session(&self.identity, &session_id).await
    }
}
