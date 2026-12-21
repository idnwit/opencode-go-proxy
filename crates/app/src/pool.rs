//! Runtime key-pool inspection bridge between forwarding and feature services.
//!
//! One `ForwardPoolInspector` handle serves the console use cases
//! (`ocp_console_usecases::PoolRuntime`) in the single-process dev/test
//! composition: the forwarding pool is the single owner of runtime key state,
//! and every operator mutation propagates here.

use std::collections::HashSet;
use std::sync::Arc;

use ocp_console_usecases::PoolRuntime;
use ocp_edge_forward::SharedAliases;
use ocp_kernel_keypool::{KeyId, KeyPoolError, KeyStatus, UnixSeconds, UpstreamMeters};
use ocp_storage_contract::AliasDefinition;
use ocp_upstream_contract::PricedModel;

use crate::ProductionForwarder;
use crate::shared_upstream::PROVIDER_OPENCODE_GO;

/// Console pool runtime backed by the forwarding service's one owned pool.
pub(crate) struct ForwardPoolInspector {
    forwarder: Arc<ProductionForwarder>,
    aliases: SharedAliases,
}

impl ForwardPoolInspector {
    /// Creates the inspector over the live forwarder and alias table.
    pub(crate) fn new(forwarder: Arc<ProductionForwarder>, aliases: SharedAliases) -> Self {
        Self { forwarder, aliases }
    }
}

impl PoolRuntime for ForwardPoolInspector {
    fn statuses(&self, now: UnixSeconds) -> Vec<KeyStatus> {
        self.forwarder.pool_statuses(now)
    }

    fn set_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        self.forwarder.set_pool_enabled(key, enabled)
    }

    fn set_free_models_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        self.forwarder.set_pool_free_models_enabled(key, enabled)
    }

    fn add_key(&self, key: &KeyId) -> Result<(), KeyPoolError> {
        self.forwarder.add_pool_key(key.clone())
    }

    fn remove_key(&self, key: &KeyId) -> Result<(), KeyPoolError> {
        self.forwarder.remove_pool_key(key)
    }

    fn update_meters(&self, key: &KeyId, meters: UpstreamMeters) {
        self.forwarder.update_pool_meters(key, meters);
    }

    fn priced_models(&self, key: &KeyId) -> Vec<PricedModel> {
        self.forwarder.priced_models_for_key(key)
    }

    fn sync_aliases(&self, aliases: Vec<AliasDefinition>) {
        self.aliases.replace_definitions(aliases);
    }

    fn free_models(&self, provider: &str) -> HashSet<String> {
        // The single-process composition wires exactly one provider partition.
        // Other registered provider ids have no keys here, so they must not
        // borrow this partition's free-model set.
        if provider == PROVIDER_OPENCODE_GO {
            self.forwarder.free_models()
        } else {
            HashSet::new()
        }
    }
}
