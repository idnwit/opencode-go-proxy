//! JSON translation for console use-case view types.
//!
//! `/internal/console/` is an internal contract, not a public API
//! (`06-account-service.md` member-and-admin rule 3): shapes mirror exactly
//! what the server-rendered console consumes and may change whenever console
//! and account service deploy together. Key material and token plaintext
//! never appear; the single plaintext reveal of token creation is the one
//! sanctioned exception of `console/03-member-tokens.md`.

use ocp_console_usecases::{
    AdminFleetView, AdminMemberRow, AdminMemberView, AdminPoolView, AdminTeamRow, AdminTeamView,
    ConsoleError, DashboardView, DimensionProgress, HistoryPage, PoolKeyRow, RequestRow, TokenRow,
};
use ocp_kernel_keypool::{DisableReason, KeyLifecycle, MeterSnapshot, MeterStatus};
use ocp_kernel_metering::UsageStatus;
use ocp_kernel_quota::{Dimension, ModelId, QuotaBound, QuotaPolicy, UsageTotals, VirtualQuota};
use ocp_pipeline_core::ProtocolFamily;
use serde_json::{Value, json};

fn status_key(status: UsageStatus) -> &'static str {
    match status {
        UsageStatus::Completed => "completed",
        UsageStatus::Incomplete => "incomplete",
        UsageStatus::Failed => "failed",
    }
}

fn protocol_key(protocol: ProtocolFamily) -> &'static str {
    match protocol {
        ProtocolFamily::AnthropicMessages => "messages",
        ProtocolFamily::OpenAiResponses => "responses",
        ProtocolFamily::OpenAiChatCompletions => "chat-completions",
    }
}

fn bound_json(bound: QuotaBound) -> Value {
    match bound {
        QuotaBound::Finite(limit) => json!({ "kind": "finite", "limit": limit }),
        QuotaBound::Unlimited => json!({ "kind": "unlimited" }),
    }
}

fn policy_json(policy: &QuotaPolicy) -> Value {
    let dimensions: Vec<Value> = policy
        .iter()
        .map(|(dimension, bound)| {
            json!({
                "dimension": dimension.wire_key(),
                "bound": bound_json(*bound),
            })
        })
        .collect();
    json!({ "dimensions": dimensions })
}

fn quota_json(quota: &VirtualQuota) -> Value {
    let dimensions: Vec<Value> = quota
        .iter()
        .map(|(dimension, bound)| {
            json!({
                "dimension": dimension.wire_key(),
                "bound": bound_json(*bound),
            })
        })
        .collect();
    json!({
        "has_sources": quota.has_sources(),
        "dimensions": dimensions,
    })
}

fn progress_json(progress: &DimensionProgress) -> Value {
    json!({
        "used": progress.used,
        "limit": progress.limit,
        "percent": progress.percent,
        "meter_class": progress.meter_class(),
    })
}

fn usage_for_dimensions(quota: &VirtualQuota, usage: &UsageTotals) -> Value {
    let dimensions: Vec<Value> = quota
        .iter()
        .map(|(dimension, _)| {
            json!({
                "dimension": dimension.wire_key(),
                "used": usage.get(dimension),
            })
        })
        .collect();
    json!({ "dimensions": dimensions })
}

fn request_row_json(row: &RequestRow) -> Value {
    json!({
        "id": row.id,
        "timestamp_ms": row.timestamp_ms,
        "status": status_key(row.status),
        "model": row.model,
        "protocol": protocol_key(row.protocol),
        "input_tokens": row.input_tokens,
        "output_tokens": row.output_tokens,
        "reasoning_tokens": row.reasoning_tokens,
        "cache_read_tokens": row.cache_read_tokens,
        "cost_micro_usd": row.cost_micro_usd,
        "latency_ms": row.latency_ms,
        "first_byte_ms": row.first_byte_ms,
        "downstream_key_id": row.downstream_key_id,
        "token_name": row.token_name,
        "session_id": row.session_id,
    })
}

