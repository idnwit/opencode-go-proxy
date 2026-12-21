//! `Token` use cases of the console application service.

use super::*;
use crate::tokens as token_ops;

impl<S, U> ConsoleUseCases<S, U>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
    U: UpstreamClient,
{
    /// Creates one self-service downstream token, returning plaintext once.
    pub async fn create_token(
        &self,
        identity: &ConsoleIdentity,
        name: TokenName,
    ) -> Result<TokenCreation, ConsoleError> {
        token_ops::create(
            self.storage(),
            identity.user_id(),
            name,
            &self.randomness,
            self.now_unix(),
        )
        .await
    }

    /// Lists the member's token rows in masked form.
    pub async fn list_tokens(
        &self,
        identity: &ConsoleIdentity,
    ) -> Result<Vec<TokenRow>, ConsoleError> {
        token_ops::list_rows(self.storage(), identity.user_id(), self.now_unix()).await
    }

    /// Revokes one downstream token owned by the member.
    pub async fn revoke_token(
        &self,
        identity: &ConsoleIdentity,
        token: &DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        token_ops::revoke(self.storage(), identity.user_id(), token).await
    }

    /// Regenerates one active downstream token owned by the member, returning
    /// the replacement plaintext once.
    pub async fn regenerate_token(
        &self,
        identity: &ConsoleIdentity,
        token: &DownstreamKeyId,
    ) -> Result<TokenCreation, ConsoleError> {
        token_ops::regenerate(
            self.storage(),
            identity.user_id(),
            token,
            &self.randomness,
            self.now_unix(),
        )
        .await
    }

    /// Revokes one token of any member; admin only.
    ///
    /// `docs/specs/console/03-member-tokens.md` self-service rule 2: admins
    /// may revoke any member's token. Ownership is still verified against the
    /// target member's token list, so a token id never crosses members.
    pub async fn admin_revoke_token(
        &self,
        identity: &ConsoleIdentity,
        user: &UserId,
        token: &DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        token_ops::revoke(self.storage(), user, token).await
    }
}
