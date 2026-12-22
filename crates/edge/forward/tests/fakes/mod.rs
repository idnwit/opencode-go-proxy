//! In-process fakes for forwarding integration tests: a scriptable upstream
//! client and deterministic storage seeding. No real network, per
//! `.rules/verification.md` rule 6.

// Each integration test binary compiles this module separately and uses a
// different subset of the scripting surface; unused-in-one-binary items are
// still live test utilities for the others.
#![allow(dead_code)]

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use ocp_kernel_accounts::PlaintextToken;
use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, Member, Role, TokenName, UserId, hash_token,
};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};
use ocp_storage_contract::{
    AccountStore, KeyPoolStore, QuotaStore, StoredUpstreamKey, UpstreamKeySecret,
};
use ocp_storage_inmem::InMemoryStorage;
use ocp_upstream_contract::{
    UpstreamClient, UpstreamCredential, UpstreamError, UpstreamExchange, UpstreamHeader,
    UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};

/// A plaintext downstream token valid for test seeding.
pub(crate) const TEST_TOKEN: &str = "ocp_tttttttttttttttttttttttttttttttt";

/// The clock reading used across tests: fixed but valid.
pub(crate) const NOW_MS: u64 = 1_769_000_000_000;

/// One scripted upstream attempt outcome.
pub(crate) enum Script {
    /// `open_exchange` fails immediately with this error class.
    OpenError(UpstreamError),
    /// A response head plus ordered chunks, optionally ending with an error.
    Respond {
        status: u16,
        content_type: Option<&'static str>,
        chunks: Vec<Vec<u8>>,
        terminal_error: Option<UpstreamError>,
    },
    /// A response head with arbitrary headers plus ordered chunks.
    RespondWithHeaders {
        status: u16,
        headers: Vec<(&'static str, &'static str)>,
        chunks: Vec<Vec<u8>>,
    },
    /// The exchange opens but never produces a byte or an error.
    Stall,
}

/// Scriptable fake exchange; drop and cancel are observable.
pub(crate) struct FakeExchange {
    chunks: VecDeque<Vec<u8>>,
    terminal_error: Option<UpstreamError>,
    stall: bool,
    state: Arc<Mutex<ExchangeObservations>>,
}

#[derive(Default)]
pub(crate) struct ExchangeObservations {
    pub(crate) cancelled: bool,
    pub(crate) dropped: bool,
    pub(crate) chunk_reads: usize,
}

impl Drop for FakeExchange {
    fn drop(&mut self) {
        self.state.lock().expect("observation lock").dropped = true;
    }
}

impl UpstreamExchange for FakeExchange {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, UpstreamError> {
        self.state.lock().expect("observation lock").chunk_reads += 1;
        if self.stall {
            // A stalled upstream: never a byte, never an error. First-byte
            // deadline tests control time, so this pending future resolves
            // only through exchange drop.
            std::future::pending::<()>().await;
        }
        if let Some(chunk) = self.chunks.pop_front() {
            return Ok(Some(chunk));
        }
        if let Some(error) = self.terminal_error.take() {
            return Err(error);
        }
        Ok(None)
    }

    async fn cancel(self) -> Result<(), UpstreamError> {
        self.state.lock().expect("observation lock").cancelled = true;
        Ok(())
    }
}

/// Attempt log `(session id, credential, body)` shared by the fake and its
/// probe clones.
type AttemptLog = Arc<Mutex<Vec<(String, String, Vec<u8>)>>>;

/// Runs inside every `open_exchange` with the one-based attempt number, so a
/// test can move the clock or mutate the pool while an attempt is in flight.
type OpenHook = Arc<Mutex<Option<Box<dyn Fn(usize) + Send>>>>;

/// One scripted fake upstream client. Each `open_exchange` pops one script;
/// credentials are recorded per attempt. Cloning shares the same scripted
/// state, so a test can keep a probe handle after the forwarder owns one.
#[derive(Clone)]
pub(crate) struct FakeUpstream {
    scripts: Arc<Mutex<VecDeque<Script>>>,
    attempts: AttemptLog,
    exchange_states: Arc<Mutex<Vec<Arc<Mutex<ExchangeObservations>>>>>,
    usage_meter: Arc<Mutex<Option<(bool, u8, u64)>>>,
    free_models_result: Arc<Mutex<Result<HashSet<String>, UpstreamError>>>,
    catalog: Arc<Mutex<Vec<u8>>>,
    on_open: OpenHook,
}

