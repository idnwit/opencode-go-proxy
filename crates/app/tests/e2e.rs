//! End-to-end scenarios over the real full app composition.
//!
//! Every test boots both listeners on ephemeral loopback ports backed by the
//! in-process fake opencode-go upstream, with `OCP_DEV_AUTH_EMAIL` dev auth.
//! No real network is contacted: the only upstream is the loopback fake.

mod e2e {
    pub mod harness;
}

use e2e::harness::{DEV_EMAIL, Rig, eventually};
use ocp_mock_opencode_go::{Behavior, COST_MICRO_USD, INPUT_TOKENS, OUTPUT_TOKENS};

const VALID_KEY: &str = "oc_sk_validkey00000001";
const RATELIMIT_KEY: &str = "oc_sk_ratelimited000001";

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("reqwest client")
}

fn inference_body(stream: bool) -> String {
    format!(
        r#"{{"model":"muse-large","max_tokens":64,"stream":{stream},"messages":[{{"role":"user","content":"say hello"}}]}}"#
    )
}

async fn anthropic_stream(client: &reqwest::Client, edge: &str, token: &str) -> reqwest::Response {
    client
        .post(format!("{edge}/anthropic/v1/messages"))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(inference_body(true))
        .send()
        .await
        .expect("inference response")
}

/// Reads usage aggregates grouped by model from the composition storage.
async fn usage_rows(
    storage: &ocp_app::ProductionStorage,
) -> Vec<ocp_storage_contract::UsageAggregate> {
    use ocp_storage_contract::{UsageGroup, UsageQuery, UsageStore};
    let query =
        UsageQuery::new(None, 0, i64::MAX as u64, UsageGroup::Model).expect("valid usage query");
    storage
        .query_usage(&query)
        .await
        .expect("usage query succeeds")
}