/// Translates the member dashboard view.
pub fn dashboard_json(view: &DashboardView) -> Value {
    json!({
        "period": view.period.as_str(),
        "from_ms": view.from_ms,
        "to_ms": view.to_ms,
        "totals": {
            "requests": view.totals.requests,
            "input_tokens": view.totals.input_tokens,
            "output_tokens": view.totals.output_tokens,
            "cost_micro_usd": view.totals.cost_micro_usd,
        },
        "models": view.models.iter().map(|row| json!({
            "model": row.model,
            "requests": row.requests,
            "tokens": row.tokens,
            "cost_micro_usd": row.cost_micro_usd,
            "share_percent": row.share_percent,
        })).collect::<Vec<_>>(),
        "days": view.days.iter().map(|row| json!({
            "day_start_ms": row.day_start_ms,
            "series": row.series,
            "total": row.total,
        })).collect::<Vec<_>>(),
        "token_shares": view.token_shares,
        "quota": {
            "quota": quota_json(&view.quota.quota),
            "usage": usage_for_dimensions(&view.quota.quota, &view.quota.usage),
            "total": progress_json(&view.quota.total),
            "models": view.quota.models.iter().map(|(model, progress)| json!({
                "model": model,
                "progress": progress_json(progress),
            })).collect::<Vec<_>>(),
            "sources": view.quota.sources.iter().map(|source| json!({
                "label": source.label,
                "policy": policy_json(&source.policy),
            })).collect::<Vec<_>>(),
            "resets_at_unix": view.quota.resets_at_unix,
            "blocked": view.quota.blocked,
            "warn": view.quota.warn,
        },
        "recent": view.recent.iter().map(request_row_json).collect::<Vec<_>>(),
    })
}

/// Translates one token row; never carries plaintext or hash material.
pub fn token_row_json(row: &TokenRow) -> Value {
    json!({
        "id": row.id.as_str(),
        "name": row.name,
        "masked": row.masked,
        "created_at_unix": row.created_at_unix,
        "last_used_at_unix": row.last_used_at_unix,
        "active": row.active,
    })
}

/// Translates the request-history page.
pub fn history_json(page: &HistoryPage) -> Value {
    json!({
        "rows": page.rows.iter().map(request_row_json).collect::<Vec<_>>(),
        "next_cursor": page.next_cursor,
        "models": page.models,
        "tokens": page.tokens,
    })
}

/// Translates the admin members list rows.
pub fn admin_member_row_json(row: &AdminMemberRow) -> Value {
    json!({
        "user_id": row.user_id.as_str(),
        "display_name": row.display_name,
        "email": row.email,
        "role": role_key(row.role),
        "private_policy": row.private_policy.as_ref().map(policy_json),
        "teams": row.teams,
        "month_tokens": row.month_tokens,
        "progress": progress_json(&row.progress),
    })
}

fn role_key(role: ocp_kernel_accounts::Role) -> &'static str {
    match role {
        ocp_kernel_accounts::Role::Admin => "admin",
        ocp_kernel_accounts::Role::Member => "member",
    }
}

/// Translates the admin member drill-down view.
pub fn admin_member_view_json(view: &AdminMemberView) -> Value {
    json!({
        "user_id": view.user_id.as_str(),
        "display_name": view.display_name,
        "email": view.email,
        "private_policy": view.private_policy.as_ref().map(policy_json),
        "quota": quota_json(&view.quota),
        "usage": usage_for_dimensions(&view.quota, &view.usage),
        "total": progress_json(&view.total),
        "sources": view.sources.iter().map(|(label, policy)| json!({
            "label": label,
            "policy": policy_json(policy),
        })).collect::<Vec<_>>(),
        "tokens": view.tokens.iter().map(token_row_json).collect::<Vec<_>>(),
    })
}

/// Translates the admin fleet view.
pub fn admin_fleet_json(view: &AdminFleetView) -> Value {
    json!({
        "totals": {
            "requests": view.totals.requests,
            "input_tokens": view.totals.input_tokens,
            "output_tokens": view.totals.output_tokens,
            "cost_micro_usd": view.totals.cost_micro_usd,
        },
        "members": view.members.iter().map(|row| json!({
            "user_id": row.user_id,
            "tokens": row.tokens,
            "requests": row.requests,
            "cost_micro_usd": row.cost_micro_usd,
            "share_percent": row.share_percent,
        })).collect::<Vec<_>>(),
        "models": view.models.iter().map(|row| json!({
            "model": row.model,
            "requests": row.requests,
            "tokens": row.tokens,
            "cost_micro_usd": row.cost_micro_usd,
            "share_percent": row.share_percent,
        })).collect::<Vec<_>>(),
    })
}

/// Translates one admin team row.
pub fn admin_team_row_json(row: &AdminTeamRow) -> Value {
    json!({
        "team_id": row.team_id.as_str(),
        "name": row.name,
        "member_count": row.member_count,
        "policy": policy_json(&row.policy),
        "month_burn_tokens": row.month_burn_tokens,
    })
}

