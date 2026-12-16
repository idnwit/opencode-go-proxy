//! Downstream authentication and start-of-request quota enforcement.
//!
//! Implements docs/specs/core/01-downstream-api.md authentication rules and
//! the quota composition model: a member's virtual quota is the dimension-wise
//! sum of their private policy plus every team allocation, enforced at request
//! start against month-to-date usage.

use std::collections::BTreeMap;

use ocp_edge_api::{DownstreamCredential, ErrorCode, ProxyError};
use ocp_kernel_accounts::{DownstreamToken, Member, PlaintextToken, TokenStatus, hash_token};
use ocp_kernel_metering::UsageRecord;
use ocp_kernel_quota::{
    Dimension, ModelId, QuotaDecision, QuotaPeriod, UsageTotals, enforce, virtual_quota,
};
use ocp_storage_contract::{AccountStore, QuotaStore, StorageError, UsageStore};

use crate::QUOTA_SCAN_LIMIT;

/// Authentication outcome: the enabled member and their active token.
pub(crate) struct Authenticated {
    pub(crate) member: Member,
    pub(crate) token: DownstreamToken,
}

/// Authenticates one downstream bearer credential by hash lookup.
///
/// Unknown tokens, revoked tokens, disabled members, and malformed token
/// shapes all fail closed with the same `UnauthenticatedError` so the
/// rejection never reveals which part failed. Storage failure also fails
/// closed: an unverifiable credential is not a credential.
pub(crate) async fn authenticate<S>(
    storage: &S,
    credential: &DownstreamCredential,
) -> Result<Authenticated, ProxyError>
where
    S: AccountStore,
{
    let unauthenticated = || {
        ProxyError::new(
            ErrorCode::UnauthenticatedError,
            "missing or unknown downstream key",
        )
    };
    let Ok(plaintext) = PlaintextToken::new(credential.expose()) else {
        return Err(unauthenticated());
    };
    let hash = hash_token(&plaintext);
    let found = storage.find_token(&hash).await.map_err(|e| {
        tracing::warn!(code = e.code(), "token lookup failed; failing closed");
        unauthenticated()
    })?;
    let Some((member, token)) = found else {
        return Err(unauthenticated());
    };
    if !member.enabled() || token.status() != TokenStatus::Active {
        return Err(unauthenticated());
    }
    Ok(Authenticated { member, token })
}

/// Enforces the member's virtual quota at request start.
///
/// Enforcement reads the private policy plus team policies, composes the
/// virtual quota, and checks finite dimensions against month-to-date usage
/// aggregated at query time (docs/specs/core/04-metering.md aggregation
/// rule 2). Storage failure fails closed as quota-exceeded: metering money
/// paths never fail open. `TBD:` spec does not yet say whether quota-stage
/// storage outages should reject or allow.
pub(crate) async fn enforce_member_quota<S>(
    storage: &S,
    member: &Member,
    model: &ModelId,
    now_unix: u64,
) -> Result<(), ProxyError>
where
    S: QuotaStore + UsageStore,
{
    let quota_error = |message: &str| ProxyError::new(ErrorCode::QuotaExceededError, message);
    let private = storage
        .private_policy(member.id())
        .await
        .map_err(|e| quota_failed_closed(e, "private"))?;
    let team = storage
        .team_policies_for_member(member.id())
        .await
        .map_err(|e| quota_failed_closed(e, "team"))?;
    let sources: Vec<_> = private.iter().chain(team.iter()).collect();
    let quota = virtual_quota(sources);
    let period = QuotaPeriod::containing(now_unix);
    let records = storage
        .member_usage(member.id(), QUOTA_SCAN_LIMIT)
        .await
        .map_err(|e| quota_failed_closed(e, "usage"))?;
    let totals = month_to_date_totals(&records, period.starts_at_unix() * 1000);
    match enforce(&quota, &totals, model, &period) {
        QuotaDecision::Allow => Ok(()),
        QuotaDecision::NoQuotaSources => Err(quota_error("member has no quota allocation")),
        QuotaDecision::Exhausted(exhaustion) => Err(quota_error(&format!(
            "quota exhausted for {}: used {} of {}, resets at {}",
            exhaustion.dimension().wire_key(),
            exhaustion.used(),
            exhaustion.limit(),
            exhaustion.resets_at_unix(),
        ))),
    }
}

fn quota_failed_closed(error: StorageError, stage: &str) -> ProxyError {
    tracing::warn!(
        code = error.code(),
        stage,
        "quota source unreadable; failing closed"
    );
    ProxyError::new(
        ErrorCode::QuotaExceededError,
        "quota allocation temporarily unreadable",
    )
}

/// Sums month-to-date usage per dimension from individual records.
///
/// Token dimensions sum input plus output tokens; cost dimensions sum
/// normalized integer micro-USD. Records without the measured field contribute
/// nothing, matching docs/specs/core/04-metering.md schema rule: absent
/// fields stay absent.
fn month_to_date_totals(records: &[UsageRecord], month_start_unix_ms: u64) -> UsageTotals {
    let mut dimensions = BTreeMap::<Dimension, u64>::new();
    let mut add = |dimension: Dimension, amount: u64| {
        dimensions
            .entry(dimension)
            .and_modify(|total| *total = total.saturating_add(amount))
            .or_insert(amount);
    };
    for record in records {
        if record.timestamp_unix_ms() < month_start_unix_ms {
            continue;
        }
        let tokens = record
            .input_tokens()
            .unwrap_or(0)
            .saturating_add(record.output_tokens().unwrap_or(0));
        if tokens > 0 {
            add(Dimension::TokensTotal, tokens);
            if let Some(model) = record.model().and_then(|m| ModelId::new(m).ok()) {
                add(Dimension::TokensModel(model), tokens);
            }
        }
        if let Some(cost) = record.cost() {
            let micros = cost.value();
            if micros > 0 {
                add(Dimension::CostTotal, micros);
                if let Some(model) = record.model().and_then(|m| ModelId::new(m).ok()) {
                    add(Dimension::CostModel(model), micros);
                }
            }
        }
    }
    UsageTotals::from_dimensions(dimensions)
}
