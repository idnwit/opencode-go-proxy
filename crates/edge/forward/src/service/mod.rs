//! The forwarding service: request lifecycle orchestration from downstream
//! authentication to an established live exchange.
//!
//! Flow per docs/specs/core/01-downstream-api.md and 02-key-pool.md:
//! authenticate → compose and enforce quota → select sticky key → rewrite and
//! open upstream → probe the first byte so pre-first-byte failures fail over
//! to the next key → return the direct-pull exchange.
//!
//! Key-pool ownership: `KeyPool` is a pure state machine needing `&mut`, while
//! `open` is shared `&self`. It is guarded by one scope-local
//! `parking_lot::Mutex` per `.rules/architecture.md` §Ownership: every guard
//! acquires and releases inside a single synchronous function, never across
//! an await point or I/O.

mod aliases;
mod headers;

pub(crate) use aliases::parse_catalog_models;
pub(crate) use headers::{downstream_headers, is_sse};

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use parking_lot::{Mutex, RwLock};

use ocp_edge_api::{ErrorCode, InferenceHandler, InferenceRequest, ProxyError};
use ocp_kernel_keypool::{
    FailureKind, KeyId, KeyPool, KeyPoolError, KeySelection, KeyStatus, MeterPolicy, SessionId,
    UpstreamMeters, catalog_permits,
};
use ocp_kernel_quota::ModelId;
use ocp_pipeline_core::ProtocolFamily;
use ocp_pipeline_transforms::{IngressRewrite, IngressRewriteConfig, SharedUsageExtension};
use ocp_upstream_contract::UpstreamClient;

use crate::ForwardExchange;
use crate::material::KeyMaterialPort;
use crate::upstream_req::extract_model;
use crate::usage::UsageFacts;
use ocp_edge_api::UsageSink;
use ocp_edge_api::ValidatePort;

/// Injected proxy clock: returns Unix time in milliseconds.
pub type ClockFn = Arc<dyn Fn() -> u64 + Send + Sync>;
/// Injected usage-record id generator.
pub type IdGenFn = Arc<dyn Fn() -> String + Send + Sync>;

/// A model id that never matches per-model quota dimensions, used when the
/// request body carries no parseable `model` field: total dimensions still
/// enforce, per-model dimensions never apply.
const UNKNOWN_MODEL: &str = "unknown";

/// Inference forwarding service wired with provider and validation ports.
///
/// The forwarder is storage-agnostic per
/// `docs/specs/core/06-account-service.md`: caller validation and quota
/// verdicts arrive through the [`ValidatePort`] seam and upstream key
/// material through the [`KeyMaterialPort`] seam, so the same forwarder runs
/// in-process (local adapters over storage) or storageless (remote adapters
/// over the console service `/proxy/` API).
pub struct Forwarder<U, V, K>
where
    U: UpstreamClient,
    V: ValidatePort,
    K: KeyMaterialPort,
{
    pub(crate) upstream: U,
    validator: V,
    key_material: K,
    keypool: Mutex<KeyPool>,
    free_models: RwLock<HashSet<String>>,
    /// Parsed model ids of the last successful catalog, so alias availability
    /// never re-parses the payload per target per request.
    pub(crate) catalog_models: RwLock<Option<BTreeSet<String>>>,
    /// Latest priced-model catalog entries per key id: display data reported
    /// in pool sync, never read by selection or metering.
    pub(crate) priced_models:
        RwLock<std::collections::HashMap<String, Vec<ocp_upstream_contract::PricedModel>>>,
    traced_upstream_keys: RwLock<HashSet<KeyId>>,
    rewrite_config: IngressRewriteConfig,
    usage_extension: Option<SharedUsageExtension>,
    provider: Option<String>,
    key_extensions: RwLock<HashMap<KeyId, SharedUsageExtension>>,
    pub(crate) clock: ClockFn,
    pub(crate) ids: IdGenFn,
    pub(crate) sink: UsageSink,
    pub(crate) ops: std::sync::Arc<crate::ops::OpsCounters>,
}

