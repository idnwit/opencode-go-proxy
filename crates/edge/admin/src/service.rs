//! Typed machine-admin business logic over the storage ports.
//!
//! Every method is deterministic: time comes from the injected clock and key
//! material from the injected randomness closure. Nothing here reads a wall
//! clock, an environment variable, or a random source directly.

use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, PlaintextToken, Team, TeamId, TeamMembership, TokenName,
    TokenStatus, UserId, hash_token,
};
use ocp_kernel_keypool::{KeyId, KeyStatus, UnixSeconds};
use ocp_kernel_quota::{QuotaPolicy, VirtualQuota, virtual_quota};
use ocp_storage_contract::UsageAggregate;
use ocp_storage_contract::{
    AccountStore, KeyPoolStore, QuotaStore, StorageError, StoredUpstreamKey, UpstreamKeySecret,
    UsageGroup, UsageQuery, UsageStore,
};

use crate::error::AdminError;
use crate::generate;
use crate::inspect::PoolInspector;
use crate::views;

/// Maximum active downstream tokens per member.
///
/// `docs/specs/console/03-member-tokens.md`: a member may hold at most 20
/// active tokens.
pub const MAX_ACTIVE_TOKENS_PER_MEMBER: usize = 20;

/// Machine admin service wired with storage ports, pool inspection, and
/// injected randomness and time.
pub struct AdminService<S>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    storage: S,
    pool: Box<dyn PoolInspector>,
    randomness: Box<dyn Fn() -> [u8; 32] + Send + Sync>,
    clock: Box<dyn Fn() -> UnixSeconds + Send + Sync>,
}

/// Injected randomness source type.
pub type RandomnessSource = Box<dyn Fn() -> [u8; 32] + Send + Sync>;
/// Injected clock source type, returning unix seconds.
pub type ClockSource = Box<dyn Fn() -> UnixSeconds + Send + Sync>;

impl<S> AdminService<S>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    /// Creates the admin service from ports selected by the composition root.
    ///
    /// `randomness` must be a cryptographically secure byte source in
    /// production; the service never invokes a randomness crate itself.
    pub fn new(
        storage: S,
        pool: Box<dyn PoolInspector>,
        randomness: RandomnessSource,
        clock: ClockSource,
    ) -> Self {
        Self {
            storage,
            pool,
            randomness,
            clock,
        }
    }

    /// Returns the storage port implementation.
    pub fn storage(&self) -> &S {
        &self.storage
    }

    fn now(&self) -> UnixSeconds {
        (self.clock)()
    }

    fn random_bytes(&self) -> [u8; 32] {
        (self.randomness)()
    }
}

