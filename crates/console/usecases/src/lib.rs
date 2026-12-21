#![doc = include_str!("../README.md")]

mod admin;
mod admin_teams;
#[cfg(test)]
mod admin_tests;
mod aliases;
mod dashboard;
mod day_series;
#[cfg(test)]
mod flow_tests;
mod ladder_query;
mod live_requests;
mod period;
mod pool;
mod pool_key_math;
mod pool_key_usage;
#[cfg(test)]
mod pool_key_usage_tests;
mod pool_meters;
#[cfg(test)]
mod pool_tests;
#[cfg(test)]
mod pool_wiring_tests;
mod quota_view;
mod requests;
mod service;
mod team_usage;
#[cfg(test)]
mod team_usage_tests;
#[cfg(test)]
mod tests;
mod token_usage;
#[cfg(test)]
mod token_usage_tests;
mod tokens;
mod traffic;

use std::fmt;
use std::future::Future;

use ocp_kernel_accounts::{DownstreamToken, PlaintextToken, Role, UserId};

pub use admin::{
    AdminFleetView, AdminMemberRow, AdminMemberView, FleetMemberRow, ProviderComparisonRow,
};
pub use admin_teams::{AdminTeamRow, AdminTeamView, TeamCandidateRow, TeamMemberRow};
pub use aliases::{
    AdminAliasView, AdminAliasesView, AliasAuditRow, AliasRow, AliasTargetRow, ProviderModels,
    TargetAvailability,
};
pub use dashboard::{DashboardView, DaySeriesRow, ModelRow, QuotaSourceRow, QuotaSummary, Totals};
pub use live_requests::{LiveRequest, LiveRequestLog, NullLiveRequestLog};
pub use period::Period;
pub use pool::{AdminPoolView, NullPoolRuntime, PoolKeyRow, PoolRuntime, mask_upstream_key};
pub use pool_key_usage::{KeyModelRow, PoolKeyKpis, PoolKeyUsageView, SeriesChart};
pub use quota_view::{DimensionProgress, build_usage_totals, compose_virtual_quota};
pub use requests::{HistoryPage, RequestFilters, RequestRow};
pub use service::{ClockSource, ConsoleUseCases, RandomnessSource};
pub use team_usage::{TeamMemberUsageRow, TeamUsage};
pub use token_usage::{TokenModelRow, TokenUsageView, TrafficSeries};
pub use tokens::TokenRow;

/// A verified console session identity derived only from Clerk claims.
pub struct ConsoleIdentity {
    user_id: UserId,
    role: Role,
    session_id: String,
    email: Option<String>,
    org_role: Option<String>,
}

impl ConsoleIdentity {
    /// Creates verified console identity.
    pub fn new(user_id: UserId, role: Role, session_id: String) -> Self {
        Self {
            user_id,
            role,
            session_id,
            email: None,
            org_role: None,
        }
    }

    /// Attaches the verified email claim when the token carries one.
    ///
    /// The email comes from the verified JWT claims only, never from
    /// request parameters, so displaying it in the shell keeps the
    /// `01-identity.md` rule-4 invariant.
    pub fn with_email(mut self, email: Option<String>) -> Self {
        self.email = email.filter(|email| !email.is_empty());
        self
    }

    /// Attaches the verified Clerk organization-role claim when present.
    ///
    /// Like the email, this value is never request input: it is copied only
    /// from a signature-verified JWT so the in-process provisioning path can
    /// re-resolve privilege server-side.
    pub fn with_org_role(mut self, org_role: Option<String>) -> Self {
        self.org_role = org_role.filter(|role| !role.is_empty());
        self
    }

    /// Returns the local member id.
    pub fn user_id(&self) -> &UserId {
        &self.user_id
    }
    /// Returns the effective role.
    pub fn role(&self) -> Role {
        self.role
    }
    /// Returns the Clerk session id.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }
    /// Returns the verified email claim when present.
    pub fn email(&self) -> Option<&str> {
        self.email.as_deref()
    }
    /// Returns the verified Clerk organization-role claim when present.
    pub fn org_role(&self) -> Option<&str> {
        self.org_role.as_deref()
    }
}

/// A Clerk session cookie or bearer value carried only for verification.
pub struct SessionToken {
    value: String,
}

impl SessionToken {
    /// Creates a redacting session token wrapper.
    pub fn new(value: String) -> Self {
        Self { value }
    }

    /// Returns the token only for verification by the identity adapter.
    pub fn expose(&self) -> &str {
        &self.value
    }
}

impl fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionToken(<redacted>)")
    }
}

/// Profile data fetched from the identity provider during lazy provisioning.
pub struct IdentityProfile {
    subject: String,
    email: String,
    display_name: String,
}

impl IdentityProfile {
    /// Creates provider profile data.
    pub fn new(subject: String, email: String, display_name: String) -> Self {
        Self {
            subject,
            email,
            display_name,
        }
    }

    /// Returns the provider subject.
    pub fn subject(&self) -> &str {
        &self.subject
    }
    /// Returns the verified email.
    pub fn email(&self) -> &str {
        &self.email
    }
    /// Returns the display name.
    pub fn display_name(&self) -> &str {
        &self.display_name
    }
}

