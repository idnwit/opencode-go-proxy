//! `ConsoleAliasOperations` implementation over the in-process [`ConsoleWeb`].
//!
//! The capability trait is separate from [`crate::ops::ConsoleOperations`], so
//! this implementation can live with the alias operations without macro-expanded
//! partial impls.

use ocp_console_usecases::{
    AdminAliasView, AdminAliasesView, ConsoleError, ConsoleIdentity, IdentityDirectory,
    SessionVerifier,
};
use ocp_storage_contract::{
    AccountStore, AliasStore, KeyPoolStore, QuotaStore, TimeSeriesStore, UsageStore,
};
use ocp_upstream_contract::UpstreamClient;

use crate::ConsoleWeb;
use crate::ops::ConsoleAliasOperations;

impl<S, U, V> ConsoleAliasOperations for ConsoleWeb<S, U, V>
where
    S: AccountStore
        + UsageStore
        + QuotaStore
        + KeyPoolStore
        + AliasStore
        + TimeSeriesStore
        + Send
        + Sync
        + 'static,
    U: UpstreamClient + Send + Sync + 'static,
    V: SessionVerifier + IdentityDirectory + Send + Sync + 'static,
{
    async fn aliases_view(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<AdminAliasesView, ConsoleError> {
        self.usecases().admin_aliases(&identity).await
    }

    async fn alias_detail(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> Result<AdminAliasView, ConsoleError> {
        self.usecases().admin_alias(&identity, &id).await
    }

    async fn alias_shadowed(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> Result<Vec<String>, ConsoleError> {
        self.usecases().alias_shadowed(&identity, &id).await
    }

    async fn create_alias(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> Result<(), ConsoleError> {
        self.usecases().create_alias(&identity, &id).await
    }

    async fn add_alias_target(
        &self,
        identity: ConsoleIdentity,
        id: String,
        provider: String,
        model: String,
        weight: u32,
        native_stop: bool,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .add_alias_target(&identity, &id, &provider, &model, weight, native_stop)
            .await
    }

    async fn set_alias_target_native_stop(
        &self,
        identity: ConsoleIdentity,
        id: String,
        provider: String,
        model: String,
        native_stop: bool,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .set_alias_target_native_stop(&identity, &id, &provider, &model, native_stop)
            .await
    }

    async fn set_alias_target_weight(
        &self,
        identity: ConsoleIdentity,
        id: String,
        provider: String,
        model: String,
        weight: u32,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .set_alias_target_weight(&identity, &id, &provider, &model, weight)
            .await
    }

    async fn remove_alias_target(
        &self,
        identity: ConsoleIdentity,
        id: String,
        provider: String,
        model: String,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .remove_alias_target(&identity, &id, &provider, &model)
            .await
    }

    async fn set_alias_enabled(
        &self,
        identity: ConsoleIdentity,
        id: String,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .set_alias_enabled(&identity, &id, enabled)
            .await
    }

    async fn delete_alias(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> Result<(), ConsoleError> {
        self.usecases().delete_alias(&identity, &id).await
    }
}
