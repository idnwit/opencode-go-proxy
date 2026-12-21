//! Provider-router unit tests.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use ocp_edge_api::DownstreamCredential;
use ocp_internal_api::{AliasTargetWire, AliasWire};
use ocp_pipeline_core::ProtocolFamily;
use serde_json::Value;

#[test]
fn rewrite_accepts_slash_bearing_upstream_targets() {
    let body = br#"{"model":"friendly","stream":true}"#;
    let rewritten = rewrite_model(body, "meta-models/Muse-Glimmer").expect("rewrite");
    let value: Value = serde_json::from_slice(&rewritten).expect("json");
    assert_eq!(
        value.get("model").and_then(Value::as_str),
        Some("meta-models/Muse-Glimmer"),
        "case=target tuple needs no escaping because clients never write provider prefixes"
    );
}

#[test]
fn rewrite_preserves_every_unrelated_byte() {
    let body = br#"{"stream":true, "model" : "friendly","messages":[{"model":"nested","n":1e0}],"z":null}"#;
    let rewritten = rewrite_model(body, "deepseek-flash").expect("rewrite");
    let expected = br#"{"stream":true, "model" : "deepseek-flash","messages":[{"model":"nested","n":1e0}],"z":null}"#;
    assert_eq!(
        rewritten, expected,
        "case=whitespace key order nested text and numeric lexemes are unchanged"
    );
}

#[test]
fn rewrite_handles_escaped_keys_and_duplicate_model_keys() {
    let body = br#"{ "\u006dodel" : "friendly","model":"friendly","x":1 }"#;
    let rewritten = rewrite_model(body, "target").expect("rewrite");
    let expected = br#"{ "\u006dodel" : "target","model":"target","x":1 }"#;
    assert_eq!(
        rewritten, expected,
        "case=escaped and duplicate keys cannot leak the alias"
    );
}

#[test]
fn rewrite_stays_aligned_when_an_overwritten_duplicate_is_not_a_string() {
    let body = br#"{"model":{"ignored":true},"model":"friendly","x":1}"#;
    let rewritten = rewrite_model(body, "target").expect("rewrite");
    let expected = br#"{"model":{"ignored":true},"model":"target","x":1}"#;
    assert_eq!(
        rewritten, expected,
        "case=nonstring overwritten duplicate never shifts object depth"
    );
}

#[test]
fn rewrite_escapes_the_upstream_target_string() {
    let body = br#"{"model":"friendly"}"#;
    let rewritten = rewrite_model(body, "target\"quoted").expect("rewrite");
    let value: Value = serde_json::from_slice(&rewritten).expect("json");
    assert_eq!(value["model"], "target\"quoted");
}

#[test]
fn rewrite_of_malformed_body_fails_closed() {
    let error = rewrite_model(b"not json", "x").expect_err("malformed rewrite");
    assert_eq!(error.code(), ErrorCode::ValidationError);
}

struct Handler {
    name: &'static str,
    available: bool,
    opens: Arc<AtomicUsize>,
}

impl Handler {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            available: true,
            opens: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn unavailable(name: &'static str) -> Self {
        Self {
            name,
            available: false,
            opens: Arc::new(AtomicUsize::new(0)),
        }
    }
}

struct Exchange {
    head: InferenceResponseHead,
    body: Option<Vec<u8>>,
}

impl InferenceExchange for Exchange {
    fn head(&self) -> &InferenceResponseHead {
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
        self.opens.fetch_add(1, Ordering::SeqCst);
        let body = serde_json::to_vec(&serde_json::json!({"handler":self.name, "body":String::from_utf8_lossy(request.body())})).unwrap();
        Ok(Exchange {
            head: InferenceResponseHead::new(200, vec![]),
            body: Some(body),
        })
    }
    async fn validate_catalog_access(&self, _: &str) -> Result<(), ProxyError> {
        Ok(())
    }
    fn model_available(&self, _: &str) -> bool {
        self.available
    }
}

fn router() -> ProviderRouter<Handler> {
    ProviderRouter::new()
        .with_provider("default", Arc::new(Handler::new("default")))
        .with_provider("cloud", Arc::new(Handler::new("cloud")))
}

