//! Cumulative-since-boot per-key ops counters of
//! docs/specs/core/04-metering.md "Attempt-level ops metering" and the
//! `boot_id` contract of docs/specs/core/06-account-service.md sync rule 3.
//!
//! Billing metering records terminal outcomes in usage records; ops counters
//! are the parallel quality axis: every upstream attempt error, every
//! failover event, and latency observations per serving key. Counters are
//! monotonically increasing within one process lifetime and reset only on
//! restart, which the console detects through the process-random `boot_id`.
//!
//! Ownership: one scope-local `parking_lot::Mutex` per
//! `.rules/architecture.md` §Ownership (registered in
//! `docs/architecture/lock-registry.md`). Every operation is a bounded CPU
//! increment — keys are bounded by pool size — so the hot-path cost is one
//! lock acquisition plus a map insert.

use std::collections::HashMap;

use ocp_kernel_keypool::FailureKind;
use ocp_kernel_metering::UsageStatus;
use parking_lot::Mutex;

/// Fixed latency histogram boundaries in milliseconds, shared by ttft and
/// generation observations. `TBD:` migrate to a shared kernel location once
/// the metrics engine of `07-timeseries-metrics.md` owns histogram
/// ingestion; both sides must agree or ingestion fails closed per spec.
pub const LATENCY_BOUNDS_MS: [u64; 9] = [100, 250, 500, 1000, 2500, 5000, 10000, 30000, 60000];

/// Histogram slots: one per boundary plus the `+Inf` overflow slot.
pub const HISTOGRAM_SLOTS: usize = LATENCY_BOUNDS_MS.len() + 1;

/// The closed upstream error-class set of docs/specs/core/07-timeseries-metrics.md.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ErrorClass {
    /// Upstream returned 429.
    RateLimited,
    /// Upstream returned a 5xx response.
    Upstream5xx,
    /// Upstream returned a non-failover 4xx response.
    Upstream4xx,
    /// The connection or transport failed.
    Network,
    /// Upstream rejected the credential with 401 or 403.
    InvalidCredential,
    /// The downstream client abandoned the stream before completion.
    ClientAbort,
}

impl ErrorClass {
    /// Every class in stable order, for iteration over the fixed array slots.
    pub(crate) const ALL: [ErrorClass; 6] = [
        ErrorClass::RateLimited,
        ErrorClass::Upstream5xx,
        ErrorClass::Upstream4xx,
        ErrorClass::Network,
        ErrorClass::InvalidCredential,
        ErrorClass::ClientAbort,
    ];

    /// The stable wire and snapshot name.
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorClass::RateLimited => "rate_limited",
            ErrorClass::Upstream5xx => "upstream_5xx",
            ErrorClass::Upstream4xx => "upstream_4xx",
            ErrorClass::Network => "network",
            ErrorClass::InvalidCredential => "invalid_credential",
            ErrorClass::ClientAbort => "client_abort",
        }
    }

    /// The array slot of this class inside per-key error counts.
    fn index(self) -> usize {
        ErrorClass::ALL.iter().position(|c| *c == self).unwrap_or(0)
    }

    /// Honest mapping of the kernel failure classification onto the closed
    /// set: the failover kernel never produces `upstream_4xx` (non-failover
    /// 4xx responses pass through live rather than failing over) or
    /// `client_abort` (a downstream-side event) — those classes are counted
    /// at their own observation points.
    pub fn from_failure_kind(kind: FailureKind) -> Self {
        match kind {
            FailureKind::RateLimited => ErrorClass::RateLimited,
            FailureKind::ServerError => ErrorClass::Upstream5xx,
            FailureKind::Network => ErrorClass::Network,
            FailureKind::InvalidCredential => ErrorClass::InvalidCredential,
        }
    }

    /// Classifies one live upstream response status passing downstream.
    ///
    /// Failover statuses (429, 401/403, 5xx) reach this point only on the
    /// final attempt, where they are the terminal failure of that key;
    /// other 4xx pass through on any attempt. Success statuses yield `None`.
    pub fn from_live_status(status: u16) -> Option<Self> {
        match status {
            429 => Some(ErrorClass::RateLimited),
            401 | 403 => Some(ErrorClass::InvalidCredential),
            500..=599 => Some(ErrorClass::Upstream5xx),
            400..=499 => Some(ErrorClass::Upstream4xx),
            _ => None,
        }
    }
}

/// The closed failover-reason set of docs/specs/core/07-timeseries-metrics.md.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FailoverReason {
    /// The attempt was rate-limited.
    RateLimited,
    /// The attempt failed with an upstream 5xx.
    Upstream5xx,
    /// The attempt failed at the transport level.
    Network,
    /// The attempt was rejected as an invalid credential; the pool does
    /// fail over on it before the latch disables the key.
    InvalidCredential,
}

