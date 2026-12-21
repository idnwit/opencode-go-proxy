//! `Pool` use cases of the console application service.

use super::*;
use crate::pool as console_pool;

impl<S, U> ConsoleUseCases<S, U>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
    U: UpstreamClient,
{
    pub async fn add_provider_key(
        &self,
        identity: &ConsoleIdentity,
        secret: &str,
        provider: &str,
        config: &str,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        let catalog = self
            .provider_catalog
            .as_ref()
            .ok_or(ConsoleError::InvalidInput)?;
        catalog
            .validate(provider, secret.trim(), config)
            .map_err(|_| ConsoleError::InvalidInput)?;
        self.store_pool_key(identity, secret.trim(), Some((provider, config)))
            .await
    }

    /// Builds the admin key-pool view: runtime state, stored metadata, and
    /// cached upstream meters; admin only.
    ///
    /// `docs/specs/console/06-key-pool.md` invariant: meter unavailability
    /// never blocks pool management — poll failures degrade to `—` rows.
    pub async fn admin_pool(
        &self,
        identity: &ConsoleIdentity,
    ) -> Result<console_pool::AdminPoolView, ConsoleError> {
        require_admin(identity)?;
        let mut view = console_pool::assemble(
            self.storage(),
            self.upstream(),
            &*self.pool,
            &self.meters,
            self.now_unix(),
        )
        .await?;
        let definitions = self.provider_definitions();
        for row in &mut view.rows {
            row.supports_balance = definitions
                .iter()
                .any(|definition| definition.id == row.provider && definition.supports_balance);
        }
        Ok(view)
    }

    /// Adds one upstream key at runtime; admin only.
    ///
    /// `docs/specs/console/06-key-pool.md` actions rule 1: shape-validated,
    /// stored, and immediately active in the live pool — never rendered
    /// again. Duplicate key material conflicts: one credential must not
    /// double its round-robin weight through two entries. The list-then-write
    /// pre-check shapes the common-case error; the authoritative rejection
    /// is the storage write itself, atomic under the single storage owner.
    pub async fn add_pool_key(
        &self,
        identity: &ConsoleIdentity,
        secret: &str,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        let secret = secret.trim();
        if !console_pool::valid_upstream_key_shape(secret) {
            return Err(ConsoleError::InvalidInput);
        }
        self.store_pool_key(identity, secret, None).await
    }

    async fn store_pool_key(
        &self,
        identity: &ConsoleIdentity,
        secret: &str,
        provider: Option<(&str, &str)>,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        let existing = self
            .storage()
            .list_upstream_keys()
            .await
            .map_err(|_| ConsoleError::Backend)?;
        if existing.iter().any(|key| key.secret().expose() == secret) {
            return Err(ConsoleError::Conflict);
        }
        let id =
            ocp_kernel_keypool::KeyId::new(crate::tokens::opaque_id("ocuk_", &(self.randomness)()));
        let record = ocp_storage_contract::StoredUpstreamKey::new(
            id.clone(),
            ocp_storage_contract::UpstreamKeySecret::new(secret.to_owned()),
            true,
            self.now_unix(),
        );
        let record = match provider {
            Some((id, json)) => record
                .with_provider(id.to_owned())
                .with_config_json(Some(json.to_owned())),
            None => record,
        };
        self.storage()
            .upsert_upstream_key(&record)
            .await
            .map_err(|error| match error {
                ocp_storage_contract::StorageError::Conflict => ConsoleError::Conflict,
                _ => ConsoleError::Backend,
            })?;
        // `DuplicateKey` in the live pool means the runtime already carries
        // the id (restart divergence or retry): the net state is correct, so
        // the addition is idempotently successful. Anything else surfaces.
        match self.pool.add_key(&id) {
            Ok(()) | Err(ocp_kernel_keypool::KeyPoolError::DuplicateKey) => Ok(()),
            Err(_) => Err(ConsoleError::Backend),
        }
    }

    /// Applies operator enablement to one upstream key; admin only.
    ///
    /// Persistence is updated first, then the change propagates to the live
    /// pool so a disabled key receives no new selections within one page
    /// refresh cycle (`docs/specs/console/06-key-pool.md` invariant).
    pub async fn set_pool_key_enabled(
        &self,
        identity: &ConsoleIdentity,
        key: &ocp_kernel_keypool::KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        self.storage()
            .set_upstream_key_enabled(key, enabled, self.now_unix())
            .await
            .map_err(|error| match error {
                ocp_storage_contract::StorageError::NotFound => ConsoleError::NotFound,
                _ => ConsoleError::Backend,
            })?;
        // Propagation failures surface: `UnknownKey` here means storage and
        // the live pool diverged, and claiming success would violate the
        // invariant that a disabled key stops receiving selections.
        self.pool
            .set_enabled(key, enabled)
            .map_err(|_| ConsoleError::Backend)
    }

    /// Applies the operator `free_models_enabled` toggle to one upstream key;
    /// admin only.
    ///
    /// Persistence is updated first, then the change propagates to the live
    /// pool.
    pub async fn set_pool_key_free_models_enabled(
        &self,
        identity: &ConsoleIdentity,
        key: &ocp_kernel_keypool::KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        self.storage()
            .set_upstream_key_free_models_enabled(key, enabled)
            .await
            .map_err(map_not_found_or_backend)?;
        self.pool
            .set_free_models_enabled(key, enabled)
            .map_err(|_| ConsoleError::Backend)
    }

    /// Toggles request-body tracing for one upstream pool key; admin only.
    pub async fn set_pool_key_trace_enabled(
        &self,
        identity: &ConsoleIdentity,
        key: &ocp_kernel_keypool::KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        self.storage()
            .set_upstream_key_trace_enabled(key, enabled)
            .await
            .map_err(map_not_found_or_backend)
    }

    /// Deletes one upstream key from storage and the live pool; admin only.
    pub async fn delete_pool_key(
        &self,
        identity: &ConsoleIdentity,
        key: &ocp_kernel_keypool::KeyId,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        self.storage()
            .delete_upstream_key(key)
            .await
            .map_err(|error| match error {
                ocp_storage_contract::StorageError::NotFound => ConsoleError::NotFound,
                _ => ConsoleError::Backend,
            })?;
        match self.pool.remove_key(key) {
            Ok(()) | Err(ocp_kernel_keypool::KeyPoolError::UnknownKey) => Ok(()),
            Err(_) => Err(ConsoleError::Backend),
        }
    }

    /// Builds the pool-key usage detail (`/admin/pool/keys/{id}`); admin only.
    ///
    /// The time-series store arrives as a separate parameter because the
    /// composition root wires one storage object behind several ports: in
    /// practice the same backend answers `KeyPoolStore` and
    /// `TimeSeriesStore`, but the usecase depends on each port explicitly.
    pub async fn admin_pool_key_usage<T: ocp_storage_contract::TimeSeriesStore>(
        &self,
        identity: &ConsoleIdentity,
        key: &ocp_kernel_keypool::KeyId,
        period: Period,
        model: Option<String>,
        timeseries: &T,
    ) -> Result<crate::pool_key_usage::PoolKeyUsageView, ConsoleError> {
        let provider = self
            .storage()
            .list_upstream_keys()
            .await
            .map_err(|_| ConsoleError::Backend)?
            .iter()
            .find(|record| record.id() == key)
            .map(|record| record.provider().to_owned())
            .unwrap_or_default();
        let supports_balance = self
            .provider_definitions()
            .iter()
            .any(|definition| definition.id == provider && definition.supports_balance);
        let request = crate::pool_key_usage::PoolKeyUsageRequest {
            key: key.clone(),
            period,
            model,
            supports_balance,
        };
        crate::pool_key_usage::assemble(
            self.storage(),
            timeseries,
            &*self.pool,
            &*self.live_requests,
            identity,
            &request,
            self.now_unix(),
        )
        .await
    }

    /// Records an operator meter-refresh request for one pool key
    /// (`docs/specs/core/06-account-service.md` refresh-on-demand); admin
    /// only. Unknown keys are `NotFound` — a refresh for nothing must not
    /// pretend to be on its way.
    pub async fn admin_request_meter_refresh(
        &self,
        identity: &ConsoleIdentity,
        key: &ocp_kernel_keypool::KeyId,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        let keys = self
            .storage()
            .list_upstream_keys()
            .await
            .map_err(|_| ConsoleError::Backend)?;
        if !keys.iter().any(|record| record.id() == key) {
            return Err(ConsoleError::NotFound);
        }
        self.pool.request_meter_refresh(key);
        Ok(())
    }

    /// Reads the live provider catalog for model choices in policy editors.
    ///
    /// `docs/specs/console/02-quota.md` admin rule 3: model ids offered in
    /// the editor come from the upstream catalog, never hardcoded.
    pub async fn model_catalog(
        &self,
        identity: &ConsoleIdentity,
        credential: &ocp_upstream_contract::UpstreamCredential,
    ) -> Result<ocp_upstream_contract::ModelCatalog, ConsoleError> {
        require_admin(identity)?;
        self.upstream
            .model_catalog(credential)
            .await
            .map_err(|_| ConsoleError::Backend)
    }
}
