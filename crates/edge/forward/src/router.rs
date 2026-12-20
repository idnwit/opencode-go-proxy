// roadmap: RM-A4
//! The provider router: core model-prefix dispatch of
//! `docs/specs/core/08-provider-routing.md`.
//!
//! The router is the one core owner of routing. Per request it reads the
//! body `model` field, splits the first `/`-separated segment, and when that
//! segment exactly matches a registered provider id, delegates to that
//! provider's forwarder with the model rewritten to the remainder — the
//! sanctioned routing body edit of spec routing rule 1. Bare names and
//! unknown prefixes delegate to the default provider with the body
//! byte-identical. Everything else — authentication, quota, key selection,
//! failover, metering — stays inside the per-provider forwarder, so each
//! provider partition is an independent pipe assembly.

use std::collections::HashMap;
use std::sync::Arc;

use ocp_edge_api::{InferenceExchange, InferenceHandler, InferenceRequest, ProxyError};

/// Provider-dispatching inference handler.
///
/// The handler type is homogeneous across providers: per-provider forwarders
/// differ in behavior, not in type, because the composition root unifies
/// provider clients behind one upstream enum. Registration order is
/// irrelevant; lookup is exact-match on the first model segment.
pub struct ProviderRouter<H>
where
    H: InferenceHandler,
{
    providers: HashMap<String, Arc<H>>,
    default_provider: String,
}

impl<H> ProviderRouter<H>
where
    H: InferenceHandler,
{
    /// Creates a router with the given default provider id. The default
    /// provider must be registered through [`Self::with_provider`] like any
    /// other; serving before registration fails closed inside the provider's
    /// own empty pool, never by misrouting.
    pub fn new(default_provider: impl Into<String>) -> Self {
        Self {
            providers: HashMap::new(),
            default_provider: default_provider.into(),
        }
    }

    /// Registers one provider id with its handler.
    pub fn with_provider(mut self, provider: impl Into<String>, handler: Arc<H>) -> Self {
        self.providers.insert(provider.into(), handler);
        self
    }

    /// Resolves the target handler and the model rewrite decision.
    ///
    /// Returns the handler plus the upstream model name when the prefix
    /// matched a registered provider; the rewrite itself happens once in
    /// [`rewrite_model_prefix`].
    fn resolve(&self, model: Option<&str>) -> Result<(&Arc<H>, Option<String>), ProxyError> {
        if let Some(model) = model
            && let Some((prefix, remainder)) = model.split_once('/')
            && let Some(handler) = self.providers.get(prefix)
        {
            if remainder.is_empty() {
                return Err(ProxyError::new(
                    ocp_edge_api::ErrorCode::ValidationError,
                    "provider-prefixed model must have a model id",
                ));
            }
            return Ok((handler, Some(remainder.to_owned())));
        }
        self.providers
            .get(&self.default_provider)
            .map(|handler| (handler, None))
            .ok_or_else(|| {
                ProxyError::new(
                    ocp_edge_api::ErrorCode::PoolExhaustedError,
                    "default provider is not registered",
                )
            })
    }
}

/// Extracts the body `model` field exactly like the forwarder's own model
/// extraction: a non-object or non-string `model` yields `None` and routing
/// falls back to the default provider.
fn extract_model(body: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    value
        .get("model")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
}

/// Rewrites the body `model` field to the stripped upstream name.
///
/// The edit is the declared routing transform of spec routing rule 1: bodies
/// carrying a registered provider prefix are non-identity by definition, so
/// JSON re-serialization is sanctioned here. Unrelated fields keep their
/// semantic content; key order is not preserved across the rewrite, which
/// the spec permits because the exchange is no longer byte-identical at the
/// model field anyway.
fn rewrite_model_prefix(body: &[u8], upstream_model: &str) -> Vec<u8> {
    let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(body) else {
        return body.to_vec();
    };
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "model".to_owned(),
            serde_json::Value::String(upstream_model.to_owned()),
        );
    }
    serde_json::to_vec(&value).unwrap_or_else(|_| body.to_vec())
}