impl<U, V, K> Forwarder<U, V, K>
where
    U: UpstreamClient,
    V: ValidatePort,
    K: KeyMaterialPort,
{
    /// Creates the forwarding service from ports selected by the composition root.
    #[allow(
        clippy::too_many_arguments,
        reason = "composition root injects each port once"
    )]
    pub fn new(
        upstream: U,
        validator: V,
        key_material: K,
        keypool: KeyPool,
        rewrite_config: IngressRewriteConfig,
        usage_extension: Option<SharedUsageExtension>,
        clock: ClockFn,
        ids: IdGenFn,
        sink: UsageSink,
    ) -> Self {
        // The boot id is minted once at composition time from the same
        // secure-random id generator usage records use, so it is unique
        // per process start in every composition that mints random ids.
        let boot_id = format!("boot-{}", ids());
        Self {
            upstream,
            validator,
            key_material,
            keypool: Mutex::new(keypool),
            free_models: RwLock::new(HashSet::new()),
            catalog_models: RwLock::new(None),
            priced_models: RwLock::new(std::collections::HashMap::new()),
            traced_upstream_keys: RwLock::new(HashSet::new()),
            rewrite_config,
            usage_extension,
            provider: None,
            key_extensions: RwLock::new(HashMap::new()),
            clock,
            ids,
            sink,
            ops: std::sync::Arc::new(crate::ops::OpsCounters::new(boot_id)),
        }
    }

    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = Some(provider.into());
        self
    }

    pub fn update_key_extensions(&self, extensions: HashMap<KeyId, SharedUsageExtension>) {
        *self.key_extensions.write() = extensions;
    }

    /// Returns the forwarder-owned cumulative ops counters.
    pub fn ops_counters(&self) -> &std::sync::Arc<crate::ops::OpsCounters> {
        &self.ops
    }

    /// Clones the full cumulative ops-counter state plus the boot id.
    pub fn ops_snapshot(&self) -> crate::ops::OpsSnapshot {
        self.ops.snapshot()
    }

    /// Returns the upstream port.
    pub fn upstream(&self) -> &U {
        &self.upstream
    }

    /// Returns the key-material port the composition root injected.
    pub(crate) fn key_material(&self) -> &K {
        &self.key_material
    }

    pub(crate) fn rewrite(&self) -> IngressRewrite {
        let config = &self.rewrite_config;
        IngressRewrite::new(IngressRewriteConfig::new(
            config.upstream_path_prefix().to_owned(),
            config.user_agent().to_owned(),
            config.inject_include_usage(),
        ))
    }

    /// Returns the provider's last-known free-model ids.
    pub fn free_models(&self) -> HashSet<String> {
        self.free_models.read().clone()
    }

    /// Runs `f` with exclusive access to the pool, the guard never escaping
    /// the closure scope — scope-local locking per `.rules/architecture.md`.
    pub(crate) fn with_pool<R>(&self, f: impl FnOnce(&mut KeyPool) -> R) -> R {
        let mut pool = self.keypool.lock();
        f(&mut pool)
    }

    /// Returns one runtime key status for composition-root pool wiring.
    ///
    /// The guard is synchronous and never crosses an await point, preserving
    /// the single-owner mutation rules documented for the forwarding pool.
    pub fn pool_status(&self, key: &KeyId, now: u64) -> Option<KeyStatus> {
        self.with_pool(|pool| pool.status(key, now).ok())
    }

    /// Propagates operator-controlled key enablement to the live pool.
    ///
    /// The result propagates back to the operator surfaces: `UnknownKey`
    /// after a storage/runtime divergence must be visible rather than
    /// silently dropped (`docs/specs/console/06-key-pool.md` invariant —
    /// a disabled key stops receiving selections, so pretending success
    /// while the pool never applied it would violate the invariant).
    pub fn set_pool_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        self.with_pool(|pool| pool.set_enabled(key, enabled))
    }

    /// Propagates operator-controlled free-model eligibility to the live pool.
    pub fn set_pool_free_models_enabled(
        &self,
        key: &KeyId,
        enabled: bool,
    ) -> Result<(), KeyPoolError> {
        self.with_pool(|pool| pool.set_free_models_enabled(key, enabled))
    }

    /// Adds one key to the live pool in the active state.
    ///
    /// `docs/specs/console/06-key-pool.md` actions rule 1: runtime addition
    /// enters the pool immediately. `DuplicateKey` means the pool already
    /// carries the id — callers treat it as idempotent success.
    pub fn add_pool_key(&self, key: KeyId) -> Result<(), KeyPoolError> {
        self.with_pool(|pool| pool.add_key(key))
    }

    /// Removes one key from the live pool entirely.
    ///
    /// `docs/specs/core/06-account-service.md` pool-sync rule 3: keys absent
    /// from the authoritative set leave the runtime pool; live sticky
    /// sessions rebind on their next request exactly as if the key had
    /// failed upstream.
    pub fn remove_pool_key(&self, key: &KeyId) -> Result<(), KeyPoolError> {
        self.with_pool(|pool| pool.remove_key(key))
    }

    /// Pushes one polled meter snapshot into the live pool.
    ///
    /// `docs/specs/core/02-key-pool.md` quota-awareness rule 2: selection
    /// skips keys whose fresh rolling or monthly meter is rate-limited, so
    /// console-polled meters must reach the pool that selects. An unknown
    /// key is dropped with a log: the meter simply never applies.
    pub fn update_pool_meters(&self, key: &KeyId, meters: UpstreamMeters) {
        if let Err(error) = self.with_pool(|pool| pool.update_meters(key, meters)) {
            tracing::info!(
                code = error.code(),
                "meter update for unknown pool key dropped"
            );
        }
    }

    /// Returns operator-visible status for every key in the live pool.
    pub fn pool_statuses(&self, now: u64) -> Vec<KeyStatus> {
        self.with_pool(|pool| pool.statuses(now))
    }

    pub(crate) fn meter_policy_for_model(&self, model: Option<&str>) -> MeterPolicy {
        let Some(model) = model else {
            return MeterPolicy::Strict;
        };
        let guard = self.free_models.read();
        if guard.contains(model) {
            MeterPolicy::AllowRateLimitedFallback
        } else {
            MeterPolicy::Strict
        }
    }

    pub(crate) fn update_free_models(&self, models: HashSet<String>) {
        *self.free_models.write() = models;
    }

    pub(crate) fn update_traced_upstream_keys(&self, keys: HashSet<KeyId>) {
        *self.traced_upstream_keys.write() = keys;
    }

    pub(crate) fn is_upstream_key_traced(&self, key_id: &KeyId) -> bool {
        self.traced_upstream_keys.read().contains(key_id)
    }

    fn facts(
        &self,
        validated: &ocp_edge_api::Validated,
        request: &InferenceRequest,
        session: &SessionId,
        request_model: Option<String>,
        started_at_unix_ms: u64,
    ) -> UsageFactsSeed {
        UsageFactsSeed {
            user_id: validated.user_id().clone(),
            downstream_key_id: validated.downstream_key_id().clone(),
            session_id: session.clone(),
            protocol: request.protocol(),
            request_model,
            started_at_unix_ms,
            trace_enabled: validated.trace_enabled(),
        }
    }

    pub(crate) fn finalize_facts(
        &self,
        seed: &UsageFactsSeed,
        key_id: KeyId,
        request_body: &[u8],
    ) -> UsageFacts {
        let traced = seed.trace_enabled || self.is_upstream_key_traced(&key_id);
        let captured_body = if traced {
            Some(String::from_utf8_lossy(request_body).into_owned())
        } else {
            None
        };
        UsageFacts {
            user_id: seed.user_id.clone(),
            downstream_key_id: seed.downstream_key_id.clone(),
            provider: self.provider.clone(),
            upstream_key_id: key_id.clone(),
            session_id: seed.session_id.clone(),
            protocol: seed.protocol,
            request_model: seed.request_model.clone(),
            started_at_unix_ms: seed.started_at_unix_ms,
            first_byte_ms: None,
            request_body: captured_body,
            usage_extension: self
                .key_extensions
                .read()
                .get(&key_id)
                .cloned()
                .or_else(|| self.usage_extension.clone()),
        }
    }

    /// Reads upstream key material through the injected port. Key ids,
    /// never secrets, may cross this boundary into logs.
    async fn load_key_secrets(&self) -> Result<HashMap<String, String>, ProxyError> {
        self.key_material.secrets().await
    }

    pub(crate) fn select_key(
        &self,
        session: &SessionId,
        policy: MeterPolicy,
        now: u64,
    ) -> Result<KeySelection, ProxyError> {
        self.with_pool(|pool| {
            pool.select_with_policy(session, policy, now)
                .map_err(|error| map_pool_error(&error))
        })
    }

    /// Records one key failure at the instant it is observed and moves the
    /// session to the next eligible key.
    ///
    /// Pool sync may remove the failed key mid-flight. No health is left to
    /// record then, so the session selects afresh, exactly as
    /// `docs/specs/core/06-account-service.md` pool-sync rule 4 asks.
    pub(crate) fn failover(
        &self,
        session: &SessionId,
        selection: &KeySelection,
        kind: FailureKind,
        policy: MeterPolicy,
    ) -> Option<KeySelection> {
        let now = (self.clock)() / 1000;
        let failed = selection.key_id();
        let next = self.with_pool(|pool| {
            match pool.failover_with_policy(session, failed, kind, policy, now) {
                Err(KeyPoolError::UnknownKey) => pool.select_with_policy(session, policy, now),
                outcome => outcome,
            }
        });
        match next {
            Ok(next) => Some(next),
            Err(error) => {
                tracing::info!(code = error.code(), "failover exhausted the key pool");
                None
            }
        }
    }
}

