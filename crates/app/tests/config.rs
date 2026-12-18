//! Single-process app config validation tables and secret-redaction proof.

use ocp_app::{
    AppConfig, ConsoleAuth, DEFAULT_CLERK_BACKEND_API, ENV_BOOTSTRAP_ADMIN_EMAILS,
    ENV_CLERK_BACKEND_API, ENV_CLERK_FRONTEND_API, ENV_CLERK_PUBLISHABLE_KEY, ENV_CLERK_SECRET_KEY,
    ENV_CLERK_SIGN_IN_URL, ENV_CONSOLE_BIND, ENV_DEV_AUTH_EMAIL, ENV_EDGE_BIND,
    ENV_INJECT_INCLUDE_USAGE, ENV_PUBLIC_BASE_URL, ENV_UPSTREAM_BASE_URL, ENV_UPSTREAM_KEYS,
};

const UPSTREAM_KEY: &str = "oc_sk_testABC123456789";
const CLERK_SECRET: &str = "sk_test_secret";
const CLERK_PK_DEV: &str = "pk_test_bXktYXBwLmNsZXJrLmFjY291bnRzLmRldiQ=";
const CLERK_PK_PROD: &str = "pk_live_Y2xlcmsuZXhhbXBsZS50ZXN0JA==";
const CLERK_PK_CUSTOM_HOST: &str = "pk_live_YXV0aC5leGFtcGxlLnRlc3Qk";

