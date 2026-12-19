//! Wire types for the per-key ops-counter payload riding
//! `POST /proxy/pool/sync`: cumulative-since-boot request, error, failover,
//! and latency-histogram counts plus the process `boot_id` of
//! docs/specs/core/06-account-service.md sync rule 3.
//!
//! The payload is additive-optional on the sync request: receivers that
//! predate it ignore it, and proxies that predate it simply omit it.

use serde::{Deserialize, Serialize};

/// The closed upstream error-class set of
/// docs/specs/core/07-timeseries-metrics.md.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorClassWire {
    /// Upstream returned 429.
    RateLimited,
    /// Upstream returned a 5xx response.
    #[serde(rename = "upstream_5xx")]
    Upstream5xx,
    /// Upstream returned a non-failover 4xx response.
    #[serde(rename = "upstream_4xx")]
    Upstream4xx,
    /// The connection or transport failed.
    Network,
    /// Upstream rejected the credential with 401 or 403.
    InvalidCredential,
    /// The downstream client abandoned the stream before completion.
    ClientAbort,
}

/// The closed failover-reason set of docs/specs/core/07-timeseries-metrics.md.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailoverReasonWire {
    /// The attempt was rate-limited.
    RateLimited,
    /// The attempt failed with an upstream 5xx.
    #[serde(rename = "upstream_5xx")]
    Upstream5xx,
    /// The attempt failed at the transport level.
    Network,
    /// The attempt was rejected as an invalid credential.
    InvalidCredential,
}

/// The terminal outcome status of one served request.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServedStatusWire {
    /// The upstream response completed.
    Completed,
    /// The stream ended before completion was observed.
    Incomplete,
    /// The request failed.
    Failed,
}

/// Terminal-outcome count for one `(model, status)` pair.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ServedCountWire {
    model: String,
    status: ServedStatusWire,
    count: u64,
}

impl ServedCountWire {
    /// Creates one served-count entry.
    pub fn new(model: String, status: ServedStatusWire, count: u64) -> Self {
        Self {
            model,
            status,
            count,
        }
    }

    /// Returns the request model.
    pub fn model(&self) -> &str {
        &self.model
    }
    /// Returns the terminal outcome status.
    pub fn status(&self) -> ServedStatusWire {
        self.status
    }
    /// Returns the cumulative count.
    pub fn count(&self) -> u64 {
        self.count
    }
}

/// Error count for one error class.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ErrorCountWire {
    class: ErrorClassWire,
    count: u64,
}

impl ErrorCountWire {
    /// Creates one error-count entry.
    pub fn new(class: ErrorClassWire, count: u64) -> Self {
        Self { class, count }
    }

    /// Returns the error class.
    pub fn class(&self) -> ErrorClassWire {
        self.class
    }
    /// Returns the cumulative count.
    pub fn count(&self) -> u64 {
        self.count
    }
}

/// Count attributed to one model.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelCountWire {
    model: String,
    count: u64,
}

impl ModelCountWire {
    /// Creates one per-model count entry.
    pub fn new(model: String, count: u64) -> Self {
        Self { model, count }
    }

    /// Returns the model.
    pub fn model(&self) -> &str {
        &self.model
    }
    /// Returns the cumulative count.
    pub fn count(&self) -> u64 {
        self.count
    }
}

/// Failover-event count for one reason.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FailoverCountWire {
    reason: FailoverReasonWire,
    count: u64,
}

impl FailoverCountWire {
    /// Creates one failover-count entry.
    pub fn new(reason: FailoverReasonWire, count: u64) -> Self {
        Self { reason, count }
    }

    /// Returns the failover reason.
    pub fn reason(&self) -> FailoverReasonWire {
        self.reason
    }
    /// Returns the cumulative count.
    pub fn count(&self) -> u64 {
        self.count
    }
}

/// Cumulative `le`-style histogram bucket counts for one model. The counts
/// align to the report-level `bounds_ms`, plus one trailing `+Inf` slot, so
/// `counts.len() == bounds_ms.len() + 1`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OpsHistogramWire {
    model: String,
    counts: Vec<u64>,
}

impl OpsHistogramWire {
    /// Creates one per-model histogram.
    pub fn new(model: String, counts: Vec<u64>) -> Self {
        Self { model, counts }
    }

    /// Returns the model.
    pub fn model(&self) -> &str {
        &self.model
    }
    /// Returns the cumulative bucket counts.
    pub fn counts(&self) -> &[u64] {
        &self.counts
    }
}

/// Cumulative ops counters of one upstream key.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct KeyOpsWire {
    key_id: String,
    #[serde(default)]
    served: Vec<ServedCountWire>,
    #[serde(default)]
    errors: Vec<ErrorCountWire>,
    #[serde(default)]
    errors_5xx_by_model: Vec<ModelCountWire>,
    #[serde(default)]
    failovers: Vec<FailoverCountWire>,
    #[serde(default)]
    ttft_ms: Vec<OpsHistogramWire>,
    #[serde(default)]
    generation_ms: Vec<OpsHistogramWire>,
}

