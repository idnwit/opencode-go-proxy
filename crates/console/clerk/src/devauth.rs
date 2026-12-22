//! Dev-mode identity adapter for local development and end-to-end tests.
//!
//! `docs/specs/console/01-identity.md` dev-mode sign-in rules: when
//! `OCP_DEV_AUTH_EMAIL` is set, the console skips Clerk verification entirely
//! and treats every request as a verified session of the member with that
//! email, auto-provisioned on first access. Admin resolution follows the same
//! bootstrap-email rules as Clerk sessions.

use ocp_console_usecases::{
    BrowserRequest, ConsoleError, ConsoleIdentity, IdentityDirectory, IdentityProfile,
    SessionToken, SessionVerdict,
};
use ocp_kernel_accounts::UserId;

use crate::resolve_role;

/// Validated dev-mode identity configuration.
pub struct DevAuthConfig {
    email: String,
    bootstrap_admin_emails: Vec<String>,
}

impl DevAuthConfig {
    /// Creates validated dev-mode configuration.
    ///
    /// Dev mode never activates silently per spec rule 2: the email must be
    /// non-empty and well-formed, and at least one bootstrap admin email is
    /// required exactly as in Clerk mode.
    pub fn new(
        email: impl Into<String>,
        bootstrap_admin_emails: Vec<String>,
    ) -> Result<Self, DevAuthConfigError> {
        let email = email.into();
        if !valid_email(&email) {
            return Err(DevAuthConfigError::InvalidEmail);
        }
        if bootstrap_admin_emails.is_empty()
            || bootstrap_admin_emails.iter().any(|e| !valid_email(e))
        {
            return Err(DevAuthConfigError::MissingBootstrapAdmin);
        }
        Ok(Self {
            email,
            bootstrap_admin_emails,
        })
    }

    /// Returns the dev member email.
    pub fn email(&self) -> &str {
        &self.email
    }

    /// Returns bootstrap admin emails.
    pub fn bootstrap_admin_emails(&self) -> &[String] {
        &self.bootstrap_admin_emails
    }
}

/// A well-formed dev email is non-empty, carries exactly one `@` with
/// non-empty local and domain parts, and no whitespace.
fn valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !email.chars().any(char::is_whitespace)
        && !domain.contains('@')
}

/// Dev-mode configuration failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DevAuthConfigError {
    /// The dev email is empty or malformed.
    InvalidEmail,
    /// No bootstrap admin email is configured.
    MissingBootstrapAdmin,
}

/// Dev-mode identity adapter: every request is the configured dev member.
///
/// Verification ignores the presented token entirely — dev mode only runs
/// where the transport already trusts every caller, and the composition root
/// refuses to combine it with real Clerk config.
pub struct DevAuth {
    config: DevAuthConfig,
}

impl DevAuth {
    /// Creates the dev-mode identity adapter.
    pub fn new(config: DevAuthConfig) -> Self {
        Self { config }
    }

    /// Returns the deterministic local user id for one dev email.
    ///
    /// The id is stable across restarts so provisioned members, tokens, and
    /// usage records survive process restarts against persistent storage.
    pub(crate) fn user_id_for(email: &str) -> UserId {
        UserId::new(format!("dev-{email}"))
    }

    fn identity(&self) -> ConsoleIdentity {
        let email = self.config.email();
        let role = resolve_role(email, &self.config.bootstrap_admin_emails);
        ConsoleIdentity::new(Self::user_id_for(email), role, "dev-session".to_owned())
            .with_email(Some(email.to_owned()))
    }
}

impl ocp_console_usecases::SessionVerifier for DevAuth {
    async fn verify(&self, _token: &SessionToken) -> Result<SessionVerdict, ConsoleError> {
        Ok(SessionVerdict::Valid(self.identity()))
    }

    /// Every request presents the dev session, with or without cookies.
    fn session_token(&self, _request: &BrowserRequest) -> Option<SessionToken> {
        Some(SessionToken::new(String::new()))
    }

    fn session_cookie_names(&self) -> &'static [&'static str] {
        crate::browser::COOKIES
    }
}