/// Translates the admin team detail view.
pub fn admin_team_view_json(view: &AdminTeamView) -> Value {
    json!({
        "team_id": view.team_id.as_str(),
        "name": view.name,
        "policy": policy_json(&view.policy),
        "members": view.members.iter().map(|row| json!({
            "user_id": row.user_id.as_str(),
            "display_name": row.display_name,
            "email": row.email,
            "month_tokens": row.month_tokens,
        })).collect::<Vec<_>>(),
    })
}

fn lifecycle_key(lifecycle: KeyLifecycle) -> &'static str {
    match lifecycle {
        KeyLifecycle::Active => "active",
        KeyLifecycle::Cooldown => "cooldown",
        KeyLifecycle::Disabled => "disabled",
    }
}

fn disable_reason_key(reason: DisableReason) -> &'static str {
    match reason {
        DisableReason::Manual => "manual",
        DisableReason::InvalidCredential => "invalid_credential",
    }
}

fn meter_json(snapshot: &MeterSnapshot) -> Value {
    json!({
        "status": match snapshot.status() {
            MeterStatus::Ok => "ok",
            MeterStatus::RateLimited => "rate_limited",
        },
        "percent": snapshot.percent(),
        "resets_at_unix": snapshot.resets_at_unix(),
        "observed_at_unix": snapshot.observed_at_unix(),
    })
}

fn pool_row_json(row: &PoolKeyRow) -> Value {
    json!({
        "key_id": row.key_id.as_str(),
        "masked": row.masked,
        "added_at_unix": row.added_at_unix,
        "lifecycle": lifecycle_key(row.lifecycle),
        "cooldown_remaining_secs": row.cooldown_remaining_secs,
        "disabled_reason": row.disabled_reason.map(disable_reason_key),
        "sticky_sessions": row.sticky_sessions,
        "rolling": row.rolling.as_ref().map(meter_json),
        "weekly": row.weekly.as_ref().map(meter_json),
        "monthly": row.monthly.as_ref().map(meter_json),
        "rate_limited_skip": row.rate_limited_skip,
    })
}

/// Translates the admin key-pool view; masked forms only, never material.
pub fn admin_pool_json(view: &AdminPoolView) -> Value {
    json!({
        "rows": view.rows.iter().map(pool_row_json).collect::<Vec<_>>(),
        "active": view.active,
        "cooldown": view.cooldown,
        "disabled": view.disabled,
        "total": view.total,
        "sticky_total": view.sticky_total,
        "next_cooldown_in_secs": view.next_cooldown_in_secs,
        "invalid_credential": view.invalid_credential,
        "manual": view.manual,
        "last_known": view.last_known,
    })
}

/// Parses a wire dimension key back into the kernel dimension; reverse of
/// `Dimension::wire_key`. Unknown or malformed keys reject the whole input.
fn dimension_from_wire(key: &str) -> Result<Dimension, ConsoleError> {
    match key {
        "tokens.total" => Ok(Dimension::TokensTotal),
        "cost.total" => Ok(Dimension::CostTotal),
        _ => {
            if let Some(model) = key.strip_prefix("tokens.models.") {
                Ok(Dimension::TokensModel(
                    ModelId::new(model).map_err(|_| ConsoleError::InvalidInput)?,
                ))
            } else if let Some(model) = key.strip_prefix("cost.models.") {
                Ok(Dimension::CostModel(
                    ModelId::new(model).map_err(|_| ConsoleError::InvalidInput)?,
                ))
            } else {
                Err(ConsoleError::InvalidInput)
            }
        }
    }
}

/// Parses one policy in the `policy_json` wire shape; reverse of
/// [`policy_json`]. The fail-closed rule applies to mutations too: one
/// malformed dimension rejects the whole policy rather than silently
/// dropping a bound the operator set.
pub fn policy_from_wire(value: &Value) -> Result<QuotaPolicy, ConsoleError> {
    let mut dimensions = std::collections::BTreeMap::new();
    let entries = value["dimensions"]
        .as_array()
        .ok_or(ConsoleError::InvalidInput)?;
    for entry in entries {
        let key = entry["dimension"]
            .as_str()
            .ok_or(ConsoleError::InvalidInput)?;
        let dimension = dimension_from_wire(key)?;
        let bound = match entry["bound"]["kind"].as_str() {
            Some("unlimited") => QuotaBound::Unlimited,
            Some("finite") => QuotaBound::Finite(
                entry["bound"]["limit"]
                    .as_u64()
                    .ok_or(ConsoleError::InvalidInput)?,
            ),
            _ => return Err(ConsoleError::InvalidInput),
        };
        dimensions.insert(dimension, bound);
    }
    Ok(QuotaPolicy::from_dimensions(dimensions))
}
