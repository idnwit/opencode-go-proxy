//! The pure key-pool state machine: sticky-session round-robin selection,
//! failover, cooldowns, and quota-aware skipping. No time source is read
//! here; every decision is a function of the explicit `now` input.

use std::collections::HashMap;

use crate::eligibility::key_eligible;
use crate::types::{
    DisableReason, KeyId, KeyLifecycle, KeyPoolError, KeySelection, KeyState, KeyStatus,
    MeterPolicy, SessionId, UpstreamMeters,
};
use crate::{
    FAILURE_COOLDOWN_SECS, FailureKind, MAX_STICKY_SESSIONS, RATE_LIMIT_COOLDOWN_SECS,
    STICKY_SESSION_TTL_SECS, UnixSeconds,
};

/// Meter observations older than this many seconds are stale and ignored.
/// docs/specs/core/02-key-pool.md, "Quota awareness" rule 3.
pub const METER_STALENESS_SECS: u64 = 600;

struct KeyEntry {
    id: KeyId,
    state: KeyState,
    meters: UpstreamMeters,
    free_models_enabled: bool,
}

struct StickyEntry {
    key_index: usize,
    last_seen: UnixSeconds,
}

impl StickyEntry {
    fn live(&self, now: UnixSeconds) -> bool {
        now.saturating_sub(self.last_seen) < STICKY_SESSION_TTL_SECS
    }
}

/// Folds one failure into a key's state without ever weakening it.
///
/// Requests in flight can fail after their key already cooled or was disabled,
/// so a late failure keeps a manual disable, never turns a disable into a
/// cooldown, and never shortens a cooldown. A repeated invalid credential
/// refreshes its observation instant, which console latching orders against
/// re-enablement.
fn state_after_failure(state: KeyState, failure: FailureKind, now: UnixSeconds) -> KeyState {
    let cooldown = match (state, failure) {
        (
            KeyState::Disabled {
                reason: DisableReason::Manual,
                ..
            },
            _,
        ) => return state,
        (_, FailureKind::InvalidCredential) => {
            return KeyState::Disabled {
                reason: DisableReason::InvalidCredential,
                invalid_observed_at: Some(now),
            };
        }
        (KeyState::Disabled { .. }, _) => return state,
        (_, FailureKind::RateLimited) => RATE_LIMIT_COOLDOWN_SECS,
        (_, FailureKind::ServerError | FailureKind::Network) => FAILURE_COOLDOWN_SECS,
    };
    let until = now.saturating_add(cooldown);
    match state {
        KeyState::Cooldown { until: current } => KeyState::Cooldown {
            until: until.max(current),
        },
        _ => KeyState::Cooldown { until },
    }
}

/// Pure sticky-session round-robin key-pool state machine.
pub struct KeyPool {
    keys: Vec<KeyEntry>,
    sticky: HashMap<SessionId, StickyEntry>,
    cursor: usize,
}

impl KeyPool {
    /// Creates a pool whose configured keys start active.
    pub fn new(keys: Vec<KeyId>) -> Self {
        Self {
            keys: keys
                .into_iter()
                .map(|id| KeyEntry {
                    id,
                    state: KeyState::Active,
                    meters: UpstreamMeters::new(None, None, None),
                    free_models_enabled: true,
                })
                .collect(),
            sticky: HashMap::new(),
            cursor: 0,
        }
    }

    /// Returns the number of configured keys.
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// Returns whether no keys are configured.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Adds one key to the pool in the active state.
    ///
    /// `docs/specs/console/06-key-pool.md` actions rule 1: a key added at
    /// runtime enters the pool active immediately — no restart. Rejecting
    /// duplicates keeps one pool entry per key id, so round-robin weight and
    /// sticky bookkeeping never split across two entries for one credential.
    pub fn add_key(&mut self, key: KeyId) -> Result<(), KeyPoolError> {
        if self.index_of(&key).is_some() {
            return Err(KeyPoolError::DuplicateKey);
        }
        self.keys.push(KeyEntry {
            id: key,
            state: KeyState::Active,
            meters: UpstreamMeters::new(None, None, None),
            free_models_enabled: true,
        });
        Ok(())
    }

