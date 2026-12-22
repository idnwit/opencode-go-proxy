use ocp_storage_contract::StorageError;

pub(crate) fn map_error(error: toasty::Error) -> StorageError {
    if error.is_record_not_found() {
        return StorageError::NotFound;
    }
    // A retryable transaction conflict: MySQL deadlock (1213) or PostgreSQL
    // serialization failure (40001). Nothing of the transaction was applied.
    if error.is_serialization_failure() || is_unique_violation(&error) {
        return StorageError::Conflict;
    }
    StorageError::Unavailable
}

fn is_unique_violation(error: &toasty::Error) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(err) = current {
        if message_is_unique_violation(&err.to_string()) {
            return true;
        }
        current = err.source();
    }
    false
}

fn message_is_unique_violation(msg: &str) -> bool {
    msg.contains("UNIQUE constraint failed")
        || msg.contains("PRIMARY KEY constraint failed")
        || msg.contains("duplicate key value violates unique constraint")
        || msg.contains("23505")
        || msg.contains("Duplicate entry")
        || msg.contains("ERROR 1062")
}

#[cfg(test)]
mod tests {
    use ocp_storage_contract::StorageError;

    use super::{map_error, message_is_unique_violation};

    #[test]
    fn retryable_transaction_failure_maps_to_conflict() {
        let deadlock = toasty_core::Error::serialization_failure("Deadlock found");
        assert_eq!(map_error(deadlock), StorageError::Conflict);
    }

    #[test]
    fn detects_unique_violations_across_dialects() {
        for msg in [
            "UNIQUE constraint failed: upstream_keys.secret",
            "PRIMARY KEY constraint failed: members.id",
            "db error: ERROR: duplicate key value violates unique constraint \"teams_name_key\"",
            "SQLSTATE 23505: unique violation",
            "ERROR 1062 (23000): Duplicate entry 'red' for key 'teams.name'",
            "Server error: `ERROR 1062 (23000)`",
        ] {
            assert!(message_is_unique_violation(msg), "expected match: {msg}");
        }
    }

    #[test]
    fn ignores_non_unique_errors() {
        for msg in [
            "connection refused",
            "no such table: members",
            "deadlock detected",
            "timeout waiting for connection",
        ] {
            assert!(!message_is_unique_violation(msg), "unexpected match: {msg}");
        }
    }
}
