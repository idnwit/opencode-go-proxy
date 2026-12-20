//! Console application service: pure-ish page-usecase assembly over storage ports.
//!
//! Deterministic-core rule (`verification.md`): time and randomness are
//! injected; nothing here reads a wall clock or a random source directly.

use std::sync::Arc;

use ocp_kernel_accounts::{DownstreamKeyId, Role, TokenName, UserId};
use ocp_kernel_keypool::UnixSeconds;
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, StorageError, UsageStore};
use ocp_upstream_contract::UpstreamClient;

use crate::dashboard::{DashboardView, SCAN_LIMIT, assemble};
use crate::live_requests::{LiveRequestLog, NullLiveRequestLog};
use crate::period::Period;
use crate::pool::{MeterCache, PoolRuntime};
use crate::requests::{HistoryPage, RequestFilters, RequestRow, paginate};
use crate::{ConsoleError, ConsoleIdentity, TokenCreation, TokenRow, admin, pool, tokens};

/// Injected randomness source type: cryptographically secure in production.
pub type RandomnessSource = Box<dyn Fn() -> [u8; 32] + Send + Sync>;
/// Injected clock source type, returning unix seconds.
pub type ClockSource = Box<dyn Fn() -> UnixSeconds + Send + Sync>;

/// Console application service for member and admin operations.
pub struct ConsoleUseCases<S, U>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
    U: UpstreamClient,
{
    storage: S,
    upstream: U,
    randomness: RandomnessSource,
    clock: ClockSource,
    pool: Box<dyn PoolRuntime>,
    meters: MeterCache,
    live_requests: Arc<dyn LiveRequestLog>,
    provider_catalog: Option<Arc<dyn ocp_upstream_contract::ProviderCatalog>>,
}

