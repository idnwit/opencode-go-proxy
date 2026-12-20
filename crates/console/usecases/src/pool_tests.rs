//! Key-pool assembly tests: fake pool runtime, spy meter fetcher, cache TTL.

use std::sync::{Arc, Mutex};

use ocp_kernel_accounts::{Role, UserId};
use ocp_kernel_keypool::{
    DisableReason, KeyId, KeyLifecycle, KeyPoolError, KeyStatus, MeterSnapshot, MeterStatus,
    UnixSeconds, UpstreamMeters,
};
use ocp_storage_contract::{KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};
use ocp_storage_inmem::InMemoryStorage;
use ocp_upstream_contract::{
    ModelCatalog, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamExchange,
    UpstreamMeter, UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};

use crate::{
    ClockSource, ConsoleIdentity, ConsoleUseCases, PoolRuntime, RandomnessSource, mask_upstream_key,
};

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

/// Spy meter fetcher: counts `usage()` calls and serves programmed meters
/// (or a failure) per credential body.
pub(crate) struct SpyUpstream {
    calls: Arc<Mutex<Vec<String>>>,
    fail: bool,
}

impl SpyUpstream {
    pub(crate) fn metered(fail: bool) -> (Self, Arc<Mutex<Vec<String>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                calls: Arc::clone(&calls),
                fail,
            },
            calls,
        )
    }
}

impl UpstreamClient for SpyUpstream {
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
    async fn usage(&self, credential: &UpstreamCredential) -> Result<UpstreamUsage, UpstreamError> {
        self.calls
            .lock()
            .expect("spy lock")
            .push(credential.expose().to_owned());
        if self.fail {
            return Err(UpstreamError::Unreachable);
        }
        Ok(UpstreamUsage::new(
            Some(UpstreamMeter::new(false, 32, NOW + 7_200)),
            Some(UpstreamMeter::new(false, 41, NOW + 3 * 86_400)),
            Some(UpstreamMeter::new(true, 100, NOW + 12 * 86_400)),
        ))
    }
}

/// Fake runtime pool: programmed statuses, recorded mutations.
struct FakePool {
    statuses: Vec<KeyStatus>,
    added: Arc<Mutex<Vec<KeyId>>>,
    removed: Arc<Mutex<Vec<KeyId>>>,
    enabled: Arc<Mutex<Vec<(KeyId, bool)>>>,
    free_models: Arc<Mutex<Vec<(KeyId, bool)>>>,
    last_known: bool,
}

type AddedSpy = Arc<Mutex<Vec<KeyId>>>;
type EnabledSpy = Arc<Mutex<Vec<(KeyId, bool)>>>;

impl FakePool {
    fn new(statuses: Vec<KeyStatus>) -> (Self, AddedSpy, EnabledSpy) {
        let added = Arc::new(Mutex::new(Vec::new()));
        let removed = Arc::new(Mutex::new(Vec::new()));
        let enabled = Arc::new(Mutex::new(Vec::new()));
        let free_models = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                statuses,
                added: Arc::clone(&added),
                removed,
                enabled: Arc::clone(&enabled),
                free_models,
                last_known: false,
            },
            added,
            enabled,
        )
    }

    fn with_last_known(mut self) -> Self {
        self.last_known = true;
        self
    }
}

impl PoolRuntime for FakePool {
    fn statuses(&self, _now: UnixSeconds) -> Vec<KeyStatus> {
        self.statuses.clone()
    }
    fn set_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        self.enabled
            .lock()
            .expect("spy lock")
            .push((key.clone(), enabled));
        Ok(())
    }
    fn set_free_models_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        self.free_models
            .lock()
            .expect("spy lock")
            .push((key.clone(), enabled));
        Ok(())
    }
    fn add_key(&self, key: &KeyId) -> Result<(), KeyPoolError> {
        self.added.lock().expect("spy lock").push(key.clone());
        Ok(())
    }
    fn remove_key(&self, key: &KeyId) -> Result<(), KeyPoolError> {
        self.removed.lock().expect("spy lock").push(key.clone());
        Ok(())
    }
    fn update_meters(&self, _key: &KeyId, _meters: UpstreamMeters) {}
    fn last_known(&self) -> bool {
        self.last_known
    }
}

