//! Wire types for `POST /proxy/usage/report`: the proxy submits exactly
//! one append-only usage record per inference request at stream end; the
//! console service deduplicates by record id. The record mirrors the kernel
//! usage record schema of `docs/specs/core/04-metering.md` in wire form.

mod record;
mod rollup;

use serde::{Deserialize, Serialize};

pub use record::{ProtocolWire, UsageRecordWire, UsageStatusWire};
pub use rollup::UsageRollupEntryWire;

fn default_provider() -> String {
    "opencode-go".to_owned()
}

/// Request of `POST /proxy/usage/report`: exactly one usage record.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UsageReportRequest {
    record: UsageRecordWire,
}

impl UsageReportRequest {
    /// Creates a report request carrying one usage record.
    pub fn new(record: UsageRecordWire) -> Self {
        Self { record }
    }

    /// Returns the usage record.
    pub fn record(&self) -> &UsageRecordWire {
        &self.record
    }
}

/// Response of `POST /proxy/usage/report`.
///
/// Empty in v1: delivery is at-least-once and the proxy stops retrying on any
/// success response, whether the record was new or a duplicate. The empty
/// object keeps the response additive for future fields.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct UsageReportResponse {}

/// Request of `POST /proxy/usage/rollup`: a batch of pre-aggregated usage rollup deltas.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UsageRollupRequest {
    batch_id: String,
    entries: Vec<UsageRollupEntryWire>,
}

impl UsageRollupRequest {
    /// Creates a rollup request carrying one batch id and its rollup entries.
    pub fn new(batch_id: String, entries: Vec<UsageRollupEntryWire>) -> Self {
        Self { batch_id, entries }
    }

    /// Returns the idempotency batch id.
    pub fn batch_id(&self) -> &str {
        &self.batch_id
    }

    /// Returns the rollup entries in this batch.
    pub fn entries(&self) -> &[UsageRollupEntryWire] {
        &self.entries
    }

    /// Consumes the request and returns the batch id and rollup entries.
    pub fn into_parts(self) -> (String, Vec<UsageRollupEntryWire>) {
        (self.batch_id, self.entries)
    }
}

/// Response of `POST /proxy/usage/rollup`.
///
/// Empty in v1: delivery is at-least-once and the proxy stops retrying on any
/// success response, whether the batch was new or a duplicate. The empty
/// object keeps the response additive for future fields.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct UsageRollupResponse {}

#[cfg(test)]
mod tests;
