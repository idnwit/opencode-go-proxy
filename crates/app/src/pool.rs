//! Runtime key-pool inspection bridge between forwarding and machine admin.

use std::sync::Arc;

use ocp_edge_admin::PoolInspector;
use ocp_kernel_keypool::{KeyId, KeyStatus, UnixSeconds};

use crate::ProductionForwarder;

/// Admin-facing inspector backed by the forwarding service's one owned pool.
pub(crate) struct ForwardPoolInspector {
    forwarder: Arc<ProductionForwarder>,
    configured_keys: Vec<KeyId>,
}

impl ForwardPoolInspector {
    /// Creates the inspector over the configured key ids and live forwarder.
    pub(crate) fn new(forwarder: Arc<ProductionForwarder>, configured_keys: Vec<KeyId>) -> Self {
        Self {
            forwarder,
            configured_keys,
        }
    }
}

impl PoolInspector for ForwardPoolInspector {
    fn statuses(&self, now: UnixSeconds) -> Vec<KeyStatus> {
        self.configured_keys
            .iter()
            .filter_map(|key| self.forwarder.pool_status(key, now))
            .collect()
    }

    fn set_enabled(&self, key: &KeyId, enabled: bool) {
        self.forwarder.set_pool_enabled(key, enabled);
    }
}
