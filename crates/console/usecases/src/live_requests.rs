//! In-memory live request log port for recent request observability.

use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_metering::UsageStatus;
use ocp_pipeline_core::ProtocolFamily;

/// One live request entry held in the in-memory ring buffer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LiveRequest {
    /// Unique usage record identifier.
    pub id: String,
    /// Request start timestamp in unix milliseconds.
    pub timestamp_unix_ms: u64,
    /// Internal member id.
    pub user_id: UserId,
    /// Downstream key id.
    pub downstream_key_id: DownstreamKeyId,
    /// Upstream key id.
    pub upstream_key_id: KeyId,
    /// Sticky session id.
    pub session_id: String,
    /// Upstream provider id.
    pub provider: String,
    /// Downstream protocol family.
    pub protocol: ProtocolFamily,
    /// Exact requested model id, when present.
    pub model: Option<String>,
    /// Input token count.
    pub input_tokens: Option<u64>,
    /// Output token count.
    pub output_tokens: Option<u64>,
    /// Reasoning token count.
    pub reasoning_tokens: Option<u64>,
    /// Cache-read token count.
    pub cache_read_tokens: Option<u64>,
    /// Cache-write token count.
    pub cache_write_tokens: Option<u64>,
    /// Normalized cost in micro-USD.
    pub cost_micro_usd: Option<u64>,
    /// Billing source tag, when reported.
    pub billing_source: Option<String>,
    /// Upstream allowance consumption, when reported.
    pub allowance: Option<u64>,
    /// Exchange completion status.
    pub status: UsageStatus,
    /// Time to first byte in milliseconds, when observed.
    pub first_byte_ms: Option<u64>,
    /// Total request duration in milliseconds.
    pub total_ms: u64,
    /// Captured request body when tracing is enabled.
    pub request_body: Option<String>,
    /// Captured response body when tracing is enabled.
    pub response_body: Option<String>,
}

/// Port for reading recent live requests from an in-memory ring buffer.
pub trait LiveRequestLog: Send + Sync {
    /// Returns all buffered requests in newest-first order.
    fn recent_all(&self) -> Vec<LiveRequest>;
    /// Returns up to `limit` buffered requests for `user` in newest-first order.
    fn recent_for_user(&self, user: &UserId, limit: usize) -> Vec<LiveRequest>;

    /// Returns up to `limit` buffered requests routed through upstream `key`,
    /// newest first.
    ///
    /// Additive default over [`LiveRequestLog::recent_all`] so existing
    /// ring-buffer implementors need no change; the scan is bounded by the
    /// buffer itself (`04-usage-views.md` retention rule: 1000 entries).
    fn recent_for_key(&self, key: &KeyId, limit: usize) -> Vec<LiveRequest> {
        self.recent_all()
            .into_iter()
            .filter(|entry| entry.upstream_key_id == *key)
            .take(limit)
            .collect()
    }
}

/// No-op live request log returning empty results when no ring buffer is wired.
pub struct NullLiveRequestLog;

impl LiveRequestLog for NullLiveRequestLog {
    fn recent_all(&self) -> Vec<LiveRequest> {
        Vec::new()
    }

    fn recent_for_user(&self, _user: &UserId, _limit: usize) -> Vec<LiveRequest> {
        Vec::new()
    }
}