pub(crate) fn admin() -> ConsoleIdentity {
    ConsoleIdentity::new(UserId::new("admin-1"), Role::Admin, "sess".to_owned())
}

fn member() -> ConsoleIdentity {
    ConsoleIdentity::new(UserId::new("user-1"), Role::Member, "sess".to_owned())
}

pub(crate) fn randomness() -> RandomnessSource {
    let bytes = Arc::new(Mutex::new(0u8));
    Box::new(move || {
        let mut guard = bytes.lock().expect("test lock");
        *guard = guard.wrapping_add(1);
        let mut state = u64::from(*guard) | 1;
        std::array::from_fn(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % 256) as u8
        })
    })
}

pub(crate) fn harness<U>(
    storage: InMemoryStorage,
    upstream: U,
    pool: Box<dyn PoolRuntime>,
) -> ConsoleUseCases<InMemoryStorage, U>
where
    U: UpstreamClient,
{
    let clock: ClockSource = Box::new(|| NOW);
    ConsoleUseCases::new(storage, upstream, randomness(), clock, pool)
}

pub(crate) const KEY_A: &str = "oc_sk_aaaaaaaaaaaa0001";
pub(crate) const KEY_B: &str = "oc_sk_bbbbbbbbbbbb0002";

pub(crate) async fn seed_key(storage: &InMemoryStorage, id: &str, secret: &str) {
    storage
        .upsert_upstream_key(&StoredUpstreamKey::new(
            KeyId::new(id),
            UpstreamKeySecret::new(secret.to_owned()),
            true,
            NOW - 86_400,
        ))
        .await
        .expect("seed key");
}

pub(crate) fn status(id: &str, lifecycle: KeyLifecycle, sticky: usize) -> KeyStatus {
    KeyStatus::new(
        KeyId::new(id),
        lifecycle,
        sticky,
        UpstreamMeters::new(None, None, None),
    )
}

#[tokio::test]
async fn pool_assembly_joins_metadata_state_and_meters() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", KEY_A).await;
    let (upstream, calls) = SpyUpstream::metered(false);
    let (pool, _, _) = FakePool::new(vec![status("k1", KeyLifecycle::Active, 7)]);
    let usecases = harness(storage, upstream, Box::new(pool));

    let view = usecases.admin_pool(&admin()).await.expect("pool view");
    assert_eq!(view.total, 1, "case=one row");
    assert_eq!(view.active, 1, "case=active count");
    assert_eq!(view.sticky_total, 7, "case=sticky total");
    let row = &view.rows[0];
    assert_eq!(row.masked, mask_upstream_key(KEY_A), "case=masked form");
    assert_eq!(row.sticky_sessions, 7, "case=sticky count");
    assert_eq!(
        row.rolling.as_ref().map(|m| m.percent()),
        Some(32),
        "case=rolling meter merged"
    );
    assert_eq!(
        row.monthly.as_ref().map(|m| m.status()),
        Some(MeterStatus::RateLimited),
        "case=monthly meter merged"
    );
    assert!(row.rate_limited_skip, "case=monthly limited skips");
    assert_eq!(calls.lock().expect("spy").len(), 1, "case=one poll per key");
}

#[tokio::test]
async fn meter_cache_avoids_refetch_within_ttl() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", KEY_A).await;
    let (upstream, calls) = SpyUpstream::metered(false);
    let (pool, _, _) = FakePool::new(vec![status("k1", KeyLifecycle::Active, 0)]);
    let usecases = harness(storage, upstream, Box::new(pool));

    usecases.admin_pool(&admin()).await.expect("first view");
    usecases.admin_pool(&admin()).await.expect("second view");
    assert_eq!(
        calls.lock().expect("spy").len(),
        1,
        "case=second load within TTL does not refetch"
    );
}