impl FailoverReason {
    /// Every reason in stable order.
    pub(crate) const ALL: [FailoverReason; 4] = [
        FailoverReason::RateLimited,
        FailoverReason::Upstream5xx,
        FailoverReason::Network,
        FailoverReason::InvalidCredential,
    ];

    /// The stable wire and snapshot name.
    pub fn as_str(self) -> &'static str {
        match self {
            FailoverReason::RateLimited => "rate_limited",
            FailoverReason::Upstream5xx => "upstream_5xx",
            FailoverReason::Network => "network",
            FailoverReason::InvalidCredential => "invalid_credential",
        }
    }

    /// The array slot of this reason inside per-key failover counts.
    fn index(self) -> usize {
        FailoverReason::ALL
            .iter()
            .position(|r| *r == self)
            .unwrap_or(0)
    }

    /// Maps a failure kind onto the closed reason set; every failover-capable
    /// failure kind has a reason per `07-timeseries-metrics.md`.
    pub fn from_failure_kind(kind: FailureKind) -> Option<Self> {
        match kind {
            FailureKind::RateLimited => Some(FailoverReason::RateLimited),
            FailureKind::ServerError => Some(FailoverReason::Upstream5xx),
            FailureKind::Network => Some(FailoverReason::Network),
            FailureKind::InvalidCredential => Some(FailoverReason::InvalidCredential),
        }
    }
}

/// The wire status string of one terminal usage outcome.
pub(crate) fn status_str(status: UsageStatus) -> &'static str {
    match status {
        UsageStatus::Completed => "completed",
        UsageStatus::Incomplete => "incomplete",
        UsageStatus::Failed => "failed",
    }
}

/// The histogram slot of one latency observation: the first boundary the
/// value fits, or the overflow slot.
fn bucket_index(ms: u64) -> usize {
    LATENCY_BOUNDS_MS
        .iter()
        .filter(|bound| **bound < ms)
        .count()
}

/// Per-key counter state; every count is cumulative since boot.
#[derive(Clone, Default)]
struct KeyOps {
    served: HashMap<(String, &'static str), u64>,
    errors: [u64; 6],
    errors_5xx_by_model: HashMap<String, u64>,
    failovers: [u64; 4],
    ttft_ms: HashMap<String, [u64; HISTOGRAM_SLOTS]>,
    generation_ms: HashMap<String, [u64; HISTOGRAM_SLOTS]>,
}

/// Owned immutable snapshot of one key's counters, for wire conversion.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeyOpsSnapshot {
    /// `(model, status, count)` terminal-outcome counts.
    pub served: Vec<(String, &'static str, u64)>,
    /// `(class, count)` upstream error counts.
    pub errors: Vec<(ErrorClass, u64)>,
    /// `(model, count)` upstream 5xx breakdown.
    pub errors_5xx_by_model: Vec<(String, u64)>,
    /// `(reason, count)` failover event counts.
    pub failovers: Vec<(FailoverReason, u64)>,
    /// `(model, cumulative bucket counts)` ttft observations.
    pub ttft_ms: Vec<(String, [u64; HISTOGRAM_SLOTS])>,
    /// `(model, cumulative bucket counts)` generation-duration observations.
    pub generation_ms: Vec<(String, [u64; HISTOGRAM_SLOTS])>,
}

/// Owned immutable snapshot of the full counter state plus the boot id.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpsSnapshot {
    /// The process-random boot identifier.
    pub boot_id: String,
    /// The histogram boundaries the bucket counts align to.
    pub bounds_ms: [u64; 9],
    /// Per-key snapshots sorted by key id for deterministic wire output.
    pub keys: Vec<(String, KeyOpsSnapshot)>,
}

/// The forwarder-owned cumulative ops counters.
pub struct OpsCounters {
    boot_id: String,
    state: Mutex<HashMap<String, KeyOps>>,
}

impl OpsCounters {
    /// Creates empty counters stamped with the process boot id.
    pub fn new(boot_id: String) -> Self {
        Self {
            boot_id,
            state: Mutex::new(HashMap::new()),
        }
    }

    /// Returns the process-random boot identifier.
    pub fn boot_id(&self) -> &str {
        &self.boot_id
    }

    /// Counts one terminal request outcome against the serving key.
    pub(crate) fn record_served(&self, key: &str, model: &str, status: UsageStatus) {
        let mut guard = self.state.lock();
        *guard
            .entry(key.to_owned())
            .or_default()
            .served
            .entry((model.to_owned(), status_str(status)))
            .or_insert(0) += 1;
    }