impl FakeUpstream {
    pub(crate) fn new(scripts: Vec<Script>) -> Self {
        Self {
            scripts: Arc::new(Mutex::new(scripts.into())),
            attempts: Arc::new(Mutex::new(Vec::new())),
            exchange_states: Arc::new(Mutex::new(Vec::new())),
            usage_meter: Arc::new(Mutex::new(None)),
            free_models_result: Arc::new(Mutex::new(Ok(HashSet::new()))),
            catalog: Arc::new(Mutex::new(b"{}".to_vec())),
            on_open: Arc::new(Mutex::new(None)),
        }
    }

    /// Scripts the raw model catalog payload polls observe.
    pub(crate) fn set_catalog(&self, bytes: &[u8]) {
        *self.catalog.lock().expect("catalog lock") = bytes.to_vec();
    }

    /// Installs the in-flight hook of every following attempt.
    pub(crate) fn on_open(&self, hook: impl Fn(usize) + Send + 'static) {
        *self.on_open.lock().expect("hook lock") = Some(Box::new(hook));
    }

    /// Credential secrets in attempt order.
    pub(crate) fn attempt_secrets(&self) -> Vec<String> {
        self.attempts
            .lock()
            .expect("attempts lock")
            .iter()
            .map(|(_, secret, _)| secret.clone())
            .collect()
    }

    /// Session ids in attempt order.
    pub(crate) fn attempt_sessions(&self) -> Vec<String> {
        self.attempts
            .lock()
            .expect("attempts lock")
            .iter()
            .map(|(session, _, _)| session.clone())
            .collect()
    }

    /// Request bodies in attempt order.
    pub(crate) fn attempt_bodies(&self) -> Vec<Vec<u8>> {
        self.attempts
            .lock()
            .expect("attempts lock")
            .iter()
            .map(|(_, _, body)| body.clone())
            .collect()
    }

    /// Number of upstream attempts so far.
    pub(crate) fn attempt_count(&self) -> usize {
        self.attempts.lock().expect("attempts lock").len()
    }

    /// Scripts the monthly meter `/v1/usage` polls observe.
    pub(crate) fn set_usage_meter(&self, rate_limited: bool, percent: u8, resets_at_unix: u64) {
        *self.usage_meter.lock().expect("meter lock") =
            Some((rate_limited, percent, resets_at_unix));
    }

    /// Scripts the response `free_models` polls observe.
    pub(crate) fn set_free_models(&self, result: Result<HashSet<String>, UpstreamError>) {
        *self.free_models_result.lock().expect("free_models lock") = result;
    }

    /// Observation handle of the most recent exchange.
    pub(crate) fn last_exchange_state(&self) -> Arc<Mutex<ExchangeObservations>> {
        self.exchange_states
            .lock()
            .expect("states lock")
            .last()
            .cloned()
            .expect("at least one exchange opened")
    }
}

impl UpstreamClient for FakeUpstream {
    type Exchange = FakeExchange;