#[tokio::test]
async fn failed_meter_poll_degrades_to_absent_meters() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", KEY_A).await;
    let (upstream, _calls) = SpyUpstream::metered(true);
    let (pool, _, _) = FakePool::new(vec![status("k1", KeyLifecycle::Active, 0)]);
    let usecases = harness(storage, upstream, Box::new(pool));

    let view = usecases.admin_pool(&admin()).await.expect("pool view");
    let row = &view.rows[0];
    assert!(row.rolling.is_none(), "case=rolling absent not zero");
    assert!(row.weekly.is_none(), "case=weekly absent not zero");
    assert!(row.monthly.is_none(), "case=monthly absent not zero");
    assert!(!row.rate_limited_skip, "case=no skip without meters");
}

#[tokio::test]
async fn stale_meter_snapshots_age_out_of_pool_rendering() {
    for (last_known, mode) in [(false, "live"), (true, "last-known")] {
        for (observed_at, fresh, case) in [
            (NOW, true, "fresh at now"),
            (NOW - 600, false, "stale at 600s boundary"),
        ] {
            let storage = InMemoryStorage::new();
            seed_key(&storage, "k1", KEY_A).await;
            // A failing upstream leaves the status-carried snapshots untouched.
            let (upstream, _calls) = SpyUpstream::metered(true);
            let meters = UpstreamMeters::new(
                Some(MeterSnapshot::new(
                    MeterStatus::Ok,
                    32,
                    NOW + 7_200,
                    observed_at,
                )),
                None,
                Some(MeterSnapshot::new(
                    MeterStatus::RateLimited,
                    100,
                    NOW + 12 * 86_400,
                    observed_at,
                )),
            );
            let runtime_status = KeyStatus::new(KeyId::new("k1"), KeyLifecycle::Active, 2, meters);
            let (pool, _, _) = FakePool::new(vec![runtime_status]);
            let pool = if last_known {
                pool.with_last_known()
            } else {
                pool
            };
            let usecases = harness(storage, upstream, Box::new(pool));
            let view = usecases.admin_pool(&admin()).await.expect("pool view");
            assert_eq!(view.last_known, last_known, "case={mode} {case}");
            let row = &view.rows[0];
            if fresh {
                assert!(row.rolling.is_some(), "rolling visible: {mode} {case}");
                assert_eq!(
                    row.monthly.as_ref().map(|m| m.status()),
                    Some(MeterStatus::RateLimited),
                    "monthly visible: {mode} {case}"
                );
                assert!(row.rate_limited_skip, "skip pill visible: {mode} {case}");
            } else {
                assert!(row.rolling.is_none(), "rolling aged out: {mode} {case}");
                assert!(row.monthly.is_none(), "monthly aged out: {mode} {case}");
                assert!(!row.rate_limited_skip, "skip pill cleared: {mode} {case}");
            }
        }
    }
}

#[tokio::test]
async fn disabled_keys_are_not_polled() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", KEY_A).await;
    seed_key(&storage, "k2", KEY_B).await;
    let (upstream, calls) = SpyUpstream::metered(false);
    let disabled =
        status("k2", KeyLifecycle::Disabled, 0).with_disabled_reason(Some(DisableReason::Manual));
    let (pool, _, _) = FakePool::new(vec![status("k1", KeyLifecycle::Active, 0), disabled]);
    let usecases = harness(storage, upstream, Box::new(pool));

    let view = usecases.admin_pool(&admin()).await.expect("pool view");
    assert_eq!(
        calls.lock().expect("spy").len(),
        1,
        "case=only active polled"
    );
    assert_eq!(view.disabled, 1, "case=disabled count");
    let row = view
        .rows
        .iter()
        .find(|r| r.key_id.as_str() == "k2")
        .expect("row");
    assert_eq!(
        row.disabled_reason,
        Some(DisableReason::Manual),
        "case=reason surfaces"
    );
}

#[tokio::test]
async fn cooldown_row_carries_remaining_time() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", KEY_A).await;
    let (upstream, _) = SpyUpstream::metered(false);
    let cooling = status("k1", KeyLifecycle::Cooldown, 3).with_cooldown_until(Some(NOW + 192));
    let (pool, _, _) = FakePool::new(vec![cooling]);
    let usecases = harness(storage, upstream, Box::new(pool));

    let view = usecases.admin_pool(&admin()).await.expect("pool view");
    assert_eq!(view.cooldown, 1, "case=cooldown count");
    assert_eq!(view.next_cooldown_in_secs, Some(192), "case=kpi countdown");
    assert_eq!(
        view.rows[0].cooldown_remaining_secs,
        Some(192),
        "case=row countdown"
    );
}