    /// Counts one upstream error against the attempting key. `upstream_5xx`
    /// errors additionally break down per model when the model is known.
    pub(crate) fn record_error(&self, key: &str, class: ErrorClass, model: Option<&str>) {
        let mut guard = self.state.lock();
        let ops = guard.entry(key.to_owned()).or_default();
        ops.errors[class.index()] += 1;
        if class == ErrorClass::Upstream5xx
            && let Some(model) = model
        {
            *ops.errors_5xx_by_model.entry(model.to_owned()).or_insert(0) += 1;
        }
    }

    /// Counts one failover event against the key the chain moved away from.
    pub(crate) fn record_failover(&self, key: &str, reason: FailoverReason) {
        let mut guard = self.state.lock();
        guard.entry(key.to_owned()).or_default().failovers[reason.index()] += 1;
    }

    /// Observes one time-to-first-byte latency for the serving key.
    pub(crate) fn record_ttft(&self, key: &str, model: &str, ms: u64) {
        let mut guard = self.state.lock();
        let ops = guard.entry(key.to_owned()).or_default();
        ops.ttft_ms.entry(model.to_owned()).or_default()[bucket_index(ms)] += 1;
    }

    /// Observes one generation duration for the serving key.
    pub(crate) fn record_generation(&self, key: &str, model: &str, ms: u64) {
        let mut guard = self.state.lock();
        let ops = guard.entry(key.to_owned()).or_default();
        ops.generation_ms.entry(model.to_owned()).or_default()[bucket_index(ms)] += 1;
    }