impl IdentityDirectory for DevAuth {
    async fn profile(&self, subject: &str) -> Result<IdentityProfile, ConsoleError> {
        // Provisioning keys on the verified user id; the dev directory only
        // ever serves the one configured dev member.
        let expected = Self::user_id_for(self.config.email());
        if subject != expected.as_str() {
            return Err(ConsoleError::Backend);
        }
        let email = self.config.email();
        let display = email.split('@').next().unwrap_or(email).to_owned();
        Ok(IdentityProfile::new(
            subject.to_owned(),
            email.to_owned(),
            display,
        ))
    }

    async fn revoke_session(&self, _session_id: &str) -> Result<(), ConsoleError> {
        // Dev sessions are process-local; there is nothing to revoke upstream.
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocp_console_usecases::SessionVerifier as _;

    fn config() -> DevAuthConfig {
        DevAuthConfig::new("dev@example.com", vec!["dev@example.com".to_owned()])
            .expect("valid dev config")
    }

    #[test]
    fn config_validation_matrix() {
        let cases = [
            ("dev@example.com", true, "plain email"),
            ("", false, "empty"),
            ("not-an-email", false, "missing at"),
            ("a@@b.test", false, "double at"),
            ("a b@test.test", false, "whitespace"),
        ];
        for (email, valid, case) in cases {
            let result = DevAuthConfig::new(email, vec!["admin@example.com".to_owned()]);
            assert_eq!(result.is_ok(), valid, "case={case}");
        }
        let no_admins = DevAuthConfig::new("dev@example.com", vec![]);
        assert_eq!(
            no_admins.map(|_| ()).err(),
            Some(DevAuthConfigError::MissingBootstrapAdmin),
            "case=bootstrap admins required"
        );
    }

    #[tokio::test]
    async fn every_request_verifies_as_dev_member() {
        let dev = DevAuth::new(config());
        for (token, case) in [("", "no token"), ("garbage", "garbage token")] {
            let verdict = dev
                .verify(&SessionToken::new(token.to_owned()))
                .await
                .expect("dev verify never fails");
            let SessionVerdict::Valid(identity) = verdict else {
                panic!("case={case}: dev mode must validate every request");
            };
            assert_eq!(identity.email(), Some("dev@example.com"), "case={case}");
            assert_eq!(
                identity.user_id().as_str(),
                "dev-dev@example.com",
                "case={case}"
            );
        }
    }

    #[test]
    fn requests_without_cookies_present_the_dev_session() {
        let request = BrowserRequest::new(Vec::new(), None, "http://localhost/".to_owned());
        assert!(DevAuth::new(config()).session_token(&request).is_some());
    }

    #[tokio::test]
    async fn bootstrap_admin_email_resolves_admin_role() {
        let dev = DevAuth::new(config());
        let verdict = dev
            .verify(&SessionToken::new(String::new()))
            .await
            .expect("dev verify");
        let SessionVerdict::Valid(identity) = verdict else {
            panic!("dev mode must validate");
        };
        assert_eq!(identity.role(), ocp_kernel_accounts::Role::Admin);
    }

    #[tokio::test]
    async fn non_admin_email_resolves_member_role() {
        let config = DevAuthConfig::new("dev@example.com", vec!["root@example.com".to_owned()])
            .expect("valid dev config");
        let dev = DevAuth::new(config);
        let verdict = dev
            .verify(&SessionToken::new(String::new()))
            .await
            .expect("dev verify");
        let SessionVerdict::Valid(identity) = verdict else {
            panic!("dev mode must validate");
        };
        assert_eq!(identity.role(), ocp_kernel_accounts::Role::Member);
    }

    #[tokio::test]
    async fn profile_serves_only_the_dev_member() {
        let dev = DevAuth::new(config());
        let profile = dev
            .profile("dev-dev@example.com")
            .await
            .expect("dev profile");
        assert_eq!(profile.email(), "dev@example.com");
        assert!(dev.profile("someone-else").await.is_err(), "case=unknown");
    }
}