impl<S> AdminService<S>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    /// Provisions one downstream token for `owner`, returning plaintext once.
    ///
    /// The plaintext is generated from injected randomness, hashed with
    /// SHA-256 for storage, and never persisted. Creation enforces the
    /// 20-active-token member bound from `docs/specs/console/03-member-tokens.md`.
    pub async fn create_user_token(
        &self,
        owner: &UserId,
        name: TokenName,
    ) -> Result<views::TokenCreation, AdminError> {
        let existing = self.storage.list_tokens(owner).await?;
        let active = existing
            .iter()
            .filter(|token| token.status() == TokenStatus::Active)
            .count();
        if active >= MAX_ACTIVE_TOKENS_PER_MEMBER {
            return Err(AdminError::Conflict("member active token limit reached"));
        }
        let plaintext = PlaintextToken::new(generate::token_plaintext(&self.random_bytes()))
            .map_err(|_| AdminError::BackendUnavailable)?;
        let hash = hash_token(&plaintext);
        let id = DownstreamKeyId::new(generate::opaque_id("ocpkey_", &self.random_bytes()));
        let metadata = DownstreamToken::new(
            id,
            owner.clone(),
            name,
            hash,
            TokenStatus::Active,
            self.now(),
            None,
        );
        self.storage
            .create_token(&metadata)
            .await
            .map_err(|error| match error {
                StorageError::Conflict => AdminError::Conflict("token id collision"),
                other => AdminError::from(other),
            })?;
        Ok(views::TokenCreation::new(metadata, plaintext))
    }

    /// Revokes one downstream key immediately for new requests.
    ///
    /// `docs/specs/core/03-accounts.md` rule 4: revoking a key rejects new
    /// requests immediately; in-flight streams finish.
    pub async fn revoke_downstream_key(&self, id: &DownstreamKeyId) -> Result<(), AdminError> {
        self.storage
            .revoke_token(id)
            .await
            .map_err(|error| match error {
                StorageError::NotFound => AdminError::NotFound("downstream key"),
                other => AdminError::from(other),
            })
    }

    /// Lists one member's downstream keys in masked metadata form.
    pub async fn list_downstream_keys(
        &self,
        owner: &UserId,
    ) -> Result<Vec<views::DownstreamKeyView>, AdminError> {
        let mut tokens = self.storage.list_tokens(owner).await?;
        tokens.sort_by(|a, b| a.id().cmp(b.id()));
        Ok(tokens
            .iter()
            .map(|token| {
                views::DownstreamKeyView::new(
                    token.id().clone(),
                    token.owner().clone(),
                    token.name().as_str().to_owned(),
                    token.status(),
                    token.created_at_unix(),
                    token.last_used_at_unix(),
                )
            })
            .collect())
    }

    /// Adds one upstream key to the pool after boundary shape validation.
    ///
    /// Plaintext is stored inside the persistence boundary only and never
    /// returned (`docs/specs/core/05-admin-api.md`); the response carries the
    /// opaque key id.
    pub async fn add_upstream_key(
        &self,
        secret: &str,
    ) -> Result<views::UpstreamKeyView, AdminError> {
        if !generate::valid_upstream_key_shape(secret) {
            return Err(AdminError::InvalidInput(
                "upstream key must be `oc_sk_` plus an alphanumeric body",
            ));
        }
        let id = KeyId::new(generate::opaque_id("ocuk_", &self.random_bytes()));
        let record = StoredUpstreamKey::new(
            id.clone(),
            UpstreamKeySecret::new(secret.to_owned()),
            true,
            self.now(),
        );
        // Duplicate key material is rejected atomically inside the storage
        // write (single storage owner), identically to the console path:
        // one credential must never double its round-robin weight.
        self.storage.upsert_upstream_key(&record).await?;
        // Runtime propagation per `docs/specs/console/06-key-pool.md`: the
        // key enters the live pool active without a restart. `DuplicateKey`
        // in the pool means the runtime already carries the id — idempotent
        // success; anything else surfaces.
        match self.pool.add_key(record.id()) {
            Ok(()) | Err(ocp_kernel_keypool::KeyPoolError::DuplicateKey) => {}
            Err(_) => return Err(AdminError::RuntimePropagation),
        }
        Ok(views::UpstreamKeyView::new(
            id,
            true,
            record.created_at_unix(),
        ))
    }

    /// Lists upstream keys in deterministic order without key material.
    pub async fn list_upstream_keys(&self) -> Result<Vec<views::UpstreamKeyView>, AdminError> {
        let mut keys = self.storage.list_upstream_keys().await?;
        keys.sort_by(|a, b| a.id().cmp(b.id()));
        Ok(keys
            .iter()
            .map(|key| {
                views::UpstreamKeyView::new(key.id().clone(), key.enabled(), key.created_at_unix())
            })
            .collect())
    }

    /// Sets operator-controlled enablement for one upstream key.
    ///
    /// Persistence is updated first, then the change propagates to the live
    /// pool so disabled keys stop receiving traffic without a restart
    /// (`docs/specs/core/02-key-pool.md` invariant).
    pub async fn set_upstream_key_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
    ) -> Result<(), AdminError> {
        self.storage
            .set_upstream_key_enabled(id, enabled, self.now())
            .await
            .map_err(|error| match error {
                StorageError::NotFound => AdminError::NotFound("upstream key"),
                other => AdminError::from(other),
            })?;
        // Propagation failures surface: `UnknownKey` after a storage/runtime
        // divergence must be visible — the invariant that disabled keys stop
        // receiving selections depends on the live pool applying this.
        self.pool
            .set_enabled(id, enabled)
            .map_err(|_| AdminError::RuntimePropagation)
    }

    /// Runs a bounded usage aggregation query.
    pub async fn usage(
        &self,
        user: Option<UserId>,
        from_unix_ms: u64,
        to_unix_ms: u64,
        group: UsageGroup,
    ) -> Result<Vec<UsageAggregate>, AdminError> {
        let query = UsageQuery::new(user, from_unix_ms, to_unix_ms, group)
            .map_err(|_| AdminError::InvalidInput("`from` must be before `to`"))?;
        Ok(self.storage.query_usage(&query).await?)
    }

    /// Returns the current injected time in unix seconds.
    pub fn now_unix(&self) -> UnixSeconds {
        self.now()
    }

    /// Returns the current UTC calendar month as `[from_ms, to_ms)` for the
    /// default usage window (`docs/specs/core/05-admin-api.md` rule 1).
    pub fn current_month_window_ms(&self) -> (u64, u64) {
        let period = ocp_kernel_quota::QuotaPeriod::containing(self.now());
        (
            period.starts_at_unix() * 1_000,
            period.resets_at_unix() * 1_000,
        )
    }

    /// Builds operator-visible pool status: key states, sticky counts, meters.
    pub fn pool_status(&self) -> Vec<KeyStatus> {
        self.pool.statuses(self.now())
    }

    /// Reads one member's private quota policy.
    pub async fn private_policy(&self, user: &UserId) -> Result<Option<QuotaPolicy>, AdminError> {
        Ok(self.storage.private_policy(user).await?)
    }

    /// Replaces one member's private quota policy.
    ///
    /// `docs/specs/console/02-quota.md`: changes apply to enforcement within
    /// 5 seconds; enforcement recomputes from sources on every check, so a
    /// storage write is sufficient.
    pub async fn set_private_policy(
        &self,
        user: &UserId,
        policy: Option<QuotaPolicy>,
    ) -> Result<(), AdminError> {
        Ok(self.storage.set_private_policy(user, policy).await?)
    }

    /// Creates a team with a generated id, or replaces it when the id exists.
    pub async fn create_team(
        &self,
        name: String,
        policy: QuotaPolicy,
    ) -> Result<TeamId, AdminError> {
        let id = TeamId::new(generate::opaque_id("team_", &self.random_bytes()));
        let team = Team::new(id.clone(), name, policy, self.now())
            .map_err(|_| AdminError::InvalidInput("team name must be 1–64 characters"))?;
        self.storage.upsert_team(&team).await?;
        Ok(id)
    }

    /// Replaces a team's per-member allocation policy and name.
    ///
    /// `docs/specs/console/05-teams.md` rule 4: editing a team's policy
    /// changes the allocation of every member at once, because enforcement
    /// recomputes the virtual quota from sources on every check.
    pub async fn upsert_team(&self, team: &Team) -> Result<(), AdminError> {
        Ok(self.storage.upsert_team(team).await?)
    }

    /// Adds one bare membership; allocation counts at once.
    pub async fn add_team_member(&self, team: &TeamId, user: &UserId) -> Result<(), AdminError> {
        let membership = TeamMembership::new(team.clone(), user.clone(), self.now());
        Ok(self.storage.upsert_membership(&membership).await?)
    }

    /// Removes one membership; allocation stops counting immediately.
    pub async fn remove_team_member(&self, team: &TeamId, user: &UserId) -> Result<(), AdminError> {
        self.storage
            .remove_membership(team, user)
            .await
            .map_err(|error| match error {
                StorageError::NotFound => AdminError::NotFound("team membership"),
                other => AdminError::from(other),
            })
    }

    /// Recomputes one member's virtual quota from live sources.
    ///
    /// The virtual quota is derived, never stored
    /// (`docs/specs/console/02-quota.md` rule 3): private policy plus the
    /// face value of every team policy, composed dimension by dimension.
    pub async fn effective_quota(&self, user: &UserId) -> Result<VirtualQuota, AdminError> {
        let mut sources = Vec::new();
        if let Some(private) = self.storage.private_policy(user).await? {
            sources.push(private);
        }
        sources.extend(self.storage.team_policies_for_member(user).await?);
        Ok(virtual_quota(sources.iter()))
    }
}
