//! Runtime key-pool inspection bridge between forwarding and feature services.
//!
//! One `ForwardPoolInspector` handle serves both the machine admin service
//! (`ocp_edge_admin::PoolInspector`) and the console use cases
//! (`ocp_console_usecases::PoolRuntime`): the forwarding pool is the single
//! owner of runtime key state, and every operator mutation propagates here.

use std::sync::Arc;

use ocp_console_usecases::PoolRuntime;
use ocp_edge_admin::PoolInspector;
use ocp_kernel_keypool::{KeyId, KeyPoolError, KeyStatus, UnixSeconds, UpstreamMeters};

use crate::ProductionForwarder;

/// Admin-facing inspector backed by the forwarding service's one owned pool.
pub(crate) struct ForwardPoolInspector {
    forwarder: Arc<ProductionForwarder>,
}

impl ForwardPoolInspector {
    /// Creates the inspector over the live forwarder.
    pub(crate) fn new(forwarder: Arc<ProductionForwarder>) -> Self {
        Self { forwarder }
    }
}

impl PoolInspector for ForwardPoolInspector {
    fn statuses(&self, now: UnixSeconds) -> Vec<KeyStatus> {
        self.forwarder.pool_statuses(now)
    }

    fn set_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        self.forwarder.set_pool_enabled(key, enabled)
    }

    fn add_key(&self, key: &KeyId) -> Result<(), KeyPoolError> {
        self.forwarder.add_pool_key(key.clone())
    }
}

impl PoolRuntime for ForwardPoolInspector {
    fn statuses(&self, now: UnixSeconds) -> Vec<KeyStatus> {
        self.forwarder.pool_statuses(now)
    }

    fn set_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        self.forwarder.set_pool_enabled(key, enabled)
    }

    fn add_key(&self, key: &KeyId) -> Result<(), KeyPoolError> {
        self.forwarder.add_pool_key(key.clone())
    }

    fn update_meters(&self, key: &KeyId, meters: UpstreamMeters) {
        self.forwarder.update_pool_meters(key, meters);
    }
}
