//! Per-key runtime status reported by the proxy.

use serde::{Deserialize, Serialize};

use super::meters::{FailureClassWire, MetersWire, PricedModelWire};

/// Per-key runtime status the proxy reports upstream in the sync request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct RuntimeKeyStatusWire {
    key_id: String,
    sticky_sessions: u64,
    meters: MetersWire,
    #[serde(skip_serializing_if = "Option::is_none")]
    cooldown_until_unix: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_failure: Option<FailureClassWire>,
    #[serde(skip_serializing_if = "Option::is_none")]
    invalid_credential_observed_at_unix: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    models: Vec<PricedModelWire>,
}

impl RuntimeKeyStatusWire {
    /// Creates one runtime status report; cooldown and last failure attach with builders.
    pub fn new(key_id: String, sticky_sessions: u64, meters: MetersWire) -> Self {
        Self {
            key_id,
            sticky_sessions,
            meters,
            cooldown_until_unix: None,
            last_failure: None,
            invalid_credential_observed_at_unix: None,
            models: Vec::new(),
        }
    }

    /// Attaches the priced-model catalog entries observed for this key.
    pub fn with_models(mut self, models: Vec<PricedModelWire>) -> Self {
        self.models = models;
        self
    }

    /// Returns the priced-model catalog entries reported for this key.
    pub fn models(&self) -> &[PricedModelWire] {
        &self.models
    }

    /// Attaches the cooldown expiry instant when the key is cooling.
    pub fn with_cooldown_until(mut self, until: Option<u64>) -> Self {
        self.cooldown_until_unix = until;
        self
    }

    /// Attaches the class of the most recent failure when one was observed.
    pub fn with_last_failure(mut self, failure: Option<FailureClassWire>) -> Self {
        self.last_failure = failure;
        self
    }

    /// Attaches when the invalid-credential failure was observed.
    pub fn with_invalid_credential_observed_at(mut self, instant: Option<u64>) -> Self {
        self.invalid_credential_observed_at_unix = instant;
        self
    }

    /// Returns the opaque upstream key id.
    pub fn key_id(&self) -> &str {
        &self.key_id
    }
    /// Returns the number of live sticky mappings.
    pub fn sticky_sessions(&self) -> u64 {
        self.sticky_sessions
    }
    /// Returns the latest meter snapshots.
    pub fn meters(&self) -> &MetersWire {
        &self.meters
    }
    /// Returns the cooldown expiry instant when the key is cooling.
    pub fn cooldown_until_unix(&self) -> Option<u64> {
        self.cooldown_until_unix
    }
    /// Returns the class of the most recent failure when one was observed.
    pub fn last_failure(&self) -> Option<FailureClassWire> {
        self.last_failure
    }
    /// Returns when the invalid-credential failure was observed.
    pub fn invalid_credential_observed_at_unix(&self) -> Option<u64> {
        self.invalid_credential_observed_at_unix
    }
}

impl<'de> Deserialize<'de> for RuntimeKeyStatusWire {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            key_id: String,
            sticky_sessions: u64,
            meters: MetersWire,
            cooldown_until_unix: Option<u64>,
            last_failure: Option<FailureClassWire>,
            invalid_credential_observed_at_unix: Option<u64>,
            #[serde(default)]
            models: Vec<PricedModelWire>,
        }
        let raw = Raw::deserialize(deserializer)?;
        if raw.last_failure == Some(FailureClassWire::InvalidCredential)
            && raw.invalid_credential_observed_at_unix.is_none()
        {
            return Err(serde::de::Error::custom(
                "invalid_credential failure requires invalid_credential_observed_at_unix",
            ));
        }
        Ok(
            RuntimeKeyStatusWire::new(raw.key_id, raw.sticky_sessions, raw.meters)
                .with_cooldown_until(raw.cooldown_until_unix)
                .with_last_failure(raw.last_failure)
                .with_invalid_credential_observed_at(raw.invalid_credential_observed_at_unix)
                .with_models(raw.models),
        )
    }
}
