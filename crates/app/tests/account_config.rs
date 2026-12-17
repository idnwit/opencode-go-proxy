//! Account-service binary configuration validation.

use ocp_app::{AccountBinConfig, AppError, DEFAULT_ACCOUNT_DB_PATH, ENV_ACCOUNT_DB_PATH};

const SERVICE_TOKEN_PROXY: &str = "account-config-proxy-token-32chars-min!";
const SERVICE_TOKEN_CONSOLE: &str = "account-config-console-token-32char-min!";
const ADMIN_KEY: &str = "account-config-machine-admin-key";

fn base_pairs() -> Vec<(String, String)> {
    [
        ("OCP_ACCOUNT_BIND", "127.0.0.1:0"),
        ("OCP_SERVICE_TOKEN_PROXY", SERVICE_TOKEN_PROXY),
        ("OCP_SERVICE_TOKEN_CONSOLE", SERVICE_TOKEN_CONSOLE),
        ("OCP_ADMIN_KEYS", ADMIN_KEY),
    ]
    .iter()
    .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
    .collect()
}

fn parse(pairs: &[(String, String)]) -> Result<AccountBinConfig, AppError> {
    AccountBinConfig::from_pairs(
        pairs
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    )
}

fn with_db_path(value: Option<&str>) -> Vec<(String, String)> {
    let mut pairs = base_pairs();
    match value {
        Some(value) => pairs.push((ENV_ACCOUNT_DB_PATH.to_owned(), value.to_owned())),
        None => pairs.retain(|pair| pair.0 != ENV_ACCOUNT_DB_PATH),
    }
    pairs
}

#[test]
fn db_path_defaults_to_account_sqlite() {
    let config = parse(&with_db_path(None)).expect("default config");
    assert_eq!(
        config.db_path(),
        DEFAULT_ACCOUNT_DB_PATH,
        "case=default-db-path"
    );
    assert_eq!(config.db_path(), "ocp-account.sqlite", "case=exact-default");
}

#[test]
fn db_path_accepts_custom_trimmed_path() {
    let config =
        parse(&with_db_path(Some("  /tmp/custom-account.sqlite  "))).expect("custom path config");
    assert_eq!(
        config.db_path(),
        "/tmp/custom-account.sqlite",
        "case=custom-db-path"
    );
}

#[test]
fn db_path_rejects_empty_whitespace_and_directory() {
    let directory = std::env::temp_dir();
    let directory_text = directory.to_str().expect("temp dir is UTF-8");
    let cases = [
        ("empty", "", "empty"),
        ("whitespace", "   ", "whitespace"),
        ("directory", directory_text, "directory"),
    ];
    for (name, value, case) in cases {
        let error = match parse(&with_db_path(Some(value))) {
            Ok(_) => panic!("case={case}"),
            Err(error) => error,
        };
        assert_eq!(
            error,
            AppError::Config("invalid account db path"),
            "case={case}"
        );
        assert_eq!(error.code(), "invalid_app_config", "case={name}");
    }
}
