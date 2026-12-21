//! `ConsoleAliasOperations` implementation over [`LocalConsole`].

use super::LocalConsole;
use ocp_console_usecases::{
    AdminAliasView, AdminAliasesView, ConsoleError, ConsoleIdentity, IdentityDirectory,
    SessionVerifier,
};
use ocp_console_web::ConsoleAliasOperations;
use ocp_storage_contract::{
    AccountStore, AliasStore, KeyPoolStore, QuotaStore, TimeSeriesStore, UsageStore,
};

impl<S, V> ConsoleAliasOperations for LocalConsole<S, V>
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
    async fn aliases_view(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<AdminAliasesView, ConsoleError> {
        self.account.usecases.admin_aliases(&identity).await
    }

    async fn alias_detail(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> Result<AdminAliasView, ConsoleError> {
        self.account.usecases.admin_alias(&identity, &id).await
    }

    async fn alias_shadowed(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> Result<Vec<String>, ConsoleError> {
        self.account.usecases.alias_shadowed(&identity, &id).await
    }

    async fn create_alias(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> Result<(), ConsoleError> {
        self.account.usecases.create_alias(&identity, &id).await
    }

    async fn add_alias_target(
        &self,
        identity: ConsoleIdentity,
        id: String,
        provider: String,
        model: String,
        weight: u32,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .add_alias_target(&identity, &id, &provider, &model, weight)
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
        self.account
            .usecases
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
        self.account
            .usecases
            .remove_alias_target(&identity, &id, &provider, &model)
            .await
    }

    async fn set_alias_enabled(
        &self,
        identity: ConsoleIdentity,
        id: String,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .set_alias_enabled(&identity, &id, enabled)
            .await
    }

    async fn delete_alias(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> Result<(), ConsoleError> {
        self.account.usecases.delete_alias(&identity, &id).await
    }
}
