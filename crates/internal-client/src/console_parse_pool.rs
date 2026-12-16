//! Parse-back of the admin key-pool wire view; split from
//! `console_parse.rs` for file size. Same fail-closed rule.

use ocp_console_usecases::{AdminPoolView, ConsoleError, PoolKeyRow};
use ocp_kernel_keypool::{DisableReason, KeyId, KeyLifecycle, MeterSnapshot, MeterStatus};
use serde_json::Value;

use crate::console_parse::{as_str, as_u64, err, field, opt_array, opt_u64};

fn parse_lifecycle(value: &Value) -> Result<KeyLifecycle, ConsoleError> {
    match as_str(value)? {
        "active" => Ok(KeyLifecycle::Active),
        "cooldown" => Ok(KeyLifecycle::Cooldown),
        "disabled" => Ok(KeyLifecycle::Disabled),
        _ => Err(err()),
    }
}

fn parse_disable_reason(value: &Value) -> Result<Option<DisableReason>, ConsoleError> {
    if value.is_null() {
        return Ok(None);
    }
    match as_str(value)? {
        "manual" => Ok(Some(DisableReason::Manual)),
        "invalid_credential" => Ok(Some(DisableReason::InvalidCredential)),
        _ => Err(err()),
    }
}

fn parse_meter(value: &Value) -> Result<Option<MeterSnapshot>, ConsoleError> {
    if value.is_null() {
        return Ok(None);
    }
    let status = match as_str(field(value, "status")?)? {
        "ok" => MeterStatus::Ok,
        "rate_limited" => MeterStatus::RateLimited,
        _ => return Err(err()),
    };
    let percent: u8 = as_u64(field(value, "percent")?)?
        .try_into()
        .map_err(|_| err())?;
    Ok(Some(MeterSnapshot::new(
        status,
        percent,
        as_u64(field(value, "resets_at_unix")?)?,
        as_u64(field(value, "observed_at_unix")?)?,
    )))
}

/// Parses the admin key-pool view response body.
pub fn parse_admin_pool(value: &Value) -> Result<AdminPoolView, ConsoleError> {
    let rows = opt_array(value, "rows")?
        .iter()
        .map(|row| {
            Ok(PoolKeyRow {
                key_id: KeyId::new(as_str(field(row, "key_id")?)?),
                masked: as_str(field(row, "masked")?)?.to_owned(),
                added_at_unix: as_u64(field(row, "added_at_unix")?)?,
                lifecycle: parse_lifecycle(field(row, "lifecycle")?)?,
                cooldown_remaining_secs: opt_u64(field(row, "cooldown_remaining_secs")?)?,
                disabled_reason: parse_disable_reason(field(row, "disabled_reason")?)?,
                sticky_sessions: as_u64(field(row, "sticky_sessions")?)?
                    .try_into()
                    .map_err(|_| err())?,
                rolling: parse_meter(field(row, "rolling")?)?,
                weekly: parse_meter(field(row, "weekly")?)?,
                monthly: parse_meter(field(row, "monthly")?)?,
                rate_limited_skip: field(row, "rate_limited_skip")?.as_bool().ok_or_else(err)?,
            })
        })
        .collect::<Result<Vec<_>, ConsoleError>>()?;
    let count =
        |key: &str| as_u64(field(value, key)?).and_then(|n| usize::try_from(n).map_err(|_| err()));
    Ok(AdminPoolView {
        rows,
        active: count("active")?,
        cooldown: count("cooldown")?,
        disabled: count("disabled")?,
        total: count("total")?,
        sticky_total: count("sticky_total")?,
        next_cooldown_in_secs: opt_u64(field(value, "next_cooldown_in_secs")?)?,
        invalid_credential: count("invalid_credential")?,
        manual: count("manual")?,
        last_known: field(value, "last_known")?.as_bool().ok_or_else(err)?,
    })
}
