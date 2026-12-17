//! Three-process smoke test: the real split compositions of all three
//! binaries booted as separate loopback services in one test process.
//!
//! Proves the full loop of `docs/architecture/04-three-service.md`:
//! console session flow provisions the member through the wire, token
//! creation crosses `/internal/console/`, inference through the proxy
//! validates remotely against the account service, reaches the fake upstream
//! with sync-delivered key material, the usage report lands in the account
//! service, and the console — reading thinly through the wire again — shows
//! the usage. No composition touches another's storage: the only shared
//! truth is the wire.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use ocp_app::{
    AccountBinConfig, ConsoleBinConfig, ProxyBinConfig, build_account, build_console, build_proxy,
};

mod e2e {
    // This binary exercises a slice of the shared rig helpers; the rest
    // serves the other e2e binaries.
    #[allow(dead_code)]
    pub mod fake;
    #[allow(dead_code)]
    pub mod harness;
}

use e2e::fake::{Behavior, FakeUpstream};
use e2e::harness::{create_token, eventually};

const SERVICE_TOKEN_PROXY: &str = "split-smoke-proxy-token-32chars-min!";
const SERVICE_TOKEN_CONSOLE: &str = "split-smoke-console-token-32chars-min!";
const ADMIN_KEY: &str = "split-smoke-machine-admin-key";
const DEV_EMAIL: &str = "dev@example.com";
const UPSTREAM_SECRET: &str = "oc_sk_splitsmokekey00001";
const CONSOLE_ADDED_SECRET: &str = "oc_sk_consoleaddedkey0002";

static TEMP_DB_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Unique temporary SQLite path removed best-effort when dropped.
struct TempDb {
    path: PathBuf,
}