/// Namespaces one provider's catalog entries into the merged downstream
/// catalog. Default-provider ids pass through bare unless they collide with
/// a registered provider prefix, in which case they namespace like any other
/// entry so every discovered id routes deterministically.
fn merge_catalog_entries<H>(
    bytes: &[u8],
    provider: &str,
    default_provider: &str,
    providers: &std::collections::HashMap<String, Arc<H>>,
) -> Result<Vec<(String, serde_json::Value)>, ProxyError> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| {
        ProxyError::new(ocp_edge_api::ErrorCode::ValidationError, "invalid catalog")
    })?;
    let mut out = Vec::new();
    for model in value["data"].as_array().into_iter().flatten() {
        let Some(model_id) = model["id"].as_str() else {
            continue;
        };
        let conflict = model_id
            .split_once('/')
            .is_some_and(|(prefix, _)| providers.contains_key(prefix));
        let routed = if provider == default_provider && !conflict {
            model_id.to_owned()
        } else {
            format!("{provider}/{model_id}")
        };
        let mut model = model.clone();
        model["id"] = routed.clone().into();
        out.push((routed, model));
    }
    Ok(out)
}

impl<H> InferenceHandler for ProviderRouter<H>
where
    H: InferenceHandler + Send + Sync,
    H::Exchange: Send,
{
    type Exchange = RoutedExchange<H::Exchange>;

    async fn catalog(&self, credential: &str) -> Result<Vec<u8>, ProxyError> {
        let mut providers: Vec<_> = self.providers.iter().collect();
        providers.sort_by_key(|(id, _)| *id);
        let mut models = std::collections::BTreeMap::new();
        for (id, handler) in providers {
            let bytes = handler.catalog(credential).await?;
            for (routed, model) in
                merge_catalog_entries::<H>(&bytes, id, &self.default_provider, &self.providers)?
            {
                models.insert(routed, model);
            }
        }
        serde_json::to_vec(
            &serde_json::json!({"object":"list", "data":models.into_values().collect::<Vec<_>>()}),
        )
        .map_err(|_| ProxyError::new(ocp_edge_api::ErrorCode::ValidationError, "invalid catalog"))
    }

    async fn open(&self, request: InferenceRequest) -> Result<Self::Exchange, ProxyError> {
        let model = extract_model(request.body());
        let (handler, stripped) = self.resolve(model.as_deref())?;
        let request = match stripped {
            Some(upstream_model) => {
                let request = request.map_body(|body| rewrite_model_prefix(body, &upstream_model));
                match model {
                    Some(model) => request.with_routed_model(model),
                    None => request,
                }
            }
            None => request,
        };
        let exchange = handler.open(request).await?;
        Ok(RoutedExchange { inner: exchange })
    }
}

/// The routed exchange: a newtype only because the router must name one
/// exchange type across providers.
pub struct RoutedExchange<E> {
    inner: E,
}