#[test]
fn masked_key_forms() {
    assert_eq!(
        mask_upstream_key("oc_sk_9f2abcdef1x7yz"),
        "oc_sk_9f2a…x7yz",
        "case=first four plus last four"
    );
    assert_eq!(
        mask_upstream_key(KEY_A),
        "oc_sk_aaaa…0001",
        "case=boot key shape"
    );
    assert_eq!(mask_upstream_key("not-a-key"), "oc_sk_…", "case=bad prefix");
}

#[tokio::test]
async fn add_pool_key_validates_stores_and_enters_runtime_pool() {
    let storage = InMemoryStorage::new();
    let (upstream, _) = SpyUpstream::metered(false);
    let (pool, added, _) = FakePool::new(vec![]);
    let usecases = harness(storage, upstream, Box::new(pool));

    usecases
        .add_pool_key(&admin(), KEY_A)
        .await
        .expect("add key");
    let keys = usecases
        .storage()
        .list_upstream_keys()
        .await
        .expect("list keys");
    assert_eq!(keys.len(), 1, "case=stored");
    assert!(keys[0].enabled(), "case=stored enabled");
    assert_eq!(added.lock().expect("spy").len(), 1, "case=runtime addition");
    assert_eq!(
        added.lock().expect("spy")[0],
        keys[0].id().clone(),
        "case=same id enters pool"
    );
}

#[tokio::test]
async fn add_pool_key_rejects_bad_shape_and_duplicates() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", KEY_A).await;
    let (upstream, _) = SpyUpstream::metered(false);
    let (pool, added, _) = FakePool::new(vec![]);
    let usecases = harness(storage, upstream, Box::new(pool));

    for bad in [
        "",
        "oc_sk_short",
        "ocpk_aaaaaaaaaaaaaaaa",
        "oc_sk_has spaces xx",
    ] {
        let result = usecases.add_pool_key(&admin(), bad).await;
        assert!(
            matches!(result, Err(crate::ConsoleError::InvalidInput)),
            "case=shape rejected: {bad}"
        );
    }
    let result = usecases.add_pool_key(&admin(), KEY_A).await;
    assert!(
        matches!(result, Err(crate::ConsoleError::Conflict)),
        "case=duplicate material rejected"
    );
    assert!(added.lock().expect("spy").is_empty(), "case=nothing added");
}

#[tokio::test]
async fn set_pool_key_enabled_persists_then_propagates() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", KEY_A).await;
    let (upstream, _) = SpyUpstream::metered(false);
    let (pool, _, enabled) = FakePool::new(vec![]);
    let usecases = harness(storage, upstream, Box::new(pool));

    usecases
        .set_pool_key_enabled(&admin(), &KeyId::new("k1"), false)
        .await
        .expect("disable");
    let keys = usecases.storage().list_upstream_keys().await.expect("list");
    assert!(!keys[0].enabled(), "case=persisted disabled");
    assert_eq!(
        enabled.lock().expect("spy").as_slice(),
        &[(KeyId::new("k1"), false)],
        "case=runtime propagation"
    );

    let missing = usecases
        .set_pool_key_enabled(&admin(), &KeyId::new("nope"), true)
        .await;
    assert!(
        matches!(missing, Err(crate::ConsoleError::NotFound)),
        "case=unknown key 404s"
    );
}

#[tokio::test]
async fn set_pool_key_free_models_enabled_persists_then_propagates() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", KEY_A).await;
    let (upstream, _) = SpyUpstream::metered(false);
    let (pool, _, _) = FakePool::new(vec![]);
    let free_models = Arc::clone(&pool.free_models);
    let usecases = harness(storage, upstream, Box::new(pool));

    usecases
        .set_pool_key_free_models_enabled(&admin(), &KeyId::new("k1"), false)
        .await
        .expect("disable free models");
    let keys = usecases.storage().list_upstream_keys().await.expect("list");
    assert!(
        !keys[0].free_models_enabled(),
        "case=persisted free_models disabled"
    );
    assert_eq!(
        free_models.lock().expect("spy").as_slice(),
        &[(KeyId::new("k1"), false)],
        "case=runtime propagation"
    );

    let missing = usecases
        .set_pool_key_free_models_enabled(&admin(), &KeyId::new("nope"), true)
        .await;
    assert!(
        matches!(missing, Err(crate::ConsoleError::NotFound)),
        "case=unknown key 404s"
    );
}

