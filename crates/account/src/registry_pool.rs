//! Registry-backed console pool inspection over last-known sync state.
//!
//! The console service owns no live forwarding pool. Its operator-visible
//! runtime state is the last-known state reported through pool sync
//! (`docs/specs/core/06-account-service.md` pool-sync rules 5 and 6), joined
//! with the authoritative enablement observed while building the sync
//! response. Mutations persist to storage; propagation to the proxy happens
//! on the next sync round, so runtime mutation methods are deliberate no-ops
//! here rather than pretending a live pool exists in this process.

use ocp_console_usecases::PoolRuntime;
use ocp_internal_api::{MeterStatusWire, MetersWire};
use ocp_kernel_keypool::{
    DisableReason, KeyId, KeyLifecycle, KeyPoolError, KeyStatus, MeterSnapshot, MeterStatus,
    UnixSeconds, UpstreamMeters,
};

use crate::sync::RuntimeRegistry;

/// Last-known operator statuses: authoritative enablement joined with the
/// runtime report of each key. The console pool assembly renders this truth.
fn statuses_of(registry: &RuntimeRegistry, now: UnixSeconds) -> Vec<KeyStatus> {
    registry
        .authoritative_entries()
        .into_iter()
        .map(|(key_id, enabled, free_models_enabled, cause)| {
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
            let disabled_reason = (!enabled).then_some(cause.unwrap_or(DisableReason::Manual));
            KeyStatus::new(KeyId::new(key_id), lifecycle, sticky, meters)
                .with_cooldown_until(
                    (lifecycle == KeyLifecycle::Cooldown)
                        .then_some(cooldown_until)
                        .flatten(),
                )
                .with_disabled_reason(disabled_reason)
                .with_invalid_credential_observed_at(invalid_observed_at)
                .with_free_models_enabled(free_models_enabled)
        })
        .collect()
}

/// Console `PoolRuntime` backed by the sync runtime registry.
///
/// The console pool page renders the last-known sync state; the live pool
/// belongs to the proxy.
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

impl PoolRuntime for RegistryPoolInspector {
    fn statuses(&self, now: UnixSeconds) -> Vec<KeyStatus> {
        statuses_of(&self.registry, now)
    }

    fn request_meter_refresh(&self, key: &KeyId) {
        self.registry.request_meter_refresh(key.as_str());
    }

    fn priced_models(&self, key: &KeyId) -> Vec<ocp_upstream_contract::PricedModel> {
        use ocp_upstream_contract::{ModelPricing, PriceRate, PricedModel};
        let split = |rate: &ocp_internal_api::PriceRateWire| match &rate.offpeak {
            Some(offpeak) => PriceRate::split(rate.peak.clone(), offpeak.clone()),
            None => PriceRate::flat(rate.peak.clone()),
        };
        self.registry
            .status(key.as_str())
            .map(|status| {
                status
                    .models()
                    .iter()
                    .map(|model| {
                        let pricing = (model.input.is_some()
                            || model.cache_read.is_some()
                            || model.output.is_some())
                        .then(|| ModelPricing {
                            input: model.input.as_ref().map(split),
                            cache_read: model.cache_read.as_ref().map(split),
                            output: model.output.as_ref().map(split),
                        });
                        PricedModel::new(model.id.clone(), model.name.clone(), pricing)
                    })
                    .collect()
            })
            .unwrap_or_default()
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
    .with_availability(wire.availability().map(|snapshot| {
        ocp_kernel_keypool::AvailabilitySnapshot {
            available: snapshot.available,
            observed_at_unix: snapshot.observed_at_unix,
            balances: snapshot.balances.clone(),
        }
    }))
}
