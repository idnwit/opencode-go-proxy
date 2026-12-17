//! Pool-wiring integration tests: polled meters landing in a real kernel
//! pool, atomic duplicate rejection, and propagation-failure surfacing.

use std::sync::{Arc, Mutex};

use ocp_kernel_keypool::{
    KeyId, KeyPool, KeyPoolError, KeyStatus, MeterStatus, SessionId, UnixSeconds, UpstreamMeters,
};
use ocp_storage_contract::KeyPoolStore;
use ocp_storage_inmem::InMemoryStorage;

use crate::pool_tests::{KEY_A, NOW, SpyUpstream, admin, harness, seed_key};
use crate::{ClockSource, ConsoleError, ConsoleUseCases, PoolRuntime};

/// Pool runtime backed by the real kernel state machine — the same wiring
/// the composition root installs through `ForwardPoolInspector` in
/// production, so these tests exercise the actual selection consequences of
/// pushed meters rather than a spy's bookkeeping. The shared handle keeps
/// kernel-level assertions possible after the box moves into the use cases.
struct KernelPoolRuntime {
    pool: Arc<Mutex<KeyPool>>,
}

impl KernelPoolRuntime {
    fn new(keys: &[&str]) -> (Self, Arc<Mutex<KeyPool>>) {
        let pool = Arc::new(Mutex::new(KeyPool::new(
            keys.iter().map(|id| KeyId::new(*id)).collect(),
        )));
        (
            Self {
                pool: Arc::clone(&pool),
            },
            pool,
        )
    }
}

impl PoolRuntime for KernelPoolRuntime {
    fn statuses(&self, now: UnixSeconds) -> Vec<KeyStatus> {
        self.pool.lock().expect("test lock").statuses(now)
    }
    fn set_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        self.pool
            .lock()
            .expect("test lock")
            .set_enabled(key, enabled)
    }
    fn set_free_models_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        self.pool
            .lock()
            .expect("test lock")
            .set_free_models_enabled(key, enabled)
    }
    fn add_key(&self, key: &KeyId) -> Result<(), KeyPoolError> {
        self.pool.lock().expect("test lock").add_key(key.clone())
    }
    fn remove_key(&self, key: &KeyId) -> Result<(), KeyPoolError> {
        self.pool.lock().expect("test lock").remove_key(key)
    }
    fn update_meters(&self, key: &KeyId, meters: UpstreamMeters) {
        self.pool
            .lock()
            .expect("test lock")
            .update_meters(key, meters)
            .expect("metered key is in the pool");
    }
}

fn select(pool: &Arc<Mutex<KeyPool>>, session: &str, now: u64) -> Result<String, KeyPoolError> {
    pool.lock()
        .expect("test lock")
        .select(&SessionId::new(session), now)
        .map(|selection| selection.key_id().as_str().to_owned())
}

/// The spy serves a rate-limited monthly meter: once it lands in the real
/// pool, the single-key pool must exhaust, and the staleness rule must
/// release it 600 seconds after observation.
#[tokio::test]
async fn polled_rate_limited_meter_lands_in_runtime_pool_and_skips_selection() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", KEY_A).await;
    let (upstream, _) = SpyUpstream::metered(false);
    let (runtime, kernel) = KernelPoolRuntime::new(&["k1"]);

    assert_eq!(
        select(&kernel, "s-pre", NOW),
        Ok("k1".to_owned()),
        "case=pre-poll selection free"
    );

    let usecases = harness(storage, upstream, Box::new(runtime));
    usecases.admin_pool(&admin()).await.expect("pool view");

    let statuses = kernel.lock().expect("test lock").statuses(NOW);
    let meters = statuses[0].meters();
    assert_eq!(
        meters.monthly().map(|m| m.status()),
        Some(MeterStatus::RateLimited),
        "case=polled meter landed in runtime pool"
    );

    assert_eq!(
        select(&kernel, "s-post", NOW),
        Err(KeyPoolError::PoolExhausted),
        "case=fresh rate-limited meter skips the only key"
    );
    assert_eq!(
        select(&kernel, "s-stale", NOW + 601),
        Ok("k1".to_owned()),
        "case=stale meter ignored after 600s"
    );
}

/// An upstream whose `/v1/usage` serves the standard metered response until
/// the shared flag flips it into failure mode mid-test.
struct FlakyUpstream {
    fail: Arc<std::sync::atomic::AtomicBool>,
}

impl ocp_upstream_contract::UpstreamClient for FlakyUpstream {
    type Exchange = crate::pool_tests::NoopExchange;
    async fn open_exchange(
        &self,
        _r: ocp_upstream_contract::UpstreamRequest,
        _c: &ocp_upstream_contract::UpstreamCredential,
    ) -> Result<
        (ocp_upstream_contract::UpstreamResponseHead, Self::Exchange),
        ocp_upstream_contract::UpstreamError,
    > {
        Err(ocp_upstream_contract::UpstreamError::Unreachable)
    }
    async fn model_catalog(
        &self,
        _c: &ocp_upstream_contract::UpstreamCredential,
    ) -> Result<ocp_upstream_contract::ModelCatalog, ocp_upstream_contract::UpstreamError> {
        Ok(ocp_upstream_contract::ModelCatalog::from_bytes(
            b"{}".to_vec(),
        ))
    }
    async fn usage(
        &self,
        _c: &ocp_upstream_contract::UpstreamCredential,
    ) -> Result<ocp_upstream_contract::UpstreamUsage, ocp_upstream_contract::UpstreamError> {
        if self.fail.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(ocp_upstream_contract::UpstreamError::Unreachable);
        }
        Ok(ocp_upstream_contract::UpstreamUsage::new(
            Some(ocp_upstream_contract::UpstreamMeter::new(
                false,
                32,
                NOW + 7_200,
            )),
            Some(ocp_upstream_contract::UpstreamMeter::new(
                false,
                41,
                NOW + 3 * 86_400,
            )),
            Some(ocp_upstream_contract::UpstreamMeter::new(
                true,
                100,
                NOW + 12 * 86_400,
            )),
        ))
    }
}

