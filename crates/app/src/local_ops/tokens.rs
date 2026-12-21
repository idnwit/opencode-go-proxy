//! `tokens` area of the local console operations.

use super::LocalConsole;
use ocp_console_usecases::{
    ConsoleError, ConsoleIdentity, IdentityDirectory, SessionVerifier, TokenCreation, TokenRow,
};
use ocp_kernel_accounts::{DownstreamKeyId, TokenName, UserId};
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
    pub(super) async fn op_list_tokens(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<Vec<TokenRow>, ConsoleError> {
        self.account.usecases.list_tokens(&identity).await
    }

    pub(super) async fn op_create_token(
        &self,
        identity: ConsoleIdentity,
        name: TokenName,
    ) -> Result<TokenCreation, ConsoleError> {
        self.account.usecases.create_token(&identity, name).await
    }

    pub(super) async fn op_revoke_token(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        self.account.usecases.revoke_token(&identity, &token).await
    }

    pub(super) async fn op_regenerate_token(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
    ) -> Result<TokenCreation, ConsoleError> {
        self.account
            .usecases
            .regenerate_token(&identity, &token)
            .await
    }

    pub(super) async fn op_admin_revoke_token(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        token: DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .admin_revoke_token(&identity, &user, &token)
            .await
    }
}
