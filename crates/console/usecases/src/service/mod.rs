//! Console application service: pure-ish page-usecase assembly over storage ports.
//!
//! Deterministic-core rule (`verification.md`): time and randomness are
//! injected; nothing here reads a wall clock or a random source directly.

mod aliases;
mod members;
mod pool;
mod teams;
mod tokens;
mod usage;

use std::sync::Arc;

use ocp_kernel_accounts::{DownstreamKeyId, Role, TokenName, UserId};
use ocp_kernel_keypool::UnixSeconds;
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, StorageError, UsageStore};
use ocp_upstream_contract::UpstreamClient;

use crate::dashboard::{DashboardView, SCAN_LIMIT, assemble};
use crate::live_requests::{LiveRequestLog, NullLiveRequestLog};
use crate::period::Period;
use crate::pool::{MeterCache, PoolRuntime};
use crate::requests::{HistoryPage, RequestFilters, RequestRow, paginate};
use crate::{ConsoleError, ConsoleIdentity, TokenCreation, TokenRow, admin};

/// Injected randomness source type: cryptographically secure in production.
pub type RandomnessSource = Box<dyn Fn() -> [u8; 32] + Send + Sync>;
/// Injected clock source type, returning unix seconds.
pub type ClockSource = Box<dyn Fn() -> UnixSeconds + Send + Sync>;

/// Console application service for member and admin operations.
pub struct ConsoleUseCases<S, U>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
    U: UpstreamClient,
{
    storage: S,
    upstream: U,
    randomness: RandomnessSource,
    clock: ClockSource,
    pool: Box<dyn PoolRuntime>,
    meters: MeterCache,
    live_requests: Arc<dyn LiveRequestLog>,
    provider_catalog: Option<Arc<dyn ocp_upstream_contract::ProviderCatalog>>,
}

impl<S, U> ConsoleUseCases<S, U>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
    U: UpstreamClient,
{
    /// Creates console use cases from ports selected by the composition root.
    ///
    /// `pool` is the runtime key-pool handle wired to the forwarding owner;
    /// meter poll results are cached in-process for
    /// [`pool::METER_CACHE_TTL_SECS`](crate::pool) per key.
    pub fn new(
        storage: S,
        upstream: U,
        randomness: RandomnessSource,
        clock: ClockSource,
        pool: Box<dyn PoolRuntime>,
    ) -> Self {
        Self {
            storage,
            upstream,
            randomness,
            clock,
            pool,
            meters: MeterCache::new(),
            live_requests: Arc::new(NullLiveRequestLog),
            provider_catalog: None,
        }
    }

    pub fn set_provider_catalog(
        &mut self,
        catalog: Arc<dyn ocp_upstream_contract::ProviderCatalog>,
    ) {
        self.provider_catalog = Some(catalog);
    }

    pub fn provider_definitions(&self) -> Vec<ocp_upstream_contract::ProviderDefinition> {
        self.provider_catalog
            .as_ref()
            .map_or_else(Vec::new, |catalog| catalog.definitions())
    }

    /// Attaches a live-request ring buffer log to this service.
    pub fn with_live_requests(mut self, log: Arc<dyn LiveRequestLog>) -> Self {
        self.live_requests = log;
        self
    }

    /// Replaces the live-request log in place.
    pub fn set_live_requests(&mut self, log: Arc<dyn LiveRequestLog>) {
        self.live_requests = log;
    }

    /// Returns the storage implementation.
    pub fn storage(&self) -> &S {
        &self.storage
    }
    /// Returns the upstream client port.
    pub fn upstream(&self) -> &U {
        &self.upstream
    }
    /// Returns the current injected time in unix seconds.
    pub fn now_unix(&self) -> UnixSeconds {
        (self.clock)()
    }
}

fn require_admin(identity: &ConsoleIdentity) -> Result<(), ConsoleError> {
    if identity.role() == Role::Admin {
        Ok(())
    } else {
        Err(ConsoleError::Forbidden)
    }
}

fn map_not_found_or_backend(error: StorageError) -> ConsoleError {
    match error {
        StorageError::NotFound => ConsoleError::NotFound,
        _ => ConsoleError::Backend,
    }
}
