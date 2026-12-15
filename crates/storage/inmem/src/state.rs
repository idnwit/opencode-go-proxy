//! Internal storage state. All collections are keyed in deterministic order.

use std::collections::{BTreeMap, HashMap, VecDeque};

use ocp_kernel_accounts::{DownstreamKeyId, DownstreamToken, Member, Team, TeamId, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_metering::UsageRecord;
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::StoredUpstreamKey;

/// Maximum retained usage records; oldest records are evicted beyond this
/// bound. In-memory retention is a bootstrap choice: the durable retention
/// policy is `TBD` in `docs/specs/core/03-accounts.md`.
pub(crate) const MAX_USAGE_RECORDS: usize = 100_000;

/// Mutable storage state owned behind one lock inside [`crate::InMemoryStorage`].
pub(crate) struct State {
    pub(crate) members: BTreeMap<UserId, Member>,
    pub(crate) tokens: BTreeMap<DownstreamKeyId, DownstreamToken>,
    /// Token-hash index for constant-time lookup by presented credential.
    pub(crate) token_hashes: HashMap<ocp_kernel_accounts::TokenHash, DownstreamKeyId>,
    /// Append-only usage records in insertion order; eviction drops the oldest.
    pub(crate) usage: VecDeque<UsageRecord>,
    pub(crate) private_policies: BTreeMap<UserId, QuotaPolicy>,
    pub(crate) teams: BTreeMap<TeamId, Team>,
    /// Bare memberships keyed by (team, user); the value is the membership
    /// creation time so listings round-trip the stored record honestly.
    pub(crate) memberships: BTreeMap<(TeamId, UserId), u64>,
    pub(crate) upstream_keys: BTreeMap<KeyId, StoredUpstreamKey>,
}

impl State {
    /// Creates empty storage state.
    pub(crate) fn new() -> Self {
        Self {
            members: BTreeMap::new(),
            tokens: BTreeMap::new(),
            token_hashes: HashMap::new(),
            usage: VecDeque::new(),
            private_policies: BTreeMap::new(),
            teams: BTreeMap::new(),
            memberships: BTreeMap::new(),
            upstream_keys: BTreeMap::new(),
        }
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}