    /// Clones the full cumulative state for sync-report embedding.
    ///
    /// Per-bucket histogram counts convert to the cumulative `le`-style
    /// counts of `07-timeseries-metrics.md` at snapshot time, so the wire
    /// format matches the ingestion contract directly.
    pub fn snapshot(&self) -> OpsSnapshot {
        fn cumulative(mut counts: [u64; HISTOGRAM_SLOTS]) -> [u64; HISTOGRAM_SLOTS] {
            for index in 1..HISTOGRAM_SLOTS {
                counts[index] = counts[index].saturating_add(counts[index - 1]);
            }
            counts
        }
        let guard = self.state.lock();
        let mut keys: Vec<(String, KeyOpsSnapshot)> = guard
            .iter()
            .map(|(key, ops)| {
                let mut served: Vec<(String, &'static str, u64)> = ops
                    .served
                    .iter()
                    .map(|((model, status), count)| (model.clone(), *status, *count))
                    .collect();
                served.sort();
                let errors = ErrorClass::ALL
                    .iter()
                    .zip(ops.errors.iter())
                    .filter(|(_, count)| **count > 0)
                    .map(|(class, count)| (*class, *count))
                    .collect();
                let mut errors_5xx_by_model: Vec<(String, u64)> = ops
                    .errors_5xx_by_model
                    .iter()
                    .map(|(model, count)| (model.clone(), *count))
                    .collect();
                errors_5xx_by_model.sort();
                let failovers = FailoverReason::ALL
                    .iter()
                    .zip(ops.failovers.iter())
                    .filter(|(_, count)| **count > 0)
                    .map(|(reason, count)| (*reason, *count))
                    .collect();
                let mut ttft_ms: Vec<(String, [u64; HISTOGRAM_SLOTS])> = ops
                    .ttft_ms
                    .iter()
                    .map(|(model, counts)| (model.clone(), cumulative(*counts)))
                    .collect();
                ttft_ms.sort();
                let mut generation_ms: Vec<(String, [u64; HISTOGRAM_SLOTS])> = ops
                    .generation_ms
                    .iter()
                    .map(|(model, counts)| (model.clone(), cumulative(*counts)))
                    .collect();
                generation_ms.sort();
                (
                    key.clone(),
                    KeyOpsSnapshot {
                        served,
                        errors,
                        errors_5xx_by_model,
                        failovers,
                        ttft_ms,
                        generation_ms,
                    },
                )
            })
            .collect();
        keys.sort_by(|a, b| a.0.cmp(&b.0));
        OpsSnapshot {
            boot_id: self.boot_id.clone(),
            bounds_ms: LATENCY_BOUNDS_MS,
            keys,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_class_mapping_covers_failure_kinds() {
        let cases = [
            (FailureKind::RateLimited, ErrorClass::RateLimited),
            (FailureKind::ServerError, ErrorClass::Upstream5xx),
            (FailureKind::Network, ErrorClass::Network),
            (
                FailureKind::InvalidCredential,
                ErrorClass::InvalidCredential,
            ),
        ];
        for (kind, want) in cases {
            assert_eq!(ErrorClass::from_failure_kind(kind), want, "case={kind:?}");
        }
    }

    #[test]
    fn live_status_classification() {
        let cases = [
            (200, None),
            (429, Some(ErrorClass::RateLimited)),
            (401, Some(ErrorClass::InvalidCredential)),
            (403, Some(ErrorClass::InvalidCredential)),
            (500, Some(ErrorClass::Upstream5xx)),
            (503, Some(ErrorClass::Upstream5xx)),
            (400, Some(ErrorClass::Upstream4xx)),
            (422, Some(ErrorClass::Upstream4xx)),
        ];
        for (status, want) in cases {
            assert_eq!(ErrorClass::from_live_status(status), want, "case={status}");
        }
    }

    #[test]
    fn failover_reason_includes_invalid_credential() {
        assert_eq!(
            FailoverReason::from_failure_kind(FailureKind::InvalidCredential),
            Some(FailoverReason::InvalidCredential),
            "case=invalid-credential"
        );
        assert_eq!(
            FailoverReason::from_failure_kind(FailureKind::RateLimited),
            Some(FailoverReason::RateLimited),
            "case=rate-limited"
        );
    }

    #[test]
    fn simulated_failover_chain_counts_attempt_and_terminal() {
        let ops = OpsCounters::new("boot-x".to_owned());
        // Chain A -> B: key-a rate-limited (attempt error + failover event),
        // key-b serves the terminal completed outcome.
        ops.record_error("key-a", ErrorClass::RateLimited, None);
        ops.record_failover("key-a", FailoverReason::RateLimited);
        ops.record_served("key-b", "gpt-test", UsageStatus::Completed);
        let snapshot = ops.snapshot();
        let a = &snapshot.keys.iter().find(|(k, _)| k == "key-a").unwrap().1;
        assert_eq!(
            a.errors,
            vec![(ErrorClass::RateLimited, 1)],
            "case=a-errors"
        );
        assert_eq!(
            a.failovers,
            vec![(FailoverReason::RateLimited, 1)],
            "case=a-failovers"
        );
        assert!(a.served.is_empty(), "case=a-never-served");
        let b = &snapshot.keys.iter().find(|(k, _)| k == "key-b").unwrap().1;
        assert_eq!(
            b.served,
            vec![("gpt-test".to_owned(), "completed", 1)],
            "case=b-served"
        );
        assert!(b.errors.is_empty(), "case=b-no-errors");
    }

    #[test]
    fn counters_are_cumulative_and_monotonic() {
        let ops = OpsCounters::new("boot-x".to_owned());
        for _ in 0..5 {
            ops.record_error("key-a", ErrorClass::Network, None);
        }
        let first = ops.snapshot();
        ops.record_error("key-a", ErrorClass::Network, None);
        let second = ops.snapshot();
        let count = |snap: &OpsSnapshot| {
            snap.keys[0]
                .1
                .errors
                .iter()
                .find(|(c, _)| *c == ErrorClass::Network)
                .map(|(_, n)| *n)
                .unwrap_or(0)
        };
        assert_eq!(count(&first), 5, "case=cumulative");
        assert_eq!(count(&second), 6, "case=monotonic");
    }

    #[test]
    fn upstream_5xx_breaks_down_per_model() {
        let ops = OpsCounters::new("boot-x".to_owned());
        ops.record_error("key-a", ErrorClass::Upstream5xx, Some("gpt-test"));
        ops.record_error("key-a", ErrorClass::Upstream5xx, Some("gpt-test"));
        ops.record_error("key-a", ErrorClass::Upstream5xx, None);
        let snapshot = ops.snapshot();
        let key = &snapshot.keys[0].1;
        assert_eq!(key.errors, vec![(ErrorClass::Upstream5xx, 3)], "case=total");
        assert_eq!(
            key.errors_5xx_by_model,
            vec![("gpt-test".to_owned(), 2)],
            "case=per-model"
        );
    }

    #[test]
    fn histogram_buckets_convert_to_cumulative() {
        let ops = OpsCounters::new("boot-x".to_owned());
        ops.record_ttft("key-a", "gpt-test", 50); // slot 0 (<=100)
        ops.record_ttft("key-a", "gpt-test", 300); // slot 2 (<=500)
        ops.record_ttft("key-a", "gpt-test", 99_999); // overflow slot
        let snapshot = ops.snapshot();
        let (_, counts) = &snapshot.keys[0].1.ttft_ms[0];
        assert_eq!(counts[0], 1, "case=le-100");
        assert_eq!(counts[2], 2, "case=le-500-cumulative");
        assert_eq!(counts[HISTOGRAM_SLOTS - 1], 3, "case=inf-total");
    }

    #[test]
    fn boot_id_rides_every_snapshot() {
        let ops = OpsCounters::new("boot-unique".to_owned());
        assert_eq!(ops.boot_id(), "boot-unique", "case=getter");
        assert_eq!(ops.snapshot().boot_id, "boot-unique", "case=snapshot");
    }
}
