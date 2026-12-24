// roadmap: RM-A4
//! The provider router: strict alias admission of
//! `docs/specs/core/10-model-aliases.md` and provider-target dispatch of
//! `docs/specs/core/08-provider-routing.md`.
//!
//! The router is the one core owner of routing. Per request it reads the
//! body `model` field and admits only an exact alias id. The alias's
//! available, positive-weight targets are filtered and one is selected by
//! weighted rendezvous keyed by the session affinity, then the body model is
//! rewritten to that target's upstream model id and the request enters that
//! target's provider partition. Unaliased upstream ids, provider-prefixed strings,
//! unknown names, and missing models reject `ValidationError` before any
//! provider partition or upstream contact. Everything else — authentication,
//! quota, key selection, failover, metering — stays inside the per-provider
//! forwarder, so each provider partition is an independent pipe assembly.

use std::collections::HashMap;
use std::sync::Arc;

mod rewrite;
mod stop;

use crate::aliases::{SharedAliases, affinity_key, select_target};
use crate::upstream_req::extract_model;
use ocp_edge_api::{
    ErrorCode, InferenceExchange, InferenceHandler, InferenceRequest, InferenceResponseHead,
    ProxyError,
};
use ocp_storage_contract::AliasTarget;
use rewrite::rewrite_model;
use stop::StopStage;

/// Provider-dispatching inference handler.
///
/// The handler type is homogeneous across providers: per-provider forwarders
/// differ in behavior, not in type, because the composition root unifies
/// provider clients behind one upstream enum. Provider lookup is exact-match
/// on the selected alias target, never on client-controlled prefix syntax.
pub struct ProviderRouter<H>
where
    H: InferenceHandler,
{
    providers: HashMap<String, Arc<H>>,
    aliases: SharedAliases,
}

/// One resolved route: the target handler plus its upstream model rewrite.
struct Resolved<'a, H> {
    handler: &'a Arc<H>,
    /// Replacement body `model` value.
    upstream_model: String,
    /// Whether the target's upstream route applies stop sequences itself.
    native_stop: bool,
}

impl<H> Default for ProviderRouter<H>
where
    H: InferenceHandler,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<H> ProviderRouter<H>
where
    H: InferenceHandler,
{
    /// Creates an empty strict alias router. Providers are registered through
    /// [`Self::with_provider`]; serving before registration fails closed.
    pub fn new() -> Self {
        Self {
            providers: HashMap::new(),
            aliases: SharedAliases::new(),
        }
    }

    /// Registers one provider id with its handler.
    pub fn with_provider(mut self, provider: impl Into<String>, handler: Arc<H>) -> Self {
        self.providers.insert(provider.into(), handler);
        self
    }

    /// Shares one alias table with the pool-sync loop that replaces it.
    pub fn with_aliases(mut self, aliases: SharedAliases) -> Self {
        self.aliases = aliases;
        self
    }

    /// Whether one alias target can currently serve: its provider is
    /// registered and that partition reports the model available.
    fn target_available(&self, target: &AliasTarget) -> bool {
        self.providers
            .get(target.provider())
            .is_some_and(|handler| handler.model_available(target.model()))
    }

    /// Resolves the target handler and upstream model rewrite.
    ///
    /// Strict alias-only admission (`docs/specs/core/10-model-aliases.md`
    /// resolution rules 1-2): every non-alias rejects `ValidationError` before
    /// downstream credential validation or provider contact.
    fn resolve<'a>(
        &'a self,
        model: Option<&str>,
        affinity: &str,
    ) -> Result<Resolved<'a, H>, ProxyError> {
        let reject = || {
            ProxyError::new(
                ErrorCode::ValidationError,
                "model must be a configured alias",
            )
        };
        let Some(model) = model else {
            return Err(reject());
        };
        // A registered provider id is never an alias: legacy rows with such
        // ids are ignored, so strict admission rejects the id like every
        // other non-alias.
        if self.providers.contains_key(model) {
            return Err(reject());
        }
        let Some(alias) = self.aliases.get(model) else {
            return Err(reject());
        };
        let target = select_target(alias.targets(), affinity, |target| {
            self.target_available(target)
        })
        .ok_or_else(|| {
            ProxyError::new(
                ErrorCode::PoolExhaustedError,
                "no available target for model alias",
            )
        })?;
        let handler = self.providers.get(target.provider()).ok_or_else(|| {
            ProxyError::new(
                ErrorCode::PoolExhaustedError,
                "alias target provider is not registered",
            )
        })?;
        Ok(Resolved {
            handler,
            upstream_model: target.model().to_owned(),
            native_stop: target.native_stop(),
        })
    }
}