    /// Removes one key from the pool entirely.
    ///
    /// `docs/specs/core/06-account-service.md` pool-sync rule 3: the runtime
    /// pool reconciles to exactly the authoritative set, so keys the account
    /// service drops must leave the pool. Live sticky mappings to the removed
    /// key are dropped; their sessions rebind on the next request exactly as
    /// if the key had failed upstream. Mappings to surviving keys are
    /// index-adjusted so removal never steals another key's affinity.
    pub fn remove_key(&mut self, key: &KeyId) -> Result<(), KeyPoolError> {
        let index = self.index_of(key).ok_or(KeyPoolError::UnknownKey)?;
        self.keys.remove(index);
        self.sticky.retain(|_, entry| entry.key_index != index);
        for entry in self.sticky.values_mut() {
            if entry.key_index > index {
                entry.key_index -= 1;
            }
        }
        self.cursor = if self.keys.is_empty() {
            0
        } else {
            self.cursor % self.keys.len()
        };
        Ok(())
    }

    /// Selects or reuses a key for one session at the supplied time using
    /// [`MeterPolicy::Strict`].
    pub fn select(
        &mut self,
        session: &SessionId,
        now: UnixSeconds,
    ) -> Result<KeySelection, KeyPoolError> {
        self.select_with_policy(session, MeterPolicy::Strict, now)
    }

    /// Selects or reuses a key for one session at the supplied time under
    /// the given [`MeterPolicy`].
    ///
    /// A live sticky mapping wins when its key is still eligible under
    /// `policy`; a mapping whose key is ineligible is rebound, because the
    /// request would fail upstream anyway (spec: "existing sticky sessions may
    /// still failover away"). Under [`MeterPolicy::AllowRateLimitedFallback`],
    /// a sticky key that is `Active` remains sticky even if its meter reports
    /// `rate-limited`, while `Disabled` and `Cooldown` keys are rebound.
    pub fn select_with_policy(
        &mut self,
        session: &SessionId,
        policy: MeterPolicy,
        now: UnixSeconds,
    ) -> Result<KeySelection, KeyPoolError> {
        if let Some(entry) = self.sticky.get(session) {
            if entry.live(now) {
                let key_index = entry.key_index;
                let sticky_ok = match policy {
                    MeterPolicy::Strict => self.eligible(key_index, now),
                    MeterPolicy::AllowRateLimitedFallback => {
                        self.is_active(key_index, now) && self.keys[key_index].free_models_enabled
                    }
                };
                if sticky_ok {
                    if let Some(entry) = self.sticky.get_mut(session) {
                        entry.last_seen = now;
                    }
                    return Ok(KeySelection::new(self.keys[key_index].id.clone(), false));
                }
                // Sticky key ineligible: fall through and rebind.
            } else {
                self.sticky.remove(session);
            }
        }
        let picked = self
            .pick_round_robin(policy, now)
            .ok_or(KeyPoolError::PoolExhausted)?;
        self.bind(session, picked, now);
        Ok(KeySelection::new(self.keys[picked].id.clone(), false))
    }

    /// Moves a session after a pre-first-byte failure and selects another
    /// eligible key using [`MeterPolicy::Strict`]. The failure is recorded even
    /// when no other key is available, so exhaustion never erases health
    /// information.
    pub fn failover(
        &mut self,
        session: &SessionId,
        failed_key: &KeyId,
        failure: FailureKind,
        now: UnixSeconds,
    ) -> Result<KeySelection, KeyPoolError> {
        self.failover_with_policy(session, failed_key, failure, MeterPolicy::Strict, now)
    }

