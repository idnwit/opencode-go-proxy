//! Alias administration use cases: list/detail views and audited,
//! version-guarded mutations. See `aliases` for the assembly itself.

use ocp_storage_contract::{
    AccountStore, AliasStore, AliasTarget, KeyPoolStore, QuotaStore, UsageStore,
};
use ocp_upstream_contract::UpstreamClient;

use crate::aliases::{
    AdminAliasView, AdminAliasesView, add_target, alias_detail, aliases_view, create_alias,
    delete_alias, edit_target, remove_target, set_enabled, shadowed_ids,
};
use crate::{ConsoleError, ConsoleIdentity};

use super::{ConsoleUseCases, require_admin};

impl<S, U> ConsoleUseCases<S, U>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + AliasStore,
    U: UpstreamClient,
{
    /// Registered provider ids in catalog order.
    pub fn provider_ids(&self) -> Vec<String> {
        self.provider_definitions()
            .into_iter()
            .map(|definition| definition.id)
            .collect()
    }

    fn alias_audit_id(&self) -> String {
        crate::tokens::opaque_id("algaud_", &(self.randomness)())
    }

    /// Installs the servable alias set into a local routing runtime.
    ///
    /// Two-service consoles leave `sync_aliases` a no-op; the single-process
    /// composition applies it immediately. A storage read failure leaves the
    /// last-known routing table in place: the mutation already succeeded and
    /// the next edit or boot reseeds it.
    async fn refresh_alias_runtime(&self) {
        let Ok(aliases) = self.storage().list_aliases().await else {
            // The mutation already succeeded; a stale local routing table is
            // repaired by the next edit or the next boot reseed.
            return;
        };
        let definitions = aliases
            .iter()
            .filter(|alias| alias.enabled())
            .filter_map(|alias| alias.definition().ok())
            .collect();
        self.pool.sync_aliases(definitions);
    }

    async fn after_alias_change(
        &self,
        result: Result<(), ConsoleError>,
    ) -> Result<(), ConsoleError> {
        if result.is_ok() {
            self.refresh_alias_runtime().await;
        }
        result
    }

    /// Builds the model-alias list page; admin only.
    pub async fn admin_aliases(
        &self,
        identity: &ConsoleIdentity,
    ) -> Result<AdminAliasesView, ConsoleError> {
        require_admin(identity)?;
        aliases_view(
            self.storage(),
            &*self.pool,
            &self.provider_ids(),
            self.now_unix(),
        )
        .await
    }

    /// Builds one alias detail page; admin only.
    pub async fn admin_alias(
        &self,
        identity: &ConsoleIdentity,
        id: &str,
    ) -> Result<AdminAliasView, ConsoleError> {
        require_admin(identity)?;
        alias_detail(
            self.storage(),
            &*self.pool,
            &self.provider_ids(),
            id,
            self.now_unix(),
        )
        .await
    }

    /// Returns every catalog or provider id the candidate alias id overlaps.
    pub async fn alias_shadowed(
        &self,
        identity: &ConsoleIdentity,
        id: &str,
    ) -> Result<Vec<String>, ConsoleError> {
        require_admin(identity)?;
        shadowed_ids(
            self.storage(),
            &*self.pool,
            &self.provider_ids(),
            id,
            self.now_unix(),
        )
        .await
    }

    /// Creates an empty alias draft; targets are edited on its detail page.
    pub async fn create_alias(
        &self,
        identity: &ConsoleIdentity,
        id: &str,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        let result = create_alias(
            self.storage(),
            &self.provider_ids(),
            identity.user_id(),
            id,
            &self.alias_audit_id(),
            self.now_unix(),
        )
        .await;
        self.after_alias_change(result).await
    }

    /// Adds one weighted target; admin only.
    pub async fn add_alias_target(
        &self,
        identity: &ConsoleIdentity,
        id: &str,
        provider: &str,
        model: &str,
        weight: u32,
        native_stop: bool,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        let target = AliasTarget::new(provider, model, weight)
            .map_err(|_| ConsoleError::InvalidInput)?
            .with_native_stop(native_stop);
        let result = add_target(
            self.storage(),
            &*self.pool,
            &self.provider_ids(),
            identity.user_id(),
            id,
            target,
            &self.alias_audit_id(),
            self.now_unix(),
        )
        .await;
        self.after_alias_change(result).await
    }

    /// Replaces one target's weight; admin only.
    pub async fn set_alias_target_weight(
        &self,
        identity: &ConsoleIdentity,
        id: &str,
        provider: &str,
        model: &str,
        weight: u32,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        let result = edit_target(
            self.storage(),
            identity.user_id(),
            id,
            provider,
            model,
            |target| target.with_weight(weight),
            &self.alias_audit_id(),
            self.now_unix(),
        )
        .await;
        self.after_alias_change(result).await
    }

    /// Sets whether one target's upstream applies stop sequences; admin only.
    pub async fn set_alias_target_native_stop(
        &self,
        identity: &ConsoleIdentity,
        id: &str,
        provider: &str,
        model: &str,
        native_stop: bool,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        let result = edit_target(
            self.storage(),
            identity.user_id(),
            id,
            provider,
            model,
            |target| target.with_native_stop(native_stop),
            &self.alias_audit_id(),
            self.now_unix(),
        )
        .await;
        self.after_alias_change(result).await
    }

    /// Removes one target; admin only.
    pub async fn remove_alias_target(
        &self,
        identity: &ConsoleIdentity,
        id: &str,
        provider: &str,
        model: &str,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        let result = remove_target(
            self.storage(),
            identity.user_id(),
            id,
            provider,
            model,
            &self.alias_audit_id(),
            self.now_unix(),
        )
        .await;
        self.after_alias_change(result).await
    }

    /// Enables or disables one alias; admin only. A disabled alias stays
    /// stored but leaves the sync payload, so the proxy drops it within one
    /// sync interval.
    pub async fn set_alias_enabled(
        &self,
        identity: &ConsoleIdentity,
        id: &str,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        let result = set_enabled(
            self.storage(),
            identity.user_id(),
            id,
            enabled,
            &self.alias_audit_id(),
            self.now_unix(),
        )
        .await;
        self.after_alias_change(result).await
    }

    /// Deletes one alias; admin only.
    pub async fn delete_alias(
        &self,
        identity: &ConsoleIdentity,
        id: &str,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        let result = delete_alias(
            self.storage(),
            identity.user_id(),
            id,
            &self.alias_audit_id(),
            self.now_unix(),
        )
        .await;
        self.after_alias_change(result).await
    }
}