/// A failed poll never clears meters already in the runtime pool: the poll
/// yields no entry for the key, so nothing overwrites the last success.
#[tokio::test]
async fn failed_meter_poll_does_not_clear_runtime_pool_meters() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", KEY_A).await;
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let upstream = FlakyUpstream {
        fail: Arc::clone(&fail),
    };
    let (runtime, kernel) = KernelPoolRuntime::new(&["k1"]);

    // Controllable clock: the first view polls and lands the meter; the
    // second view past the 60-second cache TTL re-polls against the now
    // failing upstream and must leave the landed meters untouched.
    let clock = Arc::new(Mutex::new(NOW));
    let clock_handle = Arc::clone(&clock);
    let source: ClockSource = Box::new(move || *clock_handle.lock().expect("test lock"));
    let usecases = ConsoleUseCases::new(
        storage,
        upstream,
        crate::pool_tests::randomness(),
        source,
        Box::new(runtime),
    );
    usecases.admin_pool(&admin()).await.expect("first view");
    assert!(
        kernel.lock().expect("test lock").statuses(NOW)[0]
            .meters()
            .monthly()
            .is_some(),
        "case=meter landed after first poll"
    );

    fail.store(true, std::sync::atomic::Ordering::Relaxed);
    *clock.lock().expect("test lock") = NOW + 61;
    usecases.admin_pool(&admin()).await.expect("second view");
    let later = NOW + 61;
    let meters = kernel.lock().expect("test lock").statuses(later)[0]
        .meters()
        .clone();
    assert_eq!(
        meters.monthly().map(|m| m.status()),
        Some(MeterStatus::RateLimited),
        "case=failed re-poll keeps last successful meters"
    );
}

/// Concurrent duplicate additions of one secret: exactly one succeeds.
///
/// Both additions pass the list pre-check when interleaved; the atomic
/// secret-uniqueness enforcement inside the storage write is what rejects
/// the loser.
#[tokio::test]
async fn concurrent_duplicate_adds_exactly_one_succeeds() {
    let storage = InMemoryStorage::new();
    let (upstream, _) = SpyUpstream::metered(false);
    let (runtime, kernel) = KernelPoolRuntime::new(&[]);
    let usecases = Arc::new(harness(storage, upstream, Box::new(runtime)));

    let identity_a = admin();
    let identity_b = admin();
    let first = usecases.add_pool_key(&identity_a, KEY_A);
    let second = usecases.add_pool_key(&identity_b, KEY_A);
    let (first, second) = tokio::join!(first, second);
    let outcomes = [first, second];
    let successes = outcomes.iter().filter(|outcome| outcome.is_ok()).count();
    let conflicts = outcomes
        .iter()
        .filter(|outcome| matches!(outcome, Err(ConsoleError::Conflict)))
        .count();
    assert_eq!(successes, 1, "case=exactly one success: {outcomes:?}");
    assert_eq!(conflicts, 1, "case=exactly one conflict: {outcomes:?}");

    let keys = usecases
        .storage()
        .list_upstream_keys()
        .await
        .expect("list keys");
    assert_eq!(keys.len(), 1, "case=one stored record");
    assert_eq!(
        kernel.lock().expect("test lock").len(),
        1,
        "case=one runtime pool entry"
    );
}

/// A live-pool rejection after the persistence write surfaces as a failure
/// instead of pretending the invariant holds.
#[tokio::test]
async fn set_enabled_propagation_failure_surfaces() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", KEY_A).await;
    let (upstream, _) = SpyUpstream::metered(false);
    let usecases = harness(storage, upstream, Box::new(DivergedPoolRuntime));

    let result = usecases
        .set_pool_key_enabled(&admin(), &KeyId::new("k1"), false)
        .await;
    assert!(
        matches!(result, Err(ConsoleError::Backend)),
        "case=propagation failure surfaces: {result:?}"
    );
    // Persistence itself succeeded — the failure is about the runtime.
    let keys = usecases
        .storage()
        .list_upstream_keys()
        .await
        .expect("list keys");
    assert!(!keys[0].enabled(), "case=storage write applied");
}

/// A pool runtime whose mutations always fail with `UnknownKey`, simulating
/// storage/runtime divergence after a restart.
struct DivergedPoolRuntime;

impl PoolRuntime for DivergedPoolRuntime {
    fn statuses(&self, _now: UnixSeconds) -> Vec<KeyStatus> {
        Vec::new()
    }
    fn set_enabled(&self, _key: &KeyId, _enabled: bool) -> Result<(), KeyPoolError> {
        Err(KeyPoolError::UnknownKey)
    }
    fn set_free_models_enabled(&self, _key: &KeyId, _enabled: bool) -> Result<(), KeyPoolError> {
        Err(KeyPoolError::UnknownKey)
    }
    fn add_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        Err(KeyPoolError::UnknownKey)
    }
    fn remove_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        Err(KeyPoolError::UnknownKey)
    }
    fn update_meters(&self, _key: &KeyId, _meters: UpstreamMeters) {}
}
