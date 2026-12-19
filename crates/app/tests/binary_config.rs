//! Service-binary configuration validation for the minimized two-service env.

use ocp_app::{
    AppError, ConsoleBinConfig, DEFAULT_CONSOLE_BIND, DEFAULT_CONSOLE_SERVICE_URL,
    DEFAULT_DATABASE_URL, DEFAULT_EDGE_BIND, ENV_ACCOUNT_DB_PATH, ENV_BOOTSTRAP_ADMIN_EMAILS,
    ENV_CLERK_BACKEND_API, ENV_CLERK_FRONTEND_API, ENV_CLERK_PUBLISHABLE_KEY, ENV_CLERK_SECRET_KEY,
    ENV_CLERK_SIGN_IN_URL, ENV_CONSOLE_BIND, ENV_CONSOLE_SERVICE_URL, ENV_DATABASE_URL,
    ENV_DEV_AUTH_EMAIL, ENV_EDGE_BIND, ENV_METER_POLL_INTERVAL_SECS, ENV_POOL_SYNC_INTERVAL_SECS,
    ENV_PUBLIC_BASE_URL, ENV_SERVICE_TOKEN_PROXY, ENV_UPSTREAM_KEYS, ProxyBinConfig,
};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const DEV_EMAIL: &str = "dev@example.com";

