//! Registry-backed console pool inspection over last-known sync state.
//!
//! The console service owns no live forwarding pool. Its operator-visible
//! runtime state is the last-known state reported through pool sync
//! (`docs/specs/core/06-account-service.md` pool-sync rules 5 and 6), joined
//! with the authoritative enablement observed while building the sync
//! response. Mutations persist to storage; propagation to the proxy happens
//! on the next sync round, so runtime mutation methods are deliberate no-ops
//! here rather than pretending a live pool exists in this process.

use std::collections::HashSet;

use ocp_console_usecases::PoolRuntime;
use ocp_internal_api::{MeterStatusWire, MetersWire, PriceRateWire};
use ocp_kernel_keypool::{
    DisableReason, KeyId, KeyLifecycle, KeyPoolError, KeyStatus, MeterSnapshot, MeterStatus,
    UnixSeconds, UpstreamMeters,
};
use ocp_upstream_contract::{ModelPricing, PriceRate, PricedModel};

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

    fn priced_models(&self, key: &KeyId) -> Vec<PricedModel> {
        let split = |rate: &PriceRateWire| match &rate.offpeak {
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

    /// Derives free-model ids from last-known catalog pricing for one
    /// provider. The upstream free-model call is provider behavior the console
    /// cannot make, so this uses only synced display data; entries without
    /// complete zero input/output pricing stay unknown and are not claimed free.
    fn free_models(&self, provider: &str) -> HashSet<String> {
        let mut free = HashSet::new();
        for key_id in self.registry.key_ids_for_provider(provider) {
            free.extend(free_models_for(&self.priced_models(&KeyId::new(key_id))));
        }
        free
    }
}

/// Free model ids of one provider's catalog entries.
fn free_models_for(models: &[PricedModel]) -> HashSet<String> {
    models
        .iter()
        .filter(|model| model_is_free(model))
        .map(|model| model.id().to_owned())
        .collect()
}

/// Zero decimal lexeme: at least one zero digit, at most one decimal point,
/// and no non-zero digit. Malformed decimal text is unknown evidence.
fn zero_lexeme(lexeme: &str) -> bool {
    let mut parts = lexeme.split('.');
    let integer = parts.next().unwrap_or("");
    if integer.is_empty() || !integer.bytes().all(|byte| byte == b'0') {
        return false;
    }
    match (parts.next(), parts.next()) {
        (None, None) => true,
        (Some(fraction), None) => !fraction.is_empty() && fraction.bytes().all(|byte| byte == b'0'),
        _ => false,
    }
}

fn rate_is_zero(rate: &PriceRate) -> bool {
    zero_lexeme(rate.peak()) && rate.offpeak().is_none_or(zero_lexeme)
}

/// Whether both generation directions of one catalog entry are known zero.
///
/// Missing input or output pricing is unknown evidence, never proof of a free
/// tier. This mirrors the conservative free-model rule the registered
/// providers implement; cache pricing does not decide whether ordinary token
/// generation is free.
fn model_is_free(model: &PricedModel) -> bool {
    let Some(pricing) = model.pricing() else {
        return false;
    };
    match (pricing.input.as_ref(), pricing.output.as_ref()) {
        (Some(input), Some(output)) => rate_is_zero(input) && rate_is_zero(output),
        _ => false,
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

#[cfg(test)]
mod tests {
    use ocp_upstream_contract::{ModelPricing, PriceRate};

    use super::*;

    fn zero() -> PriceRate {
        PriceRate::flat("0".to_owned())
    }

    fn priced(input: Option<PriceRate>, output: Option<PriceRate>) -> PricedModel {
        PricedModel::new(
            "x".to_owned(),
            None,
            Some(ModelPricing {
                input,
                cache_read: None,
                output,
            }),
        )
    }

    #[test]
    fn zero_lexeme_only_accepts_zero_decimal_text() {
        for (lexeme, want) in [
            ("0", true),
            ("0.0", true),
            ("00.000", true),
            ("", false),
            ("1", false),
            ("0.01", false),
            (".", false),
            ("..", false),
            ("0.", false),
            (".0", false),
            ("0..0", false),
            ("1e-9", false),
        ] {
            assert_eq!(zero_lexeme(lexeme), want, "case={lexeme}");
        }
    }

    #[test]
    fn rate_is_zero_requires_every_published_split() {
        assert!(rate_is_zero(&PriceRate::flat("0.0".to_owned())));
        assert!(rate_is_zero(&PriceRate::split(
            "0".to_owned(),
            "0.00".to_owned()
        )));
        assert!(
            !rate_is_zero(&PriceRate::split("0".to_owned(), "1".to_owned())),
            "one non-zero side is not free"
        );
    }

    #[test]
    fn model_is_free_requires_both_generation_directions_zero() {
        assert!(model_is_free(&priced(Some(zero()), Some(zero()))));
        assert!(
            !model_is_free(&priced(Some(zero()), None)),
            "input-only zero is unknown evidence, not proof of free output"
        );
        assert!(
            !model_is_free(&priced(None, Some(zero()))),
            "output-only zero is unknown evidence, not proof of free input"
        );
        assert!(
            !model_is_free(&priced(Some(zero()), Some(PriceRate::flat("1".to_owned())))),
            "one paid dimension is not free"
        );
        assert!(
            !model_is_free(&PricedModel::new("x".to_owned(), None, None)),
            "unknown pricing is not claimed free"
        );
        assert!(
            !model_is_free(&priced(None, None)),
            "known-empty pricing has no zero dimension to prove free"
        );
    }

    #[test]
    fn free_sets_are_keyed_by_provider_catalog() {
        let free = priced(Some(zero()), Some(zero()));
        let paid = priced(Some(PriceRate::flat("1".to_owned())), None);
        // Same model id under two providers: only the zero-priced catalog is free.
        assert!(free_models_for(&[free]).contains("x"), "case=free-provider");
        assert!(
            !free_models_for(&[paid]).contains("x"),
            "case=cross-provider id collision stays paid"
        );
    }

    #[tokio::test]
    async fn inspector_free_models_are_scoped_to_the_target_provider() {
        use ocp_internal_api::{
            MetersWire, PoolSyncRequest, PriceRateWire, PricedModelWire, RuntimeKeyStatusWire,
        };
        use ocp_storage_contract::{KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};
        use ocp_storage_inmem::InMemoryStorage;

        fn rate(peak: &str) -> Option<PriceRateWire> {
            Some(PriceRateWire {
                peak: peak.to_owned(),
                offpeak: None,
            })
        }
        fn report(key: &str, input: &str, output: &str) -> RuntimeKeyStatusWire {
            RuntimeKeyStatusWire::new(key.to_owned(), 0, MetersWire::new(None, None, None))
                .with_models(vec![PricedModelWire {
                    id: "same-id".to_owned(),
                    name: None,
                    input: rate(input),
                    cache_read: None,
                    output: rate(output),
                }])
        }

        let storage = InMemoryStorage::new();
        for (key, provider) in [("k1", "p1"), ("k2", "p2")] {
            let stored = StoredUpstreamKey::new(
                KeyId::new(key),
                UpstreamKeySecret::new(format!("oc_sk_secret_{key}_000000")),
                true,
                1,
            )
            .with_provider(provider.to_owned());
            storage
                .upsert_upstream_key(&stored)
                .await
                .expect("seed key");
        }
        let registry = RuntimeRegistry::new();
        let request = PoolSyncRequest::new(vec![report("k1", "0", "0"), report("k2", "0", "1")]);
        crate::sync::sync(&storage, &registry, &request, 0)
            .await
            .expect("sync");

        let inspector = RegistryPoolInspector::new(registry);
        assert!(
            inspector.free_models("p1").contains("same-id"),
            "case=zero-priced provider catalog is free"
        );
        assert!(
            !inspector.free_models("p2").contains("same-id"),
            "case=same id in paid provider catalog is not free"
        );
    }
}