#[tokio::test]
async fn pool_operations_require_admin() {
    let storage = InMemoryStorage::new();
    let (upstream, _) = SpyUpstream::metered(false);
    let (pool, _, _) = FakePool::new(vec![]);
    let usecases = harness(storage, upstream, Box::new(pool));

    assert!(
        matches!(
            usecases.admin_pool(&member()).await,
            Err(crate::ConsoleError::Forbidden)
        ),
        "case=view forbidden"
    );
    assert!(
        matches!(
            usecases.add_pool_key(&member(), KEY_A).await,
            Err(crate::ConsoleError::Forbidden)
        ),
        "case=add forbidden"
    );
    assert!(
        matches!(
            usecases
                .set_pool_key_enabled(&member(), &KeyId::new("k1"), false)
                .await,
            Err(crate::ConsoleError::Forbidden)
        ),
        "case=enablement forbidden"
    );
    assert!(
        matches!(
            usecases
                .set_pool_key_free_models_enabled(&member(), &KeyId::new("k1"), false)
                .await,
            Err(crate::ConsoleError::Forbidden)
        ),
        "case=free-models toggle forbidden"
    );
    assert!(
        matches!(
            usecases.delete_pool_key(&member(), &KeyId::new("k1")).await,
            Err(crate::ConsoleError::Forbidden)
        ),
        "case=delete forbidden"
    );
}

#[tokio::test]
async fn delete_pool_key_removes_from_storage_and_runtime() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", KEY_A).await;
    let (upstream, _) = SpyUpstream::metered(false);
    let (pool, _, _) = FakePool::new(vec![]);
    let removed = Arc::clone(&pool.removed);
    let usecases = harness(storage, upstream, Box::new(pool));

    usecases
        .delete_pool_key(&admin(), &KeyId::new("k1"))
        .await
        .expect("delete key");
    let keys = usecases.storage().list_upstream_keys().await.expect("list");
    assert!(keys.is_empty(), "case=removed from storage");
    assert_eq!(
        removed.lock().expect("spy").as_slice(),
        &[KeyId::new("k1")],
        "case=runtime propagation"
    );

    let missing = usecases.delete_pool_key(&admin(), &KeyId::new("k1")).await;
    assert!(
        matches!(missing, Err(crate::ConsoleError::NotFound)),
        "case=missing key 404s"
    );
}

#[tokio::test]
async fn set_pool_key_trace_enabled_requires_admin_and_persists() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", KEY_A).await;
    let (upstream, _) = SpyUpstream::metered(false);
    let (pool, _, _) = FakePool::new(vec![]);
    let usecases = harness(storage, upstream, Box::new(pool));

    assert!(
        matches!(
            usecases
                .set_pool_key_trace_enabled(&member(), &KeyId::new("k1"), true)
                .await,
            Err(crate::ConsoleError::Forbidden)
        ),
        "case=member forbidden"
    );
    assert!(
        matches!(
            usecases
                .set_pool_key_trace_enabled(&admin(), &KeyId::new("nope"), true)
                .await,
            Err(crate::ConsoleError::NotFound)
        ),
        "case=unknown key 404s"
    );

    usecases
        .set_pool_key_trace_enabled(&admin(), &KeyId::new("k1"), true)
        .await
        .expect("enable trace");
    let view = usecases.admin_pool(&admin()).await.expect("pool view");
    assert!(view.rows[0].trace_enabled, "case=row shows trace_enabled");
}

#[test]
fn masks_standard_api_credentials_without_exposing_material() {
    let secret = "sk-deepseek-synthetic-key";
    let masked = mask_upstream_key(secret);
    assert_eq!(masked, "sk-…-key");
    assert!(!masked.contains("synthetic"));
    assert_eq!(mask_upstream_key("sk-短"), "sk-…");
}
