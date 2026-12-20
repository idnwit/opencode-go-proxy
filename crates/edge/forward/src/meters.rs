//! Upstream meter conversion shared by the proxy-owned polling path.
//!
//! `docs/specs/core/06-account-service.md` pool-sync rule 6: in the
//! two-service composition the proxy polls upstream `/v1/usage` per key
//! itself. Conversion mirrors the console-side logic of the single-binary
//! composition; wave 4 moves polling ownership fully and retires the
//! console-side duplicate.

use ocp_kernel_keypool::{MeterSnapshot, MeterStatus, UnixSeconds, UpstreamMeters};
use ocp_upstream_contract::{UpstreamMeter, UpstreamUsage};

/// Converts contract meters into kernel snapshots observed at `now`.
pub(crate) fn to_kernel_meters(usage: &UpstreamUsage, now: UnixSeconds) -> UpstreamMeters {
    fn convert(meter: Option<&UpstreamMeter>, now: UnixSeconds) -> Option<MeterSnapshot> {
        meter.map(|meter| {
            MeterSnapshot::new(
                if meter.rate_limited() {
                    MeterStatus::RateLimited
                } else {
                    MeterStatus::Ok
                },
                meter.percent(),
                meter.resets_at_unix(),
                now,
            )
        })
    }
    UpstreamMeters::new(
        convert(usage.rolling(), now),
        convert(usage.weekly(), now),
        convert(usage.monthly(), now),
    )
    .with_availability(usage.availability().map(|snapshot| {
        ocp_kernel_keypool::AvailabilitySnapshot {
            available: snapshot.available,
            balances: snapshot.balances.clone(),
            observed_at_unix: now,
        }
    }))
}
