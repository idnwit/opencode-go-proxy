//! Bounded in-memory ring buffer for live request observability.
//!
//! Stores the most recent reported requests in memory for console live-view
//! inspection without writing per-request rows to durable storage.

use std::collections::VecDeque;
use std::sync::Mutex;

use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_metering::UsageStatus;
use ocp_pipeline_core::ProtocolFamily;

/// Default capacity of [`RequestRingBuffer`].
pub const RING_BUFFER_CAPACITY: usize = 1000;

/// One live request entry held in [`RequestRingBuffer`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LiveRequestEntry {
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

/// Bounded FIFO ring buffer of recent [`LiveRequestEntry`] values.
///
/// Interior mutability uses a scope-local `Mutex` per `.rules/architecture.md`
/// §Ownership: guards acquire and release inside single synchronous
/// functions, never across an await point or I/O.
pub struct RequestRingBuffer {
    capacity: usize,
    entries: Mutex<VecDeque<LiveRequestEntry>>,
}

impl RequestRingBuffer {
    /// Creates an empty ring buffer with [`RING_BUFFER_CAPACITY`] (1000) capacity.
    pub fn new() -> Self {
        Self::with_capacity(RING_BUFFER_CAPACITY)
    }

    /// Creates an empty ring buffer with an explicit capacity.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Mutex::new(VecDeque::with_capacity(capacity.min(RING_BUFFER_CAPACITY))),
        }
    }

    /// Pushes one entry, evicting the oldest entry if the buffer is at capacity.
    pub fn push(&self, entry: LiveRequestEntry) {
        if self.capacity == 0 {
            return;
        }
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        while entries.len() >= self.capacity {
            entries.pop_front();
        }
        entries.push_back(entry);
    }

    /// Returns all buffered entries in newest-first order.
    pub fn recent_all(&self) -> Vec<LiveRequestEntry> {
        let Ok(entries) = self.entries.lock() else {
            return Vec::new();
        };
        entries.iter().rev().cloned().collect()
    }

    /// Returns up to `limit` buffered entries for `user_id` in newest-first order.
    pub fn recent_for_user(&self, user_id: &UserId, limit: usize) -> Vec<LiveRequestEntry> {
        let Ok(entries) = self.entries.lock() else {
            return Vec::new();
        };
        entries
            .iter()
            .rev()
            .filter(|entry| &entry.user_id == user_id)
            .take(limit)
            .cloned()
            .collect()
    }

    /// Finds one buffered entry by its record id.
    pub fn get(&self, id: &str) -> Option<LiveRequestEntry> {
        let Ok(entries) = self.entries.lock() else {
            return None;
        };
        entries.iter().rev().find(|entry| entry.id == id).cloned()
    }
}

impl Default for RequestRingBuffer {
    fn default() -> Self {
        Self::new()
    }
}
