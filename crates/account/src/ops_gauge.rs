//! Gauge emission and deterministic batch-id derivation for pool-sync ops
//! ingestion.
//!
//! Quota-remaining and sticky-session gauges derive from the runtime
//! reports every sync round — they need no checkpoints because gauges are
//! point-in-time observations, not cumulative counters.
//!
//! roadmap: usage-metrics-program

use ocp_internal_api::{MeterSnapshotWire, PoolSyncRequest};
use ocp_metrics_engine::{GaugeAggregate, IngestPoint, SampleValue};
use sha2::{Digest, Sha256};

use crate::emit::{KeyProviders, push_point};

/// Emits quota-remaining and sticky-session gauges from the runtime
/// reports of this round. Windows without a meter snapshot stay unknown
/// and emit nothing.
pub(crate) fn emit_gauges(
    out: &mut Vec<IngestPoint>,
    now_unix_s: u64,
    providers: &KeyProviders<'_>,
    request: &PoolSyncRequest,
) {
    for report in request.keys() {
        let key_id = report.key_id();
        for (window, snapshot) in [
            ("rolling", report.meters().rolling()),
            ("weekly", report.meters().weekly()),
            ("monthly", report.meters().monthly()),
        ] {
            let Some(snapshot) = snapshot else { continue };
            push_point(
                out,
                "ocp_upstream_quota_remaining",
                &[
                    ("upstream_key_id", key_id),
                    ("provider", providers.of(key_id)),
                    ("window", window),
                ],
                now_unix_s,
                SampleValue::Gauge(GaugeAggregate::single(
                    remaining_fraction(snapshot),
                    now_unix_s,
                )),
            );
        }
        push_point(
            out,
            "ocp_sticky_sessions",
            &[("upstream_key_id", key_id)],
            now_unix_s,
            SampleValue::Gauge(GaugeAggregate::single(
                report.sticky_sessions() as f64,
                now_unix_s,
            )),
        );
    }
}

/// Remaining quota fraction: the wire percent is used-percent, so remaining
/// is its complement clamped into `0..=1`.
fn remaining_fraction(snapshot: &MeterSnapshotWire) -> f64 {
    (1.0 - f64::from(snapshot.percent()) / 100.0).clamp(0.0, 1.0)
}

/// Deterministic per-round batch id covering every input that influences
/// emitted points: the ops payload plus the gauge inputs of each key
/// report. Redelivery of an identical sync payload hashes identically and
/// dedupes inside storage; unchanged inputs would emit nothing new anyway.
pub(crate) fn batch_id_of(request: &PoolSyncRequest) -> String {
    let mut hasher = Sha256::new();
    if let Ok(json) = serde_json::to_vec(&request.ops()) {
        hasher.update(json);
    }
    let mut gauge_inputs: Vec<String> = request
        .keys()
        .iter()
        .map(|report| {
            let meters = report.meters();
            format!(
                "{}|{}|{}|{}|{}",
                report.key_id(),
                report.sticky_sessions(),
                meters
                    .rolling()
                    .map_or(-1, |snap| i32::from(snap.percent())),
                meters.weekly().map_or(-1, |snap| i32::from(snap.percent())),
                meters
                    .monthly()
                    .map_or(-1, |snap| i32::from(snap.percent())),
            )
        })
        .collect();
    gauge_inputs.sort();
    for input in gauge_inputs {
        hasher.update(input.as_bytes());
    }
    let digest = hasher.finalize();
    let mut id = String::with_capacity(64 + 10);
    id.push_str("ops-sync-");
    for byte in digest {
        id.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
        id.push(char::from(b"0123456789abcdef"[usize::from(byte & 0x0f)]));
    }
    id
}
