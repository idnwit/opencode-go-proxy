//! The usage-report port: one record per terminated exchange.

use std::sync::Arc;

use ocp_kernel_metering::UsageRecord;

/// Optional traced request and response bodies captured in memory when trace
/// mode is enabled.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TracePayload {
    /// Captured request body when tracing is enabled.
    pub request_body: Option<String>,
    /// Captured response body when tracing is enabled.
    pub response_body: Option<String>,
}

/// Fire-and-forget usage-record sink injected by the composition root.
///
/// It is synchronous so an exchange can finalize from `Drop`. A sink may drop
/// or delay a record, but it never blocks or fails forwarding.
pub type UsageSink = Arc<dyn Fn(UsageRecord, TracePayload) + Send + Sync>;
