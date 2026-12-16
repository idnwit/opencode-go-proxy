//! Shared in-process test harness for web transport tests.

use std::sync::Arc;

use axum::body::Body;
use axum::http::Request;
use ocp_console_usecases::{
    ClockSource, ConsoleError, ConsoleIdentity, IdentityDirectory, IdentityProfile,
    RandomnessSource, SessionToken, SessionVerdict, SessionVerifier,
};
use ocp_kernel_accounts::{Role, UserId};
use ocp_storage_inmem::InMemoryStorage;
use ocp_upstream_contract::{
    ModelCatalog, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamExchange,
    UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};

use crate::{ConsoleWeb, WebConfig, console_router};

/// Fixed test time: 2024-02-15T12:00:00Z.
pub(crate) const NOW: u64 = 1_708_099_200;

pub(crate) struct NoopExchange;
impl UpstreamExchange for NoopExchange {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, UpstreamError> {
        Ok(None)
    }
    async fn cancel(self) -> Result<(), UpstreamError> {
        Ok(())
    }
}

pub(crate) struct NoopUpstream;
impl UpstreamClient for NoopUpstream {
    type Exchange = NoopExchange;
    async fn open_exchange(
        &self,
        _r: UpstreamRequest,
        _c: &UpstreamCredential,
    ) -> Result<(UpstreamResponseHead, Self::Exchange), UpstreamError> {
        Err(UpstreamError::Unreachable)
    }
    async fn model_catalog(&self, _c: &UpstreamCredential) -> Result<ModelCatalog, UpstreamError> {
        Ok(ModelCatalog::from_bytes(b"{}".to_vec()))
    }
    async fn usage(&self, _c: &UpstreamCredential) -> Result<UpstreamUsage, UpstreamError> {
        Ok(UpstreamUsage::new(None, None, None))
    }
}

/// A verifier whose verdict is programmed per test.
pub(crate) struct ProgrammableVerifier {
    kind: VerdictKind,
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
        Self { kind }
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

/// Builds the erased router over in-memory storage with a programmed verdict.
pub(crate) fn harness(kind: VerdictKind) -> axum::Router {
    harness_mode(kind, false)
}

/// Builds the harness with dev-auth mode enabled on the web configuration.
pub(crate) fn harness_dev(kind: VerdictKind) -> axum::Router {
    harness_mode(kind, true)
}

fn harness_mode(kind: VerdictKind, dev_auth: bool) -> axum::Router {
    let randomness: RandomnessSource = Box::new(|| {
        let mut state = 7u64;
        std::array::from_fn(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % 256) as u8
        })
    });
    let clock: ClockSource = Box::new(|| NOW);
    let config = || {
        let base = WebConfig::new("127.0.0.1:0".to_owned(), "http://localhost:3000".to_owned())
            .expect("valid config")
            .with_clerk(
                "https://clerk.example.com",
                "https://accounts.example.com/sign-in",
            );
        if dev_auth { base.with_dev_auth() } else { base }
    };
    let web = ConsoleWeb::new(
        InMemoryStorage::new(),
        NoopUpstream,
        ProgrammableVerifier::new(kind),
        config(),
        randomness,
        clock,
    );
    let web = Arc::new(web);
    let ops = crate::erase_console!(web);
    console_router(ops, config())
}

pub(crate) async fn body_string(response: axum::response::Response) -> String {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body reads");
    String::from_utf8(bytes.to_vec()).expect("utf8 body")
}

pub(crate) fn get(path: &str) -> Request<Body> {
    Request::builder()
        .uri(path)
        .body(Body::empty())
        .expect("request")
}

pub(crate) fn authed(path: &str) -> Request<Body> {
    Request::builder()
        .uri(path)
        .header("cookie", "__session=fake-test-token")
        .body(Body::empty())
        .expect("request")
}

/// Posts form data with a valid session cookie.
pub(crate) fn authed_post(path: &str, form: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .header("cookie", "__session=fake-test-token")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(form.to_owned()))
        .expect("request")
}