fn request(body: &str, session: Option<&str>) -> InferenceRequest {
    InferenceRequest::new(
        ProtocolFamily::OpenAiChatCompletions,
        "/openai/v1/chat/completions".into(),
        vec![],
        body.as_bytes().to_vec(),
        DownstreamCredential::new("test".into()),
        session.map(str::to_owned),
    )
    .unwrap()
}

fn install_aliases(router: &ProviderRouter<Handler>, aliases: &[AliasWire]) {
    router.aliases.replace_all(aliases);
}

#[tokio::test]
async fn non_alias_models_reject_before_provider_partition() {
    let default = Arc::new(Handler::new("default"));
    let cloud = Arc::new(Handler::new("cloud"));
    let default_opens = Arc::clone(&default.opens);
    let cloud_opens = Arc::clone(&cloud.opens);
    let router = ProviderRouter::new()
        .with_provider("default", default)
        .with_provider("cloud", cloud);

    for (body, case) in [
        (
            r#"{ "model": "cloud/org/model", "stream":true }"#,
            "provider-prefixed",
        ),
        (
            r#"{ "model": "other/model", "stream":true }"#,
            "unknown-prefixed",
        ),
        (
            r#"{ "model": "bare-model", "stream":true }"#,
            "bare-upstream-id",
        ),
        (r#"{ "model": 3, "stream":true }"#, "non-string-model"),
        (r#"{ "stream":true }"#, "missing-model"),
        (r#"not json"#, "malformed-body"),
    ] {
        let error = router
            .open(request(body, None))
            .await
            .err()
            .expect("non-alias must reject");
        assert_eq!(error.code(), ErrorCode::ValidationError, "case={case}");
    }
    assert_eq!(
        default_opens.load(Ordering::SeqCst),
        0,
        "case=default untouched"
    );
    assert_eq!(
        cloud_opens.load(Ordering::SeqCst),
        0,
        "case=cloud untouched"
    );
}

#[tokio::test]
async fn alias_rewrites_to_one_provider_partition() {
    let cloud = Arc::new(Handler::new("cloud"));
    let default = Arc::new(Handler::new("default"));
    let cloud_opens = Arc::clone(&cloud.opens);
    let default_opens = Arc::clone(&default.opens);
    let router = ProviderRouter::new()
        .with_provider("default", default)
        .with_provider("cloud", cloud);
    install_aliases(
        &router,
        &[AliasWire::new(
            "fast",
            vec![
                AliasTargetWire::new("cloud", "cloud-model", 100),
                AliasTargetWire::new("default", "default-model", 1),
            ],
        )],
    );
    for session in ["s1", "s2", "s3"] {
        let mut exchange = router
            .open(request(r#"{"model":"fast","stream":true}"#, Some(session)))
            .await
            .unwrap();
        let result: Value =
            serde_json::from_slice(&exchange.next_chunk().await.unwrap().unwrap()).unwrap();
        // Exactly one provider served the request.
        assert_eq!(result["handler"], "cloud", "case=session {session}");
        let upstream: Value = serde_json::from_str(result["body"].as_str().unwrap()).unwrap();
        assert_eq!(upstream["model"], "cloud-model", "case=upstream model");
    }
    assert_eq!(
        cloud_opens.load(Ordering::SeqCst),
        3,
        "case=one open per request"
    );
    assert_eq!(
        default_opens.load(Ordering::SeqCst),
        0,
        "case=no fan-out across providers"
    );
}

#[tokio::test]
async fn alias_target_unavailable_falls_to_next_target_or_pool_exhausted() {
    let available = Handler::new("available");
    let unavailable = Handler::unavailable("unavailable");
    let unavailable_opens = Arc::clone(&unavailable.opens);
    let router = ProviderRouter::new()
        .with_provider("default", Arc::new(available))
        .with_provider("cloud", Arc::new(unavailable));
    install_aliases(
        &router,
        &[AliasWire::new(
            "fast",
            vec![
                AliasTargetWire::new("cloud", "gone", 100),
                AliasTargetWire::new("default", "here", 1),
            ],
        )],
    );
    let mut exchange = router
        .open(request(r#"{"model":"fast"}"#, Some("s")))
        .await
        .unwrap();
    let result: Value =
        serde_json::from_slice(&exchange.next_chunk().await.unwrap().unwrap()).unwrap();
    assert_eq!(result["handler"], "available", "case=unavailable filtered");
    assert_eq!(
        unavailable_opens.load(Ordering::SeqCst),
        0,
        "case: unavailable target never opened"
    );

    // All targets unavailable: pool exhausted before any upstream call.
    let router =
        ProviderRouter::new().with_provider("cloud", Arc::new(Handler::unavailable("cloud")));
    install_aliases(
        &router,
        &[AliasWire::new(
            "fast",
            vec![AliasTargetWire::new("cloud", "gone", 100)],
        )],
    );
    let error = router
        .open(request(r#"{"model":"fast"}"#, Some("s")))
        .await
        .err()
        .expect("must reject");
    assert_eq!(error.code(), ErrorCode::PoolExhaustedError);
}

#[tokio::test]
async fn provider_id_alias_is_ignored_and_unlisted() {
    let default = Arc::new(Handler::new("default"));
    let cloud = Arc::new(Handler::new("cloud"));
    let default_opens = Arc::clone(&default.opens);
    let cloud_opens = Arc::clone(&cloud.opens);
    let router = ProviderRouter::new()
        .with_provider("default", default)
        .with_provider("cloud", cloud);
    install_aliases(
        &router,
        &[AliasWire::new(
            "cloud",
            vec![AliasTargetWire::new("default", "shadowed", 100)],
        )],
    );
    let error = router
        .open(request(r#"{"model":"cloud","stream":true}"#, None))
        .await
        .err()
        .expect("provider-id alias is ignored, so the id is a non-alias");
    assert_eq!(error.code(), ErrorCode::ValidationError);
    assert_eq!(
        default_opens.load(Ordering::SeqCst),
        0,
        "case=default untouched"
    );
    assert_eq!(
        cloud_opens.load(Ordering::SeqCst),
        0,
        "case=cloud untouched"
    );

    let catalog = router.catalog("test").await.unwrap();
    let catalog: Value = serde_json::from_slice(&catalog).unwrap();
    assert_eq!(
        catalog["data"].as_array().unwrap().len(),
        0,
        "case=legacy provider-id alias not advertised"
    );
}

#[tokio::test]
async fn catalog_lists_only_aliases_in_deterministic_order() {
    let router = router();
    install_aliases(
        &router,
        &[
            AliasWire::new("zeta", vec![AliasTargetWire::new("cloud", "shared", 1)]),
            AliasWire::new("fast", vec![AliasTargetWire::new("cloud", "shared", 1)]),
        ],
    );
    let bytes = router.catalog("test").await.unwrap();
    let catalog: Value = serde_json::from_slice(&bytes).unwrap();
    let entries = catalog["data"].as_array().unwrap();
    let ids: Vec<_> = entries
        .iter()
        .map(|model| model["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["fast", "zeta"], "case=only aliases sorted");
    assert!(
        entries.iter().all(|model| model["owned_by"] == "alias"),
        "case=every entry is alias-owned"
    );
    assert!(
        entries.iter().all(|model| model["object"] == "model"),
        "case=every entry uses the OpenAI model object type"
    );
    assert!(
        entries.iter().all(|model| {
            let mut keys: Vec<_> = model
                .as_object()
                .expect("model object")
                .keys()
                .map(String::as_str)
                .collect();
            keys.sort_unstable();
            keys == ["id", "object", "owned_by"]
        }),
        "case=alias entries expose no pricing or target mapping"
    );
}
#[tokio::test]
async fn unavailable_alias_still_lists_but_inference_fails_closed() {
    let router =
        ProviderRouter::new().with_provider("cloud", Arc::new(Handler::unavailable("cloud")));
    install_aliases(
        &router,
        &[AliasWire::new(
            "fast",
            vec![AliasTargetWire::new("cloud", "shared", 1)],
        )],
    );
    let bytes = router.catalog("test").await.unwrap();
    let catalog: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        catalog["data"].as_array().unwrap()[0]["id"],
        "fast",
        "case=operator-supported alias remains discoverable"
    );
    let error = router
        .open(request(r#"{"model":"fast","stream":true}"#, None))
        .await
        .err()
        .expect("unavailable target rejects inference");
    assert_eq!(error.code(), ErrorCode::PoolExhaustedError);
}