impl<E> InferenceExchange for RoutedExchange<E>
where
    E: InferenceExchange + Send,
{
    fn head(&self) -> &ocp_edge_api::InferenceResponseHead {
        self.inner.head()
    }

    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, ProxyError> {
        self.inner.next_chunk().await
    }

    async fn cancel(self) -> Result<(), ProxyError> {
        self.inner.cancel().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_split_requires_nonempty_remainder() {
        // "deepseek/" alone is not a routed name — no upstream model.
        let model = "deepseek/";
        let (prefix, remainder) = model.split_once('/').expect("split");
        assert_eq!(prefix, "deepseek");
        assert!(remainder.is_empty());
    }

    #[test]
    fn rewrite_edits_only_the_model_field() {
        let body = br#"{"model":"deepseek/deepseek-flash","messages":[],"stream":true}"#;
        let rewritten = rewrite_model_prefix(body, "deepseek-flash");
        let value: serde_json::Value = serde_json::from_slice(&rewritten).expect("json");
        assert_eq!(
            value.get("model").and_then(serde_json::Value::as_str),
            Some("deepseek-flash")
        );
        assert!(
            value
                .get("stream")
                .and_then(serde_json::Value::as_bool)
                .unwrap()
        );
        assert_eq!(
            value
                .get("messages")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len),
            Some(0)
        );
    }

    #[test]
    fn rewrite_of_malformed_body_passes_bytes_through() {
        let body = b"not json";
        assert_eq!(rewrite_model_prefix(body, "x"), body);
    }
    struct Handler(&'static str);
    struct Exchange {
        head: ocp_edge_api::InferenceResponseHead,
        body: Option<Vec<u8>>,
    }

    impl InferenceExchange for Exchange {
        fn head(&self) -> &ocp_edge_api::InferenceResponseHead {
            &self.head
        }
        async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, ProxyError> {
            Ok(self.body.take())
        }
        async fn cancel(self) -> Result<(), ProxyError> {
            Ok(())
        }
    }

    impl InferenceHandler for Handler {
        type Exchange = Exchange;
        async fn open(&self, request: InferenceRequest) -> Result<Exchange, ProxyError> {
            let body = serde_json::to_vec(&serde_json::json!({"handler":self.0, "body":String::from_utf8_lossy(request.body()), "quota_model":request.routed_model()})).unwrap();
            Ok(Exchange {
                head: ocp_edge_api::InferenceResponseHead::new(200, vec![]),
                body: Some(body),
            })
        }
        async fn catalog(&self, _: &str) -> Result<Vec<u8>, ProxyError> {
            Ok(br#"{"data":[{"id":"shared","object":"model"}]}"#.to_vec())
        }
    }

    fn router() -> ProviderRouter<Handler> {
        ProviderRouter::new("default")
            .with_provider("default", Arc::new(Handler("default")))
            .with_provider("cloud", Arc::new(Handler("cloud")))
    }

    #[tokio::test]
    async fn dispatch_strips_only_registered_prefix_and_preserves_quota_identity() {
        for (body, expected_handler, expected_quota) in [
            (
                r#"{ "model": "cloud/org/model", "stream":true }"#,
                "cloud",
                Some("cloud/org/model"),
            ),
            (
                r#"{ "model": "other/model", "stream":true }"#,
                "default",
                None,
            ),
        ] {
            let request = InferenceRequest::new(
                ocp_pipeline_core::ProtocolFamily::OpenAiChatCompletions,
                "/openai/v1/chat/completions".into(),
                vec![],
                body.as_bytes().to_vec(),
                ocp_edge_api::DownstreamCredential::new("test".into()),
                None,
            )
            .unwrap();
            let mut exchange = router().open(request).await.unwrap();
            let result: serde_json::Value =
                serde_json::from_slice(&exchange.next_chunk().await.unwrap().unwrap()).unwrap();
            assert_eq!(result["handler"], expected_handler);
            assert_eq!(result["quota_model"].as_str(), expected_quota);
            if expected_quota.is_none() {
                assert_eq!(result["body"], body);
            } else {
                let upstream: serde_json::Value =
                    serde_json::from_str(result["body"].as_str().unwrap()).unwrap();
                assert_eq!(upstream["model"], "org/model");
            }
        }
    }

    #[tokio::test]
    async fn catalog_merges_namespaces_and_missing_default_fails_closed() {
        let bytes = router().catalog("test").await.unwrap();
        let catalog: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let ids: Vec<_> = catalog["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|model| model["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["cloud/shared", "shared"]);
        let router = ProviderRouter::<Handler>::new("missing")
            .with_provider("cloud", Arc::new(Handler("cloud")));
        assert!(router.resolve(Some("bare")).is_err());
        assert!(router.resolve(Some("cloud/")).is_err());
    }
}
