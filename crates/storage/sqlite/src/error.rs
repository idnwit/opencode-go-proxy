use ocp_storage_contract::StorageError;

pub(crate) fn map_error(error: toasty::Error) -> StorageError {
    if error.is_record_not_found() {
        return StorageError::NotFound;
    }
    if is_unique_violation(&error) {
        return StorageError::Conflict;
    }
    StorageError::Unavailable
}

fn is_unique_violation(error: &toasty::Error) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(err) = current {
        if err.to_string().contains("UNIQUE constraint failed") {
            return true;
        }
        current = err.source();
    }
    false
}
