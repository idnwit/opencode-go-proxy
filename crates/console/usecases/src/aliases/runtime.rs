//! Last-known runtime facts joined from storage and the pool registry.
//!
//! Availability reuses the kernel eligibility predicate, so a console pill
//! and proxy selection agree about lifecycle, meters, free-model fallback,
//! and catalog membership.

use std::collections::{BTreeMap, BTreeSet};

use ocp_kernel_keypool::{KeyStatus, MeterPolicy, UnixSeconds, catalog_permits, status_eligible};
use ocp_storage_contract::{AliasTarget, KeyPoolStore};

use crate::ConsoleError;
use crate::pool::PoolRuntime;

use super::types::TargetAvailability;

/// Runtime facts for one page render.
pub(crate) struct RuntimeContext {
    statuses: BTreeMap<String, KeyStatus>,
    provider_by_key: BTreeMap<String, String>,
    models_by_provider: BTreeMap<String, BTreeSet<String>>,
    free_models: BTreeMap<String, BTreeSet<String>>,
    registered_providers: BTreeSet<String>,
    now: UnixSeconds,
}

impl RuntimeContext {
    pub(crate) async fn gather<S>(
        storage: &S,
        pool: &dyn PoolRuntime,
        providers: &[String],
        now: UnixSeconds,
    ) -> Result<Self, ConsoleError>
    where
        S: KeyPoolStore,
    {
        let records = storage
            .list_upstream_keys()
            .await
            .map_err(|_| ConsoleError::Backend)?;
        let statuses: BTreeMap<String, KeyStatus> = pool
            .statuses(now)
            .into_iter()
            .map(|status| (status.key_id().as_str().to_owned(), status))
            .collect();
        let mut provider_by_key = BTreeMap::new();
        let mut models_by_provider: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for record in &records {
            let provider = record.provider().to_owned();
            provider_by_key.insert(record.id().as_str().to_owned(), provider.clone());
            for model in pool.priced_models(record.id()) {
                models_by_provider
                    .entry(provider.clone())
                    .or_default()
                    .insert(model.id().to_owned());
            }
        }
        Ok(Self {
            statuses,
            provider_by_key,
            models_by_provider,
            free_models: providers
                .iter()
                .map(|provider| {
                    (
                        provider.clone(),
                        pool.free_models(provider).into_iter().collect(),
                    )
                })
                .collect(),
            registered_providers: providers.iter().cloned().collect(),
            now,
        })
    }

    fn key_ids_of(&self, provider: &str) -> Vec<&String> {
        self.provider_by_key
            .iter()
            .filter(|(_, owner)| owner.as_str() == provider)
            .map(|(key, _)| key)
            .collect()
    }

    /// Sticky sessions in one provider partition; `None` when unreported.
    ///
    /// Alias affinity is never persisted, so the only honest pin count is the
    /// partition-wide sticky total the proxy reports per key.
    pub(crate) fn pinned(&self, provider: &str) -> Option<usize> {
        let keys = self.key_ids_of(provider);
        if keys.is_empty() || !keys.iter().any(|key| self.statuses.contains_key(*key)) {
            return None;
        }
        Some(
            keys.iter()
                .filter_map(|key| self.statuses.get(*key))
                .map(KeyStatus::sticky_sessions)
                .sum(),
        )
    }

    pub(crate) fn pinned_for_targets(&self, targets: &[AliasTarget]) -> Option<usize> {
        let providers: BTreeSet<&str> = targets.iter().map(AliasTarget::provider).collect();
        let values: Vec<Option<usize>> = providers
            .into_iter()
            .map(|provider| self.pinned(provider))
            .collect();
        if values.iter().all(Option::is_none) {
            return None;
        }
        Some(values.into_iter().flatten().sum())
    }

    pub(crate) fn availability(&self, target: &AliasTarget) -> (TargetAvailability, &'static str) {
        if !self.registered_providers.contains(target.provider()) {
            return (TargetAvailability::Unavailable, "provider unregistered");
        }
        let keys = self.key_ids_of(target.provider());
        if keys.is_empty() {
            return (TargetAvailability::Unavailable, "no upstream key");
        }
        let statuses: Vec<&KeyStatus> = keys
            .iter()
            .filter_map(|key| self.statuses.get(*key))
            .collect();
        if statuses.is_empty() {
            return (TargetAvailability::Unknown, "no runtime data");
        }
        if !statuses.iter().any(|status| {
            status_eligible(
                status,
                self.policy_for(target.provider(), target.model()),
                self.now,
            )
        }) {
            return (TargetAvailability::Unavailable, "no eligible upstream key");
        }
        if !catalog_permits(
            self.models_by_provider.get(target.provider()),
            target.model(),
        ) {
            return (
                TargetAvailability::Unavailable,
                "model missing from catalog",
            );
        }
        (TargetAvailability::Available, "available")
    }

    /// Meter policy the proxy would use for this model: the free-model
    /// fallback when the provider's set names it, strict otherwise.
    fn policy_for(&self, provider: &str, model: &str) -> MeterPolicy {
        if self
            .free_models
            .get(provider)
            .is_some_and(|models| models.contains(model))
        {
            MeterPolicy::AllowRateLimitedFallback
        } else {
            MeterPolicy::Strict
        }
    }

    pub(crate) fn shadowed(&self, id: &str) -> Vec<String> {
        let mut shadowed = BTreeSet::new();
        if self.registered_providers.contains(id) {
            shadowed.insert(id.to_owned());
        }
        for models in self.models_by_provider.values() {
            if models.contains(id) {
                shadowed.insert(id.to_owned());
            }
        }
        shadowed.into_iter().collect()
    }

    pub(crate) fn sticky_total(&self) -> Option<usize> {
        if self.statuses.is_empty() {
            return None;
        }
        Some(self.statuses.values().map(KeyStatus::sticky_sessions).sum())
    }

    pub(crate) fn models_of(&self, provider: &str) -> Vec<String> {
        self.models_by_provider
            .get(provider)
            .map(|models| models.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Whether a provider id is registered in this composition.
    pub(crate) fn is_registered_provider(&self, provider: &str) -> bool {
        self.registered_providers.contains(provider)
    }

    /// Whether the provider's last-known catalog lists `model`. An unknown
    /// catalog lists nothing, so a write-time check rejects it.
    pub(crate) fn model_known(&self, provider: &str, model: &str) -> bool {
        self.models_by_provider
            .get(provider)
            .is_some_and(|models| models.contains(model))
    }
}
