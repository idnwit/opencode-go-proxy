//! `POST /proxy/auth/validate`: hash lookup, member enablement, quota verdict.
//!
//! Implements `docs/specs/core/06-account-service.md` auth-validate rules:
//! the request carries only the SHA-256 hash of the downstream key; the
//! response carries the principal, enablement, and the quota verdict.
//!
//! The wire request carries the model id, so total and per-model dimensions
//! both enforce at validate time. Active-token validation also touches the
//! token's `last_used_at_unix` metadata; revoked-token lookups never count as
//! use. The metadata write is awaited but best-effort: its failure is logged
//! and never rejects inference (`P1`), while authentication and quota reads
//! stay fail-closed.

use ocp_internal_api::{QuotaVerdict, ValidateRequest, ValidateResponse};
use ocp_kernel_accounts::TokenStatus;
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPeriod, UsageTotals, virtual_quota};
use ocp_storage_contract::{AccountStore, QuotaStore, UsageGroup, UsageQuery, UsageStore};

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
        // `P1`: a failed metadata write never rejects inference.
        if let Err(error) = storage.touch_token(token.id(), now_unix).await {
            tracing::warn!(
                key_id = token.id().as_str(),
                code = error.code(),
                "token last-used update failed; continuing"
            );
        }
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
/// within one request, never requiring a restart. Only cost is limited
/// (`console/02-quota.md`).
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
        // `cost.total` resetting at the month boundary.
        let period = QuotaPeriod::containing(now_unix);
        return Ok(QuotaVerdict::Deny {
            dimension: Dimension::CostTotal.wire_key(),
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
    let totals = UsageTotals::from_model_costs(
        aggregates
            .iter()
            .map(|row| (row.group(), row.cost_micro_usd())),
    );
    for (dimension, bound) in quota.iter() {
        if matches!(dimension, Dimension::CostModel(id) if id.as_str() != model) {
            continue;
        }
        let QuotaBound::Finite(limit) = bound else {
            continue;
        };
        if totals.get(dimension) >= *limit {
            return Ok(QuotaVerdict::Deny {
                dimension: dimension.wire_key(),
                resets_at_unix: period.resets_at_unix(),
            });
        }
    }
    Ok(QuotaVerdict::Allow)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod touch_failure_tests;
