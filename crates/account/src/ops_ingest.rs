//! Console-side ingestion of the pool-key ops payload riding
//! `POST /proxy/pool/sync`: delta computation over durable checkpoints and
//! emission of the ops metrics of `docs/specs/core/07-timeseries-metrics.md`.
//!
//! `docs/specs/core/06-account-service.md` sync rule 3: wire counters are
//! cumulative since proxy boot. The console stores the last-seen values per
//! key in durable checkpoints keyed by upstream key id, computes per-round
//! deltas, and emits counter and histogram points bucketed at the sync
//! wall-clock minute. A `boot_id` change is a proxy restart: counters reset
//! to zero, so the delta is the reported value itself. Checkpoint upserts
//! and point ingestion commit atomically inside [`OpsCheckpointStore`], so
//! a console crash mid-round cannot double-count after restart.
//!
//! An absent ops payload (older proxy) is a no-op for counters and
//! histograms, never an error; quota and sticky gauges derive from the
//! runtime reports every sync round regardless.
//!
//! roadmap: usage-metrics-program

use std::collections::HashMap;

use ocp_internal_api::{KeyOpsWire, OpsReportWire, PoolSyncRequest};
use ocp_metrics_engine::{HistogramValue, IngestPoint, SampleValue};
use ocp_storage_contract::{OpsCheckpoint, OpsCheckpointStore, StoredUpstreamKey};

use crate::emit::{KeyProviders, push_counter_point, push_point};
use crate::error::AccountError;

/// The histogram boundaries the edge reports, mirrored from
/// `crates/edge/forward/src/ops.rs` `LATENCY_BOUNDS_MS`. Both sides must
/// agree: a mismatch fails closed (log plus skip) per spec rule 3, it never
/// panics or ingests misaligned buckets.
const EXPECTED_BOUNDS_MS: [u64; 9] = [100, 250, 500, 1000, 2500, 5000, 10000, 30000, 60000];

/// Applies ops-metric ingestion for one sync round.
///
/// `stored` is the round's key listing; it supplies each key's provider label.
/// Storage errors propagate to the caller, which logs them and keeps the sync
/// round alive. Malformed payload content (mismatched histogram
/// bounds, unparsable checkpoints) degrades to log-plus-skip, never error.
pub(crate) async fn ingest_ops<S>(
    storage: &S,
    now_unix_s: u64,
    stored: &[StoredUpstreamKey],
    request: &PoolSyncRequest,
) -> Result<(), AccountError>
where
    S: OpsCheckpointStore,
{
    let providers = KeyProviders::new(stored);
    let checkpoints = checkpoints_by_key(storage.load_ops_checkpoints().await?);

    let mut points = Vec::new();
    crate::ops_gauge::emit_gauges(&mut points, now_unix_s, &providers, request);

    let mut next_checkpoints = Vec::new();
    if let Some(ops) = request.ops() {
        let bounds_ok = ops.bounds_ms() == EXPECTED_BOUNDS_MS;
        if !bounds_ok {
            tracing::warn!(
                reported = ?ops.bounds_ms(),
                expected = ?EXPECTED_BOUNDS_MS,
                "ops histogram bounds mismatch; skipping ttft/generation histograms"
            );
        }
        for key_ops in ops.keys() {
            let prior = checkpoints.get(key_ops.key_id());
            emit_key_deltas(
                &mut points,
                now_unix_s,
                ops,
                key_ops,
                providers.of(key_ops.key_id()),
                prior.and_then(|checkpoint| decode_checkpoint(checkpoint, key_ops.key_id())),
                prior.is_some_and(|checkpoint| checkpoint.boot_id() == ops.boot_id()),
                bounds_ok,
            );
            match serde_json::to_string(key_ops) {
                Ok(payload) => next_checkpoints.push(OpsCheckpoint::new(
                    key_ops.key_id().to_owned(),
                    ops.boot_id().to_owned(),
                    payload,
                )),
                Err(error) => {
                    tracing::warn!(key_id = key_ops.key_id(), error = %error, "ops checkpoint encode failed; skipping")
                }
            }
        }
    }

    if points.is_empty() && next_checkpoints.is_empty() {
        return Ok(());
    }
    let batch_id = crate::ops_gauge::batch_id_of(request);
    storage
        .ingest_ops_batch(&batch_id, now_unix_s, &points, &next_checkpoints)
        .await?;
    Ok(())
}