    async fn open_exchange(
        &self,
        request: UpstreamRequest,
        credential: &UpstreamCredential,
    ) -> Result<(UpstreamResponseHead, Self::Exchange), UpstreamError> {
        self.attempts.lock().expect("attempts lock").push((
            request.session_id().to_owned(),
            credential.expose().to_owned(),
            request.body().to_vec(),
        ));
        if let Some(hook) = self.on_open.lock().expect("hook lock").as_ref() {
            hook(self.attempt_count());
        }
        let script = self
            .scripts
            .lock()
            .expect("scripts lock")
            .pop_front()
            .unwrap_or(Script::OpenError(UpstreamError::Unreachable));
        match script {
            Script::OpenError(error) => Err(error),
            Script::Respond {
                status,
                content_type,
                chunks,
                terminal_error,
            } => {
                let mut headers = vec![];
                if let Some(content_type) = content_type {
                    headers.push(UpstreamHeader::new(
                        "content-type".to_owned(),
                        content_type.to_owned(),
                    ));
                }
                let state = Arc::new(Mutex::new(ExchangeObservations::default()));
                self.exchange_states
                    .lock()
                    .expect("states lock")
                    .push(Arc::clone(&state));
                let exchange = FakeExchange {
                    chunks: chunks.into(),
                    terminal_error,
                    stall: false,
                    state,
                };
                Ok((UpstreamResponseHead::new(status, headers), exchange))
            }
            Script::RespondWithHeaders {
                status,
                headers,
                chunks,
            } => {
                let headers: Vec<UpstreamHeader> = headers
                    .into_iter()
                    .map(|(name, value)| UpstreamHeader::new(name.to_owned(), value.to_owned()))
                    .collect();
                let state = Arc::new(Mutex::new(ExchangeObservations::default()));
                self.exchange_states
                    .lock()
                    .expect("states lock")
                    .push(Arc::clone(&state));
                let exchange = FakeExchange {
                    chunks: chunks.into(),
                    terminal_error: None,
                    stall: false,
                    state,
                };
                Ok((UpstreamResponseHead::new(status, headers), exchange))
            }
            Script::Stall => {
                let headers = vec![UpstreamHeader::new(
                    "content-type".to_owned(),
                    "text/event-stream".to_owned(),
                )];
                let state = Arc::new(Mutex::new(ExchangeObservations::default()));
                self.exchange_states
                    .lock()
                    .expect("states lock")
                    .push(Arc::clone(&state));
                let exchange = FakeExchange {
                    chunks: VecDeque::new(),
                    terminal_error: None,
                    stall: true,
                    state,
                };
                Ok((UpstreamResponseHead::new(200, headers), exchange))
            }
        }
    }

    async fn model_catalog(
        &self,
        _credential: &UpstreamCredential,
    ) -> Result<ocp_upstream_contract::ModelCatalog, UpstreamError> {
        Ok(ocp_upstream_contract::ModelCatalog::from_bytes(
            self.catalog.lock().expect("catalog lock").clone(),
        ))
    }

    async fn usage(
        &self,
        _credential: &UpstreamCredential,
    ) -> Result<UpstreamUsage, UpstreamError> {
        let meter = *self.usage_meter.lock().expect("meter lock");
        let monthly = meter.map(|(rate_limited, percent, resets)| {
            ocp_upstream_contract::UpstreamMeter::new(rate_limited, percent, resets)
        });
        Ok(UpstreamUsage::new(None, None, monthly))
    }

    async fn free_models(
        &self,
        _credential: &UpstreamCredential,
    ) -> Result<HashSet<String>, UpstreamError> {
        self.free_models_result
            .lock()
            .expect("free_models lock")
            .clone()
    }
}

/// Seeds storage with one enabled member, one active token, two upstream keys,
/// and optionally a private micro-USD cost quota.
pub(crate) async fn seed_storage(cost_quota: Option<u64>) -> Arc<InMemoryStorage> {
    let storage = Arc::new(InMemoryStorage::new());
    let user_id = UserId::new("user-1");
    let member = Member::new(
        user_id.clone(),
        "clerk-subject".to_owned(),
        "dev@example.com".to_owned(),
        "Dev".to_owned(),
        Role::Member,
        true,
        None,
    )
    .expect("valid member");
    storage.upsert_member(&member).await.expect("seed member");

    let plaintext = PlaintextToken::new(TEST_TOKEN).expect("token shape");
    let token = DownstreamToken::new(
        DownstreamKeyId::new("dk-1"),
        user_id.clone(),
        TokenName::new("default").expect("name"),
        hash_token(&plaintext),
        ocp_kernel_accounts::TokenStatus::Active,
        1,
        None,
    );
    storage.create_token(&token).await.expect("seed token");

    for (id, secret) in [("key-a", "oc_sk_aaa"), ("key-b", "oc_sk_bbb")] {
        let key = StoredUpstreamKey::new(
            KeyId::new(id),
            UpstreamKeySecret::new(secret.to_owned()),
            true,
            1,
        );
        storage.upsert_upstream_key(&key).await.expect("seed key");
    }

    if let Some(limit) = cost_quota {
        let mut dimensions = std::collections::BTreeMap::new();
        dimensions.insert(Dimension::CostTotal, QuotaBound::Finite(limit));
        storage
            .set_private_policy(&user_id, Some(QuotaPolicy::from_dimensions(dimensions)))
            .await
            .expect("seed policy");
    }
    storage
}