fn pairs(entries: &[(&str, &str)]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

fn parse_console(entries: &[(&str, &str)]) -> Result<ConsoleBinConfig, AppError> {
    ConsoleBinConfig::from_pairs(pairs(entries))
}

fn parse_proxy(entries: &[(&str, &str)]) -> Result<ProxyBinConfig, AppError> {
    ProxyBinConfig::from_pairs(pairs(entries))
}

fn console_dev_base() -> Vec<(&'static str, &'static str)> {
    vec![
        (ENV_SERVICE_TOKEN_PROXY, TOKEN),
        (ENV_DEV_AUTH_EMAIL, DEV_EMAIL),
    ]
}

// ---- console service config ----

#[test]
fn console_minimal_dev_config_uses_defaults() {
    let config = parse_console(&console_dev_base()).expect("minimal dev config loads");
    assert_eq!(config.bind(), DEFAULT_CONSOLE_BIND, "case=default-bind");
    assert_eq!(
        config.database_url(),
        DEFAULT_DATABASE_URL,
        "case=default-db"
    );
    assert_eq!(config.bind(), "127.0.0.1:8081", "case=exact-bind");
    assert_eq!(
        config.database_url(),
        "sqlite:ocp-account.sqlite",
        "case=exact-db"
    );
}

#[test]
fn console_custom_bind_db_and_demo_email_load() {
    let entries = vec![
        (ENV_CONSOLE_BIND, "127.0.0.1:19081"),
        (ENV_PUBLIC_BASE_URL, "https://console.example.test"),
        (ENV_SERVICE_TOKEN_PROXY, TOKEN),
        (ENV_DEV_AUTH_EMAIL, DEV_EMAIL),
        (ENV_ACCOUNT_DB_PATH, "  /tmp/custom-console.sqlite  "),
        (ENV_UPSTREAM_KEYS, "oc_sk_abcdefghijklmnop"),
    ];
    let config = parse_console(&entries).expect("custom config loads");
    assert_eq!(config.bind(), "127.0.0.1:19081", "case=bind");
    assert_eq!(
        config.database_url(),
        "sqlite:/tmp/custom-console.sqlite",
        "case=db-fallback"
    );
}

#[test]
fn console_database_url_supports_sqlite_postgres_mysql_and_redacts_debug() {
    for (url, case) in [
        ("sqlite::memory:", "sqlite-mem"),
        ("sqlite:///data/account.sqlite", "sqlite-abs"),
        (
            "postgres://admin:supersecret@db.internal:5432/ocp",
            "postgres",
        ),
        (
            "postgresql://admin:supersecret@db.internal:5432/ocp",
            "postgresql",
        ),
        ("mysql://admin:supersecret@db.internal:3306/ocp", "mysql"),
    ] {
        let entries = console_dev_base()
            .into_iter()
            .chain([(ENV_DATABASE_URL, url)])
            .collect::<Vec<_>>();
        let config = parse_console(&entries).expect("database url loads");
        assert_eq!(config.database_url(), url, "case={case}");
        let debug_text = format!("{config:?}");
        assert!(
            !debug_text.contains("supersecret"),
            "debug must redact password: {debug_text}"
        );
    }
}

#[test]
fn console_database_url_overrides_legacy_db_path() {
    let entries = console_dev_base()
        .into_iter()
        .chain([
            (ENV_ACCOUNT_DB_PATH, "/tmp/ignored.sqlite"),
            (ENV_DATABASE_URL, "postgres://user:pass@localhost/ocp"),
        ])
        .collect::<Vec<_>>();
    let config = parse_console(&entries).expect("database url takes precedence");
    assert_eq!(config.database_url(), "postgres://user:pass@localhost/ocp");
}

#[test]
fn console_requires_proxy_service_token_without_legacy_fallback() {
    for (entries, case) in [
        (vec![(ENV_DEV_AUTH_EMAIL, DEV_EMAIL)], "missing"),
        (
            vec![
                (ENV_DEV_AUTH_EMAIL, DEV_EMAIL),
                ("OCP_SERVICE_TOKEN", TOKEN),
            ],
            "legacy token ignored",
        ),
        (
            vec![
                (ENV_DEV_AUTH_EMAIL, DEV_EMAIL),
                ("OCP_SERVICE_TOKEN_CONSOLE", TOKEN),
            ],
            "console token ignored",
        ),
    ] {
        let error = parse_console(&entries).expect_err("token required");
        assert_eq!(error.detail(), "missing service token", "case={case}");
    }
    let entries = vec![
        (ENV_DEV_AUTH_EMAIL, DEV_EMAIL),
        (ENV_SERVICE_TOKEN_PROXY, "too-short"),
    ];
    let error = parse_console(&entries).expect_err("short token rejected");
    assert_eq!(error.detail(), "service token too short", "case=short");
}

#[test]
fn console_db_config_rejects_empty_directory_and_bad_schemes() {
    let directory = std::env::temp_dir();
    let directory_text = directory.to_str().expect("temp dir is UTF-8");
    for (value, case) in [
        ("", "empty"),
        ("   ", "whitespace"),
        (directory_text, "directory"),
    ] {
        let entries = console_dev_base();
        let error = parse_console(
            &entries
                .iter()
                .copied()
                .chain([(ENV_ACCOUNT_DB_PATH, value)])
                .collect::<Vec<_>>(),
        )
        .expect_err("invalid db path");
        assert_eq!(error.detail(), "invalid account db path", "case={case}");
    }

    let sqlite_dir_url = format!("sqlite:{directory_text}");
    for (value, case) in [
        ("", "url-empty"),
        ("   ", "url-whitespace"),
        ("http://example.com/db", "url-http"),
        ("dynamodb://table", "url-dynamodb"),
        ("sqlite:", "url-sqlite-empty"),
        ("postgres://", "url-postgres-empty"),
        ("mysql://", "url-mysql-empty"),
        (sqlite_dir_url.as_str(), "url-sqlite-dir"),
    ] {
        let entries = console_dev_base();
        let error = parse_console(
            &entries
                .iter()
                .copied()
                .chain([(ENV_DATABASE_URL, value)])
                .collect::<Vec<_>>(),
        )
        .expect_err("invalid database url");
        assert_eq!(error.detail(), "invalid database url", "case={case}");
    }
}

#[test]
fn console_upstream_keys_are_optional_and_validated() {
    let config = parse_console(&console_dev_base()).expect("no keys is valid");
    assert_eq!(config.bind(), DEFAULT_CONSOLE_BIND, "case=empty-seed-ok");
    for (value, case) in [
        ("not-an-upstream-key", "bad shape"),
        (
            "oc_sk_abcdefghijklmnop,,oc_sk_qrstuvwx12345678",
            "empty item",
        ),
    ] {
        let entries = console_dev_base();
        let error = parse_console(
            &entries
                .iter()
                .copied()
                .chain([(ENV_UPSTREAM_KEYS, value)])
                .collect::<Vec<_>>(),
        )
        .expect_err("malformed key config");
        assert_eq!(error.detail(), "malformed upstream key", "case={case}");
    }
}

#[test]
fn console_dev_bootstrap_defaults_and_clerk_mode_rules() {
    let config = parse_console(&console_dev_base()).expect("dev config");
    assert_eq!(config.bind(), DEFAULT_CONSOLE_BIND, "case=dev-ok");

    // Dev mode conflicts with any Clerk variable (including publishable key).
    for (key, value, case) in [
        (
            ENV_CLERK_PUBLISHABLE_KEY,
            "pk_test_bXktYXBwLmNsZXJrLmFjY291bnRzLmRldiQ=",
            "conflict-publishable-key",
        ),
        (
            ENV_CLERK_FRONTEND_API,
            "https://clerk.example.test",
            "conflict-frontend-api",
        ),
    ] {
        let conflict = vec![
            (ENV_SERVICE_TOKEN_PROXY, TOKEN),
            (ENV_DEV_AUTH_EMAIL, DEV_EMAIL),
            (key, value),
        ];
        let error = parse_console(&conflict).expect_err("dev+clerk conflict");
        assert_eq!(
            error.detail(),
            "dev auth conflicts with clerk config",
            "case={case}"
        );
    }

    // Minimal Clerk mode requires publishable key, secret key, and bootstrap admin.
    let minimal_clerk = [
        (ENV_SERVICE_TOKEN_PROXY, TOKEN),
        (
            ENV_CLERK_PUBLISHABLE_KEY,
            "pk_test_bXktYXBwLmNsZXJrLmFjY291bnRzLmRldiQ=",
        ),
        (ENV_CLERK_SECRET_KEY, "sk_test_secret"),
        (ENV_BOOTSTRAP_ADMIN_EMAILS, "admin@example.com"),
    ];
    assert!(
        parse_console(&minimal_clerk).is_ok(),
        "case=minimal-clerk-loads"
    );

    // Clerk mode with explicit overrides still requires a bootstrap admin.
    let clerk = [
        (ENV_SERVICE_TOKEN_PROXY, TOKEN),
        (ENV_CLERK_FRONTEND_API, "https://clerk.example.test"),
        (ENV_CLERK_BACKEND_API, "https://clerk.example.test"),
        (ENV_CLERK_SECRET_KEY, "sk_test_secret"),
        (
            ENV_CLERK_SIGN_IN_URL,
            "https://accounts.example.test/sign-in",
        ),
    ];
    let error = parse_console(&clerk).expect_err("missing bootstrap admin");
    assert_eq!(
        error.detail(),
        "missing bootstrap admin emails",
        "case=bootstrap-required"
    );
    let entries = clerk
        .iter()
        .copied()
        .chain([(ENV_BOOTSTRAP_ADMIN_EMAILS, "admin@example.com")])
        .collect::<Vec<_>>();
    assert!(parse_console(&entries).is_ok(), "case=full-clerk-loads");
}

// ---- proxy config ----

#[test]
fn proxy_minimal_config_defaults_to_loopback_console() {
    let config =
        parse_proxy(&[(ENV_SERVICE_TOKEN_PROXY, TOKEN)]).expect("minimal proxy config loads");
    assert_eq!(config.edge_bind(), DEFAULT_EDGE_BIND, "case=default-edge");
    assert_eq!(
        config.console_url(),
        DEFAULT_CONSOLE_SERVICE_URL,
        "case=default-console-url"
    );
    assert_eq!(
        config.console_url(),
        "http://127.0.0.1:8081",
        "case=exact-url"
    );
}

#[test]
fn proxy_console_url_and_interval_validation() {
    let entries = vec![
        (ENV_SERVICE_TOKEN_PROXY, TOKEN),
        (ENV_CONSOLE_SERVICE_URL, "https://console.example.test"),
        (ENV_POOL_SYNC_INTERVAL_SECS, "30"),
        (ENV_METER_POLL_INTERVAL_SECS, "15"),
    ];
    let config = parse_proxy(&entries).expect("valid proxy config");
    assert_eq!(
        config.console_url(),
        "https://console.example.test",
        "case=https-console"
    );
    let plaintext = parse_proxy(&[
        (ENV_SERVICE_TOKEN_PROXY, TOKEN),
        (ENV_CONSOLE_SERVICE_URL, "http://10.0.0.5:8081"),
    ])
    .expect("plaintext console url is deployer concern");
    assert_eq!(plaintext.console_url(), "http://10.0.0.5:8081");
    let error = parse_proxy(&[
        (ENV_SERVICE_TOKEN_PROXY, TOKEN),
        (ENV_CONSOLE_SERVICE_URL, "not-a-url"),
    ])
    .expect_err("invalid console url");
    assert_eq!(error.detail(), "invalid console service url");
    for (key, case) in [
        (ENV_POOL_SYNC_INTERVAL_SECS, "sync interval"),
        (ENV_METER_POLL_INTERVAL_SECS, "meter interval"),
    ] {
        let entries = vec![(ENV_SERVICE_TOKEN_PROXY, TOKEN), (key, "0")];
        let error = parse_proxy(&entries).expect_err("bad interval");
        assert_eq!(error.detail(), "invalid interval", "case={case}");
    }
}

#[test]
fn proxy_requires_proxy_service_token_without_legacy_fallback() {
    for (entries, case) in [
        (vec![], "missing"),
        (vec![("OCP_SERVICE_TOKEN", TOKEN)], "legacy token ignored"),
    ] {
        let error = parse_proxy(&entries).expect_err("token required");
        assert_eq!(error.detail(), "missing service token", "case={case}");
    }
    let error =
        parse_proxy(&[(ENV_SERVICE_TOKEN_PROXY, "too-short")]).expect_err("short token rejected");
    assert_eq!(error.detail(), "service token too short", "case=short");
    let error = parse_proxy(&[
        (ENV_SERVICE_TOKEN_PROXY, TOKEN),
        (ENV_EDGE_BIND, "not-an-address"),
    ])
    .expect_err("bad bind");
    assert_eq!(error.detail(), "invalid edge bind address", "case=bind");
}
