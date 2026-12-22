//! Wire types for `POST /proxy/pool/sync`: the proxy reports per-key
//! runtime status and meter snapshots upstream; the console service returns
//! the authoritative key set including key material and operator enablement.
//! Key material crosses this channel only over TLS or loopback.

mod authoritative;
mod meters;
mod runtime;

use serde::{Deserialize, Serialize};

use crate::alias::AliasWire;

pub use authoritative::{AuthoritativeKeyWire, DisableCauseWire, KeyMaterial};
pub use meters::{
    AvailabilityWire, FailureClassWire, MeterSnapshotWire, MeterStatusWire, MetersWire,
    PriceRateWire, PricedModelWire,
};
pub use runtime::RuntimeKeyStatusWire;

/// Request of `POST /proxy/pool/sync`: runtime status of every pool key.
///
/// The ops-counter payload of docs/specs/core/06-account-service.md sync
/// rule 3 is additive-optional: receivers that predate it ignore it and
/// proxies that predate it omit it, so neither side breaks the other.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PoolSyncRequest {
    keys: Vec<RuntimeKeyStatusWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ops: Option<crate::OpsReportWire>,
}

impl PoolSyncRequest {
    /// Creates a sync request from per-key runtime status reports.
    pub fn new(keys: Vec<RuntimeKeyStatusWire>) -> Self {
        Self { keys, ops: None }
    }

    /// Attaches the cumulative ops-counter payload of this sync round.
    pub fn with_ops(mut self, ops: Option<crate::OpsReportWire>) -> Self {
        self.ops = ops;
        self
    }

    /// Returns the per-key runtime reports.
    pub fn keys(&self) -> &[RuntimeKeyStatusWire] {
        &self.keys
    }

    /// Returns the cumulative ops-counter payload when the proxy reported it.
    pub fn ops(&self) -> Option<&crate::OpsReportWire> {
        self.ops.as_ref()
    }
}

/// Response of `POST /proxy/pool/sync`: the full authoritative key set.
///
/// The proxy reconciles its runtime pool to exactly this set; runtime cooldown
/// is never part of it because cooldown is purely proxy state.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PoolSyncResponse {
    keys: Vec<AuthoritativeKeyWire>,
    /// Key ids the operator asked to refresh now (`docs/specs/core/
    /// 06-account-service.md` refresh-on-demand): additive-optional, so
    /// receivers and proxies of different versions never break each other.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    meter_refresh: Vec<String>,
    /// The authoritative model-alias set (`docs/specs/core/10-model-aliases.md`):
    /// additive-optional on the wire. `None` means a peer without alias support
    /// and keeps the proxy's last-known table; `Some(empty)` is authoritative
    /// emptiness and clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    aliases: Option<Vec<AliasWire>>,
}

impl PoolSyncResponse {
    /// Creates a sync response carrying the full authoritative key set.
    pub fn new(keys: Vec<AuthoritativeKeyWire>) -> Self {
        Self {
            keys,
            meter_refresh: Vec::new(),
            aliases: None,
        }
    }

    /// Attaches the meter-refresh requests consumed this round.
    pub fn with_meter_refresh(mut self, key_ids: Vec<String>) -> Self {
        self.meter_refresh = key_ids;
        self
    }

    /// Attaches the authoritative model-alias set.
    pub fn with_aliases(mut self, aliases: Vec<AliasWire>) -> Self {
        self.aliases = Some(aliases);
        self
    }

    /// Returns the authoritative key entries.
    pub fn keys(&self) -> &[AuthoritativeKeyWire] {
        &self.keys
    }

    /// Returns the key ids whose meters the proxy should poll immediately.
    pub fn meter_refresh(&self) -> &[String] {
        &self.meter_refresh
    }

    /// Returns the authoritative model-alias set when the peer carries one.
    pub fn aliases(&self) -> Option<&[AliasWire]> {
        self.aliases.as_deref()
    }
}

#[cfg(test)]
mod tests;
