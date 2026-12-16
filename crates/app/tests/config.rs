//! Config validation tables and secret-redaction proof.

use ocp_app::{
    AppConfig, ConsoleAuth, ENV_ADMIN_KEYS, ENV_BOOTSTRAP_ADMIN_EMAILS, ENV_CLERK_BACKEND_API,
    ENV_CLERK_FRONTEND_API, ENV_CLERK_SECRET_KEY, ENV_CLERK_SIGN_IN_URL, ENV_CONSOLE_BIND,
    ENV_DEV_AUTH_EMAIL, ENV_EDGE_BIND, ENV_INJECT_INCLUDE_USAGE, ENV_PUBLIC_BASE_URL,
    ENV_UPSTREAM_BASE_URL, ENV_UPSTREAM_KEYS,
};

const UPSTREAM_KEY: &str = "oc_sk_testABC123456789";
const ADMIN_KEY: &str = "admin-static-secret";
const CLERK_SECRET: &str = "sk_test_secret";

fn valid_pairs() -> Vec<(String, String)> {
    [
        (ENV_EDGE_BIND, "127.0.0.1:18080"),
        (ENV_CONSOLE_BIND, "127.0.0.1:18081"),
        (ENV_PUBLIC_BASE_URL, "http://127.0.0.1:18081"),
        (ENV_UPSTREAM_BASE_URL, "http://127.0.0.1:19000"),
        (ENV_UPSTREAM_KEYS, UPSTREAM_KEY),
        (ENV_ADMIN_KEYS, ADMIN_KEY),
        (ENV_CLERK_FRONTEND_API, "http://127.0.0.1:19001"),
        (ENV_CLERK_BACKEND_API, "http://127.0.0.1:19001"),
        (ENV_CLERK_SECRET_KEY, CLERK_SECRET),
        (ENV_BOOTSTRAP_ADMIN_EMAILS, "admin@example.com"),
        (ENV_CLERK_SIGN_IN_URL, "https://clerk.example.test/sign-in"),
        (ENV_INJECT_INCLUDE_USAGE, "true"),
    ]
    .iter()
    .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
    .collect()
}

fn parse(pairs: &[(String, String)]) -> Result<AppConfig, ocp_app::AppError> {
    AppConfig::from_pairs(
        pairs
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    )
}

fn replace(pairs: &mut [(String, String)], key: &str, value: &str) {
    for pair in pairs.iter_mut() {
        if pair.0 == key {
            pair.1 = value.to_owned();
        }
    }
}

fn remove(pairs: &mut Vec<(String, String)>, key: &str) {
    pairs.retain(|pair| pair.0 != key);
}

#[test]
fn valid_config_loads() {
    let config = parse(&valid_pairs()).expect("valid config");
    assert_eq!(config.edge_http().bind(), "127.0.0.1:18080");
    assert_eq!(config.console_web().bind(), "127.0.0.1:18081");
    assert!(config.inject_include_usage());
}