fn valid_pairs() -> Vec<(String, String)> {
    [
        (ENV_EDGE_BIND, "127.0.0.1:18080"),
        (ENV_CONSOLE_BIND, "127.0.0.1:18081"),
        (ENV_PUBLIC_BASE_URL, "http://127.0.0.1:18081"),
        (ENV_UPSTREAM_BASE_URL, "http://127.0.0.1:19000"),
        (ENV_UPSTREAM_KEYS, UPSTREAM_KEY),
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
    let cases: [(&str, &str, Option<&str>, &str); 11] = [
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
fn upstream_key_shape_matches_boundary() {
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
fn dev_auth_bootstrap_admin_defaults_to_dev_email() {
    let mut pairs = dev_pairs();
    remove(&mut pairs, ENV_BOOTSTRAP_ADMIN_EMAILS);
    let config = parse(&pairs).expect("dev config without bootstrap admins");
    match config.auth() {
        ConsoleAuth::Dev(dev) => assert_eq!(
            dev.bootstrap_admin_emails(),
            &["dev@example.com".to_owned()],
            "case=dev email is bootstrap admin"
        ),
        ConsoleAuth::Clerk(_) => panic!("case=dev mode"),
    }
}

#[test]
fn dev_auth_with_any_clerk_config_fails_closed() {
    for (key, case) in [
        (ENV_CLERK_PUBLISHABLE_KEY, "publishable key"),
        (ENV_CLERK_FRONTEND_API, "frontend api"),
        (ENV_CLERK_BACKEND_API, "backend api"),
        (ENV_CLERK_SECRET_KEY, "secret key"),
        (ENV_CLERK_SIGN_IN_URL, "sign-in url"),
    ] {
        let mut pairs = dev_pairs();
        let value = match key {
            ENV_CLERK_PUBLISHABLE_KEY => CLERK_PK_DEV,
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
    let mut pairs = valid_pairs();
    pairs.push((ENV_DEV_AUTH_EMAIL.to_owned(), "dev@example.com".to_owned()));
    let error = parse(&pairs).expect_err("dev+full clerk must fail");
    assert_eq!(error.detail(), "dev auth conflicts with clerk config");
}

#[test]
fn dev_auth_validation_matrix() {
    let cases = [
        ("", "missing clerk publishable key", "empty means absent"),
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
        ENV_CLERK_PUBLISHABLE_KEY,
        ENV_CLERK_FRONTEND_API,
        ENV_CLERK_BACKEND_API,
        ENV_CLERK_SECRET_KEY,
        ENV_CLERK_SIGN_IN_URL,
    ] {
        remove(&mut pairs, key);
    }
    let error = parse(&pairs).expect_err("no identity config must fail");
    assert_eq!(error.detail(), "missing clerk publishable key");
}

#[test]
fn minimal_clerk_prod_config_derives_urls_and_defaults() {
    let pairs = [
        (ENV_UPSTREAM_KEYS, UPSTREAM_KEY),
        (ENV_PUBLIC_BASE_URL, "https://console.example.test"),
        (ENV_CLERK_PUBLISHABLE_KEY, CLERK_PK_PROD),
        (ENV_CLERK_SECRET_KEY, "sk_live_secret"),
        (ENV_BOOTSTRAP_ADMIN_EMAILS, "admin@example.com"),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
    .collect::<Vec<_>>();

    let config = parse(&pairs).expect("minimal clerk prod config");
    match config.auth() {
        ConsoleAuth::Clerk(clerk) => {
            assert_eq!(clerk.frontend_api(), "https://clerk.example.test");
            assert_eq!(clerk.backend_api(), DEFAULT_CLERK_BACKEND_API);
        }
        ConsoleAuth::Dev(_) => panic!("expected clerk mode"),
    }
    assert_eq!(
        config.console_web().clerk_frontend_api(),
        "https://clerk.example.test"
    );
    assert_eq!(
        config.console_web().sign_in_url(),
        "https://accounts.example.test/sign-in?redirect_url=https%3A%2F%2Fconsole.example.test"
    );
}

#[test]
fn minimal_clerk_dev_config_derives_accounts_dev_sign_in_url() {
    let pairs = [
        (ENV_UPSTREAM_KEYS, UPSTREAM_KEY),
        (ENV_CLERK_PUBLISHABLE_KEY, CLERK_PK_DEV),
        (ENV_CLERK_SECRET_KEY, CLERK_SECRET),
        (ENV_BOOTSTRAP_ADMIN_EMAILS, "admin@example.com"),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
    .collect::<Vec<_>>();

    let config = parse(&pairs).expect("minimal clerk dev config");
    match config.auth() {
        ConsoleAuth::Clerk(clerk) => {
            assert_eq!(clerk.frontend_api(), "https://my-app.clerk.accounts.dev");
            assert_eq!(clerk.backend_api(), DEFAULT_CLERK_BACKEND_API);
        }
        ConsoleAuth::Dev(_) => panic!("expected clerk mode"),
    }
    assert_eq!(
        config.console_web().sign_in_url(),
        "https://my-app.accounts.dev/sign-in?redirect_url=http%3A%2F%2F127.0.0.1%3A8081"
    );
}

#[test]
fn clerk_explicit_overrides_take_precedence_over_publishable_key() {
    let pairs = [
        (ENV_UPSTREAM_KEYS, UPSTREAM_KEY),
        (ENV_CLERK_PUBLISHABLE_KEY, CLERK_PK_DEV),
        (ENV_CLERK_SECRET_KEY, CLERK_SECRET),
        (ENV_BOOTSTRAP_ADMIN_EMAILS, "admin@example.com"),
        (ENV_CLERK_FRONTEND_API, "http://127.0.0.1:19001"),
        (ENV_CLERK_BACKEND_API, "http://127.0.0.1:19002/v1"),
        (
            ENV_CLERK_SIGN_IN_URL,
            "https://custom.example.test/sign-in?foo=bar",
        ),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
    .collect::<Vec<_>>();

    let config = parse(&pairs).expect("overrides should apply");
    match config.auth() {
        ConsoleAuth::Clerk(clerk) => {
            assert_eq!(clerk.frontend_api(), "http://127.0.0.1:19001");
            assert_eq!(clerk.backend_api(), "http://127.0.0.1:19002/v1");
        }
        ConsoleAuth::Dev(_) => panic!("expected clerk mode"),
    }
    assert_eq!(
        config.console_web().sign_in_url(),
        "https://custom.example.test/sign-in?foo=bar"
    );
}

#[test]
fn clerk_key_validation_and_env_mismatch_fail_closed() {
    let base = |pk: &str, sk: &str| {
        [
            (ENV_UPSTREAM_KEYS, UPSTREAM_KEY),
            (ENV_CLERK_PUBLISHABLE_KEY, pk),
            (ENV_CLERK_SECRET_KEY, sk),
            (ENV_BOOTSTRAP_ADMIN_EMAILS, "admin@example.com"),
        ]
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect::<Vec<_>>()
    };

    for (case, pk, sk, expected_detail) in [
        (
            "test pk with live sk",
            CLERK_PK_DEV,
            "sk_live_secret",
            "clerk key environment mismatch",
        ),
        (
            "live pk with test sk",
            CLERK_PK_PROD,
            "sk_test_secret",
            "clerk key environment mismatch",
        ),
        (
            "malformed publishable key",
            "pk_test_not-valid",
            CLERK_SECRET,
            "invalid clerk publishable key",
        ),
        (
            "secret without prefix",
            CLERK_PK_DEV,
            "plain_secret",
            "invalid clerk secret",
        ),
        (
            "secret with empty body",
            CLERK_PK_DEV,
            "sk_test_",
            "invalid clerk secret",
        ),
    ] {
        let error = parse(&base(pk, sk)).expect_err("must fail closed");
        assert_eq!(error.detail(), expected_detail, "case={case}");
    }
}

#[test]
fn clerk_nonstandard_fapi_without_sign_in_url_fails_closed() {
    let custom_host = [
        (ENV_UPSTREAM_KEYS, UPSTREAM_KEY),
        (ENV_CLERK_PUBLISHABLE_KEY, CLERK_PK_CUSTOM_HOST),
        (ENV_CLERK_SECRET_KEY, "sk_live_secret"),
        (ENV_BOOTSTRAP_ADMIN_EMAILS, "admin@example.com"),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
    .collect::<Vec<_>>();
    let error = parse(&custom_host).expect_err("custom FAPI needs sign-in url");
    assert_eq!(error.detail(), "missing clerk sign-in url");

    let loopback = [
        (ENV_UPSTREAM_KEYS, UPSTREAM_KEY),
        (ENV_CLERK_FRONTEND_API, "http://127.0.0.1:19001"),
        (ENV_CLERK_SECRET_KEY, CLERK_SECRET),
        (ENV_BOOTSTRAP_ADMIN_EMAILS, "admin@example.com"),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
    .collect::<Vec<_>>();
    let error = parse(&loopback).expect_err("loopback FAPI needs sign-in url");
    assert_eq!(error.detail(), "missing clerk sign-in url");
}

#[test]
fn secrets_are_redacted_in_debug() {
    let config = parse(&valid_pairs()).expect("valid config");
    let rendered = format!("{config:?}");
    for (secret, case) in [
        (UPSTREAM_KEY, "upstream key"),
        (CLERK_SECRET, "clerk secret"),
    ] {
        assert!(!rendered.contains(secret), "case={case}");
    }
    assert!(rendered.contains("<redacted>"), "case=redaction marker");
}