/// Indexes stored checkpoints by upstream key id.
fn checkpoints_by_key(stored: Vec<OpsCheckpoint>) -> HashMap<String, OpsCheckpoint> {
    stored
        .into_iter()
        .map(|checkpoint| (checkpoint.key_id().to_owned(), checkpoint))
        .collect()
}

/// Decodes one checkpoint payload; corruption downgrades to a fresh
/// baseline with a warning rather than failing the sync round.
fn decode_checkpoint(checkpoint: &OpsCheckpoint, key_id: &str) -> Option<KeyOpsWire> {
    match serde_json::from_str::<KeyOpsWire>(checkpoint.payload()) {
        Ok(wire) => Some(wire),
        Err(error) => {
            tracing::warn!(key_id, error = %error, "ops checkpoint payload corrupt; rebasing counters");
            None
        }
    }
}

fn served_status_name(status: ocp_internal_api::ServedStatusWire) -> &'static str {
    use ocp_internal_api::ServedStatusWire as S;
    match status {
        S::Completed => "completed",
        S::Incomplete => "incomplete",
        S::Failed => "failed",
    }
}

fn error_class_name(class: ocp_internal_api::ErrorClassWire) -> &'static str {
    use ocp_internal_api::ErrorClassWire as E;
    match class {
        E::RateLimited => "rate_limited",
        E::Upstream5xx => "upstream_5xx",
        E::Upstream4xx => "upstream_4xx",
        E::Network => "network",
        E::InvalidCredential => "invalid_credential",
        E::ClientAbort => "client_abort",
    }
}

fn failover_reason_name(reason: ocp_internal_api::FailoverReasonWire) -> &'static str {
    use ocp_internal_api::FailoverReasonWire as F;
    match reason {
        F::RateLimited => "rate_limited",
        F::Upstream5xx => "upstream_5xx",
        F::Network => "network",
        F::InvalidCredential => "invalid_credential",
    }
}

/// One counter delta per the restart and regression rules.
fn counter_delta(reported: u64, previous: u64, same_boot: bool, key_id: &str, what: &str) -> u64 {
    if !same_boot {
        return reported;
    }
    if reported >= previous {
        return reported - previous;
    }
    tracing::warn!(
        key_id,
        counter = what,
        reported,
        previous,
        "ops counter regression within one boot; treating reported value as delta"
    );
    reported
}

/// Resolves one prior cumulative count for a counter identity; absent
/// checkpoint data means zero.
fn prior_count(prior: Option<&KeyOpsWire>, select: impl Fn(&KeyOpsWire) -> Option<u64>) -> u64 {
    prior.and_then(select).unwrap_or(0)
}

/// Resolves prior cumulative bucket counts of one model's histogram.
fn prior_histogram_counts<'a>(
    prior: Option<&'a [ocp_internal_api::OpsHistogramWire]>,
    model: &str,
) -> Option<&'a [u64]> {
    prior?
        .iter()
        .find(|entry| entry.model() == model)
        .map(|entry| entry.counts())
}

