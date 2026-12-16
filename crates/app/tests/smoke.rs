//! Full-composition smoke test over loopback HTTP.
//!
//! Deep inference, console, and admin behavior is covered downstream; this
//! test proves only that the composition root wires every boundary together.

use axum::Router;
use axum::routing::{get, post};
use ocp_app::{
    AppConfig, ENV_ADMIN_KEYS, ENV_BOOTSTRAP_ADMIN_EMAILS, ENV_CLERK_BACKEND_API,
    ENV_CLERK_FRONTEND_API, ENV_CLERK_SECRET_KEY, ENV_CLERK_SIGN_IN_URL, ENV_CONSOLE_BIND,
    ENV_EDGE_BIND, ENV_PUBLIC_BASE_URL, ENV_UPSTREAM_BASE_URL, ENV_UPSTREAM_KEYS, build,
};

const ADMIN_KEY: &str = "admin-static-secret";

async fn jwks() -> impl axum::response::IntoResponse {
    (
        [("content-type", "application/json")],
        r#"{"keys":[{"kid":"test-key","n":"test-modulus","e":"AQAB"}]}"#,
    )
}

async fn upstream_inference() -> impl axum::response::IntoResponse {
    (
        [("content-type", "text/event-stream")],
        "data: {\"type\":\"done\"}\n\n",
    )
}

async fn spawn_server(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        axum::serve(listener, router).await.expect("test server");
    });
    format!("http://{addr}")
}

fn config_pairs(fake_base: &str) -> Vec<(String, String)> {
    [
        (ENV_EDGE_BIND, "127.0.0.1:0"),
        (ENV_CONSOLE_BIND, "127.0.0.1:0"),
        (ENV_PUBLIC_BASE_URL, "http://127.0.0.1:8081"),
        (ENV_UPSTREAM_BASE_URL, fake_base),
        (ENV_UPSTREAM_KEYS, "oc_sk_testABC123456789"),
        (ENV_ADMIN_KEYS, ADMIN_KEY),
        (ENV_CLERK_FRONTEND_API, fake_base),
        (ENV_CLERK_BACKEND_API, fake_base),
        (ENV_CLERK_SECRET_KEY, "sk_test_secret"),
        (ENV_BOOTSTRAP_ADMIN_EMAILS, "admin@example.com"),
        (ENV_CLERK_SIGN_IN_URL, "https://clerk.example.test/sign-in"),
    ]
    .iter()
    .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
    .collect()
}

#[tokio::test]
async fn full_app_enforces_boundary_authentication() {
    let fake = Router::new()
        .route("/.well-known/jwks.json", get(jwks))
        .route("/openai/v1/chat/completions", post(upstream_inference));
    let fake_url = spawn_server(fake).await;
    let pairs = config_pairs(&fake_url);
    let config = AppConfig::from_pairs(
        pairs
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    )
    .expect("valid smoke config");
    let services = build(&config).await.expect("composition builds");
    let edge_url = spawn_server(services.edge().router()).await;
    let console_url = spawn_server(services.console_router()).await;
    let client = reqwest::Client::new();

    let inference = client
        .post(format!("{edge_url}/openai/v1/chat/completions"))
        .body(r#"{"model":"gpt-test","stream":true}"#)
        .send()
        .await
        .expect("inference response");
    assert_eq!(inference.status(), 401, "case=inference missing bearer");
    let body: serde_json::Value = inference.json().await.expect("inference envelope");
    assert_eq!(body["error"]["type"], "UnauthenticatedError");

    let sign_in = client
        .get(format!("{console_url}/sign-in"))
        .send()
        .await
        .expect("sign-in response");
    assert_eq!(sign_in.status(), 200, "case=sign-in renders");
    let body = sign_in.text().await.expect("sign-in body");
    assert!(body.contains("Sign in"), "case=sign-in content");
    assert!(
        body.contains("https://clerk.example.test/sign-in"),
        "case=clerk sign-in link"
    );

    for (authorization, want, case) in [
        (None, 401, "admin missing bearer"),
        (Some("wrong"), 401, "admin wrong bearer"),
        (Some(ADMIN_KEY), 200, "admin configured bearer"),
    ] {
        let request = client.get(format!("{edge_url}/admin/pool"));
        let request = match authorization {
            Some(key) => request.header("authorization", format!("Bearer {key}")),
            None => request,
        };
        let response = request.send().await.expect("admin response");
        assert_eq!(response.status(), want, "case={case}");
    }

    // The bearer scheme is case-insensitive per RFC 9110.
    for (scheme, case) in [
        ("bearer", "lowercase scheme"),
        ("BEARER", "uppercase scheme"),
    ] {
        let response = client
            .get(format!("{edge_url}/admin/pool"))
            .header("authorization", format!("{scheme} {ADMIN_KEY}"))
            .send()
            .await
            .expect("admin response");
        assert_eq!(response.status(), 200, "case={case}");
    }

    let pool: serde_json::Value = client
        .get(format!("{edge_url}/admin/pool"))
        .header("authorization", format!("Bearer {ADMIN_KEY}"))
        .send()
        .await
        .expect("admin pool response")
        .json()
        .await
        .expect("admin pool json");
    assert_eq!(pool["keys"][0]["id"], "boot-key-1", "case=pool key id");
    assert_eq!(pool["keys"][0]["state"], "active", "case=pool key state");

    let disable = client
        .post(format!("{edge_url}/admin/pool/keys/boot-key-1/disable"))
        .header("authorization", format!("Bearer {ADMIN_KEY}"))
        .send()
        .await
        .expect("disable response");
    assert_eq!(disable.status(), 200, "case=disable upstream key");
    let pool: serde_json::Value = client
        .get(format!("{edge_url}/admin/pool"))
        .header("authorization", format!("Bearer {ADMIN_KEY}"))
        .send()
        .await
        .expect("admin pool response")
        .json()
        .await
        .expect("admin pool json");
    assert_eq!(
        pool["keys"][0]["state"], "disabled",
        "case=runtime enablement propagates"
    );
}
