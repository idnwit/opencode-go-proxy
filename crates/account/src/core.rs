//! The concrete account core: storage-backed services.
//!
//! Composition roots build one `AccountCore` over the selected storage port;
//! it implements [`crate::AccountOperations`] for the axum surfaces.
//! Everything here is deterministic-core: time and randomness are injected.

use std::sync::Arc;

use ocp_console_usecases::{ConsoleError, ConsoleIdentity, ConsoleUseCases};
use ocp_internal_api::{
    PoolSyncRequest, PoolSyncResponse, UsageReportRequest, UsageReportResponse, UsageRollupRequest,
    UsageRollupResponse, ValidateRequest, ValidateResponse,
};
use ocp_kernel_accounts::UserId;
use ocp_storage_contract::{
    AccountStore, AliasStore, KeyPoolStore, OpsCheckpointStore, QuotaStore, TimeSeriesStore,
    UsageStore,
};

use crate::error::AccountError;
use crate::null_upstream::NullUpstream;
use crate::proxy::ClockSource;
use crate::registry_pool::RegistryPoolInspector;
use crate::report::ReportDedupe;
use crate::ring_buffer::RequestRingBuffer;
use crate::sync::RuntimeRegistry;
use crate::{report, sync, validate};

/// Injected randomness shared by the console token flow.
pub type SharedRandomness = Arc<dyn Fn() -> [u8; 32] + Send + Sync>;

/// The storage-backed account core over one storage port.
///
/// The core holds no live key pool; it owns the last-known runtime state
/// reported by sync. Mutations propagate to the proxy through the next sync
/// round. The console use-case service runs in the same process with
/// `NullUpstream` and the registry-backed pool runtime: the console pool page
/// renders last-known sync state rather than polling an upstream.
pub struct AccountCore<S>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
{
    /// The storage port implementation backing every surface.
    pub storage: S,
    /// The console use-case service called in process by the console UI.
    pub usecases: Arc<ConsoleUseCases<S, NullUpstream>>,
    /// The bounded usage-report dedupe window.
    pub dedupe: ReportDedupe,
    /// Bounded in-memory ring buffer for live request observability.
    pub ring_buffer: Arc<RequestRingBuffer>,
    /// Last-known runtime pool state from sync reports.
    pub registry: RuntimeRegistry,
    /// The injected clock in unix seconds.
    pub clock: ClockSource,
    /// Bootstrap admin emails for first-sign-in role resolution.
    pub bootstrap_admin_emails: Vec<String>,
}

impl<S> AccountCore<S>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
{
    /// Builds the core services over one storage implementation.
    ///
    /// `randomness` must be cryptographically secure in production; one
    /// shared source backs the console token flow.
    pub fn new(storage: S, randomness: SharedRandomness, clock: ClockSource) -> Self {
        let registry = RuntimeRegistry::new();
        let console_randomness: ocp_console_usecases::RandomnessSource = {
            let randomness = Arc::clone(&randomness);
            Box::new(move || randomness())
        };
        let console_clock: ocp_console_usecases::ClockSource = {
            let clock = Arc::clone(&clock);
            Box::new(move || clock())
        };
        let usecases = Arc::new(ConsoleUseCases::new(
            storage.clone(),
            NullUpstream,
            console_randomness,
            console_clock,
            // The console pool screen renders last-known sync state; its
            // mutations persist to storage and propagate on the next sync.
            Box::new(RegistryPoolInspector::new(registry.clone())),
        ));
        Self {
            storage,
            usecases,
            dedupe: ReportDedupe::new(),
            ring_buffer: Arc::new(RequestRingBuffer::new()),
            registry,
            clock,
            bootstrap_admin_emails: Vec::new(),
        }
    }

    /// Returns the shared live-request ring buffer.
    pub fn ring_buffer(&self) -> &Arc<RequestRingBuffer> {
        &self.ring_buffer
    }

    /// Sets the bootstrap admin emails consulted at member provisioning.
    ///
    /// Role resolution is server-side even though the identity verifier
    /// computed the same answer at verification time: privilege-affecting
    /// input derives only from configuration and verified session claims.
    pub fn with_bootstrap_admins(mut self, emails: Vec<String>) -> Self {
        self.bootstrap_admin_emails = emails;
        self
    }

    pub fn with_provider_catalog(
        mut self,
        catalog: Arc<dyn ocp_upstream_contract::ProviderCatalog>,
    ) -> Self {
        if let Some(usecases) = Arc::get_mut(&mut self.usecases) {
            usecases.set_provider_catalog(catalog);
        }
        self
    }

    /// Attaches a live-request ring buffer log to the console use-case service.
    pub fn with_live_requests(
        mut self,
        log: Arc<dyn ocp_console_usecases::LiveRequestLog>,
    ) -> Self {
        if let Some(usecases) = Arc::get_mut(&mut self.usecases) {
            usecases.set_live_requests(log);
        }
        self
    }
}

