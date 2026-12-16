//! Parse-back of the `/internal/console/` wire shapes into view types.
//!
//! The console-internal contract (`docs/specs/core/06-account-service.md`
//! member-and-admin rule 3) is private to the service pair and may change
//! whenever both deploy together; this module is the client-side mirror of
//! the server-side translation. Every parse fails closed: a shape mismatch
//! is a backend failure of the whole view, never a partially fabricated
//! screen — usage numbers are money-adjacent and half-parsed quota meters
//! would mislead members about their limits.

use ocp_console_usecases::{
    AdminFleetView, AdminMemberRow, AdminMemberView, AdminTeamRow, AdminTeamView, ConsoleError,
    DashboardView, DaySeriesRow, DimensionProgress, FleetMemberRow, HistoryPage, ModelRow, Period,
    QuotaSourceRow, QuotaSummary, RequestRow, TeamMemberRow, TokenRow, Totals,
};
use ocp_kernel_accounts::{DownstreamKeyId, Role, TeamId, UserId};
use ocp_kernel_metering::UsageStatus;
use ocp_kernel_quota::{Dimension, ModelId, QuotaBound, QuotaPolicy, UsageTotals, VirtualQuota};
use ocp_pipeline_core::ProtocolFamily;
use serde_json::Value;

pub(crate) fn err() -> ConsoleError {
    ConsoleError::Backend
}

pub(crate) fn as_u64(value: &Value) -> Result<u64, ConsoleError> {
    value.as_u64().ok_or_else(err)
}

pub(crate) fn as_str(value: &Value) -> Result<&str, ConsoleError> {
    value.as_str().ok_or_else(err)
}

pub(crate) fn field<'a>(value: &'a Value, key: &str) -> Result<&'a Value, ConsoleError> {
    value.get(key).ok_or_else(err)
}

pub(crate) fn opt_u64(value: &Value) -> Result<Option<u64>, ConsoleError> {
    if value.is_null() {
        return Ok(None);
    }
    Ok(Some(as_u64(value)?))
}

pub(crate) fn opt_string(value: &Value) -> Result<Option<String>, ConsoleError> {
    if value.is_null() {
        return Ok(None);
    }
    Ok(Some(as_str(value)?.to_owned()))
}

pub(crate) fn opt_array(value: &Value, key: &str) -> Result<Vec<Value>, ConsoleError> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(array) => array.as_array().cloned().ok_or_else(err),
    }
}

/// Reverse of `Dimension::wire_key`.
fn parse_dimension(key: &str) -> Result<Dimension, ConsoleError> {
    match key {
        "tokens.total" => Ok(Dimension::TokensTotal),
        "cost.total" => Ok(Dimension::CostTotal),
        _ => {
            if let Some(model) = key.strip_prefix("tokens.models.") {
                Ok(Dimension::TokensModel(
                    ModelId::new(model).map_err(|_| err())?,
                ))
            } else if let Some(model) = key.strip_prefix("cost.models.") {
                Ok(Dimension::CostModel(
                    ModelId::new(model).map_err(|_| err())?,
                ))
            } else {
                Err(err())
            }
        }
    }
}

fn parse_bound(value: &Value) -> Result<QuotaBound, ConsoleError> {
    match as_str(field(value, "kind")?)? {
        "unlimited" => Ok(QuotaBound::Unlimited),
        "finite" => Ok(QuotaBound::Finite(as_u64(field(value, "limit")?)?)),
        _ => Err(err()),
    }
}

fn parse_policy(value: &Value) -> Result<QuotaPolicy, ConsoleError> {
    let mut dimensions = std::collections::BTreeMap::new();
    for entry in opt_array(value, "dimensions")? {
        let dimension = parse_dimension(as_str(field(&entry, "dimension")?)?)?;
        dimensions.insert(dimension, parse_bound(field(&entry, "bound")?)?);
    }
    Ok(QuotaPolicy::from_dimensions(dimensions))
}

fn parse_virtual_quota(value: &Value) -> Result<VirtualQuota, ConsoleError> {
    let mut dimensions = std::collections::BTreeMap::new();
    for entry in opt_array(value, "dimensions")? {
        let dimension = parse_dimension(as_str(field(&entry, "dimension")?)?)?;
        dimensions.insert(dimension, parse_bound(field(&entry, "bound")?)?);
    }
    // The wire carries only whether sources exist; the composition itself is
    // server-side. One synthetic source preserves the has_sources semantic
    // exactly — source count is never rendered, only its zero/nonzero state.
    let has_sources = field(value, "has_sources")?.as_bool().ok_or_else(err)?;
    Ok(VirtualQuota::from_parts(
        dimensions,
        usize::from(has_sources),
    ))
}