impl KeyOpsWire {
    /// Creates one per-key ops report.
    pub fn new(
        key_id: String,
        served: Vec<ServedCountWire>,
        errors: Vec<ErrorCountWire>,
        errors_5xx_by_model: Vec<ModelCountWire>,
        failovers: Vec<FailoverCountWire>,
        ttft_ms: Vec<OpsHistogramWire>,
        generation_ms: Vec<OpsHistogramWire>,
    ) -> Self {
        Self {
            key_id,
            served,
            errors,
            errors_5xx_by_model,
            failovers,
            ttft_ms,
            generation_ms,
        }
    }

    /// Returns the opaque upstream key id.
    pub fn key_id(&self) -> &str {
        &self.key_id
    }
    /// Returns terminal-outcome counts per `(model, status)`.
    pub fn served(&self) -> &[ServedCountWire] {
        &self.served
    }
    /// Returns error counts per class.
    pub fn errors(&self) -> &[ErrorCountWire] {
        &self.errors
    }
    /// Returns the upstream-5xx per-model breakdown.
    pub fn errors_5xx_by_model(&self) -> &[ModelCountWire] {
        &self.errors_5xx_by_model
    }
    /// Returns failover-event counts per reason.
    pub fn failovers(&self) -> &[FailoverCountWire] {
        &self.failovers
    }
    /// Returns ttft histograms per model.
    pub fn ttft_ms(&self) -> &[OpsHistogramWire] {
        &self.ttft_ms
    }
    /// Returns generation-duration histograms per model.
    pub fn generation_ms(&self) -> &[OpsHistogramWire] {
        &self.generation_ms
    }
}

/// The full ops-counter payload of one sync round: the process boot id, the
/// shared histogram boundaries, and every key with observed activity.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OpsReportWire {
    boot_id: String,
    bounds_ms: Vec<u64>,
    keys: Vec<KeyOpsWire>,
}

impl OpsReportWire {
    /// Creates the ops payload; `bounds_ms` must be ascending because the
    /// console fails closed on mismatched or malformed boundaries.
    pub fn new(boot_id: String, bounds_ms: Vec<u64>, keys: Vec<KeyOpsWire>) -> Self {
        Self {
            boot_id,
            bounds_ms,
            keys,
        }
    }

    /// Returns the process-random boot identifier.
    pub fn boot_id(&self) -> &str {
        &self.boot_id
    }
    /// Returns the shared histogram boundaries in milliseconds.
    pub fn bounds_ms(&self) -> &[u64] {
        &self.bounds_ms
    }
    /// Returns the per-key counter reports.
    pub fn keys(&self) -> &[KeyOpsWire] {
        &self.keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_report() -> OpsReportWire {
        OpsReportWire::new(
            "boot-abc".to_owned(),
            vec![100, 250, 500],
            vec![KeyOpsWire::new(
                "uk-1".to_owned(),
                vec![ServedCountWire::new(
                    "gpt-test".to_owned(),
                    ServedStatusWire::Completed,
                    7,
                )],
                vec![
                    ErrorCountWire::new(ErrorClassWire::RateLimited, 2),
                    ErrorCountWire::new(ErrorClassWire::Upstream5xx, 1),
                ],
                vec![ModelCountWire::new("gpt-test".to_owned(), 1)],
                vec![FailoverCountWire::new(FailoverReasonWire::RateLimited, 2)],
                vec![OpsHistogramWire::new(
                    "gpt-test".to_owned(),
                    vec![3, 4, 5, 5],
                )],
                vec![OpsHistogramWire::new(
                    "gpt-test".to_owned(),
                    vec![1, 2, 2, 2],
                )],
            )],
        )
    }

    #[test]
    fn ops_report_round_trips() {
        let report = sample_report();
        let json = serde_json::to_string(&report).unwrap();
        let back: OpsReportWire = serde_json::from_str(&json).unwrap();
        assert_eq!(back, report, "case=round-trip");
        assert!(
            json.contains("\"boot_id\":\"boot-abc\""),
            "case=boot-id json={json}"
        );
        assert!(json.contains("rate_limited"), "case=snake-case json={json}");
    }

    #[test]
    fn wire_names_match_spec_closed_sets() {
        let classes = [
            (ErrorClassWire::RateLimited, "rate_limited"),
            (ErrorClassWire::Upstream5xx, "upstream_5xx"),
            (ErrorClassWire::Upstream4xx, "upstream_4xx"),
            (ErrorClassWire::Network, "network"),
            (ErrorClassWire::InvalidCredential, "invalid_credential"),
            (ErrorClassWire::ClientAbort, "client_abort"),
        ];
        for (class, want) in classes {
            assert_eq!(
                serde_json::to_string(&class).unwrap(),
                format!("\"{want}\""),
                "case={want}"
            );
        }
        let reasons = [
            (FailoverReasonWire::RateLimited, "rate_limited"),
            (FailoverReasonWire::Upstream5xx, "upstream_5xx"),
            (FailoverReasonWire::Network, "network"),
            (FailoverReasonWire::InvalidCredential, "invalid_credential"),
        ];
        for (reason, want) in reasons {
            assert_eq!(
                serde_json::to_string(&reason).unwrap(),
                format!("\"{want}\""),
                "case=reason-{want}"
            );
        }
    }
}
