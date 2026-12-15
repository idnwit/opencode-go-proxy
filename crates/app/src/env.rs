//! Environment key/value extraction helpers.

use std::collections::HashMap;

use crate::AppError;

pub(crate) fn optional(vars: &HashMap<String, String>, key: &str, default: &str) -> String {
    vars.get(key)
        .filter(|value| !value.trim().is_empty())
        .map_or_else(|| default.to_owned(), |value| value.trim().to_owned())
}

pub(crate) fn required(
    vars: &HashMap<String, String>,
    key: &str,
    detail: &'static str,
) -> Result<String, AppError> {
    vars.get(key)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or(AppError::Config(detail))
}

pub(crate) fn required_list(
    vars: &HashMap<String, String>,
    key: &str,
    detail: &'static str,
) -> Result<Vec<String>, AppError> {
    let raw = required(vars, key, detail)?;
    let values: Vec<String> = raw.split(',').map(|part| part.trim().to_owned()).collect();
    if values.iter().any(String::is_empty) {
        return Err(AppError::Config(detail));
    }
    Ok(values)
}

pub(crate) fn parse_bool(raw: Option<&str>, default: bool) -> Result<bool, AppError> {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        None => Ok(default),
        Some("true" | "1" | "yes") => Ok(true),
        Some("false" | "0" | "no") => Ok(false),
        Some(_) => Err(AppError::Config("invalid boolean configuration")),
    }
}