/// The outcome of verifying one presented session token.
///
/// Expiry is distinct from invalidity because `docs/specs/console/01-identity.md`
/// rule 3 sends expired sessions through the Clerk handshake for a silent
/// refresh, while invalid tokens must fail closed.
pub enum SessionVerdict {
    /// The token verified against JWKS and carries required claims.
    Valid(ConsoleIdentity),
    /// The token is well-formed and signed but outside its validity window.
    Expired,
    /// The token fails signature, shape, or claim validation.
    Invalid,
}

/// Clerk session verification port.
pub trait SessionVerifier {
    /// Verifies one session token and classifies the outcome.
    fn verify(
        &self,
        token: &SessionToken,
    ) -> impl Future<Output = Result<SessionVerdict, ConsoleError>> + Send;

    /// Verifies a Clerk handshake token and returns sanitized `Set-Cookie` directives.
    fn resolve_handshake(
        &self,
        _token: &str,
    ) -> impl Future<Output = Result<Vec<String>, ConsoleError>> + Send {
        async { Err(ConsoleError::Unauthenticated) }
    }
}

/// Provisions the local member for one verified identity when missing.
///
/// `docs/specs/console/01-identity.md` users-and-roles rules 4, 5, and 10:
/// provisioning is lazy. An already-provisioned member returns without any
/// identity-backend call; only a first sign-in fetches the profile and
/// upserts. Provisioning upgrades a stored member to admin when the verified
/// identity resolves admin (bootstrap-listed email), but never demotes a
/// stored admin, so admin-granted roles persist until an admin revokes them.
/// New members start enabled only for bootstrap-resolved admins; every other
/// member starts disabled. Concurrent first requests may both upsert — the
/// write is idempotent because both derive the same inputs from verified
/// identity.
pub async fn provision_member<S, D>(
    storage: &S,
    directory: &D,
    identity: &ConsoleIdentity,
) -> Result<ocp_kernel_accounts::Member, ConsoleError>
where
    S: ocp_storage_contract::AccountStore,
    D: IdentityDirectory,
{
    if let Some(member) = storage
        .find_member(identity.user_id())
        .await
        .map_err(|_| ConsoleError::Backend)?
    {
        if member.role() == Role::Admin || identity.role() != Role::Admin {
            return Ok(member);
        }
        let policy = member.private_policy().map(|policy| {
            ocp_kernel_quota::QuotaPolicy::from_dimensions(
                policy
                    .iter()
                    .map(|(dimension, bound)| (dimension.clone(), *bound))
                    .collect(),
            )
        });
        let refreshed = ocp_kernel_accounts::Member::new(
            member.id().clone(),
            member.clerk_subject().to_owned(),
            member.email().to_owned(),
            member.display_name().to_owned(),
            Role::Admin,
            member.enabled(),
            policy,
        )
        .map_err(|_| ConsoleError::Backend)?;
        storage
            .upsert_member(&refreshed)
            .await
            .map_err(|_| ConsoleError::Backend)?;
        return Ok(refreshed);
    }
    let profile = directory.profile(identity.user_id().as_str()).await?;
    let member = ocp_kernel_accounts::Member::new(
        identity.user_id().clone(),
        profile.subject().to_owned(),
        profile.email().to_owned(),
        profile.display_name().to_owned(),
        identity.role(),
        identity.role() == Role::Admin,
        None,
    )
    .map_err(|_| ConsoleError::Backend)?;
    storage
        .upsert_member(&member)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    Ok(member)
}

/// Identity-provider directory port used for lazy provisioning and sign-out.
pub trait IdentityDirectory {
    /// Fetches profile data for a verified provider subject.
    fn profile(
        &self,
        subject: &str,
    ) -> impl Future<Output = Result<IdentityProfile, ConsoleError>> + Send;
    /// Revokes one provider session during sign-out.
    fn revoke_session(
        &self,
        session_id: &str,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;
}

/// The only response object that may carry token plaintext.
pub struct TokenCreation {
    metadata: DownstreamToken,
    plaintext: PlaintextToken,
}

impl TokenCreation {
    /// Creates a one-time token creation result.
    pub(crate) fn new(metadata: DownstreamToken, plaintext: PlaintextToken) -> Self {
        Self {
            metadata,
            plaintext,
        }
    }

    /// Returns persistent token metadata.
    pub fn metadata(&self) -> &DownstreamToken {
        &self.metadata
    }
    /// Returns plaintext for the single reveal response.
    pub fn plaintext(&self) -> &PlaintextToken {
        &self.plaintext
    }
}

/// Console operation failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConsoleError {
    /// The session is absent, expired, or invalid.
    Unauthenticated,
    /// The verified member lacks the required role or ownership.
    Forbidden,
    /// The requested entity does not exist.
    NotFound,
    /// The operation conflicts with a uniqueness or count bound.
    Conflict,
    /// Input failed validation.
    InvalidInput,
    /// A backing port failed.
    Backend,
}

impl ConsoleError {
    /// Returns the stable error class used at boundaries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unauthenticated => "console_unauthenticated",
            Self::Forbidden => "console_forbidden",
            Self::NotFound => "console_not_found",
            Self::Conflict => "console_conflict",
            Self::InvalidInput => "invalid_console_input",
            Self::Backend => "console_backend_failure",
        }
    }
}
