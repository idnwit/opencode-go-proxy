use ocp_kernel_quota::QuotaPolicy;

use crate::{AccountError, UserId};

/// Console and operator role.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    /// Self-service member.
    Member,
    /// Fleet administrator.
    Admin,
}

/// A tenant member provisioned from console identity.
pub struct Member {
    id: UserId,
    clerk_subject: String,
    email: String,
    display_name: String,
    role: Role,
    enabled: bool,
    private_policy: Option<QuotaPolicy>,
}

impl Member {
    /// Creates a validated member aggregate.
    ///
    /// Clerk subject, email, and display name must be non-empty; the email
    /// must carry an `@` sign. Uniqueness and provisioning concerns belong to
    /// the storage port, not the kernel.
    pub fn new(
        id: UserId,
        clerk_subject: String,
        email: String,
        display_name: String,
        role: Role,
        enabled: bool,
        private_policy: Option<QuotaPolicy>,
    ) -> Result<Self, AccountError> {
        let valid = !clerk_subject.is_empty()
            && !email.is_empty()
            && email.contains('@')
            && !display_name.is_empty()
            && display_name.chars().count() <= 64;
        if !valid {
            return Err(AccountError::InvalidIdentity);
        }
        Ok(Self {
            id,
            clerk_subject,
            email,
            display_name,
            role,
            enabled,
            private_policy,
        })
    }

    /// Returns the member id.
    pub fn id(&self) -> &UserId {
        &self.id
    }
    /// Returns the Clerk subject.
    pub fn clerk_subject(&self) -> &str {
        &self.clerk_subject
    }
    /// Returns the verified email.
    pub fn email(&self) -> &str {
        &self.email
    }
    /// Returns the display name.
    pub fn display_name(&self) -> &str {
        &self.display_name
    }
    /// Returns the local role.
    pub fn role(&self) -> Role {
        self.role
    }
    /// Returns whether inference is enabled.
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    /// Returns the member's private quota policy.
    pub fn private_policy(&self) -> Option<&QuotaPolicy> {
        self.private_policy.as_ref()
    }
}
