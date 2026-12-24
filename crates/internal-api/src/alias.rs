//! Wire form of the authoritative model-alias set carried by pool sync
//! (`docs/specs/core/10-model-aliases.md`, `docs/specs/core/06-account-service.md`
//! pool-sync rule 4).
//!
//! The wire carries configuration only: ids, targets, and weights. The proxy
//! validates it when installing the alias table, so an invalid definition
//! never enters routing.

use serde::{Deserialize, Serialize};

/// One `(provider id, upstream model id)` target with its relative weight.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AliasTargetWire {
    provider: String,
    model: String,
    weight: u32,
    /// Additive: absent means the upstream route applies stop sequences.
    #[serde(default = "native_stop_default")]
    native_stop: bool,
}

fn native_stop_default() -> bool {
    true
}

impl AliasTargetWire {
    /// Creates one target entry.
    pub fn new(provider: impl Into<String>, model: impl Into<String>, weight: u32) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            weight,
            native_stop: true,
        }
    }

    /// Sets whether the upstream route applies stop sequences itself.
    pub fn with_native_stop(mut self, native_stop: bool) -> Self {
        self.native_stop = native_stop;
        self
    }

    /// Returns the provider id.
    pub fn provider(&self) -> &str {
        &self.provider
    }
    /// Returns the provider-native upstream model id.
    pub fn model(&self) -> &str {
        &self.model
    }
    /// Returns the relative integer weight; zero drains the target.
    pub fn weight(&self) -> u32 {
        self.weight
    }
    /// Returns whether the upstream route applies stop sequences itself.
    pub fn native_stop(&self) -> bool {
        self.native_stop
    }
}

/// One alias definition: a client-facing id and its weighted targets.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AliasWire {
    id: String,
    targets: Vec<AliasTargetWire>,
}

impl AliasWire {
    /// Creates one alias entry.
    pub fn new(id: impl Into<String>, targets: Vec<AliasTargetWire>) -> Self {
        Self {
            id: id.into(),
            targets,
        }
    }

    /// Returns the client-facing alias id.
    pub fn id(&self) -> &str {
        &self.id
    }
    /// Returns the weighted targets.
    pub fn targets(&self) -> &[AliasTargetWire] {
        &self.targets
    }
}
