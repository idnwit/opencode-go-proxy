//! Quota composition and usage-total derivation shared by member and admin views.
//!
//! `docs/specs/console/02-quota.md`: the virtual quota is the dimension-wise
//! sum of the member's private policy plus the face-value policy of every
//! team membership, derived never stored. Cache-read tokens count toward
//! every token dimension at face value (rule 4).

use std::collections::BTreeMap;

use ocp_kernel_accounts::UserId;
use ocp_kernel_quota::{Dimension, ModelId, QuotaBound, UsageTotals, VirtualQuota, virtual_quota};
use ocp_storage_contract::{AccountStore, QuotaStore, StorageError, UsageAggregate};

/// Composes one member's virtual quota from live storage sources.
///
/// This is the composition oracle used by both the member dashboard and the
/// admin views; enforcement in the kernel uses the same `virtual_quota`
/// function, so console display can never disagree with enforcement.
pub async fn compose_virtual_quota<S>(
    storage: &S,
    user: &UserId,
) -> Result<(VirtualQuota, Vec<(String, ocp_kernel_quota::QuotaPolicy)>), StorageError>
where
    S: AccountStore + QuotaStore,
{
    let mut labeled: Vec<(String, ocp_kernel_quota::QuotaPolicy)> = Vec::new();
    if let Some(private) = storage.private_policy(user).await? {
        labeled.push(("private".to_owned(), private));
    }
    // Resolve team names through memberships so breakdown rows match what
    // admins see on team pages.
    for membership in storage.memberships_for_member(user).await? {
        if let Some(team) = storage.find_team(membership.team_id()).await? {
            labeled.push((team.name().to_owned(), clone_policy(team.policy())));
        }
    }
    let quota = virtual_quota(labeled.iter().map(|(_, policy)| policy));
    Ok((quota, labeled))
}

/// Copies a quota policy through its public iteration surface.
pub(crate) fn clone_policy(
    policy: &ocp_kernel_quota::QuotaPolicy,
) -> ocp_kernel_quota::QuotaPolicy {
    let mut dimensions = BTreeMap::new();
    for (dimension, bound) in policy.iter() {
        dimensions.insert(dimension.clone(), *bound);
    }
    ocp_kernel_quota::QuotaPolicy::from_dimensions(dimensions)
}

/// Builds kernel [`UsageTotals`] from per-model aggregate rows.
///
/// Token dimensions sum input, output, and cache-read tokens at face value
/// (`docs/specs/console/02-quota.md` rule 4). Every model row contributes to
/// the total dimensions plus its own per-model dimensions; rows whose group
/// key is empty (missing model) contribute to totals only.
pub fn build_usage_totals(model_rows: &[UsageAggregate]) -> UsageTotals {
    let mut dimensions = BTreeMap::new();
    let mut add = |dimension: Dimension, amount: u64| {
        let entry = dimensions.entry(dimension).or_insert(0u64);
        *entry = entry.saturating_add(amount);
    };
    for row in model_rows {
        let tokens = row
            .input_tokens()
            .saturating_add(row.output_tokens())
            .saturating_add(row.cache_read_tokens());
        add(Dimension::TokensTotal, tokens);
        add(Dimension::CostTotal, row.cost_micro_usd());
        if let Ok(model) = ModelId::new(row.group()) {
            add(Dimension::TokensModel(model.clone()), tokens);
            add(Dimension::CostModel(model), row.cost_micro_usd());
        }
    }
    UsageTotals::from_dimensions(dimensions)
}

/// Usage-against-limit progress for one finite dimension.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DimensionProgress {
    /// Observed month usage.
    pub used: u64,
    /// Finite limit; `None` when unlimited or absent.
    pub limit: Option<u64>,
    /// Percentage of the limit consumed, clamped to 100; 0 when unlimited.
    pub percent: u8,
}

impl DimensionProgress {
    /// Derives progress for one dimension from quota and usage.
    pub fn derive(quota: &VirtualQuota, usage: &UsageTotals, dimension: &Dimension) -> Self {
        let used = usage.get(dimension);
        let limit = match quota.get(dimension) {
            Some(QuotaBound::Finite(limit)) => Some(limit),
            _ => None,
        };
        let percent = match limit {
            Some(0) => 100,
            Some(limit) => {
                let raw = used.saturating_mul(100) / limit;
                u8::try_from(raw.min(100)).unwrap_or(100)
            }
            None => 0,
        };
        Self {
            used,
            limit,
            percent,
        }
    }

    /// Returns the meter state: green under 80%, amber from 80%, red at 100%.
    ///
    /// `docs/specs/console/02-quota.md` member-facing rule 2.
    pub fn meter_class(&self) -> &'static str {
        if self.percent >= 100 {
            "err"
        } else if self.percent >= 80 {
            "warn"
        } else {
            "ok"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(group: &str, input: u64, output: u64, cache: u64, cost: u64) -> UsageAggregate {
        UsageAggregate::new(group.to_owned(), 1, input, output, cache, cost, 0)
    }

    #[test]
    fn usage_totals_sum_models_and_cache_reads_at_face_value() {
        let rows = [
            row("kimi-k3", 100, 50, 25, 1_000),
            row("glm-5.3", 200, 100, 0, 2_000),
        ];
        let totals = build_usage_totals(&rows);
        assert_eq!(
            totals.get(&Dimension::TokensTotal),
            475,
            "case=total tokens include cache reads"
        );
        assert_eq!(totals.get(&Dimension::CostTotal), 3_000, "case=total cost");
        let kimi = ModelId::new("kimi-k3").expect("valid model id");
        assert_eq!(
            totals.get(&Dimension::TokensModel(kimi.clone())),
            175,
            "case=per-model tokens"
        );
        assert_eq!(
            totals.get(&Dimension::CostModel(kimi)),
            1_000,
            "case=per-model cost"
        );
    }

    #[test]
    fn progress_meters_match_spec_thresholds() {
        let cases = [
            (0u64, 0u8, "ok"),
            (79, 79, "ok"),
            (80, 80, "warn"),
            (99, 99, "warn"),
            (100, 100, "err"),
            (150, 100, "err"),
        ];
        let mut dims = BTreeMap::new();
        dims.insert(Dimension::TokensTotal, QuotaBound::Finite(100));
        let quota = VirtualQuota::from_dimensions(dims);
        for (used, want_percent, want_class) in cases {
            let mut usage = BTreeMap::new();
            usage.insert(Dimension::TokensTotal, used);
            let totals = UsageTotals::from_dimensions(usage);
            let progress = DimensionProgress::derive(&quota, &totals, &Dimension::TokensTotal);
            assert_eq!(progress.percent, want_percent, "case used={used}");
            assert_eq!(progress.meter_class(), want_class, "case used={used}");
        }
    }
}
