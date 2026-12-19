use std::path::PathBuf;

use ocp_storage_contract::StorageError;

/// SQL backend dialect selected by a database URI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatabaseDialect {
    Sqlite,
    Postgres,
    Mysql,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DatabaseTarget {
    SqliteMemory,
    SqliteFile(PathBuf),
    Postgres(String),
    Mysql(String),
}

fn sqlite_file_target(rest: &str) -> Result<DatabaseTarget, StorageError> {
    if rest.is_empty() || rest.ends_with('/') {
        return Err(StorageError::InvalidInput);
    }
    Ok(DatabaseTarget::SqliteFile(PathBuf::from(rest)))
}

/// Parses the sqlite URI family; `None` means the URI is not sqlite at all.
fn parse_sqlite_target(trimmed: &str) -> Option<Result<DatabaseTarget, StorageError>> {
    if matches!(trimmed, "sqlite::memory:" | "sqlite://:memory:") {
        return Some(Ok(DatabaseTarget::SqliteMemory));
    }
    if let Some(rest) = trimmed.strip_prefix("sqlite://") {
        return Some(sqlite_file_target(rest));
    }
    let rest = trimmed.strip_prefix("sqlite:")?;
    if rest == ":memory:" {
        return Some(Ok(DatabaseTarget::SqliteMemory));
    }
    Some(sqlite_file_target(rest))
}

type RemoteCtor = fn(String) -> DatabaseTarget;

const REMOTE_SCHEMES: &[(&[&str], RemoteCtor)] = &[
    (&["postgres://", "postgresql://"], DatabaseTarget::Postgres),
    (&["mysql://"], DatabaseTarget::Mysql),
];

fn parse_remote_target(trimmed: &str) -> Result<DatabaseTarget, StorageError> {
    for (prefixes, ctor) in REMOTE_SCHEMES {
        let Some(rest) = prefixes
            .iter()
            .find_map(|prefix| trimmed.strip_prefix(prefix))
        else {
            continue;
        };
        if rest.is_empty() || trimmed.chars().any(char::is_whitespace) {
            return Err(StorageError::InvalidInput);
        }
        return Ok(ctor(trimmed.to_owned()));
    }
    Err(StorageError::InvalidInput)
}

pub(crate) fn parse_target(uri: &str) -> Result<DatabaseTarget, StorageError> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return Err(StorageError::InvalidInput);
    }
    if let Some(target) = parse_sqlite_target(trimmed) {
        return target;
    }
    parse_remote_target(trimmed)
}

/// Validates a database URI and returns the selected SQL dialect.
pub fn parse_dialect(uri: &str) -> Result<DatabaseDialect, StorageError> {
    match parse_target(uri)? {
        DatabaseTarget::SqliteMemory | DatabaseTarget::SqliteFile(_) => Ok(DatabaseDialect::Sqlite),
        DatabaseTarget::Postgres(_) => Ok(DatabaseDialect::Postgres),
        DatabaseTarget::Mysql(_) => Ok(DatabaseDialect::Mysql),
    }
}

/// Returns the local filesystem path when `uri` points to a file-backed SQLite database.
pub fn sqlite_file_path(uri: &str) -> Option<PathBuf> {
    match parse_target(uri).ok()? {
        DatabaseTarget::SqliteFile(path) => Some(path),
        _ => None,
    }
}

/// Redacts embedded userinfo credentials from `scheme://user:pass@host/...` database URIs.
pub fn redact_database_url(uri: &str) -> String {
    let trimmed = uri.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return trimmed.to_owned();
    };
    let (authority, tail) = match rest.find(['/', '?']) {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if let Some((_userinfo, host)) = authority.rsplit_once('@') {
        return format!("{scheme}://***@{host}{tail}");
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sqlite_variants() {
        assert_eq!(
            parse_target("sqlite::memory:"),
            Ok(DatabaseTarget::SqliteMemory)
        );
        assert_eq!(
            parse_target("sqlite://:memory:"),
            Ok(DatabaseTarget::SqliteMemory)
        );
        assert_eq!(
            parse_target("sqlite:rel/account.sqlite"),
            Ok(DatabaseTarget::SqliteFile(PathBuf::from(
                "rel/account.sqlite"
            )))
        );
        assert_eq!(
            parse_target("sqlite:///var/lib/ocp/account.sqlite"),
            Ok(DatabaseTarget::SqliteFile(PathBuf::from(
                "/var/lib/ocp/account.sqlite"
            )))
        );
        assert_eq!(
            parse_target("sqlite://rel/account.sqlite"),
            Ok(DatabaseTarget::SqliteFile(PathBuf::from(
                "rel/account.sqlite"
            )))
        );
        assert_eq!(
            parse_dialect("sqlite:ocp-account.sqlite"),
            Ok(DatabaseDialect::Sqlite)
        );
        assert_eq!(sqlite_file_path("sqlite::memory:"), None);
        assert_eq!(
            sqlite_file_path("sqlite:///tmp/test.sqlite"),
            Some(PathBuf::from("/tmp/test.sqlite"))
        );
    }

    #[test]
    fn parses_postgres_and_mysql() {
        assert_eq!(
            parse_target("postgres://user:pass@db.internal:5432/ocp"),
            Ok(DatabaseTarget::Postgres(
                "postgres://user:pass@db.internal:5432/ocp".to_owned()
            ))
        );
        assert_eq!(
            parse_dialect("postgresql://user@localhost/ocp?sslmode=require"),
            Ok(DatabaseDialect::Postgres)
        );
        assert_eq!(
            parse_target("mysql://user:pass@127.0.0.1:3306/ocp"),
            Ok(DatabaseTarget::Mysql(
                "mysql://user:pass@127.0.0.1:3306/ocp".to_owned()
            ))
        );
        assert_eq!(parse_dialect("mysql://host/db"), Ok(DatabaseDialect::Mysql));
        assert_eq!(sqlite_file_path("postgres://host/db"), None);
    }

    #[test]
    fn rejects_invalid_uris() {
        for bad in [
            "",
            "   ",
            "ocp-account.sqlite",
            "/tmp/ocp-account.sqlite",
            "http://example.com/db",
            "dynamodb://table",
            "sqlite:",
            "sqlite://",
            "sqlite:///tmp/",
            "sqlite:/tmp/",
            "postgres://",
            "postgresql://",
            "mysql://",
            "postgres://user:pass@host/db with space",
            "mysql://user:pass@host/\tdb",
        ] {
            assert_eq!(
                parse_target(bad),
                Err(StorageError::InvalidInput),
                "uri={bad}"
            );
            assert_eq!(
                parse_dialect(bad),
                Err(StorageError::InvalidInput),
                "dialect={bad}"
            );
        }
    }

    #[test]
    fn redacts_credentials_in_urls() {
        assert_eq!(
            redact_database_url("postgres://admin:s3cr3t@db.example.com:5432/ocp"),
            "postgres://***@db.example.com:5432/ocp"
        );
        assert_eq!(
            redact_database_url("mysql://user:p@ss@word@10.0.0.2:3306/ocp?tls=true"),
            "mysql://***@10.0.0.2:3306/ocp?tls=true"
        );
        assert_eq!(
            redact_database_url("postgres://db.example.com:5432/ocp"),
            "postgres://db.example.com:5432/ocp"
        );
        assert_eq!(
            redact_database_url("sqlite:///data/account.sqlite"),
            "sqlite:///data/account.sqlite"
        );
    }
}
