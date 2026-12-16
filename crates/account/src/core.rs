//! The concrete account-service core: storage-backed services before erasure.
//!
//! Composition roots build one `AccountCore` over the selected storage port,
//! then erase it through [`crate::erase_account!`]. Everything here is
//! deterministic-core: time and randomness are injected.

use std::sync::Arc;

use ocp_console_usecases::{ConsoleError, ConsoleIdentity, ConsoleUseCases, NullPoolRuntime};
use ocp_edge_admin::{AdminService, NullPoolInspector};
use ocp_internal_api::{
    PoolSyncRequest, PoolSyncResponse, UsageReportRequest, UsageReportResponse, ValidateRequest,
    ValidateResponse,
};
use ocp_kernel_accounts::UserId;
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, UsageStore};

use crate::error::AccountError;
use crate::internal::ClockSource;
use crate::null_upstream::NullUpstream;
use crate::report::ReportDedupe;
use crate::service::SharedRandomness;
use crate::sync::RuntimeRegistry;
use crate::{report, sync, validate};

/// The storage-backed services of the account service over one storage port.
///
/// The machine admin service runs with `NullPoolInspector`: the account
/// service holds no live key pool — propagation to the proxy happens
/// exclusively through pool sync within one interval. The console use-case
/// service runs with `NullUpstream` and `NullPoolRuntime`: the account
/// service is provider-neutral, and pool rendering from last-known sync
/// state is wave-3 scope (see `console.rs` module docs).
pub struct AccountCore<S>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
{
    /// The storage port implementation backing every surface.
    pub storage: S,
    /// The console use-case service reused for `/internal/console/`.
    pub usecases: Arc<ConsoleUseCases<S, NullUpstream>>,
    /// The typed machine admin service of `05-admin-api.md`.
    pub admin: Arc<AdminService<S>>,
    /// The bounded usage-report dedupe window.
    pub dedupe: ReportDedupe,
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
    /// shared source backs both the console token flow and machine admin
    /// token generation so the injection point stays singular.
    pub fn new(storage: S, randomness: SharedRandomness, clock: ClockSource) -> Self {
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
            Box::new(NullPoolRuntime),
        ));
        let admin_randomness: ocp_edge_admin::RandomnessSource = {
            let randomness = Arc::clone(&randomness);
            Box::new(move || randomness())
        };
        let admin_clock: ocp_edge_admin::ClockSource = {
            let clock = Arc::clone(&clock);
            Box::new(move || clock())
        };
        let admin = Arc::new(AdminService::new(
            storage.clone(),
            Box::new(NullPoolInspector),
            admin_randomness,
            admin_clock,
        ));
        Self {
            storage,
            usecases,
            admin,
            dedupe: ReportDedupe::new(),
            registry: RuntimeRegistry::new(),
            clock,
            bootstrap_admin_emails: Vec::new(),
        }
    }

    /// Sets the bootstrap admin emails consulted at member provisioning.
    ///
    /// Role resolution is server-side even though the console computed the
    /// same answer at verification time: the trusted-member channel carries
    /// identity, never privilege, so privilege-affecting input derives only
    /// from account-service configuration.
    pub fn with_bootstrap_admins(mut self, emails: Vec<String>) -> Self {
        self.bootstrap_admin_emails = emails;
        self
    }
}

/// Erasure-target for the validate operation; resolved at concrete types.
pub async fn validate_now<S>(
    core: &AccountCore<S>,
    request: &ValidateRequest,
) -> Result<ValidateResponse, AccountError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
{
    validate::validate(&core.storage, request, (core.clock)()).await
}

/// Erasure-target for the report operation.
pub async fn report_record<S>(
    core: &AccountCore<S>,
    request: &UsageReportRequest,
) -> Result<UsageReportResponse, AccountError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
{
    report::report(&core.storage, &core.dedupe, request.record()).await
}

/// Erasure-target for the pool-sync operation.
pub async fn sync_round<S>(
    core: &AccountCore<S>,
    request: &PoolSyncRequest,
) -> Result<PoolSyncResponse, AccountError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
{
    sync::sync(&core.storage, &core.registry, request).await
}

/// Erasure-target for first-sign-in member provisioning.
///
/// Mirrors `ocp_console_usecases::provision_member` with server-side role
/// resolution: an existing member returns unchanged (the stored role wins
/// forever); a new member enters enabled with the admin role exactly when
/// the profile email is bootstrap-listed. Profile data arrives in the
/// request because the account service holds no identity-provider directory
/// — the console owns the Clerk or dev-mode directory and forwards the
/// verified claims.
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
    if core
        .storage
        .find_member(&user_id)
        .await
        .map_err(|_| ConsoleError::Backend)?
        .is_some()
    {
        return Ok(());
    }
    let role = if core
        .bootstrap_admin_emails
        .iter()
        .any(|listed| listed == email)
    {
        Role::Admin
    } else {
        Role::Member
    };
    let member = Member::new(
        user_id,
        subject.to_owned(),
        email.to_owned(),
        display_name.to_owned(),
        role,
        true,
        None,
    )
    .map_err(|_| ConsoleError::InvalidInput)?;
    core.storage
        .upsert_member(&member)
        .await
        .map_err(|_| ConsoleError::Backend)
}

/// Erasure-target for console identity resolution.
///
/// The member must exist and be enabled; the role comes from the stored
/// member record, never from the header, so a forged header cannot escalate
/// privileges beyond the member it names.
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