    /// Moves a session after a pre-first-byte failure and selects another
    /// eligible key under the given [`MeterPolicy`]. The failure is recorded
    /// even when no other key is available, so exhaustion never erases health
    /// information.
    pub fn failover_with_policy(
        &mut self,
        session: &SessionId,
        failed_key: &KeyId,
        failure: FailureKind,
        policy: MeterPolicy,
        now: UnixSeconds,
    ) -> Result<KeySelection, KeyPoolError> {
        let index = self.index_of(failed_key).ok_or(KeyPoolError::UnknownKey)?;
        self.keys[index].state = state_after_failure(self.keys[index].state, failure, now);
        let picked = self
            .pick_round_robin(policy, now)
            .ok_or(KeyPoolError::PoolExhausted)?;
        self.bind(session, picked, now);
        Ok(KeySelection::new(self.keys[picked].id.clone(), true))
    }

    /// Records upstream meter observations for one key.
    ///
    /// Snapshots carry their own observation instant, so staleness is a
    /// function of the selection-time clock, never of a poll-time write.
    pub fn update_meters(
        &mut self,
        key: &KeyId,
        meters: UpstreamMeters,
    ) -> Result<(), KeyPoolError> {
        let index = self.index_of(key).ok_or(KeyPoolError::UnknownKey)?;
        self.keys[index].meters = meters;
        Ok(())
    }

    /// Sets operator-controlled enablement for one key.
    pub fn set_enabled(&mut self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        let index = self.index_of(key).ok_or(KeyPoolError::UnknownKey)?;
        self.keys[index].state = if enabled {
            KeyState::Active
        } else {
            KeyState::Disabled {
                reason: DisableReason::Manual,
                invalid_observed_at: None,
            }
        };
        Ok(())
    }

    /// Sets whether one key is eligible for free-model fallback selection.
    pub fn set_free_models_enabled(
        &mut self,
        key: &KeyId,
        enabled: bool,
    ) -> Result<(), KeyPoolError> {
        let index = self.index_of(key).ok_or(KeyPoolError::UnknownKey)?;
        self.keys[index].free_models_enabled = enabled;
        Ok(())
    }

    /// Clears only the invalid-credential disable latch of one key.
    ///
    /// Manual disable, cooldown, and active state are unaffected. The
    /// operation is idempotent because sync recovery signals may repeat after
    /// a lost response.
    pub fn clear_invalid_credential(&mut self, key: &KeyId) -> Result<(), KeyPoolError> {
        let index = self.index_of(key).ok_or(KeyPoolError::UnknownKey)?;
        if let KeyState::Disabled {
            reason: DisableReason::InvalidCredential,
            ..
        } = self.keys[index].state
        {
            self.keys[index].state = KeyState::Active;
        }
        Ok(())
    }

    /// Returns operator-visible status for one key.
    pub fn status(&self, key: &KeyId, now: UnixSeconds) -> Result<KeyStatus, KeyPoolError> {
        let index = self.index_of(key).ok_or(KeyPoolError::UnknownKey)?;
        Ok(self.status_at(index, now))
    }

    /// Returns operator-visible status for every configured key in pool order.
    pub fn statuses(&self, now: UnixSeconds) -> Vec<KeyStatus> {
        (0..self.keys.len())
            .map(|index| self.status_at(index, now))
            .collect()
    }

    fn status_at(&self, index: usize, now: UnixSeconds) -> KeyStatus {
        let entry = &self.keys[index];
        let sticky_sessions = self
            .sticky
            .values()
            .filter(|s| s.key_index == index && s.live(now))
            .count();
        let lifecycle = entry.state.at(now);
        // Cooldown expiry is a function of time: an expired cooldown reports
        // active and carries no remaining time.
        let cooldown_until = match (entry.state, lifecycle) {
            (KeyState::Cooldown { until }, KeyLifecycle::Cooldown) => Some(until),
            _ => None,
        };
        let (disabled_reason, invalid_observed_at) = match entry.state {
            KeyState::Disabled {
                reason,
                invalid_observed_at,
            } => (Some(reason), invalid_observed_at),
            _ => (None, None),
        };
        KeyStatus::new(
            entry.id.clone(),
            lifecycle,
            sticky_sessions,
            entry.meters.clone(),
        )
        .with_cooldown_until(cooldown_until)
        .with_disabled_reason(disabled_reason)
        .with_invalid_credential_observed_at(invalid_observed_at)
        .with_free_models_enabled(entry.free_models_enabled)
    }