#[test]
fn invalid_config_table_fails_closed() {
    let cases: [(&str, &str, Option<&str>, &str); 13] = [
        (
            "missing upstream keys",
            ENV_UPSTREAM_KEYS,
            None,
            "missing upstream keys",
        ),
        (
            "malformed upstream key",
            ENV_UPSTREAM_KEYS,
            Some("not-an-upstream-key"),
            "malformed upstream key",
        ),
        (
            "missing admin keys",
            ENV_ADMIN_KEYS,
            None,
            "missing admin keys",
        ),
        (
            "short admin key",
            ENV_ADMIN_KEYS,
            Some("short"),
            "admin key too short",
        ),
        (
            "insecure nonloopback public url",
            ENV_PUBLIC_BASE_URL,
            Some("http://console.example.test"),
            "invalid public base url",
        ),
        (
            "bad upstream url",
            ENV_UPSTREAM_BASE_URL,
            Some("not-a-url"),
            "invalid upstream base url",
        ),
        (
            "insecure nonloopback upstream url",
            ENV_UPSTREAM_BASE_URL,
            Some("http://upstream.example.test"),
            "invalid upstream base url",
        ),
        (
            "bad clerk url",
            ENV_CLERK_FRONTEND_API,
            Some("not-a-url"),
            "invalid clerk api url",
        ),
        (
            "missing bootstrap admins",
            ENV_BOOTSTRAP_ADMIN_EMAILS,
            None,
            "missing bootstrap admin emails",
        ),
        (
            "bad bootstrap email",
            ENV_BOOTSTRAP_ADMIN_EMAILS,
            Some("not-an-email"),
            "missing bootstrap admin emails",
        ),
        (
            "bad edge bind",
            ENV_EDGE_BIND,
            Some("not-an-address"),
            "invalid bind address",
        ),
        (
            "relative clerk sign-in url",
            ENV_CLERK_SIGN_IN_URL,
            Some("/sign-in"),
            "invalid clerk sign-in url",
        ),
        (
            "bad boolean",
            ENV_INJECT_INCLUDE_USAGE,
            Some("perhaps"),
            "invalid boolean configuration",
        ),
    ];
    for (case, key, value, detail) in cases {
        let mut pairs = valid_pairs();
        match value {
            Some(value) => replace(&mut pairs, key, value),
            None => remove(&mut pairs, key),
        }
        let error = parse(&pairs).expect_err("config must fail");
        assert_eq!(error.detail(), detail, "case={case}");
        assert_eq!(error.code(), "invalid_app_config", "case={case}");
    }
}

#[test]
fn clerk_sign_in_url_accepts_redirect_query() {
    let mut pairs = valid_pairs();
    replace(
        &mut pairs,
        ENV_CLERK_SIGN_IN_URL,
        "https://accounts.example.test/sign-in?redirect_url=https%3A%2F%2Fconsole.example.test",
    );
    assert!(parse(&pairs).is_ok(), "case=redirect query");
}

#[test]
fn upstream_key_shape_matches_admin_boundary() {
    let cases = [
        ("oc_sk_abcdefghijklmnop", true),
        ("oc_sk_abcd1234-EFGH_ijkl", true),
        ("oc_sk_short", false),
        ("oc_sk_abcdefghijklmn p", false),
    ];
    for (key, valid) in cases {
        let mut pairs = valid_pairs();
        replace(&mut pairs, ENV_UPSTREAM_KEYS, key);
        assert_eq!(parse(&pairs).is_ok(), valid, "case={key}");
    }
}

#[test]
fn comma_lists_reject_empty_entries() {
    let mut pairs = valid_pairs();
    replace(
        &mut pairs,
        ENV_UPSTREAM_KEYS,
        "oc_sk_abcdefghijklmnop,,oc_sk_qrstuvwx12345678",
    );
    let error = parse(&pairs).expect_err("empty list item must fail");
    assert_eq!(error.detail(), "missing upstream keys");
}

/// Dev-mode pairs: drops every Clerk variable, keeps bootstrap admins.
fn dev_pairs() -> Vec<(String, String)> {
    let mut pairs = valid_pairs();
    for key in [
        ENV_CLERK_FRONTEND_API,
        ENV_CLERK_BACKEND_API,
        ENV_CLERK_SECRET_KEY,
        ENV_CLERK_SIGN_IN_URL,
    ] {
        remove(&mut pairs, key);
    }
    pairs.push((ENV_DEV_AUTH_EMAIL.to_owned(), "dev@example.com".to_owned()));
    pairs
}

#[test]
fn dev_auth_only_config_loads() {
    let config = parse(&dev_pairs()).expect("dev-only config is valid");
    match config.auth() {
        ConsoleAuth::Dev(dev) => {
            assert_eq!(dev.email(), "dev@example.com", "case=dev email");
            assert_eq!(
                dev.bootstrap_admin_emails(),
                &["admin@example.com".to_owned()],
                "case=bootstrap admins still apply"
            );
        }
        ConsoleAuth::Clerk(_) => panic!("case=dev mode must not resolve clerk"),
    }
    assert!(config.console_web().dev_auth(), "case=web config dev flag");
}

