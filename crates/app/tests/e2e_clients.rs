//! End-to-end scenarios driven by the real coding-agent CLIs installed on the
//! host. Each test boots the full app plus the fake upstream, points one CLI at
//! the downstream edge, and requires the fake's canonical `hello` answer in the
//! CLI output. Hosts without a CLI skip that test at runtime so CI remains
//! hermetic; no test contacts a real provider.

mod e2e {
    #[allow(dead_code)]
    pub mod harness;
}

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use e2e::harness::Rig;

const VALID_KEY: &str = "oc_sk_validkey00000001";
const PROMPT: &str = "reply with one word";
const TIMEOUT: Duration = Duration::from_secs(60);

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("reqwest client")
}

fn binary_available(binary: &str) -> bool {
    Command::new(binary)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// A per-test configuration directory inside `target`, not the system temp
/// directory: codex refuses to use a `CODEX_HOME` under `/tmp`.
struct TestDir(PathBuf);

impl TestDir {
    fn new(name: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("target/e2e-client-homes")
            .join(format!("{name}-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&root).expect("create test config directory");
        Self(root)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct CliOutput {
    status: Option<i32>,
    stdout: String,
    stderr: String,
    timed_out: bool,
}

fn run_cli_blocking(
    program: &str,
    args: &[&OsStr],
    envs: Vec<(String, String)>,
    dir: &Path,
) -> CliOutput {
    let stdout_path = dir.join("stdout.log");
    let stderr_path = dir.join("stderr.log");
    let stdout = fs::File::create(&stdout_path).expect("stdout log");
    let stderr = fs::File::create(&stderr_path).expect("stderr log");
    let mut command = Command::new(program);
    // Scrub the inherited environment so developer machine provider
    // credentials or config variables can never leak into the CLI under
    // test; only a minimal deterministic base plus explicit test envs.
    let inherited_path = std::env::var("PATH").unwrap_or_default();
    command
        .args(args)
        .env_clear()
        .env("PATH", inherited_path)
        .env("HOME", dir)
        .env("TERM", "dumb")
        .envs(envs)
        .current_dir(dir)
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost")
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr));
    let mut child = command.spawn().expect("spawn coding agent CLI");
    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait().expect("poll coding agent CLI") {
            Some(status) => break status.code(),
            None if started.elapsed() >= TIMEOUT => {
                timed_out = true;
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    CliOutput {
        status,
        stdout: fs::read_to_string(&stdout_path).unwrap_or_default(),
        stderr: fs::read_to_string(&stderr_path).unwrap_or_default(),
        timed_out,
    }
}

async fn run_cli(
    program: &str,
    args: &[&OsStr],
    envs: Vec<(String, String)>,
    dir: &Path,
) -> CliOutput {
    let program = program.to_owned();
    let args: Vec<PathBuf> = args.iter().map(PathBuf::from).collect();
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let refs: Vec<&OsStr> = args.iter().map(|p| p.as_path().as_os_str()).collect();
        run_cli_blocking(&program, &refs, envs, &dir)
    })
    .await
    .expect("join CLI subprocess task")
}

fn assert_cli_request_reached_upstream(rig: &Rig, path: &str, client_name: &str) {
    let captures = rig.fake.captures();
    let matching: Vec<_> = captures
        .iter()
        .filter(|capture| capture.method == "POST" && capture.path == path)
        .collect();
    assert!(
        !matching.is_empty(),
        "case={client_name} reached upstream path {path}; captures={captures:?}"
    );
    let body: serde_json::Value =
        serde_json::from_slice(&matching[0].body).expect("client inference body is json");
    assert_eq!(
        body["stream"].as_bool(),
        Some(true),
        "case={client_name} uses a streaming inference request"
    );
}

fn assert_hello(output: &CliOutput, client_name: &str) {
    assert!(
        !output.timed_out,
        "case={client_name} CLI exceeded {}s\nstdout:\n{}\nstderr:\n{}",
        TIMEOUT.as_secs(),
        output.stdout,
        output.stderr
    );
    assert_eq!(
        output.status,
        Some(0),
        "case={client_name} CLI exits successfully\nstdout:\n{}\nstderr:\n{}",
        output.stdout,
        output.stderr
    );
    assert!(
        output.stdout.to_ascii_lowercase().contains("hello"),
        "case={client_name} stdout carries fake upstream hello\nstdout:\n{}\nstderr:\n{}",
        output.stdout,
        output.stderr
    );
}

/// Claude Code recipe: `ANTHROPIC_BASE_URL` is the protocol root, not the
/// endpoint root. Claude appends `/v1/messages?beta=true` itself, so pointing
/// it at `<edge>/anthropic` lands exactly on the proxy's Anthropic route.
/// `ANTHROPIC_AUTH_TOKEN` makes it send `authorization: Bearer <downstream
/// token>`. `--bare` avoids keychain, plugin, and onboarding side effects.
#[tokio::test]
async fn claude_code_roundtrip_through_proxy() {
    if !binary_available("claude") {
        eprintln!("skip: claude binary is not available on PATH");
        return;
    }
    let rig = Rig::boot(&[VALID_KEY], vec![]).await;
    let token = rig.provision_inference(&client()).await;
    let home = TestDir::new("claude");
    let envs = vec![
        ("HOME".to_owned(), home.path().display().to_string()),
        (
            "ANTHROPIC_BASE_URL".to_owned(),
            format!("{}/anthropic", rig.edge),
        ),
        ("ANTHROPIC_AUTH_TOKEN".to_owned(), token),
    ];
    let args: Vec<&OsStr> = [
        OsStr::new("--bare"),
        OsStr::new("--model"),
        OsStr::new("muse-large"),
        OsStr::new("-p"),
        OsStr::new(PROMPT),
    ]
    .into();
    let output = run_cli("claude", &args, envs, home.path()).await;
    assert_hello(&output, "claude");
    assert_cli_request_reached_upstream(&rig, "/anthropic/v1/messages?beta=true", "claude");
}

/// Codex recipe: an isolated `CODEX_HOME` carries a custom `model_providers`
/// entry whose `base_url` is `<edge>/openai/v1`; codex appends `/responses`.
/// `wire_api = "responses"` selects the Responses protocol and `env_key` makes
/// it send the downstream token as a bearer credential.
#[tokio::test]
async fn codex_roundtrip_through_proxy() {
    if !binary_available("codex") {
        eprintln!("skip: codex binary is not available on PATH");
        return;
    }
    let rig = Rig::boot(&[VALID_KEY], vec![]).await;
    let token = rig.provision_inference(&client()).await;
    let home = TestDir::new("codex");
    fs::write(
        home.path().join("config.toml"),
        format!(
            r#"model_provider = "ocp-e2e"
model = "muse-large"
model_reasoning_effort = "low"
approval_policy = "never"

[model_providers.ocp-e2e]
name = "OCP E2E"
base_url = "{}/openai/v1"
env_key = "OCP_E2E_TOKEN"
wire_api = "responses"
"#,
            rig.edge
        ),
    )
    .expect("write codex config");
    let envs = vec![
        ("HOME".to_owned(), home.path().display().to_string()),
        ("CODEX_HOME".to_owned(), home.path().display().to_string()),
        ("OCP_E2E_TOKEN".to_owned(), token),
    ];
    let args: Vec<&OsStr> = [
        OsStr::new("exec"),
        OsStr::new("--skip-git-repo-check"),
        OsStr::new("--ephemeral"),
        OsStr::new("--ignore-rules"),
        OsStr::new("--sandbox"),
        OsStr::new("read-only"),
        OsStr::new(PROMPT),
    ]
    .into();
    let output = run_cli("codex", &args, envs, home.path()).await;
    assert_hello(&output, "codex");
    assert_cli_request_reached_upstream(&rig, "/openai/v1/responses", "codex");
}

/// Pi recipe: an isolated `--agent-dir` carries `models.json` with a custom
/// OpenAI Chat Completions provider. Pi appends `/chat/completions` to the
/// configured `<edge>/openai/v1` base URL, and `authHeader` makes the resolved
/// key travel as `authorization: Bearer <downstream token>`.
#[tokio::test]
async fn pi_roundtrip_through_proxy() {
    if !binary_available("pi") {
        eprintln!("skip: pi binary is not available on PATH");
        return;
    }
    let rig = Rig::boot(&[VALID_KEY], vec![]).await;
    let token = rig.provision_inference(&client()).await;
    let home = TestDir::new("pi");
    let agent = home.path().join("agent");
    fs::create_dir_all(&agent).expect("create pi agent directory");
    fs::write(
        agent.join("models.json"),
        format!(
            r#"{{"providers":{{"ocp-e2e":{{"name":"OCP E2E","baseUrl":"{}/openai/v1","api":"openai-completions","apiKey":"$OCP_E2E_TOKEN","authHeader":true,"models":[{{"id":"muse-large","name":"Muse Large","cost":{{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}}}}]}}}}}}"#,
            rig.edge
        ),
    )
    .expect("write pi models config");
    let agent_arg = agent.display().to_string();
    let envs = vec![
        ("HOME".to_owned(), home.path().display().to_string()),
        ("PI_OFFLINE".to_owned(), "1".to_owned()),
        ("OCP_E2E_TOKEN".to_owned(), token),
    ];
    let args_owned = [
        "-p",
        "--agent-dir",
        agent_arg.as_str(),
        "--provider",
        "ocp-e2e",
        "--model",
        "muse-large",
        "--no-tools",
        "--no-extensions",
        "--no-mcp",
        "--no-skills",
        "--no-context-files",
        "--no-session",
        PROMPT,
    ];
    let args: Vec<&OsStr> = args_owned.iter().map(OsStr::new).collect();
    let output = run_cli("pi", &args, envs, home.path()).await;
    assert_hello(&output, "pi");
    assert_cli_request_reached_upstream(&rig, "/openai/v1/chat/completions", "pi");
}