impl TempDb {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_DB_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!("ocp-{tag}-{}-{nanos}-{seq}.sqlite", std::process::id());
        Self {
            path: std::env::temp_dir().join(name),
        }
    }

    fn path(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        // Best-effort cleanup: a failed removal leaves only a file in the
        // operating system temp directory, never in the repository.
        let _ = std::fs::remove_file(&self.path);
        let sidecar_wal = format!("{}-wal", self.path.display());
        let sidecar_shm = format!("{}-shm", self.path.display());
        let _ = std::fs::remove_file(sidecar_wal);
        let _ = std::fs::remove_file(sidecar_shm);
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

fn pairs(entries: &[(&str, &str)]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

/// Boots the account-service composition exactly as `opencode-go-account`
/// does, serving on an ephemeral loopback port.
async fn boot_account(db_path: &str) -> String {
    let config = AccountBinConfig::from_pairs(pairs(&[
        ("OCP_ACCOUNT_BIND", "127.0.0.1:0"),
        ("OCP_ACCOUNT_DB_PATH", db_path),
        ("OCP_SERVICE_TOKEN_PROXY", SERVICE_TOKEN_PROXY),
        ("OCP_SERVICE_TOKEN_CONSOLE", SERVICE_TOKEN_CONSOLE),
        ("OCP_ADMIN_KEYS", ADMIN_KEY),
        ("OCP_UPSTREAM_KEYS", UPSTREAM_SECRET),
        ("OCP_BOOTSTRAP_ADMIN_EMAILS", DEV_EMAIL),
    ]))
    .expect("valid account config");
    let services = build_account(&config).await.expect("account builds");
    spawn(services.router()).await
}

/// Boots the proxy composition exactly as `opencode-go-proxy` does.
async fn boot_proxy(account_url: &str, upstream_url: &str) -> String {
    let config = ProxyBinConfig::from_pairs(pairs(&[
        ("OCP_EDGE_BIND", "127.0.0.1:0"),
        ("OCP_UPSTREAM_BASE_URL", upstream_url),
        ("OCP_ACCOUNT_SERVICE_URL", account_url),
        ("OCP_SERVICE_TOKEN_PROXY", SERVICE_TOKEN_PROXY),
        ("OCP_POOL_SYNC_INTERVAL_SECS", "1"),
        ("OCP_METER_POLL_INTERVAL_SECS", "1"),
    ]))
    .expect("valid proxy config");
    let services = build_proxy(&config).await.expect("proxy builds");
    spawn(services.edge().router()).await
}

/// Boots the thin console composition exactly as `opencode-go-console` does.
async fn boot_console(account_url: &str) -> String {
    let config = ConsoleBinConfig::from_pairs(pairs(&[
        ("OCP_CONSOLE_BIND", "127.0.0.1:0"),
        ("OCP_PUBLIC_BASE_URL", "http://127.0.0.1:8081"),
        ("OCP_ACCOUNT_SERVICE_URL", account_url),
        ("OCP_SERVICE_TOKEN_CONSOLE", SERVICE_TOKEN_CONSOLE),
        ("OCP_DEV_AUTH_EMAIL", DEV_EMAIL),
        ("OCP_BOOTSTRAP_ADMIN_EMAILS", DEV_EMAIL),
    ]))
    .expect("valid console config");
    let services = build_console(&config).await.expect("console builds");
    spawn(services.router()).await
}

#[tokio::test]
async fn three_service_split_proves_the_full_loop() {
    let fake = FakeUpstream::spawn(vec![
        (UPSTREAM_SECRET.to_owned(), Behavior::Valid),
        (CONSOLE_ADDED_SECRET.to_owned(), Behavior::Valid),
    ])
    .await;
    let account_db = TempDb::new("split-smoke");
    let account = boot_account(&account_db.path()).await;
    let proxy = boot_proxy(&account, fake.url()).await;
    let console = boot_console(&account).await;
    let client = reqwest::Client::new();
    let dev_user = format!("dev-{DEV_EMAIL}");

    // 1. Console session flow: the first dashboard navigation provisions the
    // dev member through `POST /internal/console/provision` — the thin
    // console holds no storage, so a 200 here already proves the wire round.
    let page = client
        .get(format!("{console}/"))
        .send()
        .await
        .expect("dashboard response");
    assert_eq!(page.status(), 200, "case=thin-dashboard-provisions");

    // 2. The member needs quota before inference validates allow; the machine
    // admin API now lives on the account service, never the proxy edge.
    let quota = client
        .put(format!("{account}/admin/users/{dev_user}/quota"))
        .header("authorization", format!("Bearer {ADMIN_KEY}"))
        .header("content-type", "application/json")
        .body(r#"{"policy":{"tokens.total": 1000000000}}"#)
        .send()
        .await
        .expect("quota response");
    assert_eq!(quota.status(), 200, "case=quota-via-account-admin");

    // 3. Token creation crosses the thin console mutation path.
    let plaintext = create_token(&client, &console).await;
    assert!(plaintext.starts_with("ocp_"), "case=thin-token-reveal");

    // 4. Inference through the proxy: validation crosses
    // `/internal/auth/validate`, the upstream key material arrives through
    // pool sync — the proxy config never carried it. The pool is empty
    // until the first sync round, so retry through the boot window.
    let mut served = String::new();
    for _ in 0..40 {
        let response = client
            .post(format!("{proxy}/openai/v1/chat/completions"))
            .header("authorization", format!("Bearer {plaintext}"))
            .header("content-type", "application/json")
            .body(r#"{"model":"gpt-split","stream":true,"messages":[]}"#)
            .send()
            .await
            .expect("inference response");
        if response.status() == 200 {
            served = response.text().await.expect("stream body");
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    assert!(
        served.contains("data:"),
        "case=inference-served got={served:?}"
    );

    // 5. The upstream saw the sync-delivered key material.
    assert!(
        eventually(|| async {
            fake.captures().iter().any(|capture| {
                capture
                    .authorization
                    .as_deref()
                    .is_some_and(|value| value.contains(UPSTREAM_SECRET))
            })
        })
        .await,
        "case=upstream-material-from-sync"
    );

    // 6. The usage report landed in the account service and the console —
    // reading thinly through `/internal/console/requests` — renders it.
    assert!(
        eventually(|| async {
            let page = client
                .get(format!("{console}/requests"))
                .send()
                .await
                .expect("requests page");
            page.status() == 200
                && page
                    .text()
                    .await
                    .map(|body| body.contains("gpt-split"))
                    .unwrap_or(false)
        })
        .await,
        "case=usage-visible-in-thin-console"
    );

    // 7. The dashboard reads the same usage through the wire: the model
    // breakdown renders the inferred model. Polled because the trailing
    // window end advances with render time.
    assert!(
        eventually(|| async {
            let page = client
                .get(format!("{console}/"))
                .send()
                .await
                .expect("dashboard reread");
            page.status() == 200
                && page
                    .text()
                    .await
                    .map(|body| body.contains("gpt-split"))
                    .unwrap_or(false)
        })
        .await,
        "case=dashboard-shows-usage"
    );

    // 8. An admin quota edit through the thin console UI changes validate
    // behavior: a 1-token private policy makes inference 429, and restoring
    // a large policy through the same console POST makes it serve again.
    let denied = client
        .post(format!("{console}/admin/members/{dev_user}/quota"))
        .form(&[("tokens_total", "1")])
        .send()
        .await
        .expect("quota form response");
    assert_eq!(denied.status(), 200, "case=thin-quota-edit-accepted");
    assert!(
        eventually(|| async {
            client
                .post(format!("{proxy}/openai/v1/chat/completions"))
                .header("authorization", format!("Bearer {plaintext}"))
                .header("content-type", "application/json")
                .body(r#"{"model":"gpt-split","stream":true,"messages":[]}"#)
                .send()
                .await
                .map(|response| response.status() == 429)
                .unwrap_or(false)
        })
        .await,
        "case=console-quota-edit-429s-inference"
    );
    let restored = client
        .post(format!("{console}/admin/members/{dev_user}/quota"))
        .form(&[("tokens_total", "1000000000")])
        .send()
        .await
        .expect("quota restore response");
    assert_eq!(restored.status(), 200, "case=thin-quota-restore-accepted");

    // 9. The admin pool screen renders thinly from last-known sync state and
    // honestly discloses the propagation lag.
    assert!(
        eventually(|| async {
            let page = client
                .get(format!("{console}/admin/pool"))
                .send()
                .await
                .expect("pool page");
            page.status() == 200
                && page
                    .text()
                    .await
                    .map(|body| {
                        body.contains("oc_sk_spli…0001") && body.contains("last sync report")
                    })
                    .unwrap_or(false)
        })
        .await,
        "case=pool-screen-thin-last-known"
    );

    // 10. Pool actions via the thin console persist on the account service
    // and propagate to the proxy within the sync interval: add one key,
    // disable the seeded boot key, then inference must reach the upstream
    // with the console-added material — it is the only enabled key left.
    let added = client
        .post(format!("{console}/admin/pool/keys"))
        .form(&[("key", CONSOLE_ADDED_SECRET)])
        .send()
        .await
        .expect("add key response");
    assert_eq!(added.status(), 200, "case=thin-pool-add-key");
    let disabled = client
        .post(format!("{console}/admin/pool/keys/boot-key-1/disable"))
        .send()
        .await
        .expect("disable key response");
    assert_eq!(disabled.status(), 200, "case=thin-pool-disable-key");
    assert!(
        eventually(|| async {
            let response = client
                .post(format!("{proxy}/openai/v1/chat/completions"))
                .header("authorization", format!("Bearer {plaintext}"))
                .header("content-type", "application/json")
                .body(r#"{"model":"gpt-split","stream":true,"messages":[]}"#)
                .send()
                .await;
            matches!(response, Ok(r) if r.status() == 200)
                && fake.captures().iter().any(|capture| {
                    capture.method == "POST"
                        && capture
                            .authorization
                            .as_deref()
                            .is_some_and(|value| value.contains(CONSOLE_ADDED_SECRET))
                })
        })
        .await,
        "case=console-pool-actions-propagate"
    );
    if std::env::var("SPLIT_SMOKE_DEBUG").is_ok() {
        let raw = client
            .get(format!("{account}/internal/console/dashboard"))
            .header("authorization", format!("Bearer {SERVICE_TOKEN_CONSOLE}"))
            .header("x-ocp-member", &dev_user)
            .send()
            .await
            .expect("raw dashboard")
            .text()
            .await
            .expect("raw body");
        std::fs::write("/tmp/dash.json", &raw).expect("write json");
    }
}