#[test]
fn dev_auth_with_any_clerk_config_fails_closed() {
    // `docs/specs/console/01-identity.md` dev-mode rule 3: combining dev auth
    // with real Clerk config is a config error.
    for (key, case) in [
        (ENV_CLERK_FRONTEND_API, "frontend api"),
        (ENV_CLERK_BACKEND_API, "backend api"),
        (ENV_CLERK_SECRET_KEY, "secret key"),
        (ENV_CLERK_SIGN_IN_URL, "sign-in url"),
    ] {
        let mut pairs = dev_pairs();
        let value = match key {
            ENV_CLERK_SECRET_KEY => CLERK_SECRET,
            ENV_CLERK_SIGN_IN_URL => "https://clerk.example.test/sign-in",
            _ => "https://clerk.example.test",
        };
        pairs.push((key.to_owned(), value.to_owned()));
        let error = parse(&pairs).expect_err("dev+clerk must fail closed");
        assert_eq!(
            error.detail(),
            "dev auth conflicts with clerk config",
            "case={case}"
        );
    }
    // The full Clerk set is equally invalid.
    let mut pairs = valid_pairs();
    pairs.push((ENV_DEV_AUTH_EMAIL.to_owned(), "dev@example.com".to_owned()));
    let error = parse(&pairs).expect_err("dev+full clerk must fail");
    assert_eq!(error.detail(), "dev auth conflicts with clerk config");
}

#[test]
fn dev_auth_validation_matrix() {
    let cases = [
        ("", "missing clerk frontend api", "empty means absent"),
        ("not-an-email", "invalid dev auth email", "malformed email"),
        ("dev@example.com", "", "valid email loads"),
    ];
    for (email, detail, case) in cases {
        let mut pairs = dev_pairs();
        replace(&mut pairs, ENV_DEV_AUTH_EMAIL, email);
        let result = parse(&pairs);
        if detail.is_empty() {
            assert!(result.is_ok(), "case={case}");
        } else {
            assert_eq!(
                result.expect_err("must fail").detail(),
                detail,
                "case={case}"
            );
        }
    }
}

#[test]
fn neither_dev_auth_nor_clerk_fails_closed() {
    let mut pairs = valid_pairs();
    for key in [
        ENV_CLERK_FRONTEND_API,
        ENV_CLERK_BACKEND_API,
        ENV_CLERK_SECRET_KEY,
        ENV_CLERK_SIGN_IN_URL,
    ] {
        remove(&mut pairs, key);
    }
    let error = parse(&pairs).expect_err("no identity config must fail");
    assert_eq!(error.detail(), "missing clerk frontend api");
}

#[test]
fn secrets_are_redacted_in_debug() {
    let config = parse(&valid_pairs()).expect("valid config");
    let rendered = format!("{config:?}");
    for (secret, case) in [
        (UPSTREAM_KEY, "upstream key"),
        (ADMIN_KEY, "admin key"),
        (CLERK_SECRET, "clerk secret"),
    ] {
        assert!(!rendered.contains(secret), "case={case}");
    }
    assert!(rendered.contains("<redacted>"), "case=redaction marker");
}

// ---- Remote-mode (three-service) configuration ----

fn remote_pairs() -> Vec<(String, String)> {
    let mut pairs = valid_pairs();
    pairs.push((
        "OCP_ACCOUNT_SERVICE_URL".to_owned(),
        "http://127.0.0.1:8082".to_owned(),
    ));
    pairs.push((
        "OCP_SERVICE_TOKEN".to_owned(),
        "0123456789abcdef0123456789abcdef".to_owned(),
    ));
    pairs
}

#[test]
fn remote_mode_loads_when_both_present() {
    let config = parse(&remote_pairs()).expect("remote config");
    let account = config.account_service().expect("remote mode selected");
    assert_eq!(account.url(), "http://127.0.0.1:8082", "case=url");
    assert_eq!(account.sync_interval_secs(), 10, "case=default-interval");
}

