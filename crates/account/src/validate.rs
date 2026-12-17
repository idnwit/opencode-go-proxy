//! `POST /proxy/auth/validate`: hash lookup, member enablement, quota verdict.
//!
//! Implements `docs/specs/core/06-account-service.md` auth-validate rules:
//! the request carries only the SHA-256 hash of the downstream key; the
//! response carries the principal, enablement, and the quota verdict.
//!
//! The wire request carries the model id, so total and per-model dimensions
//! both enforce at validate time. Active-token validation also touches the
//! token's `last_used_at_unix` metadata; revoked-token lookups never count as
//! use. The metadata write is synchronous because token observability is part
//! of the console-service contract, not a best-effort side effect.

use ocp_internal_api::{QuotaVerdict, ValidateRequest, ValidateResponse};
use ocp_kernel_accounts::TokenStatus;
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPeriod, virtual_quota};
use ocp_storage_contract::{
    AccountStore, QuotaStore, UsageAggregate, UsageGroup, UsageQuery, UsageStore,
};

use crate::error::AccountError;

/// Validates one downstream key hash and computes the quota verdict.
///
/// Storage failure fails closed as `UnknownKey`-shaped rejection upstream:
/// the proxy treats an unreachable validation as `503` anyway, but the
/// console service itself never reveals which stage failed, mirroring the
/// downstream authentication rule that rejection never reveals the cause.
pub async fn validate<S>(
    storage: &S,
    request: &ValidateRequest,
    now_unix: u64,
) -> Result<ValidateResponse, AccountError>
where
    S: AccountStore + QuotaStore + UsageStore,
{
    let hash = ocp_kernel_accounts::TokenHash::from_bytes(*request.key_hash().as_bytes());
    let found = storage.find_token(&hash).await?;
    let Some((member, token)) = found else {
        return Ok(ValidateResponse::unknown_key());
    };
    let enabled = member.enabled() && token.status() == TokenStatus::Active;
    if enabled {
        storage.touch_token(token.id(), now_unix).await?;
    }
    let trace_enabled = member.trace_enabled() || token.trace_enabled();
    let quota = quota_verdict(storage, &member, request.model(), now_unix).await?;
    Ok(ValidateResponse::known(
        member.id().as_str().to_owned(),
        token.id().as_str().to_owned(),
        enabled,
        quota,
    )
    .with_trace_enabled(trace_enabled))
}

/// Computes the quota verdict for one member at request start.
///
/// Composition recomputes from live sources on every call — private policy
/// plus the face value of every team membership — so policy edits propagate
/// within one request, never requiring a restart. Cache-read tokens count
/// toward token dimensions at face value (`console/02-quota.md` rule 4).
async fn quota_verdict<S>(
    storage: &S,
    member: &ocp_kernel_accounts::Member,
    model: &str,
    now_unix: u64,
) -> Result<QuotaVerdict, AccountError>
where
    S: QuotaStore + UsageStore,
{
    let private = storage.private_policy(member.id()).await?;
    let team = storage.team_policies_for_member(member.id()).await?;
    let sources: Vec<_> = private.iter().chain(team.iter()).collect();
    if sources.is_empty() {
        // A member with zero quota sources is fully blocked
        // (`console/02-quota.md` composition rule). The wire verdict shape
        // carries an exhausted dimension, so the block reports as
        // `tokens.total` resetting at the month boundary.
        let period = QuotaPeriod::containing(now_unix);
        return Ok(QuotaVerdict::Deny {
            dimension: Dimension::TokensTotal.wire_key(),
            resets_at_unix: period.resets_at_unix(),
        });
    }
    let quota = virtual_quota(sources);
    let period = QuotaPeriod::containing(now_unix);
    let month_start_ms = period.starts_at_unix().saturating_mul(1_000);
    let month_end_ms = period.resets_at_unix().saturating_mul(1_000);
    let query = UsageQuery::new(
        Some(member.id().clone()),
        month_start_ms,
        month_end_ms,
        UsageGroup::Model,
    )?;
    let aggregates = storage.query_usage(&query).await?;
    for (dimension, bound) in quota.iter() {
        let QuotaBound::Finite(limit) = bound else {
            continue;
        };
        let used = month_usage_for_dimension(&aggregates, dimension, model);
        if used >= *limit {
            return Ok(QuotaVerdict::Deny {
                dimension: dimension.wire_key(),
                resets_at_unix: period.resets_at_unix(),
            });
        }
    }
    Ok(QuotaVerdict::Allow)
}

/// Sums month-to-date usage for one dimension from pre-aggregated model rows.
///
/// Token dimensions sum input plus output plus cache-read tokens at face
/// value; cost dimensions sum normalized integer micro-USD. Per-model
/// dimensions only count aggregates of the requested model.
fn month_usage_for_dimension(
    aggregates: &[UsageAggregate],
    dimension: &Dimension,
    model: &str,
) -> u64 {
    let mut total = 0u64;
    for agg in aggregates {
        let applies = match dimension {
            Dimension::TokensTotal | Dimension::CostTotal => true,
            Dimension::TokensModel(id) | Dimension::CostModel(id) => {
                agg.group() == id.as_str() && id.as_str() == model
            }
        };
        if !applies {
            continue;
        }
        match dimension {
            Dimension::TokensTotal | Dimension::TokensModel(_) => {
                total = total.saturating_add(
                    agg.input_tokens()
                        .saturating_add(agg.output_tokens())
                        .saturating_add(agg.cache_read_tokens()),
                );
            }
            Dimension::CostTotal | Dimension::CostModel(_) => {
                total = total.saturating_add(agg.cost_micro_usd());
            }
        }
    }
    total
}

#[cfg(test)]
mod tests;