    fn index_of(&self, key: &KeyId) -> Option<usize> {
        self.keys.iter().position(|k| &k.id == key)
    }

    fn bind(&mut self, session: &SessionId, key_index: usize, now: UnixSeconds) {
        // The sticky map is bounded: expired entries are swept on insertion
        // pressure, and a still-full map evicts the stalest mapping so a
        // flood of distinct sessions cannot grow memory without limit.
        if !self.sticky.contains_key(session) && self.sticky.len() >= MAX_STICKY_SESSIONS {
            self.sticky.retain(|_, entry| entry.live(now));
            if self.sticky.len() >= MAX_STICKY_SESSIONS {
                self.evict_stalest();
            }
        }
        self.sticky.insert(
            session.clone(),
            StickyEntry {
                key_index,
                last_seen: now,
            },
        );
        if !self.keys.is_empty() {
            self.cursor = (key_index + 1) % self.keys.len();
        }
    }

    /// Removes the mapping with the oldest `last_seen`. Ties break on the
    /// session id's total order, so eviction is deterministic despite hash
    /// map iteration order.
    fn evict_stalest(&mut self) {
        let victim = self
            .sticky
            .iter()
            .min_by(|(session_a, entry_a), (session_b, entry_b)| {
                (entry_a.last_seen, session_a).cmp(&(entry_b.last_seen, session_b))
            })
            .map(|(session, _)| session.clone());
        if let Some(victim) = victim {
            self.sticky.remove(&victim);
        }
    }

    /// Next eligible key in round-robin order starting at the cursor.
    fn pick_round_robin(&mut self, policy: MeterPolicy, now: UnixSeconds) -> Option<usize> {
        let len = self.keys.len();
        if len == 0 {
            return None;
        }
        let allowed_for_policy = |index: usize| match policy {
            MeterPolicy::Strict => true,
            MeterPolicy::AllowRateLimitedFallback => self.keys[index].free_models_enabled,
        };
        if let Some(index) = (0..len)
            .map(|offset| (self.cursor + offset) % len)
            .find(|&index| allowed_for_policy(index) && self.eligible(index, now))
        {
            return Some(index);
        }
        if policy == MeterPolicy::AllowRateLimitedFallback {
            return (0..len)
                .map(|offset| (self.cursor + offset) % len)
                .find(|&index| self.keys[index].free_models_enabled && self.is_active(index, now));
        }
        None
    }

    /// Reports whether any key is selectable under `policy` at `now`.
    ///
    /// Alias availability (`docs/specs/core/10-model-aliases.md`) needs the
    /// eligibility answer without binding a session or moving the round-robin
    /// cursor, so this mirrors [`Self::pick_round_robin`]'s search space as a
    /// pure query.
    pub fn has_eligible(&self, policy: MeterPolicy, now: UnixSeconds) -> bool {
        self.keys.iter().any(|entry| {
            key_eligible(
                entry.state.at(now),
                &entry.meters,
                entry.free_models_enabled,
                policy,
                now,
            )
        })
    }

    fn is_active(&self, index: usize, now: UnixSeconds) -> bool {
        self.keys[index].state.at(now) == KeyLifecycle::Active
            && !self.keys[index].meters.unavailable(now)
    }

    /// A key is eligible when lifecycle-active at `now` and no fresh rolling
    /// or monthly meter reports `rate-limited` (spec: quota awareness). The
    /// shared [`key_eligible`] predicate is the same one console views use.
    fn eligible(&self, index: usize, now: UnixSeconds) -> bool {
        let entry = &self.keys[index];
        key_eligible(
            entry.state.at(now),
            &entry.meters,
            entry.free_models_enabled,
            MeterPolicy::Strict,
            now,
        )
    }
}
