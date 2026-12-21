//! Shared end-to-end boot harness: the real full app composition on ephemeral
//! loopback listeners backed by the fake upstream, plus small assertion helpers.

use axum::Router;
use ocp_app::{
    AppConfig, ENV_BOOTSTRAP_ADMIN_EMAILS, ENV_CONSOLE_BIND, ENV_DEV_AUTH_EMAIL, ENV_EDGE_BIND,
    ENV_PUBLIC_BASE_URL, ENV_UPSTREAM_BASE_URL, ENV_UPSTREAM_KEYS, ProductionStorage, build,
};

use ocp_mock_opencode_go::{Behavior, MockUpstream};

/// Dev-mode console email; also the bootstrap admin, so the dev member is admin.
pub const DEV_EMAIL: &str = "dev@example.com";

/// One booted end-to-end rig.
pub struct Rig {
    /// Inference edge base URL.
    pub edge: String,
    /// Console base URL.
    pub console: String,
    /// The fake upstream with its capture log.
    pub fake: MockUpstream,
    /// The deterministic local user id of the dev member.
    pub dev_user_id: String,
    storage: ProductionStorage,
}

impl Rig {
    /// Boots the full composition with the given upstream keys and fake
    /// behavior table, dev auth active.
    pub async fn boot(upstream_keys: &[&str], behaviors: Vec<(String, Behavior)>) -> Self {
        let fake = MockUpstream::spawn_on("127.0.0.1:0", behaviors).await;
        let keys = upstream_keys.join(",");
        let pairs: Vec<(String, String)> = [
            (ENV_EDGE_BIND, "127.0.0.1:0"),
            (ENV_CONSOLE_BIND, "127.0.0.1:0"),
            (ENV_PUBLIC_BASE_URL, "http://127.0.0.1:8081"),
            (ENV_UPSTREAM_BASE_URL, fake.url()),
            (ENV_UPSTREAM_KEYS, keys.as_str()),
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
        let storage = services.storage().clone();
        let edge = spawn(services.edge().router()).await;
        let console = spawn(services.console_router()).await;
        seed_identity_aliases(&console).await;
        Self {
            edge,
            console,
            fake,
            dev_user_id: format!("dev-{DEV_EMAIL}"),
            storage,
        }
    }

    /// Returns the in-memory storage handle for usage assertions.
    pub fn storage(&self) -> &ProductionStorage {
        &self.storage
    }

    /// Creates a downstream token for the dev member through the console UI
    /// and returns its plaintext.
    pub async fn provision_inference(&self, client: &reqwest::Client) -> String {
        // The dev member exists only after first console contact: dashboard
        // navigation is what lazily provisions the member.
        let page = client
            .get(format!("{}/", self.console))
            .send()
            .await
            .expect("dashboard response");
        assert_eq!(page.status(), 200, "case=dashboard provisions dev member");
        self.set_quota(client, 1_000_000_000).await;
        create_token(client, &self.console).await
    }

    /// Replaces the dev member's private token quota through the console
    /// htmx quota form.
    pub async fn set_quota(&self, client: &reqwest::Client, tokens_total: u64) {
        let response = client
            .post(format!(
                "{}/admin/members/{}/quota",
                self.console, self.dev_user_id
            ))
            .form(&[("tokens_total", tokens_total.to_string())])
            .send()
            .await
            .expect("quota response");
        assert_eq!(response.status(), 200, "case=quota policy set");
    }
}

/// Seeds the operator-facing aliases ordinary tests use as their public
/// model ids. Strict alias-only routing makes this the realistic deployment
/// baseline: clients can keep using `muse-large` or `deepseek-v4` only because
/// the operator created same-name aliases for those upstream targets.
async fn seed_identity_aliases(console: &str) {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("alias seed client");
    // First console contact provisions the dev member as bootstrap admin.
    let page = client
        .get(format!("{console}/"))
        .send()
        .await
        .expect("dashboard response");
    assert_eq!(page.status(), 200, "case=dev member provisioned");

    for model in ["muse-large", "deepseek-v4"] {
        let created = client
            .post(format!("{console}/admin/aliases"))
            .form(&[("alias", model), ("confirm", model)])
            .send()
            .await
            .expect("create identity alias response");
        assert_eq!(created.status(), 303, "case=identity alias {model} created");
        assert!(
            eventually(|| async {
                match client
                    .get(format!(
                        "{console}/admin/aliases/{model}/target-form?provider=opencode-go"
                    ))
                    .send()
                    .await
                {
                    Ok(response) => response
                        .text()
                        .await
                        .map(|body| body.contains(model))
                        .unwrap_or(false),
                    Err(_) => false,
                }
            })
            .await,
            "case=identity alias {model} catalog visible"
        );
        let added = client
            .post(format!("{console}/admin/aliases/{model}/targets"))
            .form(&[
                ("provider", "opencode-go"),
                ("model", model),
                ("weight", "100"),
            ])
            .send()
            .await
            .expect("add identity target response");
        assert_eq!(added.status(), 303, "case=identity target {model} added");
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
