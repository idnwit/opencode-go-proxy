//! Console pool runtime over the account core's last-known sync state.
//!
//! The console service owns no live forwarding pool. Mutations persist to
//! storage in the console use case and reach the proxy on the next sync round
//! (`docs/specs/core/06-account-service.md` pool-sync rules 5 and 6), so the
//! runtime mutation methods are deliberate no-ops here rather than pretending
//! a live pool exists in this process.

use std::collections::HashSet;

use ocp_account::RuntimeRegistry;
use ocp_console_usecases::PoolRuntime;
use ocp_kernel_keypool::{KeyId, KeyPoolError, KeyStatus, UnixSeconds, UpstreamMeters};
use ocp_upstream_contract::PricedModel;

/// Console [`PoolRuntime`] backed by the sync runtime registry.
pub(crate) struct RegistryPoolInspector {
    registry: RuntimeRegistry,
}

impl RegistryPoolInspector {
    /// Creates an inspector over the shared sync registry.
    pub(crate) fn new(registry: RuntimeRegistry) -> Self {
        Self { registry }
    }
}

impl PoolRuntime for RegistryPoolInspector {
    fn statuses(&self, now: UnixSeconds) -> Vec<KeyStatus> {
        self.registry.key_statuses(now)
    }

    fn request_meter_refresh(&self, key: &KeyId) {
        self.registry.request_meter_refresh(key.as_str());
    }

    fn priced_models(&self, key: &KeyId) -> Vec<PricedModel> {
        self.registry.priced_models(key)
    }

    fn set_enabled(&self, _key: &KeyId, _enabled: bool) -> Result<(), KeyPoolError> {
        // The console use case already persisted the enablement change;
        // the next sync round applies it to the proxy's runtime pool.
        Ok(())
    }

    fn set_free_models_enabled(&self, _key: &KeyId, _enabled: bool) -> Result<(), KeyPoolError> {
        // Persisted by the console use case; next sync round applies it.
        Ok(())
    }

    fn add_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        Ok(())
    }

    fn remove_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        Ok(())
    }

    fn update_meters(&self, _key: &KeyId, _meters: UpstreamMeters) {
        // The console service never polls upstream; meters arrive through
        // sync reports, so polled-meter pushes have no live pool to reach.
    }

    fn last_known(&self) -> bool {
        true
    }

    fn free_models(&self, provider: &str) -> HashSet<String> {
        self.registry.free_models(provider)
    }
}