/// Emits every ops counter and histogram delta of one key.
#[allow(clippy::too_many_arguments)]
fn emit_key_deltas(
    out: &mut Vec<IngestPoint>,
    now_unix_s: u64,
    report: &OpsReportWire,
    key_ops: &KeyOpsWire,
    provider: &str,
    prior: Option<KeyOpsWire>,
    same_boot: bool,
    bounds_ok: bool,
) {
    let key_id = key_ops.key_id();
    for served in key_ops.served() {
        let previous = prior_count(prior.as_ref(), |wire| {
            wire.served()
                .iter()
                .find(|entry| entry.model() == served.model() && entry.status() == served.status())
                .map(|entry| entry.count())
        });
        push_counter_point(
            out,
            "ocp_upstream_requests_total",
            &[
                ("upstream_key_id", key_id),
                ("provider", provider),
                ("model", served.model()),
                ("status", served_status_name(served.status())),
            ],
            now_unix_s,
            counter_delta(served.count(), previous, same_boot, key_id, "served"),
        );
    }

    for error in key_ops.errors() {
        let previous = prior_count(prior.as_ref(), |wire| {
            wire.errors()
                .iter()
                .find(|entry| entry.class() == error.class())
                .map(|entry| entry.count())
        });
        push_counter_point(
            out,
            "ocp_upstream_errors_total",
            &[
                ("upstream_key_id", key_id),
                ("provider", provider),
                ("error_class", error_class_name(error.class())),
            ],
            now_unix_s,
            counter_delta(error.count(), previous, same_boot, key_id, "errors"),
        );
    }

    for model_error in key_ops.errors_5xx_by_model() {
        let previous = prior_count(prior.as_ref(), |wire| {
            wire.errors_5xx_by_model()
                .iter()
                .find(|entry| entry.model() == model_error.model())
                .map(|entry| entry.count())
        });
        push_counter_point(
            out,
            "ocp_upstream_5xx_errors_total",
            &[
                ("upstream_key_id", key_id),
                ("provider", provider),
                ("model", model_error.model()),
            ],
            now_unix_s,
            counter_delta(
                model_error.count(),
                previous,
                same_boot,
                key_id,
                "errors_5xx",
            ),
        );
    }

    for failover in key_ops.failovers() {
        let previous = prior_count(prior.as_ref(), |wire| {
            wire.failovers()
                .iter()
                .find(|entry| entry.reason() == failover.reason())
                .map(|entry| entry.count())
        });
        push_counter_point(
            out,
            "ocp_failover_events_total",
            &[
                ("upstream_key_id", key_id),
                ("provider", provider),
                ("reason", failover_reason_name(failover.reason())),
            ],
            now_unix_s,
            counter_delta(failover.count(), previous, same_boot, key_id, "failovers"),
        );
    }

    if !bounds_ok {
        return;
    }
    for (metric, reported, prior_histograms) in [
        (
            "ocp_ttft_ms",
            key_ops.ttft_ms(),
            prior.as_ref().map(|wire| wire.ttft_ms()),
        ),
        (
            "ocp_generation_ms",
            key_ops.generation_ms(),
            prior.as_ref().map(|wire| wire.generation_ms()),
        ),
    ] {
        for histogram in reported {
            let previous = prior_histogram_counts(prior_histograms, histogram.model());
            emit_histogram_delta(
                out,
                metric,
                key_id,
                provider,
                report,
                histogram.model(),
                histogram.counts(),
                previous,
                same_boot,
                now_unix_s,
            );
        }
    }
}

/// Emits one per-model latency-histogram delta as non-cumulative bucket
/// counts of the minute. The wire carries cumulative `le` counts; the
/// metrics engine stores non-cumulative per-bucket counts. The wire has no
/// latency sum, so `sum` ingests as zero: quantile queries (count-based)
/// stay exact while mean-of-histogram aggregations are meaningless for
/// these series. `TBD:` extend the wire with sums if means become an
/// operator question.
#[allow(clippy::too_many_arguments)]
fn emit_histogram_delta(
    out: &mut Vec<IngestPoint>,
    metric: &str,
    key_id: &str,
    provider: &str,
    report: &OpsReportWire,
    model: &str,
    reported: &[u64],
    previous: Option<&[u64]>,
    same_boot: bool,
    now_unix_s: u64,
) {
    if reported.len() != report.bounds_ms().len() + 1 {
        tracing::warn!(
            key_id,
            model,
            metric,
            "ops histogram slot count mismatch; skipping series"
        );
        return;
    }
    let mut cumulative_delta = Vec::with_capacity(reported.len());
    for (idx, count) in reported.iter().enumerate() {
        let prior = previous
            .filter(|counts| counts.len() == reported.len())
            .map_or(0, |counts| counts[idx]);
        cumulative_delta.push(counter_delta(*count, prior, same_boot, key_id, metric));
    }
    let mut counts = Vec::with_capacity(cumulative_delta.len());
    let mut running = 0_u64;
    let mut total = 0_u64;
    for cumulative in cumulative_delta {
        let slot = cumulative.saturating_sub(running);
        running = cumulative;
        total = total.saturating_add(slot);
        counts.push(slot);
    }
    if total == 0 {
        return;
    }
    let histogram = match HistogramValue::new(report.bounds_ms().to_vec(), counts, 0, total) {
        Ok(histogram) => histogram,
        Err(error) => {
            tracing::warn!(key_id, model, metric, error = %error, "ops histogram invalid; skipping");
            return;
        }
    };
    push_point(
        out,
        metric,
        &[
            ("provider", provider),
            ("model", model),
            ("upstream_key_id", key_id),
        ],
        now_unix_s,
        SampleValue::Histogram(histogram),
    );
}

#[cfg(test)]
#[path = "ops_ingest/tests.rs"]
mod tests;