impl<S, U> ConsoleUseCases<S, U>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
    U: UpstreamClient,
{
    /// Creates console use cases from ports selected by the composition root.
    ///
    /// `pool` is the runtime key-pool handle wired to the forwarding owner;
    /// meter poll results are cached in-process for
    /// [`pool::METER_CACHE_TTL_SECS`](crate::pool) per key.
    pub fn new(
        storage: S,
        upstream: U,
        randomness: RandomnessSource,
        clock: ClockSource,
        pool: Box<dyn PoolRuntime>,
    ) -> Self {
        Self {
            storage,
            upstream,
            randomness,
            clock,
            pool,
            meters: MeterCache::new(),
            live_requests: Arc::new(NullLiveRequestLog),
            provider_catalog: None,
        }
    }

    pub fn set_provider_catalog(
        &mut self,
        catalog: Arc<dyn ocp_upstream_contract::ProviderCatalog>,
    ) {
        self.provider_catalog = Some(catalog);
    }

    pub fn provider_definitions(&self) -> Vec<ocp_upstream_contract::ProviderDefinition> {
        self.provider_catalog
            .as_ref()
            .map_or_else(Vec::new, |catalog| catalog.definitions())
    }

    pub async fn add_provider_key(
        &self,
        identity: &ConsoleIdentity,
        secret: &str,
        provider: &str,
        config: &str,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        let catalog = self
            .provider_catalog
            .as_ref()
            .ok_or(ConsoleError::InvalidInput)?;
        catalog
            .validate(provider, secret.trim(), config)
            .map_err(|_| ConsoleError::InvalidInput)?;
        self.store_pool_key(identity, secret.trim(), Some((provider, config)))
            .await
    }

    /// Attaches a live-request ring buffer log to this service.
    pub fn with_live_requests(mut self, log: Arc<dyn LiveRequestLog>) -> Self {
        self.live_requests = log;
        self
    }

    /// Replaces the live-request log in place.
    pub fn set_live_requests(&mut self, log: Arc<dyn LiveRequestLog>) {
        self.live_requests = log;
    }

    /// Returns the storage implementation.
    pub fn storage(&self) -> &S {
        &self.storage
    }
    /// Returns the upstream client port.
    pub fn upstream(&self) -> &U {
        &self.upstream
    }
    /// Returns the current injected time in unix seconds.
    pub fn now_unix(&self) -> UnixSeconds {
        (self.clock)()
    }

    /// Creates one self-service downstream token, returning plaintext once.
    pub async fn create_token(
        &self,
        identity: &ConsoleIdentity,
        name: TokenName,
    ) -> Result<TokenCreation, ConsoleError> {
        tokens::create(
            self.storage(),
            identity.user_id(),
            name,
            &self.randomness,
            self.now_unix(),
        )
        .await
    }

    /// Lists the member's token rows in masked form.
    pub async fn list_tokens(
        &self,
        identity: &ConsoleIdentity,
    ) -> Result<Vec<TokenRow>, ConsoleError> {
        tokens::list_rows(self.storage(), identity.user_id(), self.now_unix()).await
    }

    /// Revokes one downstream token owned by the member.
    pub async fn revoke_token(
        &self,
        identity: &ConsoleIdentity,
        token: &DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        tokens::revoke(self.storage(), identity.user_id(), token).await
    }

    /// Regenerates one active downstream token owned by the member, returning
    /// the replacement plaintext once.
    pub async fn regenerate_token(
        &self,
        identity: &ConsoleIdentity,
        token: &DownstreamKeyId,
    ) -> Result<TokenCreation, ConsoleError> {
        tokens::regenerate(
            self.storage(),
            identity.user_id(),
            token,
            &self.randomness,
            self.now_unix(),
        )
        .await
    }

    /// Revokes one token of any member; admin only.
    ///
    /// `docs/specs/console/03-member-tokens.md` self-service rule 2: admins
    /// may revoke any member's token. Ownership is still verified against the
    /// target member's token list, so a token id never crosses members.
    pub async fn admin_revoke_token(
        &self,
        identity: &ConsoleIdentity,
        user: &UserId,
        token: &DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        tokens::revoke(self.storage(), user, token).await
    }

    /// Reads one page of the member's request history.
    ///
    /// NOTE(storage-gap): the usage contract exposes no cursor-aware scan, so
    /// pagination walks a bounded newest-first window of [`SCAN_LIMIT`]
    /// records; the cursor is a position inside that window.
    pub async fn request_history(
        &self,
        identity: &ConsoleIdentity,
        filters: &RequestFilters,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<HistoryPage, ConsoleError> {
        let user = identity.user_id();
        let records = self.live_requests.recent_for_user(user, SCAN_LIMIT);
        let names = tokens::token_name_map(self.storage(), user).await?;
        let rows: Vec<RequestRow> = records
            .iter()
            .map(|entry| RequestRow::from_live(entry, None).with_token_lookup(&names))
            .collect();
        let mut models: Vec<String> = rows.iter().filter_map(|row| row.model.clone()).collect();
        models.sort();
        models.dedup();
        let tokens_list: Vec<(String, String)> = self
            .list_tokens(identity)
            .await?
            .iter()
            .map(|row| (row.id.as_str().to_owned(), row.name.clone()))
            .collect();
        let (rows, next_cursor) = paginate(rows, filters, cursor, limit);
        Ok(HistoryPage {
            rows,
            next_cursor,
            models,
            tokens: tokens_list,
        })
    }

    /// Builds the admin fleet usage view for the selected period.
    pub async fn admin_fleet(
        &self,
        identity: &ConsoleIdentity,
        period: Period,
    ) -> Result<admin::AdminFleetView, ConsoleError> {
        require_admin(identity)?;
        let (from_ms, to_ms) = period.window_ms(self.now_unix());
        admin::fleet(self.storage(), from_ms, to_ms).await
    }

    /// Replaces a member's private quota policy; admin only.
    ///
    /// `docs/specs/console/02-quota.md` admin rule 2: enforcement recomputes
    /// from sources on every check, so a storage write applies within the
    /// propagation budget without restart.
    pub async fn set_private_policy(
        &self,
        identity: &ConsoleIdentity,
        user: &UserId,
        policy: Option<QuotaPolicy>,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        self.storage()
            .set_private_policy(user, policy)
            .await
            .map_err(|_| ConsoleError::Backend)
    }

    /// Creates a team with a generated id; admin only.
    pub async fn create_team(
        &self,
        identity: &ConsoleIdentity,
        name: String,
        policy: QuotaPolicy,
    ) -> Result<ocp_kernel_accounts::TeamId, ConsoleError> {
        require_admin(identity)?;
        crate::admin_teams::create_team(
            self.storage(),
            name,
            policy,
            &self.randomness,
            self.now_unix(),
        )
        .await
    }

    /// Updates a team name and uniform per-member policy; admin only.
    pub async fn update_team(
        &self,
        identity: &ConsoleIdentity,
        team: &ocp_kernel_accounts::TeamId,
        name: String,
        policy: QuotaPolicy,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        crate::admin_teams::update_team(self.storage(), team, name, policy).await
    }

    /// Deletes a team and cascades memberships; admin only.
    pub async fn delete_team(
        &self,
        identity: &ConsoleIdentity,
        team: &ocp_kernel_accounts::TeamId,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        crate::admin_teams::delete_team(self.storage(), team).await
    }

    /// Adds one member to a team; admin only.
    pub async fn add_team_member(
        &self,
        identity: &ConsoleIdentity,
        team: &ocp_kernel_accounts::TeamId,
        user: &UserId,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        crate::admin_teams::add_team_member(self.storage(), team, user, self.now_unix()).await
    }

    /// Removes one member from a team; admin only.
    pub async fn remove_team_member(
        &self,
        identity: &ConsoleIdentity,
        team: &ocp_kernel_accounts::TeamId,
        user: &UserId,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        crate::admin_teams::remove_team_member(self.storage(), team, user).await
    }

    /// Lists members with quota composition for the admin members page.
    pub async fn admin_members_list(
        &self,
        identity: &ConsoleIdentity,
    ) -> Result<Vec<admin::AdminMemberRow>, ConsoleError> {
        require_admin(identity)?;
        admin::members_list(self.storage(), self.now_unix()).await
    }

    /// Lists teams for the admin teams page.
    pub async fn admin_teams_list(
        &self,
        identity: &ConsoleIdentity,
    ) -> Result<Vec<crate::admin_teams::AdminTeamRow>, ConsoleError> {
        require_admin(identity)?;
        crate::admin_teams::teams_list(self.storage(), self.now_unix()).await
    }

    /// Builds the admin key-pool view: runtime state, stored metadata, and
    /// cached upstream meters; admin only.
    ///
    /// `docs/specs/console/06-key-pool.md` invariant: meter unavailability
    /// never blocks pool management — poll failures degrade to `—` rows.
    pub async fn admin_pool(
        &self,
        identity: &ConsoleIdentity,
    ) -> Result<pool::AdminPoolView, ConsoleError> {
        require_admin(identity)?;
        let mut view = pool::assemble(
            self.storage(),
            self.upstream(),
            &*self.pool,
            &self.meters,
            self.now_unix(),
        )
        .await?;
        let definitions = self.provider_definitions();
        for row in &mut view.rows {
            row.supports_balance = definitions
                .iter()
                .any(|definition| definition.id == row.provider && definition.supports_balance);
        }
        Ok(view)
    }

    /// Adds one upstream key at runtime; admin only.
    ///
    /// `docs/specs/console/06-key-pool.md` actions rule 1: shape-validated,
    /// stored, and immediately active in the live pool — never rendered
    /// again. Duplicate key material conflicts: one credential must not
    /// double its round-robin weight through two entries. The list-then-write
    /// pre-check shapes the common-case error; the authoritative rejection
    /// is the storage write itself, atomic under the single storage owner.
    pub async fn add_pool_key(
        &self,
        identity: &ConsoleIdentity,
        secret: &str,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        let secret = secret.trim();
        if !pool::valid_upstream_key_shape(secret) {
            return Err(ConsoleError::InvalidInput);
        }
        self.store_pool_key(identity, secret, None).await
    }

    async fn store_pool_key(
        &self,
        identity: &ConsoleIdentity,
        secret: &str,
        provider: Option<(&str, &str)>,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        let existing = self
            .storage()
            .list_upstream_keys()
            .await
            .map_err(|_| ConsoleError::Backend)?;
        if existing.iter().any(|key| key.secret().expose() == secret) {
            return Err(ConsoleError::Conflict);
        }
        let id =
            ocp_kernel_keypool::KeyId::new(crate::tokens::opaque_id("ocuk_", &(self.randomness)()));
        let record = ocp_storage_contract::StoredUpstreamKey::new(
            id.clone(),
            ocp_storage_contract::UpstreamKeySecret::new(secret.to_owned()),
            true,
            self.now_unix(),
        );
        let record = match provider {
            Some((id, json)) => record
                .with_provider(id.to_owned())
                .with_config_json(Some(json.to_owned())),
            None => record,
        };
        self.storage()
            .upsert_upstream_key(&record)
            .await
            .map_err(|error| match error {
                ocp_storage_contract::StorageError::Conflict => ConsoleError::Conflict,
                _ => ConsoleError::Backend,
            })?;
        // `DuplicateKey` in the live pool means the runtime already carries
        // the id (restart divergence or retry): the net state is correct, so
        // the addition is idempotently successful. Anything else surfaces.
        match self.pool.add_key(&id) {
            Ok(()) | Err(ocp_kernel_keypool::KeyPoolError::DuplicateKey) => Ok(()),
            Err(_) => Err(ConsoleError::Backend),
        }
    }

    /// Applies operator enablement to one upstream key; admin only.
    ///
    /// Persistence is updated first, then the change propagates to the live
    /// pool so a disabled key receives no new selections within one page
    /// refresh cycle (`docs/specs/console/06-key-pool.md` invariant).
    pub async fn set_pool_key_enabled(
        &self,
        identity: &ConsoleIdentity,
        key: &ocp_kernel_keypool::KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        self.storage()
            .set_upstream_key_enabled(key, enabled, self.now_unix())
            .await
            .map_err(|error| match error {
                ocp_storage_contract::StorageError::NotFound => ConsoleError::NotFound,
                _ => ConsoleError::Backend,
            })?;
        // Propagation failures surface: `UnknownKey` here means storage and
        // the live pool diverged, and claiming success would violate the
        // invariant that a disabled key stops receiving selections.
        self.pool
            .set_enabled(key, enabled)
            .map_err(|_| ConsoleError::Backend)
    }

    /// Applies the operator `free_models_enabled` toggle to one upstream key;
    /// admin only.
    ///
    /// Persistence is updated first, then the change propagates to the live
    /// pool.
    pub async fn set_pool_key_free_models_enabled(
        &self,
        identity: &ConsoleIdentity,
        key: &ocp_kernel_keypool::KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        self.storage()
            .set_upstream_key_free_models_enabled(key, enabled)
            .await
            .map_err(map_not_found_or_backend)?;
        self.pool
            .set_free_models_enabled(key, enabled)
            .map_err(|_| ConsoleError::Backend)
    }

    /// Toggles request-body tracing for one member; admin only.
    pub async fn set_member_trace_enabled(
        &self,
        identity: &ConsoleIdentity,
        target: &UserId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        self.storage()
            .set_member_trace_enabled(target, enabled)
            .await
            .map_err(map_not_found_or_backend)
    }

    /// Toggles request-body tracing for one downstream token; owner or admin.
    pub async fn set_token_trace_enabled(
        &self,
        identity: &ConsoleIdentity,
        token: &DownstreamKeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        if identity.role() != Role::Admin {
            let owned = self
                .storage()
                .list_tokens(identity.user_id())
                .await
                .map_err(|_| ConsoleError::Backend)?;
            if !owned.iter().any(|existing| existing.id() == token) {
                return Err(ConsoleError::NotFound);
            }
        }
        self.storage()
            .set_token_trace_enabled(token, enabled)
            .await
            .map_err(map_not_found_or_backend)
    }

    /// Toggles request-body tracing for one upstream pool key; admin only.
    pub async fn set_pool_key_trace_enabled(
        &self,
        identity: &ConsoleIdentity,
        key: &ocp_kernel_keypool::KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        self.storage()
            .set_upstream_key_trace_enabled(key, enabled)
            .await
            .map_err(map_not_found_or_backend)
    }

    /// Deletes one upstream key from storage and the live pool; admin only.
    pub async fn delete_pool_key(
        &self,
        identity: &ConsoleIdentity,
        key: &ocp_kernel_keypool::KeyId,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        self.storage()
            .delete_upstream_key(key)
            .await
            .map_err(|error| match error {
                ocp_storage_contract::StorageError::NotFound => ConsoleError::NotFound,
                _ => ConsoleError::Backend,
            })?;
        match self.pool.remove_key(key) {
            Ok(()) | Err(ocp_kernel_keypool::KeyPoolError::UnknownKey) => Ok(()),
            Err(_) => Err(ConsoleError::Backend),
        }
    }

    /// Builds the pool-key usage detail (`/admin/pool/keys/{id}`); admin only.
    ///
    /// The time-series store arrives as a separate parameter because the
    /// composition root wires one storage object behind several ports: in
    /// practice the same backend answers `KeyPoolStore` and
    /// `TimeSeriesStore`, but the usecase depends on each port explicitly.
    pub async fn admin_pool_key_usage<T: ocp_storage_contract::TimeSeriesStore>(
        &self,
        identity: &ConsoleIdentity,
        key: &ocp_kernel_keypool::KeyId,
        period: Period,
        model: Option<String>,
        timeseries: &T,
    ) -> Result<crate::pool_key_usage::PoolKeyUsageView, ConsoleError> {
        let provider = self
            .storage()
            .list_upstream_keys()
            .await
            .map_err(|_| ConsoleError::Backend)?
            .iter()
            .find(|record| record.id() == key)
            .map(|record| record.provider().to_owned())
            .unwrap_or_default();
        let supports_balance = self
            .provider_definitions()
            .iter()
            .any(|definition| definition.id == provider && definition.supports_balance);
        let request = crate::pool_key_usage::PoolKeyUsageRequest {
            key: key.clone(),
            period,
            model,
            supports_balance,
        };
        crate::pool_key_usage::assemble(
            self.storage(),
            timeseries,
            &*self.pool,
            &*self.live_requests,
            identity,
            &request,
            self.now_unix(),
        )
        .await
    }

    /// Records an operator meter-refresh request for one pool key
    /// (`docs/specs/core/06-account-service.md` refresh-on-demand); admin
    /// only. Unknown keys are `NotFound` — a refresh for nothing must not
    /// pretend to be on its way.
    pub async fn admin_request_meter_refresh(
        &self,
        identity: &ConsoleIdentity,
        key: &ocp_kernel_keypool::KeyId,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        let keys = self
            .storage()
            .list_upstream_keys()
            .await
            .map_err(|_| ConsoleError::Backend)?;
        if !keys.iter().any(|record| record.id() == key) {
            return Err(ConsoleError::NotFound);
        }
        self.pool.request_meter_refresh(key);
        Ok(())
    }

    /// Reads the live provider catalog for model choices in policy editors.
    ///
    /// `docs/specs/console/02-quota.md` admin rule 3: model ids offered in
    /// the editor come from the upstream catalog, never hardcoded.
    pub async fn model_catalog(
        &self,
        identity: &ConsoleIdentity,
        credential: &ocp_upstream_contract::UpstreamCredential,
    ) -> Result<ocp_upstream_contract::ModelCatalog, ConsoleError> {
        require_admin(identity)?;
        self.upstream
            .model_catalog(credential)
            .await
            .map_err(|_| ConsoleError::Backend)
    }
}

impl<S, U> ConsoleUseCases<S, U>
where
    S: AccountStore
        + UsageStore
        + QuotaStore
        + KeyPoolStore
        + ocp_storage_contract::TimeSeriesStore,
    U: UpstreamClient,
{
    /// Builds one member's dashboard for the selected period.
    ///
    /// The traffic chart reads the minute-grain timeseries counters, so the
    /// assembly requires the time-series port alongside the billing stores.
    pub async fn member_dashboard(
        &self,
        identity: &ConsoleIdentity,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<DashboardView, ConsoleError> {
        assemble(
            self.storage(),
            &*self.live_requests,
            identity.user_id(),
            period,
            model_filter,
            self.now_unix(),
        )
        .await
    }

    /// Builds the admin drill-down for one member, embedding the same usage
    /// anatomy the member sees (`04-usage-views.md` unified anatomy).
    pub async fn admin_member(
        &self,
        identity: &ConsoleIdentity,
        user: &UserId,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<admin::AdminMemberView, ConsoleError> {
        require_admin(identity)?;
        admin::member_detail(
            self.storage(),
            &*self.live_requests,
            user,
            period,
            model_filter,
            self.now_unix(),
        )
        .await
    }

    /// Builds the admin team detail view with the unified usage anatomy
    /// derived at query time over current members.
    pub async fn admin_team_detail(
        &self,
        identity: &ConsoleIdentity,
        team: &ocp_kernel_accounts::TeamId,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<Option<crate::admin_teams::AdminTeamView>, ConsoleError> {
        require_admin(identity)?;
        crate::admin_teams::team_detail(
            self.storage(),
            &*self.live_requests,
            team,
            period,
            model_filter,
            self.now_unix(),
        )
        .await
    }

    /// Builds the downstream-token usage detail view (`/tokens/{id}`).
    ///
    /// Ownership resolves inside the assembly: a token foreign to the
    /// requester is `NotFound` before any usage read runs.
    pub async fn token_usage(
        &self,
        identity: &ConsoleIdentity,
        token: &DownstreamKeyId,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<crate::token_usage::TokenUsageView, ConsoleError> {
        crate::token_usage::assemble(
            self.storage(),
            &*self.live_requests,
            identity,
            token,
            period,
            model_filter,
            self.now_unix(),
        )
        .await
    }
}

fn require_admin(identity: &ConsoleIdentity) -> Result<(), ConsoleError> {
    if identity.role() == Role::Admin {
        Ok(())
    } else {
        Err(ConsoleError::Forbidden)
    }
}

fn map_not_found_or_backend(error: StorageError) -> ConsoleError {
    match error {
        StorageError::NotFound => ConsoleError::NotFound,
        _ => ConsoleError::Backend,
    }
}
