#![doc = include_str!("../README.md")]

use std::fmt;

use ocp_kernel_accounts::{DownstreamToken, PlaintextToken, Role, TeamId, TokenName, UserId};
use ocp_kernel_keypool::KeyStatus;
use ocp_kernel_metering::UsageRecord;
use ocp_kernel_quota::{Dimension, QuotaPolicy, UsageTotals, VirtualQuota};
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, UsageStore};
use ocp_upstream_contract::{ModelCatalog, UpstreamClient};

/// A verified console session identity derived only from Clerk claims.
pub struct ConsoleIdentity {
    user_id: UserId,
    role: Role,
    session_id: String,
}

impl ConsoleIdentity {
    /// Creates verified console identity.
    pub fn new(user_id: UserId, role: Role, session_id: String) -> Self {
        Self {
            user_id,
            role,
            session_id,
        }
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

/// Clerk session verification port.
#[allow(
    async_fn_in_trait,
    reason = "native async port traits are intentional workspace contracts"
)]
pub trait SessionVerifier {
    /// Verifies one session token and returns verified identity when valid.
    async fn verify(&self, token: &SessionToken) -> Result<Option<ConsoleIdentity>, ConsoleError>;
}

/// Identity-provider directory port used for lazy provisioning and sign-out.
#[allow(
    async_fn_in_trait,
    reason = "native async port traits are intentional workspace contracts"
)]
pub trait IdentityDirectory {
    /// Fetches profile data for a verified provider subject.
    async fn profile(&self, subject: &str) -> Result<IdentityProfile, ConsoleError>;
    /// Revokes one provider session during sign-out.
    async fn revoke_session(&self, session_id: &str) -> Result<(), ConsoleError>;
}

/// Member dashboard view data.
pub struct MemberDashboard {
    quota: VirtualQuota,
    usage: UsageTotals,
    recent_records: Vec<UsageRecord>,
}

impl MemberDashboard {
    /// Creates member dashboard view data.
    pub fn new(quota: VirtualQuota, usage: UsageTotals, recent_records: Vec<UsageRecord>) -> Self {
        Self {
            quota,
            usage,
            recent_records,
        }
    }

    /// Returns composed virtual quota.
    pub fn quota(&self) -> &VirtualQuota {
        &self.quota
    }
    /// Returns month usage totals.
    pub fn usage(&self) -> &UsageTotals {
        &self.usage
    }
    /// Returns newest usage records.
    pub fn recent_records(&self) -> &[UsageRecord] {
        &self.recent_records
    }
}

/// The only response object that may carry token plaintext.
pub struct TokenCreation {
    metadata: DownstreamToken,
    plaintext: PlaintextToken,
}

impl TokenCreation {
    /// Creates a one-time token creation result.
    pub fn new(metadata: DownstreamToken, plaintext: PlaintextToken) -> Self {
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

/// Admin member detail view data.
pub struct AdminMemberView {
    user_id: UserId,
    private_policy: Option<QuotaPolicy>,
    team_ids: Vec<TeamId>,
    usage: UsageTotals,
}

impl AdminMemberView {
    /// Creates admin member detail data.
    pub fn new(
        user_id: UserId,
        private_policy: Option<QuotaPolicy>,
        team_ids: Vec<TeamId>,
        usage: UsageTotals,
    ) -> Self {
        Self {
            user_id,
            private_policy,
            team_ids,
            usage,
        }
    }

    /// Returns the member id.
    pub fn user_id(&self) -> &UserId {
        &self.user_id
    }
    /// Returns the private policy.
    pub fn private_policy(&self) -> Option<&QuotaPolicy> {
        self.private_policy.as_ref()
    }
    /// Returns team memberships.
    pub fn team_ids(&self) -> &[TeamId] {
        &self.team_ids
    }
    /// Returns usage totals.
    pub fn usage(&self) -> &UsageTotals {
        &self.usage
    }
}

/// Console application service for member and admin operations.
pub struct ConsoleUseCases<S, U>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
    U: UpstreamClient,
{
    storage: S,
    upstream: U,
}

impl<S, U> ConsoleUseCases<S, U>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
    U: UpstreamClient,
{
    /// Creates console use cases from ports selected by the composition root.
    pub fn new(storage: S, upstream: U) -> Self {
        Self { storage, upstream }
    }

    /// Returns the storage implementation.
    pub fn storage(&self) -> &S {
        &self.storage
    }
    /// Returns the upstream client port.
    pub fn upstream(&self) -> &U {
        &self.upstream
    }

    /// Builds one member's dashboard for the current UTC month.
    pub async fn member_dashboard(
        &self,
        identity: &ConsoleIdentity,
    ) -> Result<MemberDashboard, ConsoleError> {
        let _ = identity;
        todo!()
    }

    /// Creates one self-service downstream token and returns plaintext exactly once.
    pub async fn create_token(
        &self,
        identity: &ConsoleIdentity,
        name: TokenName,
    ) -> Result<TokenCreation, ConsoleError> {
        let _ = (identity, name);
        todo!()
    }

    /// Revokes one downstream token owned by the member or any token for an admin.
    pub async fn revoke_token(
        &self,
        identity: &ConsoleIdentity,
        token: &ocp_kernel_accounts::DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        let _ = (identity, token);
        todo!()
    }

    /// Builds the admin detail view for one member.
    pub async fn admin_member(
        &self,
        identity: &ConsoleIdentity,
        user: &UserId,
    ) -> Result<AdminMemberView, ConsoleError> {
        let _ = (identity, user);
        todo!()
    }

    /// Replaces a member's private quota policy.
    pub async fn set_private_policy(
        &self,
        identity: &ConsoleIdentity,
        user: &UserId,
        policy: Option<QuotaPolicy>,
    ) -> Result<(), ConsoleError> {
        let _ = (identity, user, policy);
        todo!()
    }

    /// Reads the live provider catalog for model choices.
    pub async fn model_catalog(
        &self,
        identity: &ConsoleIdentity,
    ) -> Result<ModelCatalog, ConsoleError> {
        let _ = identity;
        todo!()
    }

    /// Builds operator-visible upstream pool status.
    pub async fn pool_status(
        &self,
        identity: &ConsoleIdentity,
    ) -> Result<Vec<KeyStatus>, ConsoleError> {
        let _ = identity;
        todo!()
    }

    /// Explains one exhausted dimension for member-facing error display.
    pub fn quota_explanation(&self, dimension: &Dimension) -> String {
        let _ = dimension;
        todo!()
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
            Self::InvalidInput => "invalid_console_input",
            Self::Backend => "console_backend_failure",
        }
    }
}
