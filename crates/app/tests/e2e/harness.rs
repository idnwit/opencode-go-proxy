//! Shared end-to-end boot harness: the real full app composition on ephemeral
//! loopback listeners backed by the fake upstream, plus small assertion helpers.

use axum::Router;
use ocp_app::{
    AppConfig, ENV_ADMIN_KEYS, ENV_BOOTSTRAP_ADMIN_EMAILS, ENV_CONSOLE_BIND, ENV_DEV_AUTH_EMAIL,
    ENV_EDGE_BIND, ENV_PUBLIC_BASE_URL, ENV_UPSTREAM_BASE_URL, ENV_UPSTREAM_KEYS, build,
};

use crate::e2e::fake::{Behavior, FakeUpstream};

/// Static machine-admin key for the rig; fake material per security rules.
pub const ADMIN_KEY: &str = "admin-e2e-static-key";
/// Dev-mode console email; also the bootstrap admin, so the dev member is admin.
pub const DEV_EMAIL: &str = "dev@example.com";

/// One booted end-to-end rig.
pub struct Rig {
    /// Edge (inference + machine admin) base URL.
    pub edge: String,
    /// Console base URL.
    pub console: String,
    /// The fake upstream with its capture log.
    pub fake: FakeUpstream,
    /// The deterministic local user id of the dev member.
    pub dev_user_id: String,
}

impl Rig {
    /// Boots the full composition with the given upstream keys and fake
    /// behavior table, dev auth active.
    pub async fn boot(upstream_keys: &[&str], behaviors: Vec<(String, Behavior)>) -> Self {
        let fake = FakeUpstream::spawn(behaviors).await;
        let keys = upstream_keys.join(",");
        let pairs: Vec<(String, String)> = [
            (ENV_EDGE_BIND, "127.0.0.1:0"),
            (ENV_CONSOLE_BIND, "127.0.0.1:0"),
            (ENV_PUBLIC_BASE_URL, "http://127.0.0.1:8081"),
            (ENV_UPSTREAM_BASE_URL, fake.url()),
            (ENV_UPSTREAM_KEYS, keys.as_str()),
            (ENV_ADMIN_KEYS, ADMIN_KEY),
            (ENV_BOOTSTRAP_ADMIN_EMAILS, DEV_EMAIL),
            (ENV_DEV_AUTH_EMAIL, DEV_EMAIL),
        ]
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect();
        let config = AppConfig::from_pairs(
            pairs
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str())),
        )
        .expect("valid e2e config");
        let services = build(&config).await.expect("composition builds");
        let edge = spawn(services.edge().router()).await;
        let console = spawn(services.console_router()).await;
        Self {
            edge,
            console,
            fake,
            dev_user_id: format!("dev-{DEV_EMAIL}"),
        }
    }

    /// Creates a downstream token for the dev member through the machine admin
    /// API and returns its plaintext.
    pub async fn provision_inference(&self, client: &reqwest::Client) -> String {
        // The dev member exists only after first console contact: dashboard
        // navigation is what lazily provisions the member.
        let page = client
            .get(format!("{}/", self.console))
            .send()
            .await
            .expect("dashboard response");
        assert_eq!(page.status(), 200, "case=dashboard provisions dev member");
        self.set_quota(client, r#"{"tokens.total": 1000000000}"#)
            .await;
        create_token(client, &self.console).await
    }

    /// Replaces the dev member's private quota policy through the machine
    /// admin API.
    pub async fn set_quota(&self, client: &reqwest::Client, policy_json: &str) {
        let response = client
            .put(format!(
                "{}/admin/users/{}/quota",
                self.edge, self.dev_user_id
            ))
            .header("authorization", format!("Bearer {ADMIN_KEY}"))
            .header("content-type", "application/json")
            .body(format!(r#"{{"policy":{policy_json}}}"#))
            .send()
            .await
            .expect("quota response");
        assert_eq!(response.status(), 200, "case=quota policy set");
    }
}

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

/// Creates one console token and extracts the plaintext from the reveal HTML.
pub async fn create_token(client: &reqwest::Client, console: &str) -> String {
    let response = client
        .post(format!("{console}/tokens"))
        .form(&[("name", "e2e-token")])
        .send()
        .await
        .expect("create token response");
    assert_eq!(response.status(), 200, "case=token created");
    let body = response.text().await.expect("reveal body");
    extract_token(&body).expect("reveal carries plaintext")
}

/// Extracts the one-time `ocp_` plaintext from the token reveal HTML.
///
/// The help copy also mentions a masked `ocp_…` prefix, so every occurrence
/// is scanned and only the full-length token shape matches.
pub fn extract_token(html: &str) -> Option<String> {
    let mut rest = html;
    while let Some(start) = rest.find("ocp_") {
        let tail = &rest[start..];
        let end = tail
            .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
            .unwrap_or(tail.len());
        let token = &tail[..end];
        if token.len() == 36 {
            return Some(token.to_owned());
        }
        rest = &rest[start + 4..];
    }
    None
}

/// Polls an async assertion until it holds or the deadline passes: usage
/// records finalize through a fire-and-forget sink, so exact arrival timing
/// is not deterministic.
pub async fn eventually<F, Fut>(mut check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..100 {
        if check().await {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    false
}
