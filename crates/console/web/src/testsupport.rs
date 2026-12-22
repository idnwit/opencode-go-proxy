//! Shared in-process test harness for web transport tests.

use axum::body::Body;
use axum::http::Request;
use ocp_console_usecases::{
    ClockSource, ConsoleError, ConsoleIdentity, IdentityDirectory, IdentityProfile, LiveRequest,
    LiveRequestLog, PoolRuntime, RandomnessSource, SessionToken, SessionVerdict, SessionVerifier,
};
use ocp_kernel_accounts::{Member, Role, UserId};
use ocp_kernel_keypool::{
    DisableReason, KeyId, KeyLifecycle, KeyPoolError, KeyStatus, UnixSeconds, UpstreamMeters,
};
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

    async fn resolve_handshake(&self, token: &str) -> Result<Vec<String>, ConsoleError> {
        if token == "valid" {
            Ok(vec!["__session=abc; Path=/".to_owned()])
        } else {
            Err(ConsoleError::Unauthenticated)
        }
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

/// Seeds the two identities every programmed verdict resolves, as enabled
/// members — mirroring the pre-change world where first sign-in provisioned
/// them enabled. Tests that exercise provisioning or disabled rejection
/// overwrite these rows through the returned storage handle.
pub(crate) async fn seed_console_members(storage: &InMemoryStorage) {
    for (id, role, email, name) in [
        ("user-1", Role::Member, "an@example.com", "An Nguyen"),
        ("admin-1", Role::Admin, "admin@example.com", "Admin"),
    ] {
        let member = Member::new(
            UserId::new(id),
            format!("clerk-{id}"),
            email.to_owned(),
            name.to_owned(),
            role,
            true,
            None,
        )
        .expect("seed member valid");
        storage.upsert_member(&member).await.expect("seed member");
    }
}

/// Builds the console router over in-memory storage with a programmed verdict.
pub(crate) async fn harness(kind: VerdictKind) -> axum::Router {
    harness_mode(kind, false).await
}

/// Builds the harness with dev-auth mode enabled on the web configuration.
pub(crate) async fn harness_dev(kind: VerdictKind) -> axum::Router {
    harness_mode(kind, true).await
}

/// Builds the console router and returns it with its backing in-memory storage.
pub(crate) async fn harness_with_storage(kind: VerdictKind) -> (axum::Router, InMemoryStorage) {
    let storage = InMemoryStorage::new();
    let router = harness_mode_storage(kind, false, storage.clone(), None).await;
    (router, storage)
}

/// Builds the console router over supplied storage and pool runtime.
pub(crate) async fn harness_with_pool_runtime(
    kind: VerdictKind,
    storage: InMemoryStorage,
    pool_runtime: Box<dyn PoolRuntime>,
) -> axum::Router {
    harness_mode_storage_with_runtime(kind, false, storage, None, pool_runtime).await
}

/// In-memory live request log for web transport tests.
#[derive(Default)]
pub(crate) struct FakeLiveLog(pub(crate) StdMutex<Vec<LiveRequest>>);

impl LiveRequestLog for FakeLiveLog {
    fn recent_all(&self) -> Vec<LiveRequest> {
        self.0.lock().expect("live log lock").clone()
    }

    fn recent_for_user(&self, user: &UserId, limit: usize) -> Vec<LiveRequest> {
        self.0
            .lock()
            .expect("live log lock")
            .iter()
            .filter(|entry| &entry.user_id == user)
            .rev()
            .take(limit)
            .cloned()
            .collect()
    }
}

/// Builds the console router with both in-memory storage and a live request log.
pub(crate) async fn harness_with_live(
    kind: VerdictKind,
) -> (axum::Router, InMemoryStorage, std::sync::Arc<FakeLiveLog>) {
    let storage = InMemoryStorage::new();
    let live = std::sync::Arc::new(FakeLiveLog::default());
    let router = harness_mode_storage(
        kind,
        false,
        storage.clone(),
        Some(std::sync::Arc::clone(&live) as std::sync::Arc<dyn LiveRequestLog>),
    )
    .await;
    (router, storage, live)
}

async fn harness_mode(kind: VerdictKind, dev_auth: bool) -> axum::Router {
    harness_mode_storage(kind, dev_auth, InMemoryStorage::new(), None).await
}

async fn harness_mode_storage(
    kind: VerdictKind,
    dev_auth: bool,
    storage: InMemoryStorage,
    live_requests: Option<std::sync::Arc<dyn LiveRequestLog>>,
) -> axum::Router {
    harness_mode_storage_with_runtime(
        kind,
        dev_auth,
        storage,
        live_requests,
        Box::new(ocp_console_usecases::NullPoolRuntime),
    )
    .await
}

async fn harness_mode_storage_with_runtime(
    kind: VerdictKind,
    dev_auth: bool,
    storage: InMemoryStorage,
    live_requests: Option<std::sync::Arc<dyn LiveRequestLog>>,
    pool_runtime: Box<dyn PoolRuntime>,
) -> axum::Router {
    seed_console_members(&storage).await;
    let counter = std::sync::Arc::new(StdMutex::new(0u8));
    let randomness: RandomnessSource = Box::new(move || {
        let mut guard = counter.lock().expect("test lock");
        *guard = guard.wrapping_add(1);
        // Spread consecutive counters across the seed space: `counter | 1`
        // mapped every even/odd pair onto one seed, so back-to-back mutations
        // could mint identical ids and collide as audit primary keys.
        let mut state = u64::from(*guard).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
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
    let mut web = ConsoleWeb::new(
        storage,
        NoopUpstream,
        ProgrammableVerifier::new(kind),
        config(),
        randomness,
        clock,
        pool_runtime,
    )
    .with_bootstrap_admins(vec!["admin@example.com".to_owned()]);
    if let Some(log) = live_requests {
        web = web.with_live_requests(log);
    }
    console_router(web, config())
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

use std::sync::Mutex as StdMutex;

use ocp_storage_contract::{AccountStore, KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};

/// Programmable runtime pool for pool-page tests: fixed statuses plus
/// recorded mutations.
pub(crate) struct FakePoolRuntime {
    statuses: StdMutex<Vec<KeyStatus>>,
    added: std::sync::Arc<StdMutex<Vec<KeyId>>>,
    enabled: std::sync::Arc<StdMutex<Vec<(KeyId, bool)>>>,
}

type AddedSpy = std::sync::Arc<StdMutex<Vec<KeyId>>>;
type EnabledSpy = std::sync::Arc<StdMutex<Vec<(KeyId, bool)>>>;

impl FakePoolRuntime {
    pub(crate) fn new(statuses: Vec<KeyStatus>) -> (Self, AddedSpy, EnabledSpy) {
        let added = std::sync::Arc::new(StdMutex::new(Vec::new()));
        let enabled = std::sync::Arc::new(StdMutex::new(Vec::new()));
        (
            Self {
                statuses: StdMutex::new(statuses),
                added: std::sync::Arc::clone(&added),
                enabled: std::sync::Arc::clone(&enabled),
            },
            added,
            enabled,
        )
    }
}

impl PoolRuntime for FakePoolRuntime {
    fn statuses(&self, _now: UnixSeconds) -> Vec<KeyStatus> {
        self.statuses.lock().expect("spy lock").clone()
    }
    fn set_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        self.enabled
            .lock()
            .expect("spy lock")
            .push((key.clone(), enabled));
        // Mirror production: the runtime pool reflects enablement, so the
        // refreshed live fragment answers with updated KPI counts and row.
        let mut statuses = self.statuses.lock().expect("spy lock");
        if let Some(status) = statuses.iter_mut().find(|status| status.key_id() == key) {
            let sticky = status.sticky_sessions();
            let meters = status.meters().clone();
            let free_models = status.free_models_enabled();
            *status = if enabled {
                KeyStatus::new(key.clone(), KeyLifecycle::Active, sticky, meters)
                    .with_free_models_enabled(free_models)
            } else {
                KeyStatus::new(key.clone(), KeyLifecycle::Disabled, sticky, meters)
                    .with_disabled_reason(Some(DisableReason::Manual))
                    .with_free_models_enabled(free_models)
            };
        }
        Ok(())
    }
    fn set_free_models_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        let mut statuses = self.statuses.lock().expect("spy lock");
        if let Some(status) = statuses.iter_mut().find(|status| status.key_id() == key) {
            *status = status.clone().with_free_models_enabled(enabled);
        }
        Ok(())
    }
    fn add_key(&self, key: &KeyId) -> Result<(), KeyPoolError> {
        self.added.lock().expect("spy lock").push(key.clone());
        // Mirror production: a runtime addition enters the pool active, so
        // later status reads include the row — the re-rendered fragment a
        // mutation response carries can show the new key.
        self.statuses.lock().expect("spy lock").push(KeyStatus::new(
            key.clone(),
            KeyLifecycle::Active,
            0,
            UpstreamMeters::new(None, None, None),
        ));
        Ok(())
    }
    fn remove_key(&self, key: &KeyId) -> Result<(), KeyPoolError> {
        self.statuses
            .lock()
            .expect("spy lock")
            .retain(|status| status.key_id() != key);
        Ok(())
    }
    fn update_meters(&self, _key: &KeyId, _meters: UpstreamMeters) {}
}

/// An upstream whose `/v1/usage` answers fixed non-empty meters.
pub(crate) struct MeteredUpstream;

impl UpstreamClient for MeteredUpstream {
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
        use ocp_upstream_contract::UpstreamMeter;
        Ok(UpstreamUsage::new(
            Some(UpstreamMeter::new(false, 32, NOW + 7_200)),
            Some(UpstreamMeter::new(false, 41, NOW + 3 * 86_400)),
            Some(UpstreamMeter::new(false, 100, NOW + 12 * 86_400)),
        ))
    }
}

/// Builds the admin harness with seeded upstream keys and a programmable
/// runtime pool. Returns the router plus the add/enable mutation spies.
pub(crate) async fn harness_pool(
    seed: &[(&str, &str)],
    statuses: Vec<KeyStatus>,
) -> (axum::Router, AddedSpy, EnabledSpy) {
    let storage = InMemoryStorage::new();
    for (id, secret) in seed {
        let record = StoredUpstreamKey::new(
            KeyId::new(*id),
            UpstreamKeySecret::new((*secret).to_owned()),
            true,
            NOW - 86_400,
        );
        storage
            .upsert_upstream_key(&record)
            .await
            .expect("seed key");
    }
    let counter = std::sync::Arc::new(StdMutex::new(0u8));
    let randomness: RandomnessSource = Box::new(move || {
        let mut guard = counter.lock().expect("test lock");
        *guard = guard.wrapping_add(1);
        // Spread consecutive counters across the seed space: `counter | 1`
        // mapped every even/odd pair onto one seed, so back-to-back mutations
        // could mint identical ids and collide as audit primary keys.
        let mut state = u64::from(*guard).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        std::array::from_fn(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % 256) as u8
        })
    });
    let clock: ClockSource = Box::new(|| NOW);
    let config = || {
        WebConfig::new("127.0.0.1:0".to_owned(), "http://localhost:3000".to_owned())
            .expect("valid config")
    };
    let (pool, added, enabled) = FakePoolRuntime::new(statuses);
    seed_console_members(&storage).await;
    let web = ConsoleWeb::new(
        storage,
        MeteredUpstream,
        ProgrammableVerifier::new(VerdictKind::Admin),
        config(),
        randomness,
        clock,
        Box::new(pool),
    );
    (console_router(web, config()), added, enabled)
}
