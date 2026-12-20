//! Two-service smoke test: the real console-service and proxy compositions
//! booted as separate loopback services in one test process.
//!
//! Proves the full loop of `docs/architecture/03-two-binary.md`: console
//! session flow provisions the member in process, token creation and admin
//! actions use the htmx routes, inference through the proxy validates against
//! `/proxy/auth/validate` and receives sync-delivered key material, usage
//! reports land in the console service, and the console shows usage and the
//! last-known sync pool state. The two processes share no storage; the only
//! shared truth is the wire.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use ocp_app::{ConsoleBinConfig, ProxyBinConfig, build_console, build_proxy};

mod e2e {
    // This binary exercises a slice of the shared rig helpers; the rest
    // serves the other e2e binaries.
    #[allow(dead_code)]
    pub mod harness;
}

use e2e::harness::{create_token, eventually};
use ocp_mock_opencode_go::{Behavior, MockUpstream};

const SERVICE_TOKEN_PROXY: &str = "two-service-proxy-token-32chars-min!";
const DEV_EMAIL: &str = "dev@example.com";
const UPSTREAM_SECRET: &str = "oc_sk_twoservicekey00001";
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

/// Boots the combined console composition exactly as `opencode-go-console`
/// does, serving on an ephemeral loopback port.
async fn boot_console(db_path: &str) -> String {
    let config = ConsoleBinConfig::from_pairs(pairs(&[
        ("OCP_CONSOLE_BIND", "127.0.0.1:0"),
        ("OCP_PUBLIC_BASE_URL", "http://127.0.0.1:8081"),
        ("OCP_ACCOUNT_DB_PATH", db_path),
        ("OCP_SERVICE_TOKEN_PROXY", SERVICE_TOKEN_PROXY),
        ("OCP_UPSTREAM_KEYS", UPSTREAM_SECRET),
        ("OCP_DEV_AUTH_EMAIL", DEV_EMAIL),
    ]))
    .expect("valid console config");
    let services = build_console(&config).await.expect("console builds");
    spawn(services.router()).await
}

/// Boots the proxy composition exactly as `opencode-go-proxy` does.
async fn boot_proxy(console_url: &str, upstream_url: &str) -> String {
    let config = ProxyBinConfig::from_pairs(pairs(&[
        ("OCP_EDGE_BIND", "127.0.0.1:0"),
        ("OCP_UPSTREAM_BASE_URL", upstream_url),
        ("OCP_CONSOLE_SERVICE_URL", console_url),
        ("OCP_SERVICE_TOKEN_PROXY", SERVICE_TOKEN_PROXY),
        ("OCP_POOL_SYNC_INTERVAL_SECS", "1"),
        ("OCP_METER_POLL_INTERVAL_SECS", "1"),
        ("OCP_USAGE_ROLLUP_INTERVAL_SECS", "1"),
    ]))
    .expect("valid proxy config");
    let services = build_proxy(&config).await.expect("proxy builds");
    spawn(services.edge().router()).await
}

