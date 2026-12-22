//! Sign-in redirects of the composed console with the Clerk adapter.
//!
//! `docs/specs/console/01-identity.md` sign-in rule 3: the transport and the
//! identity adapter are tested apart; this proves the wired result.

use axum::Router;
use axum::routing::get;
use ocp_app::{
    AppConfig, ENV_BOOTSTRAP_ADMIN_EMAILS, ENV_CLERK_BACKEND_API, ENV_CLERK_FRONTEND_API,
    ENV_CLERK_SECRET_KEY, ENV_CLERK_SIGN_IN_URL, ENV_CONSOLE_BIND, ENV_EDGE_BIND,
    ENV_PUBLIC_BASE_URL, ENV_UPSTREAM_BASE_URL, ENV_UPSTREAM_KEYS, build,
};

const JWKS: &str = r#"{"keys":[{"kid":"test-key","n":"test-modulus","e":"AQAB"}]}"#;

async fn spawn(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        axum::serve(listener, router).await.expect("test server");
    });
    format!("http://{addr}")
}

async fn clerk_console(clerk: &str) -> String {
    let config = AppConfig::from_pairs([
        (ENV_EDGE_BIND, "127.0.0.1:0"),
        (ENV_CONSOLE_BIND, "127.0.0.1:0"),
        (ENV_PUBLIC_BASE_URL, "http://localhost:3000"),
        (ENV_UPSTREAM_BASE_URL, clerk),
        (ENV_UPSTREAM_KEYS, "oc_sk_testABC123456789"),
        (ENV_CLERK_FRONTEND_API, clerk),
        (ENV_CLERK_BACKEND_API, clerk),
        (ENV_CLERK_SECRET_KEY, "sk_test_secret"),
        (ENV_BOOTSTRAP_ADMIN_EMAILS, "admin@example.com"),
        (ENV_CLERK_SIGN_IN_URL, "https://clerk.example.test/sign-in"),
    ])
    .expect("valid config");
    let services = build(&config).await.expect("composition builds");
    spawn(services.console_router()).await
}

#[tokio::test]
async fn clerk_state_decides_between_handshake_and_sign_in() {
    let clerk = spawn(Router::new().route("/.well-known/jwks.json", get(async || JWKS))).await;
    let console = clerk_console(&clerk).await;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("client");
    let handshake = format!("{clerk}/v1/client/handshake?redirect_url=");
    let encoded_home = "redirect_url=http%3A%2F%2Flocalhost%3A3000%2F";
    let stripped = format!("{encoded_home}&");
    let cases: [(&str, &str, &str, u16, &[&str]); 6] = [
        ("no state", "/", "", 303, &["/sign-in"]),
        (
            "client state",
            "/",
            "__client_uat=12345",
            307,
            &[&handshake, encoded_home],
        ),
        (
            "query string survives",
            "/?period=7d",
            "__client_uat=12345",
            307,
            &["%3Fperiod%3D7d"],
        ),
        (
            "dev browser query",
            "/?__clerk_db_jwt=tok",
            "",
            307,
            &["__clerk_db_jwt=tok", "suffixed_cookies=false", &stripped],
        ),
        (
            "signed out does not loop",
            "/",
            "__client_uat=0; __clerk_db_jwt=tok",
            303,
            &["/sign-in"],
        ),
        (
            "forged callback",
            "/?__clerk_handshake=forged",
            "",
            303,
            &["/sign-in"],
        ),
    ];
    for (case, path, cookie, status, fragments) in cases {
        let response = client
            .get(format!("{console}{path}"))
            .header("cookie", cookie)
            .send()
            .await
            .expect("console response");
        assert_eq!(response.status(), status, "case={case}");
        let location = response.headers()["location"].to_str().expect("location");
        for fragment in fragments {
            assert!(location.contains(fragment), "case={case} got {location}");
        }
        if status == 303 {
            assert_eq!(location, "/sign-in", "case={case}");
        } else {
            assert_eq!(
                response.headers()["cache-control"],
                "no-store",
                "case={case}"
            );
        }
    }
}
