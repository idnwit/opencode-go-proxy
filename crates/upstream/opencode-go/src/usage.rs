//! Parsing of the `GET /v1/usage` quota meter payload.
//!
//! Shape documented in docs/specs/providers/01-opencode-go.md ("Quota meters").

use ocp_upstream_contract::{UpstreamMeter, UpstreamUsage};
use serde::Deserialize;

use crate::time::parse_iso8601_z;

#[derive(Deserialize)]
struct UsageEnvelope {
    usage: UsageMeters,
}

#[derive(Deserialize)]
struct UsageMeters {
    rolling: Option<MeterJson>,
    weekly: Option<MeterJson>,
    monthly: Option<MeterJson>,
}

#[derive(Deserialize)]
struct MeterJson {
    status: String,
    percent: u8,
    #[serde(rename = "resetsAt")]
    resets_at: String,
}

impl MeterJson {
    fn into_meter(self) -> Result<UpstreamMeter, ()> {
        let rate_limited = match self.status.as_str() {
            "ok" => false,
            "rate-limited" => true,
            // Unknown meter states fail closed at the boundary.
            _ => return Err(()),
        };
        if self.percent > 100 {
            return Err(());
        }
        let resets_at_unix = parse_iso8601_z(&self.resets_at).ok_or(())?;
        Ok(UpstreamMeter::new(
            rate_limited,
            self.percent,
            resets_at_unix,
        ))
    }
}

/// Parses the `/v1/usage` body into contract meters.
///
/// A missing meter key yields `None`; a malformed meter, unknown status, or
/// unparseable timestamp fails the whole snapshot because partial quota data
/// must not drive key-pool decisions (docs/specs/core/02-key-pool.md rule:
/// stale or absent meter data is ignored, never guessed).
pub(crate) fn parse_usage_body(body: &[u8]) -> Result<UpstreamUsage, ()> {
    let envelope: UsageEnvelope = serde_json::from_slice(body).map_err(|_| ())?;
    let meters = envelope.usage;
    let rolling = meters.rolling.map(MeterJson::into_meter).transpose()?;
    let weekly = meters.weekly.map(MeterJson::into_meter).transpose()?;
    let monthly = meters.monthly.map(MeterJson::into_meter).transpose()?;
    Ok(UpstreamUsage::new(rolling, weekly, monthly))
}
