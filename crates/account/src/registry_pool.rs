//! Registry-backed machine-admin pool inspection for the split account service.
//!
//! The account service owns no live forwarding pool. Its operator-visible
//! runtime state is the last-known state reported through pool sync
//! (`docs/specs/core/06-account-service.md` rule 5 and rule 6), joined with
//! the authoritative enablement observed while building the sync response.
//! Mutations still write storage in `AdminService`; propagation to the proxy
//! happens on the next sync round, so runtime mutation methods are deliberate
//! no-ops here rather than pretending a live pool exists in this process.

use ocp_console_usecases::PoolRuntime;
use ocp_edge_admin::PoolInspector;
use ocp_internal_api::{MeterStatusWire, MetersWire};
use ocp_kernel_keypool::{
    DisableReason, KeyId, KeyLifecycle, KeyPoolError, KeyStatus, MeterSnapshot, MeterStatus,
    UnixSeconds, UpstreamMeters,
};

use crate::sync::RuntimeRegistry;

/// Last-known operator statuses: authoritative enablement joined with the
/// runtime report of each key. Shared by the machine-admin inspector and
/// the console pool assembly so both surfaces render one truth.
fn statuses_of(registry: &RuntimeRegistry, now: UnixSeconds) -> Vec<KeyStatus> {
    registry
        .authoritative_entries()
        .into_iter()
        .map(|(key_id, enabled)| {
            let report = registry.status(&key_id);
            let cooldown_until = report.and_then(|status| status.cooldown_until_unix());
            let lifecycle = if !enabled {
                KeyLifecycle::Disabled
            } else if cooldown_until.is_some_and(|until| now < until) {
                KeyLifecycle::Cooldown
            } else {
                KeyLifecycle::Active
            };
            let (sticky, meters, invalid_observed_at) = match registry.status(&key_id) {
                Some(status) => (
                    status.sticky_sessions() as usize,
                    kernel_meters(status.meters()),
                    status.invalid_credential_observed_at_unix(),
                ),
                None => (0, UpstreamMeters::new(None, None, None), None),
            };
            let disabled_reason = (!enabled).then_some({
                if registry.invalid_latch(&key_id).is_some() {
                    DisableReason::InvalidCredential
                } else {
                    DisableReason::Manual
                }
            });
            KeyStatus::new(KeyId::new(key_id), lifecycle, sticky, meters)
                .with_cooldown_until(
                    (lifecycle == KeyLifecycle::Cooldown)
                        .then_some(cooldown_until)
                        .flatten(),
                )
                .with_disabled_reason(disabled_reason)
                .with_invalid_credential_observed_at(invalid_observed_at)
        })
        .collect()
}

/// Machine-admin pool inspector backed by the sync runtime registry.
///
/// The same handle backs the console `PoolRuntime`: the console pool page
/// renders the same last-known sync state the machine admin API reports.
#[derive(Clone)]
pub(crate) struct RegistryPoolInspector {
    registry: RuntimeRegistry,
}

impl RegistryPoolInspector {
    /// Creates an inspector over the shared sync registry.
    pub(crate) fn new(registry: RuntimeRegistry) -> Self {
        Self { registry }
    }
}

impl PoolInspector for RegistryPoolInspector {
    fn statuses(&self, now: UnixSeconds) -> Vec<KeyStatus> {
        statuses_of(&self.registry, now)
    }

    fn set_enabled(&self, _key: &KeyId, _enabled: bool) -> Result<(), KeyPoolError> {
        // The live pool belongs to the proxy. Storage was already updated by
        // AdminService; sync propagates the change within one interval.
        Ok(())
    }

    fn add_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        // Same propagation model as enablement: the authoritative storage
        // record enters the proxy pool on the next sync round.
        Ok(())
    }
}

impl PoolRuntime for RegistryPoolInspector {
    fn statuses(&self, now: UnixSeconds) -> Vec<KeyStatus> {
        statuses_of(&self.registry, now)
    }

    fn set_enabled(&self, _key: &KeyId, _enabled: bool) -> Result<(), KeyPoolError> {
        // The console use case already persisted the enablement change;
        // the next sync round applies it to the proxy's runtime pool.
        Ok(())
    }

    fn add_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        Ok(())
    }

    fn update_meters(&self, _key: &KeyId, _meters: UpstreamMeters) {
        // The account service never polls upstream; meters arrive through
        // sync reports, so polled-meter pushes have no live pool to reach.
    }

    fn last_known(&self) -> bool {
        true
    }
}

/// Converts wire meter snapshots back to kernel operator status. Wire
/// snapshots already enforce the percent invariant at deserialization.
fn kernel_meters(wire: &MetersWire) -> UpstreamMeters {
    fn convert(snapshot: Option<&ocp_internal_api::MeterSnapshotWire>) -> Option<MeterSnapshot> {
        let snapshot = snapshot?;
        let status = match snapshot.status() {
            MeterStatusWire::Ok => MeterStatus::Ok,
            MeterStatusWire::RateLimited => MeterStatus::RateLimited,
        };
        Some(MeterSnapshot::new(
            status,
            snapshot.percent(),
            snapshot.resets_at_unix(),
            snapshot.observed_at_unix(),
        ))
    }
    UpstreamMeters::new(
        convert(wire.rolling()),
        convert(wire.weekly()),
        convert(wire.monthly()),
    )
}
