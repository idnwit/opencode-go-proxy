//! `pool` area of the local console operations.

use super::LocalConsole;
use ocp_console_usecases::{
    AdminPoolView, ConsoleError, ConsoleIdentity, IdentityDirectory, Period, SessionVerifier,
};
use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_keypool::KeyId;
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
    pub(super) async fn op_pool_view(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<AdminPoolView, ConsoleError> {
        self.account.usecases.admin_pool(&identity).await
    }

    pub(super) fn op_provider_definitions(&self) -> Vec<ocp_upstream_contract::ProviderDefinition> {
        self.account.usecases.provider_definitions()
    }

    pub(super) async fn op_add_provider_key(
        &self,
        identity: ConsoleIdentity,
        secret: String,
        provider: String,
        config: String,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .add_provider_key(&identity, &secret, &provider, &config)
            .await
    }

    pub(super) async fn op_add_pool_key(
        &self,
        identity: ConsoleIdentity,
        secret: String,
    ) -> Result<(), ConsoleError> {
        self.account.usecases.add_pool_key(&identity, &secret).await
    }

    pub(super) async fn op_set_pool_key_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .set_pool_key_enabled(&identity, &key, enabled)
            .await
    }

    pub(super) async fn op_set_pool_key_free_models_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .set_pool_key_free_models_enabled(&identity, &key, enabled)
            .await
    }

    pub(super) async fn op_set_member_role(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        role: ocp_kernel_accounts::Role,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .set_member_role(&identity, &user, role)
            .await
    }

    pub(super) async fn op_set_member_enabled(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .set_member_enabled(&identity, &user, enabled)
            .await
    }

    pub(super) async fn op_set_member_trace_enabled(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .set_member_trace_enabled(&identity, &user, enabled)
            .await
    }

    pub(super) async fn op_set_token_trace_enabled(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .set_token_trace_enabled(&identity, &token, enabled)
            .await
    }

    pub(super) async fn op_set_pool_key_trace_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .set_pool_key_trace_enabled(&identity, &key, enabled)
            .await
    }

    pub(super) async fn op_delete_pool_key(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
    ) -> Result<(), ConsoleError> {
        self.account.usecases.delete_pool_key(&identity, &key).await
    }

    pub(super) async fn op_pool_key_usage(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        period: Period,
        model: Option<String>,
    ) -> Result<ocp_console_usecases::PoolKeyUsageView, ConsoleError> {
        // The account core's one storage object backs both the key-pool and
        // time-series ports; the usecase still depends on each explicitly.
        self.account
            .usecases
            .admin_pool_key_usage(&identity, &key, period, model, &self.account.storage)
            .await
    }

    pub(super) async fn op_pool_key_meter_refresh(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .admin_request_meter_refresh(&identity, &key)
            .await
    }
}