/// Deterministic clock pinned to `NOW_MS`.
pub(crate) fn fixed_clock() -> Arc<dyn Fn() -> u64 + Send + Sync> {
    Arc::new(|| NOW_MS)
}

/// Sequential id generator.
pub(crate) fn id_gen() -> Arc<dyn Fn() -> String + Send + Sync> {
    let counter = Arc::new(Mutex::new(0u64));
    Arc::new(move || {
        let mut guard = counter.lock().expect("counter lock");
        *guard += 1;
        format!("ur-{}", *guard)
    })
}

/// Test-support usage extension replicating the opencode-go wire extension
/// minimally, so edge integration tests can assert that extension-produced
/// cost fields flow through the metering plumbing into usage records. The
/// real logic lives in `crates/upstream/opencode-go` and is covered by its
/// own tests; edge tests prove plumbing, not provider semantics
/// (`docs/architecture/07-provider-plugging.md`).
pub(crate) struct TestUsageExtension;

impl ocp_pipeline_transforms::UsageExtension for TestUsageExtension {
    fn fill_tokens(
        &self,
        usage: &serde_json::Value,
        _native: &ocp_pipeline_core::ObservedTokens,
    ) -> ocp_pipeline_transforms::TokenFills {
        let oc_tokens = usage.get("opencode").and_then(|oc| oc.get("tokens"));
        let pick = |key: &str| {
            oc_tokens
                .and_then(|t| t.get(key))
                .and_then(serde_json::Value::as_u64)
        };
        let cache_write = pick("cache_write").or_else(|| {
            match (pick("cache_write_5m"), pick("cache_write_1h")) {
                (None, None) => None,
                (a, b) => Some(a.unwrap_or(0) + b.unwrap_or(0)),
            }
        });
        ocp_pipeline_transforms::TokenFills {
            input: pick("input"),
            output: pick("output"),
            reasoning: pick("reasoning"),
            cache_read: pick("cache_read"),
            cache_write,
        }
    }

    fn cost_fields(
        &self,
        usage: &serde_json::Value,
        _model: Option<&str>,
        _tokens: &ocp_pipeline_core::ObservedTokens,
    ) -> ocp_pipeline_transforms::CostFields {
        fn lexeme(v: &serde_json::Value) -> Option<&str> {
            match v {
                serde_json::Value::Number(n) => Some(n.as_str()),
                _ => None,
            }
        }
        let nonzero = |l: &str| l.bytes().any(|b| b != b'0' && b != b'.');
        let opencode = usage.get("opencode");
        let billing_source = opencode
            .and_then(|oc| oc.get("billing_source"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let oc_cost = opencode.and_then(|oc| oc.get("cost")).and_then(lexeme);
        let top_cost = usage.get("cost").and_then(lexeme);
        let list_cost = opencode.and_then(|oc| oc.get("list_cost")).and_then(lexeme);
        let mut cost = [oc_cost, top_cost]
            .into_iter()
            .flatten()
            .find(|c| nonzero(c));
        if cost.is_none() {
            let subscription = matches!(billing_source.as_deref(), Some("go") | Some("go-plus"));
            if subscription && let Some(list) = list_cost.filter(|l| nonzero(l)) {
                cost = Some(list);
            }
        }
        let cost = cost.or(oc_cost).or(top_cost).or(list_cost);
        ocp_pipeline_transforms::CostFields {
            cost_lexeme: cost.map(str::to_owned),
            billing_source,
            allowance_lexeme: opencode
                .and_then(|oc| oc.get("allowance"))
                .and_then(lexeme)
                .map(str::to_owned),
        }
    }
}

/// The injected extension handle every test forwarder wires.
pub(crate) fn test_usage_extension() -> Option<ocp_pipeline_transforms::SharedUsageExtension> {
    Some(Arc::new(TestUsageExtension))
}
