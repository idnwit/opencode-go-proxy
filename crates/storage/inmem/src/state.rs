//! Internal storage state. All collections are keyed in deterministic order.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use ocp_kernel_accounts::{DownstreamKeyId, DownstreamToken, Member, Team, TeamId, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_metering::UsageRecord;
use ocp_kernel_quota::QuotaPolicy;
use ocp_metrics_engine::{Resolution, SampleValue, SeriesKey};
use ocp_storage_contract::{AliasAuditEntry, StoredAlias, StoredUpstreamKey};

/// Maximum retained usage records; oldest records are evicted beyond this
/// bound. In-memory retention is a bootstrap choice: the durable retention
/// policy is `TBD` in `docs/specs/core/03-accounts.md`.
pub(crate) const MAX_USAGE_RECORDS: usize = 100_000;

/// Key for an in-memory usage rollup bucket:
/// `(utc_day, user_id, downstream_key_id, provider, model_or_empty, protocol_str)`.
pub(crate) type RollupKey = (
    String,
    UserId,
    DownstreamKeyId,
    String,
    String,
    &'static str,
);

/// Accumulated counters for one usage rollup bucket.
#[derive(Default)]
pub(crate) struct RollupTotals {
    pub(crate) requests: u64,
    pub(crate) incomplete_requests: u64,
    pub(crate) failed_requests: u64,
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) reasoning_tokens: u64,
    pub(crate) cache_read_tokens: u64,
    pub(crate) cache_write_tokens: u64,
    pub(crate) cost_micro_usd: u64,
    pub(crate) allowance: u64,
    pub(crate) first_byte_ms_sum: u64,
    pub(crate) first_byte_count: u64,
    pub(crate) total_ms_sum: u64,
    pub(crate) gen_ms_sum: u64,
    pub(crate) gen_output_tokens: u64,
    pub(crate) cost_known_requests: u64,
}

/// Mutable storage state owned behind one lock inside [`crate::InMemoryStorage`].
pub(crate) struct State {
    pub(crate) members: BTreeMap<UserId, Member>,
    pub(crate) tokens: BTreeMap<DownstreamKeyId, DownstreamToken>,
    /// Token-hash index for constant-time lookup by presented credential.
    pub(crate) token_hashes: HashMap<ocp_kernel_accounts::TokenHash, DownstreamKeyId>,
    /// Append-only usage records in insertion order; eviction drops the oldest.
    pub(crate) usage: VecDeque<UsageRecord>,
    /// Pre-aggregated usage rollups keyed by `(utc_day, user_id, downstream_key_id, provider, model, protocol)`.
    pub(crate) usage_rollups: BTreeMap<RollupKey, RollupTotals>,
    /// Applied rollup batch ids for idempotency.
    pub(crate) usage_rollup_batches: HashSet<String>,
    pub(crate) private_policies: BTreeMap<UserId, QuotaPolicy>,
    pub(crate) teams: BTreeMap<TeamId, Team>,
    /// Bare memberships keyed by (team, user); the value is the membership
    /// creation time so listings round-trip the stored record honestly.
    pub(crate) memberships: BTreeMap<(TeamId, UserId), u64>,
    pub(crate) upstream_keys: BTreeMap<KeyId, StoredUpstreamKey>,
    /// Model-alias definitions keyed by alias id, in deterministic order.
    pub(crate) aliases: BTreeMap<String, StoredAlias>,
    /// Append-only alias mutation audit entries in insertion order.
    pub(crate) alias_audit: Vec<AliasAuditEntry>,
    /// Canonical series metadata keyed by `SeriesKey::canonical_key()`.
    pub(crate) ts_series: BTreeMap<String, SeriesKey>,
    /// Bucketed metric samples keyed by `(resolution, aligned_bucket_ts_unix_s, canonical_key)`.
    pub(crate) ts_samples: BTreeMap<(Resolution, u64, String), SampleValue>,
    /// Applied time-series ingest batch ids mapped to their ingestion timestamp.
    pub(crate) ts_batches: BTreeMap<String, u64>,
    /// Last-seen cumulative ops-counter checkpoints keyed by upstream key id,
    /// valued by `(boot_id, opaque payload)` of the owning proxy boot.
    pub(crate) ops_checkpoints: BTreeMap<String, (String, String)>,
}

impl State {
    /// Creates empty storage state.
    pub(crate) fn new() -> Self {
        Self {
            members: BTreeMap::new(),
            tokens: BTreeMap::new(),
            token_hashes: HashMap::new(),
            usage: VecDeque::new(),
            usage_rollups: BTreeMap::new(),
            usage_rollup_batches: HashSet::new(),
            private_policies: BTreeMap::new(),
            teams: BTreeMap::new(),
            memberships: BTreeMap::new(),
            upstream_keys: BTreeMap::new(),
            aliases: BTreeMap::new(),
            alias_audit: Vec::new(),
            ts_series: BTreeMap::new(),
            ts_samples: BTreeMap::new(),
            ts_batches: BTreeMap::new(),
            ops_checkpoints: BTreeMap::new(),
        }
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}