fn parse_usage_totals(value: &Value) -> Result<UsageTotals, ConsoleError> {
    let mut dimensions = std::collections::BTreeMap::new();
    for entry in opt_array(value, "dimensions")? {
        let dimension = parse_dimension(as_str(field(&entry, "dimension")?)?)?;
        dimensions.insert(dimension, as_u64(field(&entry, "used")?)?);
    }
    Ok(UsageTotals::from_dimensions(dimensions))
}

fn parse_progress(value: &Value) -> Result<DimensionProgress, ConsoleError> {
    Ok(DimensionProgress {
        used: as_u64(field(value, "used")?)?,
        limit: opt_u64(field(value, "limit")?)?,
        percent: as_u64(field(value, "percent")?)?
            .try_into()
            .map_err(|_| err())?,
    })
}

fn parse_status(value: &Value) -> Result<UsageStatus, ConsoleError> {
    match as_str(value)? {
        "completed" => Ok(UsageStatus::Completed),
        "incomplete" => Ok(UsageStatus::Incomplete),
        "failed" => Ok(UsageStatus::Failed),
        _ => Err(err()),
    }
}

fn parse_protocol(value: &Value) -> Result<ProtocolFamily, ConsoleError> {
    match as_str(value)? {
        "messages" => Ok(ProtocolFamily::AnthropicMessages),
        "responses" => Ok(ProtocolFamily::OpenAiResponses),
        "chat-completions" => Ok(ProtocolFamily::OpenAiChatCompletions),
        _ => Err(err()),
    }
}

fn parse_request_row(value: &Value) -> Result<RequestRow, ConsoleError> {
    Ok(RequestRow {
        id: as_str(field(value, "id")?)?.to_owned(),
        timestamp_ms: as_u64(field(value, "timestamp_ms")?)?,
        status: parse_status(field(value, "status")?)?,
        model: opt_string(field(value, "model")?)?,
        protocol: parse_protocol(field(value, "protocol")?)?,
        input_tokens: opt_u64(field(value, "input_tokens")?)?,
        output_tokens: opt_u64(field(value, "output_tokens")?)?,
        reasoning_tokens: opt_u64(field(value, "reasoning_tokens")?)?,
        cache_read_tokens: opt_u64(field(value, "cache_read_tokens")?)?,
        cost_micro_usd: opt_u64(field(value, "cost_micro_usd")?)?,
        latency_ms: as_u64(field(value, "latency_ms")?)?,
        first_byte_ms: opt_u64(field(value, "first_byte_ms")?)?,
        downstream_key_id: as_str(field(value, "downstream_key_id")?)?.to_owned(),
        token_name: opt_string(field(value, "token_name")?)?,
        session_id: as_str(field(value, "session_id")?)?.to_owned(),
    })
}

fn parse_totals(value: &Value) -> Result<Totals, ConsoleError> {
    Ok(Totals {
        requests: as_u64(field(value, "requests")?)?,
        input_tokens: as_u64(field(value, "input_tokens")?)?,
        output_tokens: as_u64(field(value, "output_tokens")?)?,
        cost_micro_usd: as_u64(field(value, "cost_micro_usd")?)?,
    })
}

fn parse_model_row(value: &Value) -> Result<ModelRow, ConsoleError> {
    Ok(ModelRow {
        model: as_str(field(value, "model")?)?.to_owned(),
        requests: as_u64(field(value, "requests")?)?,
        tokens: as_u64(field(value, "tokens")?)?,
        cost_micro_usd: as_u64(field(value, "cost_micro_usd")?)?,
        share_percent: as_u64(field(value, "share_percent")?)?
            .try_into()
            .map_err(|_| err())?,
    })
}

fn parse_role(value: &Value) -> Result<Role, ConsoleError> {
    match as_str(value)? {
        "admin" => Ok(Role::Admin),
        "member" => Ok(Role::Member),
        _ => Err(err()),
    }
}

/// Parses one token row of the list response.
pub fn parse_token_row(value: &Value) -> Result<TokenRow, ConsoleError> {
    Ok(TokenRow {
        id: DownstreamKeyId::new(as_str(field(value, "id")?)?),
        name: as_str(field(value, "name")?)?.to_owned(),
        masked: as_str(field(value, "masked")?)?.to_owned(),
        created_at_unix: as_u64(field(value, "created_at_unix")?)?,
        last_used_at_unix: opt_u64(field(value, "last_used_at_unix")?)?,
        active: field(value, "active")?.as_bool().ok_or_else(err)?,
    })
}

