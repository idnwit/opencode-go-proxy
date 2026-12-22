//! Failure, meter, availability, and price wire values.

use serde::{Deserialize, Serialize};

use crate::WireError;

/// Why an upstream attempt failed before the first response byte.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureClassWire {
    /// Upstream returned 429.
    RateLimited,
    /// Upstream returned a 5xx response.
    ServerError,
    /// The connection or transport failed.
    Network,
    /// Upstream rejected the credential with 401 or 403.
    InvalidCredential,
}

/// Health of one upstream quota meter.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeterStatusWire {
    /// The meter accepts traffic.
    Ok,
    /// The meter is rate-limited.
    RateLimited,
}

/// One upstream quota meter observation in wire form.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct MeterSnapshotWire {
    status: MeterStatusWire,
    percent: u8,
    resets_at_unix: u64,
    observed_at_unix: u64,
}

impl MeterSnapshotWire {
    /// Creates one meter observation; `percent` must not exceed 100.
    pub fn new(
        status: MeterStatusWire,
        percent: u8,
        resets_at_unix: u64,
        observed_at_unix: u64,
    ) -> Result<Self, WireError> {
        if percent > 100 {
            return Err(WireError::InvalidMeterPercent);
        }
        Ok(Self {
            status,
            percent,
            resets_at_unix,
            observed_at_unix,
        })
    }

    /// Returns the meter health.
    pub fn status(&self) -> MeterStatusWire {
        self.status
    }
    /// Returns the upstream-reported percentage, at most 100.
    pub fn percent(&self) -> u8 {
        self.percent
    }
    /// Returns the meter reset instant.
    pub fn resets_at_unix(&self) -> u64 {
        self.resets_at_unix
    }
    /// Returns when the proxy observed the meter.
    pub fn observed_at_unix(&self) -> u64 {
        self.observed_at_unix
    }
}

impl<'de> Deserialize<'de> for MeterSnapshotWire {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            status: MeterStatusWire,
            percent: u8,
            resets_at_unix: u64,
            observed_at_unix: u64,
        }
        let raw = Raw::deserialize(deserializer)?;
        MeterSnapshotWire::new(
            raw.status,
            raw.percent,
            raw.resets_at_unix,
            raw.observed_at_unix,
        )
        .map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AvailabilityWire {
    pub available: bool,
    pub observed_at_unix: u64,
    pub balances: Vec<(String, String)>,
}

/// Rolling, weekly, and monthly upstream meter observations; absent meters are unknown.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct MetersWire {
    #[serde(skip_serializing_if = "Option::is_none")]
    rolling: Option<MeterSnapshotWire>,
    #[serde(skip_serializing_if = "Option::is_none")]
    weekly: Option<MeterSnapshotWire>,
    #[serde(skip_serializing_if = "Option::is_none")]
    monthly: Option<MeterSnapshotWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    availability: Option<AvailabilityWire>,
}

impl MetersWire {
    pub fn with_availability(mut self, availability: Option<AvailabilityWire>) -> Self {
        self.availability = availability;
        self
    }

    pub fn availability(&self) -> Option<&AvailabilityWire> {
        self.availability.as_ref()
    }

    /// Creates a meter set; absent meters are unknown.
    pub fn new(
        rolling: Option<MeterSnapshotWire>,
        weekly: Option<MeterSnapshotWire>,
        monthly: Option<MeterSnapshotWire>,
    ) -> Self {
        Self {
            rolling,
            weekly,
            monthly,
            availability: None,
        }
    }

    /// Returns the rolling meter.
    pub fn rolling(&self) -> Option<&MeterSnapshotWire> {
        self.rolling.as_ref()
    }
    /// Returns the weekly meter.
    pub fn weekly(&self) -> Option<&MeterSnapshotWire> {
        self.weekly.as_ref()
    }
    /// Returns the monthly meter.
    pub fn monthly(&self) -> Option<&MeterSnapshotWire> {
        self.monthly.as_ref()
    }
}

/// One rate dimension of a model's display pricing on the wire: exact
/// decimal lexemes in USD per million tokens, optionally split peak/off-peak
/// (`docs/specs/core/08-provider-routing.md` priced-model catalog).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PriceRateWire {
    /// The peak or only rate lexeme.
    pub peak: String,
    /// The off-peak rate lexeme, when the dimension splits by hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offpeak: Option<String>,
}

/// One normalized catalog model entry for display. Entries are display data
/// only; selection, routing, and metering never read them.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PricedModelWire {
    /// The provider-native model id.
    pub id: String,
    /// The display name, when the catalog carries one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Non-cached or cache-miss input rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<PriceRateWire>,
    /// Cache-read input rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<PriceRateWire>,
    /// Output rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<PriceRateWire>,
}
