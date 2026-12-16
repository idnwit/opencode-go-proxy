//! Shared test utilities: executor, deterministic sources, pool spy.
#![cfg(test)]

use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};

use ocp_kernel_keypool::{KeyId, KeyPoolError, KeyStatus, UnixSeconds};
use ocp_storage_inmem::InMemoryStorage;

use crate::inspect::PoolInspector;
use crate::service::AdminService;

struct NoopWake;

impl Wake for NoopWake {
    fn wake(self: Arc<Self>) {}
}

/// Drives a non-blocking future to completion without a runtime dependency.
pub fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(NoopWake));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(value) => return value,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

/// One hour after 2024-01-01T00:00:00Z, inside January 2024.
pub const FIXED_NOW_SECS: u64 = 1_704_067_200 + 3_600;
/// 2024-01-01T00:00:00Z in milliseconds.
pub const JAN_2024_START_MS: u64 = 1_704_067_200_000;
/// 2024-02-01T00:00:00Z in milliseconds.
pub const FEB_2024_START_MS: u64 = 1_706_745_600_000;

/// A deterministic randomness closure varying its output on every call.
///
/// A splitmix64 stream avalanches the counter so consecutive calls produce
/// independent-looking bytes; the modulo alphabet mapping in generation then
/// effectively never collides across the small call counts tests exercise.
pub fn varying_randomness() -> Box<dyn Fn() -> [u8; 32] + Send + Sync> {
    let counter = Arc::new(AtomicU64::new(0));
    Box::new(move || {
        let mut seed = counter.fetch_add(1, Ordering::Relaxed);
        let mut bytes = [0u8; 32];
        for chunk in bytes.chunks_exact_mut(8) {
            seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = seed;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            chunk.copy_from_slice(&z.to_le_bytes());
        }
        bytes
    })
}

/// A fixed clock closure at [`FIXED_NOW_SECS`].
pub fn fixed_clock() -> Box<dyn Fn() -> UnixSeconds + Send + Sync> {
    Box::new(|| FIXED_NOW_SECS)
}

/// A pool inspector spy: replays configured statuses and records enablement.
pub struct SpyPoolInspector {
    statuses: Vec<KeyStatus>,
    enabled_calls: Arc<Mutex<Vec<(KeyId, bool)>>>,
}

impl SpyPoolInspector {
    pub fn new(statuses: Vec<KeyStatus>) -> Self {
        Self {
            statuses,
            enabled_calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Returns the shared record of enablement propagation calls.
    pub fn enabled_calls(&self) -> Arc<Mutex<Vec<(KeyId, bool)>>> {
        Arc::clone(&self.enabled_calls)
    }
}

impl PoolInspector for SpyPoolInspector {
    fn statuses(&self, _now: UnixSeconds) -> Vec<KeyStatus> {
        self.statuses.clone()
    }

    fn set_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        if let Ok(mut calls) = self.enabled_calls.lock() {
            calls.push((key.clone(), enabled));
        }
        Ok(())
    }

    fn add_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        Ok(())
    }
}

/// Builds the service under test over real in-memory storage.
pub fn service_with(pool: Box<dyn PoolInspector>) -> AdminService<InMemoryStorage> {
    AdminService::new(
        InMemoryStorage::new(),
        pool,
        varying_randomness(),
        fixed_clock(),
    )
}

/// Builds the service under test with a null pool inspector.
pub fn service() -> AdminService<InMemoryStorage> {
    service_with(Box::new(crate::inspect::NullPoolInspector))
}