impl<H> InferenceHandler for ProviderRouter<H>
where
    H: InferenceHandler + Send + Sync,
    H::Exchange: Send,
{
    type Exchange = RoutedExchange<H::Exchange>;

    async fn catalog(&self, credential: &str) -> Result<Vec<u8>, ProxyError> {
        self.validate_catalog_access(credential).await?;
        // `docs/specs/core/10-model-aliases.md` catalog rules 1-3: discovery is
        // exactly the installed alias table in deterministic id order. Provider
        // snapshots remain internal availability data and never merge into the
        // downstream list. `definitions` iterates its BTreeMap in sorted order.
        let mut data = Vec::new();
        for alias in self.aliases.definitions() {
            if self.providers.contains_key(alias.id()) {
                tracing::warn!(
                    alias = alias.id(),
                    "alias id equals a registered provider id; not resolving or listing it"
                );
                continue;
            }
            data.push(serde_json::json!({
                "id": alias.id(),
                "object": "model",
                "owned_by": "alias",
            }));
        }
        serde_json::to_vec(&serde_json::json!({"object":"list", "data":data}))
            .map_err(|_| ProxyError::new(ErrorCode::ValidationError, "invalid catalog"))
    }

    async fn validate_catalog_access(&self, credential: &str) -> Result<(), ProxyError> {
        let mut providers: Vec<_> = self.providers.iter().collect();
        providers.sort_by_key(|(id, _)| *id);
        let Some((_, handler)) = providers.first() else {
            return Err(ProxyError::new(
                ErrorCode::PoolExhaustedError,
                "no provider is registered",
            ));
        };
        handler.validate_catalog_access(credential).await
    }

    async fn open(&self, request: InferenceRequest) -> Result<Self::Exchange, ProxyError> {
        let model = extract_model(request.body());
        // Affinity never leaves memory: session id when supplied, else a
        // digest of the downstream credential.
        let affinity = affinity_key(request.session_id(), request.credential().expose());
        // Ordering is deliberate: alias availability filters read-only
        // provider runtime state before the downstream credential is
        // authenticated. Nothing contacts upstream here, and the selected
        // handler still performs authentication and quota before key
        // selection.
        let Resolved {
            handler,
            upstream_model,
            native_stop,
        } = self.resolve(model.as_deref(), &affinity)?;
        let mut upstream_body = rewrite_model(request.body(), &upstream_model)?;
        let stops = if native_stop {
            None
        } else {
            stop::take_stop_sequences(request.protocol(), &mut upstream_body)
        };
        let request = request.map_body(|_| upstream_body);
        let exchange = handler.open(request).await?;
        let stop = stops.and_then(|stops| StopStage::for_response(exchange.head(), stops));
        Ok(RoutedExchange {
            inner: exchange,
            stop,
        })
    }
}

/// The routed exchange: names one exchange type across providers and applies
/// stop-sequence emulation when the selected target needs it.
pub struct RoutedExchange<E> {
    inner: E,
    stop: Option<StopStage>,
}

impl<E> InferenceExchange for RoutedExchange<E>
where
    E: InferenceExchange + Send,
{
    fn head(&self) -> &InferenceResponseHead {
        self.inner.head()
    }

    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, ProxyError> {
        let Some(stage) = self.stop.as_mut() else {
            return self.inner.next_chunk().await;
        };
        // Withheld text yields no bytes, so keep pulling: an empty chunk would
        // be noise, and upstream must reach its end for usage to be metered.
        while let Some(chunk) = self.inner.next_chunk().await? {
            let out = stage.accept(&chunk)?;
            if !out.is_empty() {
                return Ok(Some(out));
            }
        }
        let rest = stage.finish();
        Ok((!rest.is_empty()).then_some(rest))
    }

    async fn cancel(self) -> Result<(), ProxyError> {
        self.inner.cancel().await
    }
}

#[cfg(test)]
mod tests;