/// Parses the token-list response body.
pub fn parse_token_list(value: &Value) -> Result<Vec<TokenRow>, ConsoleError> {
    opt_array(value, "tokens")?
        .iter()
        .map(parse_token_row)
        .collect()
}

/// Parses the request-history page response body.
pub fn parse_history(value: &Value) -> Result<HistoryPage, ConsoleError> {
    let rows = opt_array(value, "rows")?
        .iter()
        .map(parse_request_row)
        .collect::<Result<Vec<_>, _>>()?;
    let next_cursor = opt_string(field(value, "next_cursor")?)?;
    let models = opt_array(value, "models")?
        .iter()
        .map(|model| as_str(model).map(str::to_owned))
        .collect::<Result<Vec<_>, _>>()?;
    let tokens = opt_array(value, "tokens")?
        .iter()
        .map(|pair| {
            let pair = pair.as_array().ok_or_else(err)?;
            if pair.len() != 2 {
                return Err(err());
            }
            Ok((as_str(&pair[0])?.to_owned(), as_str(&pair[1])?.to_owned()))
        })
        .collect::<Result<Vec<_>, ConsoleError>>()?;
    Ok(HistoryPage {
        rows,
        next_cursor,
        models,
        tokens,
    })
}

/// Parses the member dashboard response body.
pub fn parse_dashboard(value: &Value) -> Result<DashboardView, ConsoleError> {
    let period = Period::parse(Some(as_str(field(value, "period")?)?));
    let days = opt_array(value, "days")?
        .iter()
        .map(|day| {
            let series = opt_array(day, "series")?
                .iter()
                .map(|pair| {
                    let pair = pair.as_array().ok_or_else(err)?;
                    if pair.len() != 2 {
                        return Err(err());
                    }
                    Ok((as_str(&pair[0])?.to_owned(), as_u64(&pair[1])?))
                })
                .collect::<Result<Vec<_>, ConsoleError>>()?;
            Ok(DaySeriesRow {
                day_start_ms: as_u64(field(day, "day_start_ms")?)?,
                series,
                total: as_u64(field(day, "total")?)?,
            })
        })
        .collect::<Result<Vec<_>, ConsoleError>>()?;
    let token_shares = opt_array(value, "token_shares")?
        .iter()
        .map(|pair| {
            let pair = pair.as_array().ok_or_else(err)?;
            if pair.len() != 2 {
                return Err(err());
            }
            let share: u8 = as_u64(&pair[1])?.try_into().map_err(|_| err())?;
            Ok((as_str(&pair[0])?.to_owned(), share))
        })
        .collect::<Result<Vec<_>, ConsoleError>>()?;
    let quota_value = field(value, "quota")?;
    let quota = QuotaSummary {
        quota: parse_virtual_quota(field(quota_value, "quota")?)?,
        usage: parse_usage_totals(field(quota_value, "usage")?)?,
        total: parse_progress(field(quota_value, "total")?)?,
        models: opt_array(quota_value, "models")?
            .iter()
            .map(|entry| {
                Ok((
                    as_str(field(entry, "model")?)?.to_owned(),
                    parse_progress(field(entry, "progress")?)?,
                ))
            })
            .collect::<Result<Vec<_>, ConsoleError>>()?,
        sources: opt_array(quota_value, "sources")?
            .iter()
            .map(|entry| {
                Ok(QuotaSourceRow {
                    label: as_str(field(entry, "label")?)?.to_owned(),
                    policy: parse_policy(field(entry, "policy")?)?,
                })
            })
            .collect::<Result<Vec<_>, ConsoleError>>()?,
        resets_at_unix: as_u64(field(quota_value, "resets_at_unix")?)?,
        blocked: field(quota_value, "blocked")?.as_bool().ok_or_else(err)?,
        warn: field(quota_value, "warn")?.as_bool().ok_or_else(err)?,
    };
    Ok(DashboardView {
        period,
        from_ms: as_u64(field(value, "from_ms")?)?,
        to_ms: as_u64(field(value, "to_ms")?)?,
        totals: parse_totals(field(value, "totals")?)?,
        models: opt_array(value, "models")?
            .iter()
            .map(parse_model_row)
            .collect::<Result<Vec<_>, _>>()?,
        days,
        token_shares,
        quota,
        recent: opt_array(value, "recent")?
            .iter()
            .map(parse_request_row)
            .collect::<Result<Vec<_>, _>>()?,
    })
}

