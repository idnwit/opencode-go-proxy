//! Full-composition smoke test over loopback HTTP.
//!
//! Deep inference, console, and admin behavior is covered downstream; this
//! test proves only that the composition root wires every boundary together
//! and keeps the three surfaces distinct.

use axum::Router;
use axum::routing::{get, post};
use ocp_app::{
    AppConfig, ENV_BOOTSTRAP_ADMIN_EMAILS, ENV_CLERK_BACKEND_API, ENV_CLERK_FRONTEND_API,
    ENV_CLERK_SECRET_KEY, ENV_CLERK_SIGN_IN_URL, ENV_CONSOLE_BIND, ENV_EDGE_BIND,
    ENV_PUBLIC_BASE_URL, ENV_UPSTREAM_BASE_URL, ENV_UPSTREAM_KEYS, build,
};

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
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("client");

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

    // Console pages require a verified session: no cookie redirects.
    let admin_page = client
        .get(format!("{console_url}/admin/pool"))
        .send()
        .await
        .expect("admin page response");
    assert_eq!(
        admin_page.status(),
        303,
        "case=console admin page requires session"
    );

    // Edge serves inference routes only; admin and proxy API are absent.
    let edge_admin = client
        .get(format!("{edge_url}/admin/pool"))
        .send()
        .await
        .expect("edge admin response");
    assert_eq!(edge_admin.status(), 404, "case=edge has no admin route");
    let edge_proxy = client
        .post(format!("{edge_url}/proxy/auth/validate"))
        .send()
        .await
        .expect("edge proxy response");
    assert_eq!(edge_proxy.status(), 404, "case=edge has no proxy api");
}