impl<S> AccountCore<S>
where
    S: AccountStore
        + UsageStore
        + QuotaStore
        + KeyPoolStore
        + TimeSeriesStore
        + Clone
        + Send
        + Sync
        + 'static,
{
    /// Ingests one pre-aggregated usage rollup batch idempotently.
    pub async fn rollup(
        &self,
        request: UsageRollupRequest,
    ) -> Result<UsageRollupResponse, AccountError> {
        report::rollup(&self.storage, (self.clock)(), &request).await
    }
}

/// Shared validate operation helper for [`crate::AccountOperations`] implementations.
pub(crate) async fn validate_now<S>(
    core: &AccountCore<S>,
    request: &ValidateRequest,
) -> Result<ValidateResponse, AccountError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
{
    validate::validate(&core.storage, request, (core.clock)()).await
}

/// Shared usage-report operation helper for [`crate::AccountOperations`] implementations.
pub(crate) async fn report_record<S>(
    core: &AccountCore<S>,
    request: &UsageReportRequest,
) -> Result<UsageReportResponse, AccountError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
{
    report::report(&core.dedupe, &core.ring_buffer, request.record()).await
}

/// Shared pool-sync operation helper for [`crate::AccountOperations`] implementations.
pub(crate) async fn sync_round<S>(
    core: &AccountCore<S>,
    request: &PoolSyncRequest,
) -> Result<PoolSyncResponse, AccountError>
where
    S: AccountStore
        + UsageStore
        + QuotaStore
        + KeyPoolStore
        + OpsCheckpointStore
        + AliasStore
        + Clone
        + Send
        + Sync
        + 'static,
{
    sync::sync(&core.storage, &core.registry, request, (core.clock)()).await
}

/// Shared first-sign-in provisioning helper used in process by the console.
///
/// A new member enters enabled with the admin role exactly when the verified
/// email is bootstrap-listed (case-insensitively); the Clerk organization-role
/// claim is not consulted (`01-identity.md` users-and-roles rule 1). Every
/// other new member starts disabled. An existing member refreshes only an
/// upgrade to admin, so admin-granted roles persist until an admin revokes
/// them; profile fields and enablement stay stored-state. Profile data comes
/// only from verified session claims or the provider directory.
pub async fn provision_member<S>(
    core: &AccountCore<S>,
    user_id: &str,
    subject: &str,
    email: &str,
    display_name: &str,
) -> Result<(), ConsoleError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
{
    use ocp_kernel_accounts::{Member, Role};
    let user_id = UserId::new(user_id);
    let bootstrap_listed = core
        .bootstrap_admin_emails
        .iter()
        .any(|listed| listed.eq_ignore_ascii_case(email));
    let role = if bootstrap_listed {
        Role::Admin
    } else {
        Role::Member
    };
    if let Some(existing) = core
        .storage
        .find_member(&user_id)
        .await
        .map_err(|_| ConsoleError::Backend)?
    {
        if existing.role() == Role::Admin || role == Role::Member {
            return Ok(());
        }
        let policy = existing.private_policy().map(|policy| {
            ocp_kernel_quota::QuotaPolicy::from_dimensions(
                policy
                    .iter()
                    .map(|(dimension, bound)| (dimension.clone(), *bound))
                    .collect(),
            )
        });
        let refreshed = Member::new(
            existing.id().clone(),
            existing.clerk_subject().to_owned(),
            existing.email().to_owned(),
            existing.display_name().to_owned(),
            Role::Admin,
            existing.enabled(),
            policy,
        )
        .map_err(|_| ConsoleError::Backend)?;
        return core
            .storage
            .upsert_member(&refreshed)
            .await
            .map_err(|_| ConsoleError::Backend);
    }
    let member = Member::new(
        user_id,
        subject.to_owned(),
        email.to_owned(),
        display_name.to_owned(),
        role,
        bootstrap_listed,
        None,
    )
    .map_err(|_| ConsoleError::InvalidInput)?;
    core.storage
        .upsert_member(&member)
        .await
        .map_err(|_| ConsoleError::Backend)
}

/// Resolves the effective console identity from the stored member record.
///
/// The member must exist and be enabled; the role comes from storage, never
/// from a claim or request parameter, so privilege cannot be forged.
pub async fn resolve_member<S>(
    core: &AccountCore<S>,
    user_id: &str,
) -> Result<ConsoleIdentity, ConsoleError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
{
    let user_id = UserId::new(user_id);
    let member = core
        .storage
        .find_member(&user_id)
        .await
        .map_err(|_| ConsoleError::Backend)?
        .filter(|member| member.enabled())
        .ok_or(ConsoleError::Unauthenticated)?;
    Ok(ConsoleIdentity::new(
        user_id,
        member.role(),
        "internal-console".to_owned(),
    ))
}