#[tokio::test]
async fn two_service_split_proves_the_full_loop() {
    let fake = MockUpstream::spawn_on(
        "127.0.0.1:0",
        vec![
            (UPSTREAM_SECRET.to_owned(), Behavior::Valid),
            (CONSOLE_ADDED_SECRET.to_owned(), Behavior::Valid),
        ],
    )
    .await;
    let console_db = TempDb::new("two-service");
    let console = boot_console(&console_db.path()).await;
    let proxy = boot_proxy(&console, fake.url()).await;
    let client = reqwest::Client::new();
    let dev_user = format!("dev-{DEV_EMAIL}");

    // 1. Console session flow: the first navigation provisions the dev member
    // in process and resolves the stored bootstrap admin role.
    let page = client
        .get(format!("{console}/"))
        .send()
        .await
        .expect("dashboard response");
    assert_eq!(page.status(), 200, "case=console-provisions");

    // 2. Admin quota edit uses the htmx form on the console; no machine REST
    // admin API exists.
    let quota = client
        .post(format!("{console}/admin/members/{dev_user}/quota"))
        .form(&[("tokens_total", "1000000000")])
        .send()
        .await
        .expect("quota response");
    assert_eq!(quota.status(), 200, "case=quota-via-htmx");

    // 3. Token creation uses the member htmx route.
    let plaintext = create_token(&client, &console).await;
    assert!(plaintext.starts_with("ocp_"), "case=token-reveal");

    // 4. Inference through the proxy: validation crosses
    // `/proxy/auth/validate`, key material arrives through pool sync — the
    // proxy config never carried it. The pool is empty until the first sync
    // round, so retry through the boot window.
    let mut served = String::new();
    for _ in 0..40 {
        let response = client
            .post(format!("{proxy}/openai/v1/chat/completions"))
            .header("authorization", format!("Bearer {plaintext}"))
            .header("content-type", "application/json")
            .body(r#"{"model":"gpt-two","stream":true,"messages":[]}"#)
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

    // 6. Usage report landed in the console service and the request history
    // renders it.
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
                    .map(|body| body.contains("gpt-two"))
                    .unwrap_or(false)
        })
        .await,
        "case=usage-visible-in-console"
    );

    // 7. Dashboard reads the same in-process usage.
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
                    .map(|body| body.contains("gpt-two"))
                    .unwrap_or(false)
        })
        .await,
        "case=dashboard-shows-usage"
    );

    // 8. A 1-token private policy makes inference 429; restoring a large
    // policy through the same console form makes it serve again.
    let denied = client
        .post(format!("{console}/admin/members/{dev_user}/quota"))
        .form(&[("tokens_total", "1")])
        .send()
        .await
        .expect("quota form response");
    assert_eq!(denied.status(), 200, "case=quota-edit-accepted");
    assert!(
        eventually(|| async {
            client
                .post(format!("{proxy}/openai/v1/chat/completions"))
                .header("authorization", format!("Bearer {plaintext}"))
                .header("content-type", "application/json")
                .body(r#"{"model":"gpt-two","stream":true,"messages":[]}"#)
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
    assert_eq!(restored.status(), 200, "case=quota-restore-accepted");
    assert!(
        eventually(|| async {
            client
                .post(format!("{proxy}/openai/v1/chat/completions"))
                .header("authorization", format!("Bearer {plaintext}"))
                .header("content-type", "application/json")
                .body(r#"{"model":"gpt-two","stream":true,"messages":[]}"#)
                .send()
                .await
                .map(|response| response.status() == 200)
                .unwrap_or(false)
        })
        .await,
        "case=quota-restore-serves"
    );

    // 9. The admin pool screen renders last-known sync state and honestly
    // discloses the propagation lag.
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
                        body.contains("oc_sk_twos…0001") && body.contains("last sync report")
                    })
                    .unwrap_or(false)
        })
        .await,
        "case=pool-screen-last-known"
    );

    // 10. Pool actions via the console persist and propagate to the proxy
    // within the sync interval: add one key, disable the seeded boot key,
    // then inference must reach upstream with the added material.
    let added = client
        .post(format!("{console}/admin/pool/keys"))
        .form(&[("key", CONSOLE_ADDED_SECRET)])
        .send()
        .await
        .expect("add key response");
    assert_eq!(added.status(), 200, "case=pool-add-key");
    let disabled = client
        .post(format!("{console}/admin/pool/keys/boot-key-1/disable"))
        .send()
        .await
        .expect("disable key response");
    assert_eq!(disabled.status(), 200, "case=pool-disable-key");
    assert!(
        eventually(|| async {
            let response = client
                .post(format!("{proxy}/openai/v1/chat/completions"))
                .header("authorization", format!("Bearer {plaintext}"))
                .header("content-type", "application/json")
                .body(r#"{"model":"gpt-two","stream":true,"messages":[]}"#)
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

    // 11. Surface boundaries: the proxy API requires the bearer token, and
    // removed internal-console and former admin surfaces return 404. The
    // proxy edge serves inference only.
    let unauth = client
        .post(format!("{console}/proxy/auth/validate"))
        .json(&serde_json::json!({"key_hash": "0".repeat(64), "model": "gpt-two"}))
        .send()
        .await
        .expect("proxy api response");
    assert_eq!(unauth.status(), 401, "case=proxy-api-requires-token");
    for (method, url) in [
        ("GET", format!("{console}/internal/console/dashboard")),
        ("GET", format!("{console}/admin/users/{dev_user}/quota")),
        ("GET", format!("{proxy}/admin/pool")),
        ("POST", format!("{proxy}/proxy/pool/sync")),
    ] {
        let request = match method {
            "POST" => client.post(&url),
            _ => client.get(&url),
        };
        let response = request.send().await.expect("removed surface response");
        assert_eq!(
            response.status(),
            404,
            "case=removed surface {method} {url}"
        );
    }
}