#[tokio::test]
async fn console_alias_resolves_in_single_process_composition() {
    let rig = Rig::boot(&[VALID_KEY], vec![]).await;
    let client = client();
    let token = rig.provision_inference(&client).await;

    let created = client
        .post(format!("{}/admin/aliases", rig.console))
        .form(&[("alias", "dev-fast")])
        .send()
        .await
        .expect("create alias response");
    assert_eq!(created.status(), 303, "case=alias created");

    // The background meter/catalog poll makes muse-large a known model; the
    // console write-time catalog check accepts it once the sync-shaped
    // snapshot arrives.
    assert!(
        eventually(|| async {
            match client
                .get(format!(
                    "{}/admin/aliases/dev-fast/target-form?provider=opencode-go",
                    rig.console
                ))
                .send()
                .await
            {
                Ok(response) => response
                    .text()
                    .await
                    .map(|body| body.contains("muse-large"))
                    .unwrap_or(false),
                Err(_) => false,
            }
        })
        .await,
        "case=dev alias catalog visible"
    );
    let added = client
        .post(format!("{}/admin/aliases/dev-fast/targets", rig.console))
        .form(&[
            ("provider", "opencode-go"),
            ("model", "muse-large"),
            ("weight", "100"),
        ])
        .send()
        .await
        .expect("add target response");
    assert_eq!(added.status(), 303, "case=target added");

    let response = client
        .post(format!("{}/anthropic/v1/messages", rig.edge))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(
            r#"{"model":"dev-fast","max_tokens":64,"stream":true,"messages":[{"role":"user","content":"say hello"}]}"#,
        )
        .send()
        .await
        .expect("inference response");
    assert_eq!(response.status(), 200, "case=alias serves");
    let _ = response.text().await.expect("stream body");

    let bodies: Vec<String> = rig
        .fake
        .captures()
        .iter()
        .filter(|capture| capture.method == "POST")
        .map(|capture| String::from_utf8_lossy(&capture.body).into_owned())
        .collect();
    assert!(
        bodies
            .iter()
            .any(|body| body.contains(r#""model":"muse-large""#)),
        "case=upstream sees the target model"
    );
    assert!(
        bodies.iter().all(|body| !body.contains("dev-fast")),
        "case=alias never reaches upstream"
    );
}

#[tokio::test]
async fn strict_alias_only_catalog_and_inference_boundary() {
    let rig = Rig::boot(&[VALID_KEY], vec![]).await;
    let client = client();
    let token = rig.provision_inference(&client).await;

    let catalog_response = client
        .get(format!("{}/openai/v1/models", rig.edge))
        .header("authorization", format!("Bearer {token}"))
        .send()
        .await
        .expect("catalog response");
    assert_eq!(catalog_response.status(), 200, "case=catalog serves");
    let catalog: serde_json::Value = catalog_response.json().await.expect("catalog json");
    let entries = catalog["data"].as_array().expect("catalog data");
    let ids: Vec<_> = entries
        .iter()
        .filter_map(|entry| entry["id"].as_str())
        .collect();
    assert_eq!(
        ids,
        vec!["deepseek-v4", "muse-large"],
        "case=catalog is exactly the operator aliases"
    );
    assert!(
        entries.iter().all(|entry| entry["owned_by"] == "alias"),
        "case=every catalog entry is alias-owned"
    );

    let unauthenticated = client
        .get(format!("{}/openai/v1/models", rig.edge))
        .header("authorization", "Bearer ocp_unknowncatalogtoken0000001")
        .send()
        .await
        .expect("unauthenticated catalog response");
    assert_eq!(
        unauthenticated.status(),
        401,
        "case=catalog still validates downstream credentials"
    );

    for (model, case) in [
        ("opencode-go/muse-large", "provider-prefixed"),
        ("not-configured", "unknown-bare"),
    ] {
        let response = client
            .post(format!("{}/openai/v1/chat/completions", rig.edge))
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(format!(
                r#"{{"model":"{model}","stream":true,"messages":[]}}"#
            ))
            .send()
            .await
            .expect("non-alias inference response");
        assert_eq!(response.status(), 400, "case={case} rejects 400");
        let body: serde_json::Value = response.json().await.expect("error envelope");
        assert_eq!(
            body["error"]["type"], "ValidationError",
            "case={case} stable validation error"
        );
    }
    assert!(
        rig.fake
            .captures()
            .iter()
            .all(|capture| capture.path != "/openai/v1/chat/completions"),
        "case=non-alias never reaches upstream"
    );
}

#[tokio::test]
async fn single_process_console_exposes_only_wired_providers() {
    use ocp_storage_contract::KeyPoolStore;

    let rig = Rig::boot(&[VALID_KEY], vec![]).await;
    let client = client();

    let form = client
        .get(format!("{}/admin/pool/keys/new", rig.console))
        .send()
        .await
        .expect("provider form response");
    assert_eq!(form.status(), 200, "case=provider form renders");
    let body = form.text().await.expect("provider form body");
    assert!(
        body.contains(r#"value="opencode-go""#),
        "case=wired provider offered: {body}"
    );
    for unwired in ["deepseek", "local-openai"] {
        assert!(
            !body.contains(&format!(r#"value="{unwired}""#)),
            "case=unwired provider hidden {unwired}: {body}"
        );
    }

    let rejected = client
        .post(format!("{}/admin/pool/keys", rig.console))
        .form(&[
            ("key", "sk-deepseek-test-material"),
            ("provider", "deepseek"),
        ])
        .send()
        .await
        .expect("unwired provider add response");
    assert_eq!(rejected.status(), 422, "case=unwired provider rejected");
    let keys = rig.storage().list_upstream_keys().await.expect("list keys");
    assert!(
        keys.iter().all(|key| key.provider() != "deepseek"),
        "case=unwired provider key never enters storage"
    );
}

#[tokio::test]
async fn console_member_flow_provisions_and_manages_tokens() {
    let rig = Rig::boot(&[VALID_KEY], vec![]).await;
    let client = client();

    // No cookies, no Clerk: dev mode renders the dashboard directly.
    let dashboard = client
        .get(format!("{}/", rig.console))
        .send()
        .await
        .expect("dashboard response");
    assert_eq!(
        dashboard.status(),
        200,
        "case=dashboard renders for dev user"
    );
    let body = dashboard.text().await.expect("dashboard body");
    assert!(body.contains(DEV_EMAIL), "case=sidebar shows dev identity");

    let token = e2e::harness::create_token(&client, &rig.console).await;
    assert!(token.starts_with("ocp_"), "case=plaintext shape");
    assert_eq!(token.len(), 36, "case=plaintext length");

    let listing = client
        .get(format!("{}/tokens", rig.console))
        .send()
        .await
        .expect("tokens listing response");
    assert_eq!(listing.status(), 200, "case=tokens page renders");
    let body = listing.text().await.expect("tokens body");
    assert!(body.contains("e2e-token"), "case=listing shows token name");
    // The masked display derives from the token hash suffix, never plaintext.
    assert!(body.contains("ocp_…"), "case=listing shows masked form");
    assert!(!body.contains(&token), "case=plaintext never listed");
}

#[tokio::test]
async fn proxy_flow_roundtrip_streams_and_meters() {
    let rig = Rig::boot(&[VALID_KEY], vec![]).await;
    let client = client();
    let token = rig.provision_inference(&client).await;

    let response = anthropic_stream(&client, &rig.edge, &token).await;
    assert_eq!(response.status(), 200, "case=stream opens");
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    assert!(
        content_type.starts_with("text/event-stream"),
        "case=sse content type"
    );
    let body = response.text().await.expect("stream body");

    // Byte-shape correctness: the full Anthropic event sequence in order.
    let sequence = [
        "event: message_start",
        "event: content_block_start",
        "event: content_block_delta",
        "event: content_block_stop",
        "event: message_delta",
        "event: message_stop",
    ];
    let mut cursor = 0;
    for event in sequence {
        let position = body[cursor..].find(event).map(|p| p + cursor);
        assert!(position.is_some(), "case=event present: {event}");
        cursor = position.expect("checked above");
    }
    assert!(
        body.contains(r#""type":"text_delta","text":"hello""#),
        "case=hello delta byte shape"
    );

    // Metering: the usage record lands with request model, tokens, and the
    // normalized opencode cost extension.
    let storage = rig.storage().clone();
    let settled = eventually(|| {
        let storage = storage.clone();
        async move {
            usage_rows(&storage).await.iter().any(|row| {
                row.input_tokens() == INPUT_TOKENS
                    && row.output_tokens() == OUTPUT_TOKENS
                    && row.cost_micro_usd() == COST_MICRO_USD
            })
        }
    })
    .await;
    assert!(settled, "case=usage record with model tokens cost");
    let rows = usage_rows(rig.storage()).await;
    assert!(
        rows.iter().any(|row| row.group() == "muse-large"),
        "case=row grouped by request model"
    );
}

#[tokio::test]
async fn inference_query_string_passes_through_upstream() {
    let rig = Rig::boot(&[VALID_KEY], vec![]).await;
    let client = client();
    let token = rig.provision_inference(&client).await;

    let response = client
        .post(format!("{}/anthropic/v1/messages?beta=true", rig.edge))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(inference_body(true))
        .send()
        .await
        .expect("query inference response");
    assert_eq!(response.status(), 200, "case=query request opens");
    let _ = response.text().await;

    let captures = rig.fake.captures();
    assert!(
        captures
            .iter()
            .any(|capture| capture.path == "/anthropic/v1/messages?beta=true"),
        "case=query string reaches upstream unchanged: {captures:?}"
    );
}

#[tokio::test]
async fn quota_enforcement_rejects_with_dimension_naming_envelope() {
    let rig = Rig::boot(&[VALID_KEY], vec![]).await;
    let client = client();
    let token = rig.provision_inference(&client).await;

    // One successful request establishes month-to-date usage.
    let first = anthropic_stream(&client, &rig.edge, &token).await;
    assert_eq!(first.status(), 200, "case=first request allowed");
    let _ = first.text().await;
    let storage = rig.storage().clone();
    let settled = eventually(|| {
        let storage = storage.clone();
        async move { !usage_rows(&storage).await.is_empty() }
    })
    .await;
    assert!(settled, "case=usage settled before tightening quota");

    // The recorded cost now exceeds a one micro-USD budget.
    rig.set_quota(&client, "0.000001").await;
    let rejected = anthropic_stream(&client, &rig.edge, &token).await;
    assert_eq!(rejected.status(), 429, "case=quota exceeded rejects");
    let body: serde_json::Value = rejected.json().await.expect("error envelope");
    assert_eq!(body["type"], "error", "case=envelope shape");
    assert_eq!(
        body["error"]["type"], "QuotaExceededError",
        "case=stable error type"
    );
    let message = body["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.contains("cost.total"),
        "case=envelope names the exhausted dimension: {message}"
    );
}

#[tokio::test]
async fn failover_retries_next_key_transparently() {
    let rig = Rig::boot(
        &[RATELIMIT_KEY, VALID_KEY],
        vec![(RATELIMIT_KEY.to_owned(), Behavior::Always429)],
    )
    .await;
    let client = client();
    let token = rig.provision_inference(&client).await;

    let response = anthropic_stream(&client, &rig.edge, &token).await;
    assert_eq!(
        response.status(),
        200,
        "case=failover succeeds transparently"
    );
    let body = response.text().await.expect("stream body");
    assert!(body.contains("message_stop"), "case=full stream served");

    let captures = rig.fake.captures();
    let inference: Vec<_> = captures
        .iter()
        .filter(|c| c.path == "/anthropic/v1/messages")
        .collect();
    assert_eq!(inference.len(), 2, "case=both keys attempted");
    assert!(
        inference.iter().all(|c| c.method == "POST"),
        "case=inference method captured"
    );
    assert_eq!(
        inference[0].authorization.as_deref(),
        Some(format!("Bearer {RATELIMIT_KEY}").as_str()),
        "case=first attempt on the ratelimited key"
    );
    assert_eq!(
        inference[1].authorization.as_deref(),
        Some(format!("Bearer {VALID_KEY}").as_str()),
        "case=retry on the valid key"
    );
}

#[tokio::test]
async fn chat_completions_stream_injects_usage_and_meters_cost() {
    let rig = Rig::boot(&[VALID_KEY], vec![]).await;
    let client = client();
    let token = rig.provision_inference(&client).await;

    let response = client
        .post(format!("{}/openai/v1/chat/completions", rig.edge))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(
            r#"{"model":"deepseek-v4","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .send()
        .await
        .expect("chat completions response");
    assert_eq!(response.status(), 200, "case=chat stream opens");
    let body = response.text().await.expect("chat stream body");
    assert!(
        body.contains(r#""content":"hello""#),
        "case=hello delta present"
    );
    assert!(
        body.contains(r#""prompt_tokens":12"#),
        "case=downstream receives usage chunk"
    );
    assert!(body.contains("data: [DONE]"), "case=done terminator");

    // The ingress rewrite sanctioned edit injected include_usage upstream.
    let captures = rig.fake.captures();
    let upstream = captures
        .iter()
        .find(|c| c.path == "/openai/v1/chat/completions")
        .expect("upstream capture");
    let sent: serde_json::Value =
        serde_json::from_slice(&upstream.body).expect("upstream body json");
    assert_eq!(
        sent["stream_options"]["include_usage"].as_bool(),
        Some(true),
        "case=include_usage injected upstream"
    );

    let storage = rig.storage().clone();
    let settled = eventually(|| {
        let storage = storage.clone();
        async move {
            usage_rows(&storage)
                .await
                .iter()
                .any(|row| row.cost_micro_usd() == COST_MICRO_USD)
        }
    })
    .await;
    assert!(settled, "case=chat completion record carries cost");
}

/// Harness self-test: the per-key behavior table drives upstream statuses,
/// which the proxy then surfaces as failover-triggering server errors.
#[tokio::test]
async fn error_injection_table_drives_upstream_statuses() {
    use ocp_mock_opencode_go::MockUpstream;
    let broken_key = "oc_sk_brokenkey00000001";
    let fake = MockUpstream::spawn_on(
        "127.0.0.1:0",
        vec![
            (RATELIMIT_KEY.to_owned(), Behavior::Always429),
            (broken_key.to_owned(), Behavior::Always500),
        ],
    )
    .await;
    let client = client();
    for (key, want, case) in [
        (RATELIMIT_KEY, 429, "ratelimited key always 429"),
        (broken_key, 500, "broken key always 500"),
        (VALID_KEY, 200, "unknown key defaults valid"),
    ] {
        let response = client
            .post(format!("{}/anthropic/v1/messages", fake.url()))
            .header("authorization", format!("Bearer {key}"))
            .body(inference_body(false))
            .send()
            .await
            .expect("fake response");
        assert_eq!(response.status(), want, "case={case}");
    }
    // Non-streaming JSON variant carries usage for body metering.
    let response = client
        .post(format!("{}/anthropic/v1/messages", fake.url()))
        .header("authorization", format!("Bearer {VALID_KEY}"))
        .body(inference_body(false))
        .send()
        .await
        .expect("nonstream response");
    let body: serde_json::Value = response.json().await.expect("nonstream json");
    assert_eq!(body["type"], "message", "case=nonstream type marker");
    assert_eq!(
        body["usage"]["input_tokens"].as_u64(),
        Some(INPUT_TOKENS),
        "case=nonstream usage"
    );
    // Quota meter endpoints answer plausible payloads.
    let usage = client
        .get(format!("{}/v1/usage", fake.url()))
        .header("authorization", format!("Bearer {VALID_KEY}"))
        .send()
        .await
        .expect("usage meter response");
    assert_eq!(usage.status(), 200, "case=usage meter endpoint");
    let body: serde_json::Value = usage.json().await.expect("usage json");
    assert_eq!(
        body["usage"]["rolling"]["status"].as_str(),
        Some("ok"),
        "case=rolling meter shape"
    );
    let models = client
        .get(format!("{}/v1/models", fake.url()))
        .header("authorization", format!("Bearer {VALID_KEY}"))
        .send()
        .await
        .expect("models response");
    assert_eq!(models.status(), 200, "case=models endpoint");
}

#[tokio::test]
async fn admin_views_reflect_seeded_pool_and_traffic() {
    let rig = Rig::boot(&[VALID_KEY, "oc_sk_validkey00000002"], vec![]).await;
    let client = client();
    let token = rig.provision_inference(&client).await;

    let response = anthropic_stream(&client, &rig.edge, &token).await;
    assert_eq!(response.status(), 200, "case=traffic generated");
    let _ = response.text().await;

    let pool_page = client
        .get(format!("{}/admin/pool", rig.console))
        .send()
        .await
        .expect("pool page response");
    assert_eq!(pool_page.status(), 200, "case=pool page renders");
    let body = pool_page.text().await.expect("pool page body");
    assert!(body.contains("oc_sk_vali…0001"), "case=first boot key");
    assert!(body.contains("oc_sk_vali…0002"), "case=second boot key");
    assert!(body.contains("active"), "case=keys active");

    let storage = rig.storage().clone();
    let settled = eventually(|| {
        let storage = storage.clone();
        async move {
            usage_rows(&storage)
                .await
                .iter()
                .map(ocp_storage_contract::UsageAggregate::requests)
                .sum::<u64>()
                == 1
        }
    })
    .await;
    assert!(settled, "case=usage aggregates reflect the traffic");
}

#[tokio::test]
async fn console_pool_flow_adds_masks_and_disables_keys() {
    let new_key = "oc_sk_e2ekey000000000001";
    let rig = Rig::boot(&[VALID_KEY], vec![(new_key.to_owned(), Behavior::Valid)]).await;
    let client = client();
    // Provision the dev member and a downstream token for runtime-pool proof.
    let token = rig.provision_inference(&client).await;

    // Add a key through the console mutation.
    let added = client
        .post(format!("{}/admin/pool/keys", rig.console))
        .form(&[("key", new_key)])
        .send()
        .await
        .expect("add key response");
    assert_eq!(added.status(), 200, "case=console add key accepted");

    // The pool page renders the masked form and never the material.
    let page = client
        .get(format!("{}/admin/pool", rig.console))
        .send()
        .await
        .expect("pool page response");
    assert_eq!(page.status(), 200, "case=pool page renders");
    let body = page.text().await.expect("pool page body");
    assert!(body.contains("oc_sk_e2ek…0001"), "case=masked form renders");
    assert!(!body.contains(new_key), "case=key material never rendered");

    // Storage carries the boot key plus the added key.
    use ocp_storage_contract::KeyPoolStore;
    let keys = rig
        .storage()
        .list_upstream_keys()
        .await
        .expect("stored keys");
    assert_eq!(keys.len(), 2, "case=boot key plus added key");
    let added_key = keys
        .iter()
        .find(|key| key.id().as_str() != "boot-key-1")
        .expect("added key present");
    assert!(added_key.enabled(), "case=added key enters pool active");
    let added_id = added_key.id().as_str().to_owned();

    // Independent runtime oracle: disable the boot key through the console,
    // then a real inference request must reach upstream with the added key.
    let disabled_boot = client
        .post(format!(
            "{}/admin/pool/keys/boot-key-1/disable",
            rig.console
        ))
        .send()
        .await
        .expect("boot key disable response");
    assert_eq!(
        disabled_boot.status(),
        200,
        "case=boot key disable accepted"
    );
    let served = anthropic_stream(&client, &rig.edge, &token).await;
    assert_eq!(served.status(), 200, "case=runtime pool selects added key");
    let expected_auth = format!("Bearer {new_key}");
    assert!(
        rig.fake.captures().iter().any(|capture| capture
            .authorization
            .as_deref()
            .is_some_and(|value| value == expected_auth)),
        "case=added key material used by runtime pool"
    );

    // Disable the added key too: storage and the live runtime pool both see
    // the mutation, so the next request exhausts the pool.
    let disabled = client
        .post(format!(
            "{}/admin/pool/keys/{added_id}/disable",
            rig.console
        ))
        .send()
        .await
        .expect("disable response");
    assert_eq!(disabled.status(), 200, "case=console disable accepted");
    let exhausted = anthropic_stream(&client, &rig.edge, &token).await;
    assert_eq!(
        exhausted.status(),
        503,
        "case=disabled added key removed from runtime pool"
    );
    let body = exhausted.text().await.expect("error body");
    assert!(
        body.contains("PoolExhaustedError"),
        "case=pool exhausted envelope got={body}"
    );

    let keys = rig
        .storage()
        .list_upstream_keys()
        .await
        .expect("stored keys");
    let key = keys
        .iter()
        .find(|key| key.id().as_str() == added_id.as_str())
        .expect("key still listed");
    assert!(!key.enabled(), "case=storage reflects disable");
}