/// Request-fixed usage facts before the serving key is known.
pub(crate) struct UsageFactsSeed {
    pub(crate) user_id: ocp_kernel_accounts::UserId,
    pub(crate) downstream_key_id: ocp_kernel_accounts::DownstreamKeyId,
    pub(crate) session_id: SessionId,
    pub(crate) protocol: ProtocolFamily,
    pub(crate) request_model: Option<String>,
    pub(crate) started_at_unix_ms: u64,
    pub(crate) trace_enabled: bool,
}

pub(crate) fn pool_exhausted() -> ProxyError {
    ProxyError::new(
        ErrorCode::PoolExhaustedError,
        "no upstream key eligible after failover",
    )
}

fn map_pool_error(error: &KeyPoolError) -> ProxyError {
    tracing::info!(code = error.code(), "key pool selection failed");
    pool_exhausted()
}

impl<U, V, K> InferenceHandler for Forwarder<U, V, K>
where
    U: UpstreamClient + Send + Sync,
    U::Exchange: Send,
    V: ValidatePort + Send + Sync,
    K: KeyMaterialPort + Send + Sync,
{
    type Exchange = ForwardExchange<U::Exchange>;

    async fn validate_catalog_access(&self, credential: &str) -> Result<(), ProxyError> {
        self.validator
            .validate(credential, UNKNOWN_MODEL, (self.clock)() / 1000)
            .await?;
        Ok(())
    }

    /// Reports whether this partition can serve `model` for alias filtering
    /// (`docs/specs/core/10-model-aliases.md` availability): a known catalog
    /// must list the id, and the pool must have an eligible key under the
    /// model's meter policy. An unknown catalog never excludes.
    fn model_available(&self, model: &str) -> bool {
        let now = (self.clock)() / 1000;
        if !catalog_permits(self.catalog_models.read().as_ref(), model) {
            return false;
        }
        let policy = self.meter_policy_for_model(Some(model));
        self.with_pool(|pool| pool.has_eligible(policy, now))
    }

    async fn open(&self, request: InferenceRequest) -> Result<Self::Exchange, ProxyError> {
        let started_at_unix_ms = (self.clock)();
        let now_secs = started_at_unix_ms / 1000;

        let request_model = extract_model(request.body());
        // A missing or unparseable model falls back to the never-matching
        // unknown model: total quota dimensions still enforce, per-model
        // dimensions never apply.
        let model = request_model
            .as_deref()
            .filter(|m| ModelId::new(*m).is_ok())
            .unwrap_or(UNKNOWN_MODEL)
            .to_owned();

        // Authentication and the quota verdict are one port call:
        // in-process composition enforces against storage, the two-service
        // composition against `POST /proxy/auth/validate`. Both fail
        // closed per docs/specs/core/06-account-service.md rule 5.
        let validated = self
            .validator
            .validate(request.credential().expose(), &model, now_secs)
            .await?;

        let session = request.session_id().map(str::to_owned).unwrap_or_else(|| {
            // docs/specs/core/02-key-pool.md selection rule 3: synthesized
            // session per downstream key and hourly bucket.
            format!(
                "proxy-{}-{}",
                validated.downstream_key_id().as_str(),
                now_secs / 3600
            )
        });
        let session_id = SessionId::new(session);
        let seed = self.facts(
            &validated,
            &request,
            &session_id,
            request_model,
            started_at_unix_ms,
        );
        let secrets = self.load_key_secrets().await?;
        tracing::debug!(protocol = ?request.protocol(), "opening inference exchange");
        self.open_with_failover(&request, &seed, &secrets).await
    }
}