#[test]
fn proxy_pair_token_loads_without_legacy_token() {
    let mut pairs = valid_pairs();
    pairs.push((
        "OCP_ACCOUNT_SERVICE_URL".to_owned(),
        "http://127.0.0.1:8082".to_owned(),
    ));
    pairs.push((
        "OCP_SERVICE_TOKEN_PROXY".to_owned(),
        "0123456789abcdef0123456789abcdef".to_owned(),
    ));
    let config = parse(&pairs).expect("proxy pair token config");
    assert!(
        config.account_service().is_some(),
        "case=pair-token-selects-remote"
    );
}

#[test]
fn in_process_mode_when_both_absent() {
    let config = parse(&valid_pairs()).expect("in-process config");
    assert!(config.account_service().is_none(), "case=in-process");
}

#[test]
fn url_without_token_is_a_config_error() {
    let mut pairs = valid_pairs();
    pairs.push((
        "OCP_ACCOUNT_SERVICE_URL".to_owned(),
        "http://127.0.0.1:8082".to_owned(),
    ));
    let error = parse(&pairs).expect_err("must reject");
    assert!(
        matches!(error, ocp_app::AppError::Config("missing service token")),
        "case=url-without-token got={error:?}"
    );
}

#[test]
fn token_without_url_is_a_config_error() {
    let mut pairs = valid_pairs();
    pairs.push((
        "OCP_SERVICE_TOKEN".to_owned(),
        "0123456789abcdef0123456789abcdef".to_owned(),
    ));
    let error = parse(&pairs).expect_err("must reject");
    assert!(
        matches!(
            error,
            ocp_app::AppError::Config("missing account service url")
        ),
        "case=token-without-url got={error:?}"
    );
}

#[test]
fn short_service_token_is_a_config_error() {
    let mut pairs = remote_pairs();
    replace(&mut pairs, "OCP_SERVICE_TOKEN", "too-short");
    let error = parse(&pairs).expect_err("must reject");
    assert!(
        matches!(error, ocp_app::AppError::Config("service token too short")),
        "case=short-token got={error:?}"
    );
}

#[test]
fn plaintext_remote_url_over_network_is_a_config_error() {
    // docs/specs/core/06-account-service.md inter-service rule 3: key
    // material crosses this channel, so plaintext off-loopback never boots.
    let mut pairs = remote_pairs();
    replace(
        &mut pairs,
        "OCP_ACCOUNT_SERVICE_URL",
        "http://10.0.0.5:8082",
    );
    let error = parse(&pairs).expect_err("must reject");
    assert!(
        matches!(
            error,
            ocp_app::AppError::Config("invalid account service url")
        ),
        "case=plaintext-network got={error:?}"
    );
}

#[test]
fn remote_mode_does_not_require_upstream_keys() {
    let mut pairs = remote_pairs();
    remove(&mut pairs, ENV_UPSTREAM_KEYS);
    let config = parse(&pairs).expect("remote mode needs no upstream keys");
    assert!(config.account_service().is_some(), "case=remote");
}

#[test]
fn sync_interval_parses_and_validates() {
    let mut pairs = remote_pairs();
    pairs.push(("OCP_POOL_SYNC_INTERVAL_SECS".to_owned(), "30".to_owned()));
    let config = parse(&pairs).expect("valid interval");
    assert_eq!(
        config
            .account_service()
            .expect("remote")
            .sync_interval_secs(),
        30,
        "case=custom-interval"
    );
    let mut bad = remote_pairs();
    bad.push(("OCP_POOL_SYNC_INTERVAL_SECS".to_owned(), "zero".to_owned()));
    assert!(parse(&bad).is_err(), "case=bad-interval");
}

#[test]
fn debug_redacts_service_token() {
    let config = parse(&remote_pairs()).expect("remote config");
    let debug = format!("{config:?}");
    assert!(
        !debug.contains("0123456789abcdef"),
        "case=token-redacted got={debug}"
    );
}