/// Parses the admin members-list response body.
pub fn parse_admin_members(value: &Value) -> Result<Vec<AdminMemberRow>, ConsoleError> {
    opt_array(value, "members")?
        .iter()
        .map(|row| {
            let private_policy = match row.get("private_policy") {
                None | Some(Value::Null) => None,
                Some(policy) => Some(parse_policy(policy)?),
            };
            Ok(AdminMemberRow {
                user_id: UserId::new(as_str(field(row, "user_id")?)?),
                display_name: as_str(field(row, "display_name")?)?.to_owned(),
                email: as_str(field(row, "email")?)?.to_owned(),
                role: parse_role(field(row, "role")?)?,
                private_policy,
                teams: opt_array(row, "teams")?
                    .iter()
                    .map(|team| as_str(team).map(str::to_owned))
                    .collect::<Result<Vec<_>, _>>()?,
                month_tokens: as_u64(field(row, "month_tokens")?)?,
                progress: parse_progress(field(row, "progress")?)?,
            })
        })
        .collect()
}

/// Parses the admin member drill-down response body.
pub fn parse_admin_member(value: &Value) -> Result<AdminMemberView, ConsoleError> {
    let private_policy = match value.get("private_policy") {
        None | Some(Value::Null) => None,
        Some(policy) => Some(parse_policy(policy)?),
    };
    Ok(AdminMemberView {
        user_id: UserId::new(as_str(field(value, "user_id")?)?),
        display_name: as_str(field(value, "display_name")?)?.to_owned(),
        email: as_str(field(value, "email")?)?.to_owned(),
        private_policy,
        quota: parse_virtual_quota(field(value, "quota")?)?,
        usage: parse_usage_totals(field(value, "usage")?)?,
        total: parse_progress(field(value, "total")?)?,
        sources: opt_array(value, "sources")?
            .iter()
            .map(|entry| {
                Ok((
                    as_str(field(entry, "label")?)?.to_owned(),
                    parse_policy(field(entry, "policy")?)?,
                ))
            })
            .collect::<Result<Vec<_>, ConsoleError>>()?,
        tokens: opt_array(value, "tokens")?
            .iter()
            .map(parse_token_row)
            .collect::<Result<Vec<_>, _>>()?,
    })
}

/// Parses the admin fleet response body.
pub fn parse_admin_fleet(value: &Value) -> Result<AdminFleetView, ConsoleError> {
    Ok(AdminFleetView {
        totals: parse_totals(field(value, "totals")?)?,
        members: opt_array(value, "members")?
            .iter()
            .map(|row| {
                Ok(FleetMemberRow {
                    user_id: as_str(field(row, "user_id")?)?.to_owned(),
                    tokens: as_u64(field(row, "tokens")?)?,
                    requests: as_u64(field(row, "requests")?)?,
                    cost_micro_usd: as_u64(field(row, "cost_micro_usd")?)?,
                    share_percent: as_u64(field(row, "share_percent")?)?
                        .try_into()
                        .map_err(|_| err())?,
                })
            })
            .collect::<Result<Vec<_>, ConsoleError>>()?,
        models: opt_array(value, "models")?
            .iter()
            .map(parse_model_row)
            .collect::<Result<Vec<_>, _>>()?,
    })
}

/// Parses the admin teams-list response body.
pub fn parse_admin_teams(value: &Value) -> Result<Vec<AdminTeamRow>, ConsoleError> {
    opt_array(value, "teams")?
        .iter()
        .map(|row| {
            Ok(AdminTeamRow {
                team_id: TeamId::new(as_str(field(row, "team_id")?)?),
                name: as_str(field(row, "name")?)?.to_owned(),
                member_count: as_u64(field(row, "member_count")?)?
                    .try_into()
                    .map_err(|_| err())?,
                policy: parse_policy(field(row, "policy")?)?,
                month_burn_tokens: as_u64(field(row, "month_burn_tokens")?)?,
            })
        })
        .collect()
}

/// Parses the admin team detail response body.
pub fn parse_admin_team(value: &Value) -> Result<AdminTeamView, ConsoleError> {
    Ok(AdminTeamView {
        team_id: TeamId::new(as_str(field(value, "team_id")?)?),
        name: as_str(field(value, "name")?)?.to_owned(),
        policy: parse_policy(field(value, "policy")?)?,
        members: opt_array(value, "members")?
            .iter()
            .map(|row| {
                Ok(TeamMemberRow {
                    user_id: UserId::new(as_str(field(row, "user_id")?)?),
                    display_name: as_str(field(row, "display_name")?)?.to_owned(),
                    email: as_str(field(row, "email")?)?.to_owned(),
                    month_tokens: as_u64(field(row, "month_tokens")?)?,
                })
            })
            .collect::<Result<Vec<_>, ConsoleError>>()?,
    })
}
