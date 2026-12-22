//! Programmable identity adapter for web transport tests.

use ocp_console_usecases::{
    BrowserRequest, CompletedSignIn, ConsoleError, ConsoleIdentity, IdentityDirectory,
    IdentityProfile, RejectedSession, SessionToken, SessionVerdict, SessionVerifier, SignInStep,
};
use ocp_kernel_accounts::{Role, UserId};

/// A verifier whose verdict is programmed per test.
///
/// Its provider uses a `session` cookie, a `returning` cookie for refreshable
/// browser state, and a `callback` query parameter.
pub(crate) struct ProgrammableVerifier {
    kind: VerdictKind,
    dev_auth: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum VerdictKind {
    Member,
    Admin,
    Expired,
    Invalid,
}

impl ProgrammableVerifier {
    pub(crate) fn new(kind: VerdictKind) -> Self {
        Self {
            kind,
            dev_auth: false,
        }
    }

    /// Presents a session for every request, like the dev identity adapter.
    pub(super) fn with_dev_auth(mut self, dev_auth: bool) -> Self {
        self.dev_auth = dev_auth;
        self
    }
}

impl SessionVerifier for ProgrammableVerifier {
    async fn verify(&self, _token: &SessionToken) -> Result<SessionVerdict, ConsoleError> {
        Ok(match self.kind {
            VerdictKind::Member => SessionVerdict::Valid(
                ConsoleIdentity::new(UserId::new("user-1"), Role::Member, "sess-1".to_owned())
                    .with_email(Some("an@example.com".to_owned())),
            ),
            VerdictKind::Admin => SessionVerdict::Valid(
                ConsoleIdentity::new(UserId::new("admin-1"), Role::Admin, "sess-2".to_owned())
                    .with_email(Some("admin@example.com".to_owned())),
            ),
            VerdictKind::Expired => SessionVerdict::Expired,
            VerdictKind::Invalid => SessionVerdict::Invalid,
        })
    }

    fn session_token(&self, request: &BrowserRequest) -> Option<SessionToken> {
        request
            .cookie("session")
            .or(self.dev_auth.then_some(""))
            .map(|value| SessionToken::new(value.to_owned()))
    }

    async fn complete_sign_in(
        &self,
        request: &BrowserRequest,
    ) -> Option<Result<CompletedSignIn, ConsoleError>> {
        let base = request.url().split('?').next().unwrap_or_default();
        Some(match request.query_param("callback")? {
            "valid" => Ok(CompletedSignIn::new(
                vec!["session=abc; Path=/".to_owned(), "extra=1".to_owned()],
                Some(base.to_owned()),
            )),
            "sessionless" => Ok(CompletedSignIn::new(Vec::new(), None)),
            _ => Err(ConsoleError::Unauthenticated),
        })
    }

    fn next_sign_in_step(
        &self,
        request: &BrowserRequest,
        rejected: Option<RejectedSession>,
    ) -> SignInStep {
        let refreshable = match rejected {
            Some(rejected) => rejected == RejectedSession::Expired,
            None => request.cookie("returning").is_some(),
        };
        if refreshable {
            SignInStep::Redirect(format!(
                "https://identity.example.com/refresh?return_to={}",
                crate::url_encode(request.url())
            ))
        } else {
            SignInStep::SignIn
        }
    }

    fn session_cookie_names(&self) -> &'static [&'static str] {
        &["session", "returning"]
    }
}

impl IdentityDirectory for ProgrammableVerifier {
    async fn profile(&self, subject: &str) -> Result<IdentityProfile, ConsoleError> {
        Ok(IdentityProfile::new(
            subject.to_owned(),
            "an@example.com".to_owned(),
            "An Nguyen".to_owned(),
        ))
    }
    async fn revoke_session(&self, _session_id: &str) -> Result<(), ConsoleError> {
        Ok(())
    }
}
