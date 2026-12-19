//! Team usage assembly for the unified anatomy (`/admin/teams/{id}`).
//!
//! `docs/specs/console/04-usage-views.md` unified anatomy rule 3: no team id
//! is stamped on usage records, so every aggregate on the team screen is a
//! **query-time fan-out over current member ids** — membership is mutable and
//! removing a member retroactively changes team burn. The screen carries the
//! `derived · current members` honesty label everywhere.
//!
//! Query shape at 50-member scale, honestly counted:
//! - one `UsageGroup::Model` rollup query per member per window (totals,
//!   breakdown merge, member-ranked rows) plus the month query the
//!   management panel already ran for grant-used percentages;
//! - one ladder-union timeseries read for traffic: `user_id In(members)` is
//!   a single `RangeQuery` matcher per tier because both storage backends
//!   implement `LabelMatcher::In` — no per-member query fan-out here;
//! - a bounded live-ring scan per member for recent requests, merged
//!   newest-first in memory.

use std::collections::BTreeMap;

use ocp_kernel_accounts::UserId;
use ocp_metrics_engine::LabelMatcher;
use ocp_storage_contract::{
    AccountStore, QuotaStore, TimeSeriesStore, UsageGroup, UsageQuery, UsageStore,
};

use crate::dashboard::{ModelRow, Totals, headline_totals, model_breakdown};
use crate::live_requests::LiveRequestLog;
use crate::period::Period;
use crate::requests::RequestRow;
use crate::traffic::TrafficSeries;
use crate::{ConsoleError, tokens};

/// One member row of the ranked-by-usage panel.
#[derive(Clone, Debug, PartialEq)]
pub struct TeamMemberUsageRow {
    /// Member id.
    pub user_id: UserId,
    /// Display name, falling back to the id.
    pub display_name: String,
    /// Verified email when provisioned.
    pub email: String,
    /// Window requests.
    pub requests: u64,
    /// Window total tokens (in + out + cache read).
    pub tokens: u64,
    /// Window cost estimate in micro-USD.
    pub cost_micro_usd: u64,
    /// Share of team window tokens in percent.
    pub share_percent: u8,
    /// Month burn against the team's own granted cap in percent — cost when
    /// the policy carries a finite cost cap, else tokens; `None` when the
    /// policy grants no finite dimension.
    pub grant_used_percent: Option<u8>,
}

/// Team usage sections of the unified anatomy; everything derived at query
/// time over the members current at read time.
pub struct TeamUsage {
    /// Selected period.
    pub period: Period,
    /// Active model filter, when present.
    pub model_filter: Option<String>,
    /// Team headline sums over current members in the window.
    pub totals: Totals,
    /// Models observed in the window before filtering, ranked by tokens.
    pub models_available: Vec<String>,
    /// Tokens-over-time series, already model-filtered.
    pub traffic: TrafficSeries,
    /// Per-model breakdown merged across members, already model-filtered.
    pub breakdown: Vec<ModelRow>,
    /// Member rows ranked by window tokens.
    pub members: Vec<TeamMemberUsageRow>,
    /// Newest live requests across current members.
    pub recent: Vec<RequestRow>,
}

/// Month burn inputs the management panel already computed, keyed by member.
pub(crate) struct MemberBurn {
    pub user_id: UserId,
    pub month_tokens: u64,
    pub month_cost_micro_usd: u64,
}

fn percent_cap(used: u64, limit: u64) -> u8 {
    if limit == 0 {
        return 100;
    }
    used.saturating_mul(100)
        .checked_div(limit)
        .map_or(100, |value| u8::try_from(value.min(100)).unwrap_or(100))
}

/// Grant-used percent against the team's own policy face value: cost is the
/// primary dimension when finite, tokens otherwise
/// (`05-teams.md` model rule 5).
fn grant_used_percent(
    policy: &ocp_kernel_quota::QuotaPolicy,
    month_tokens: u64,
    month_cost_micro_usd: u64,
) -> Option<u8> {
    use ocp_kernel_quota::{Dimension, QuotaBound};
    if let Some(QuotaBound::Finite(limit)) = policy.get(&Dimension::CostTotal) {
        return Some(percent_cap(month_cost_micro_usd, limit));
    }
    if let Some(QuotaBound::Finite(limit)) = policy.get(&Dimension::TokensTotal) {
        return Some(percent_cap(month_tokens, limit));
    }
    None
}

/// Inputs of one team usage assembly, bundled so the read shape is explicit.
pub(crate) struct TeamUsageRequest<'a> {
    /// Ids of the members current at read time.
    pub member_ids: &'a [UserId],
    /// Month burn per member the management assembly already computed.
    pub burns: &'a [MemberBurn],
    /// The team's own per-member policy face value.
    pub policy: &'a ocp_kernel_quota::QuotaPolicy,
    /// Selected period.
    pub period: Period,
    /// Active model filter, when present.
    pub model_filter: Option<String>,
}

/// Assembles the team usage sections for the members current at read time.
///
/// `members` carries `(user, display fallback inputs, month burn)` triples the
/// management assembly already resolved, so membership and month burn are
/// read exactly once per page.
pub(crate) async fn assemble<S>(
    storage: &S,
    live_requests: &dyn LiveRequestLog,
    request: &TeamUsageRequest<'_>,
    now_unix: u64,
) -> Result<TeamUsage, ConsoleError>
where
    S: AccountStore + UsageStore + QuotaStore + TimeSeriesStore,
{
    let member_ids = request.member_ids;
    let burns = request.burns;
    let policy = request.policy;
    let period = request.period;
    let model_filter = request.model_filter.clone();
    let (from_ms, to_ms) = period.window_ms(now_unix);

    // Rollup fan-out: one window query per member, merged client-side by
    // model. The usage contract keys queries on one optional user id, so
    // team totals cannot be one query — at 50 members this is 50 small
    // indexed scans, honest and bounded.
    let mut merged_rows: Vec<ocp_storage_contract::UsageAggregate> = Vec::new();
    let mut per_member: BTreeMap<String, (u64, u64, u64)> = BTreeMap::new();
    let mut team_tokens_total = 0u64;
    for user in member_ids {
        let query = UsageQuery::new(Some(user.clone()), from_ms, to_ms, UsageGroup::Model)
            .map_err(|_| ConsoleError::Backend)?;
        let rows = storage
            .query_usage(&query)
            .await
            .map_err(|_| ConsoleError::Backend)?;
        let mut requests = 0u64;
        let mut tokens_sum = 0u64;
        let mut cost = 0u64;
        for row in &rows {
            requests = requests.saturating_add(row.requests());
            let tokens = row.input_tokens() + row.output_tokens() + row.cache_read_tokens();
            tokens_sum = tokens_sum.saturating_add(tokens);
            cost = cost.saturating_add(row.cost_micro_usd());
        }
        team_tokens_total = team_tokens_total.saturating_add(tokens_sum);
        per_member.insert(user.as_str().to_owned(), (requests, tokens_sum, cost));
        merged_rows.extend(rows);
    }
    // Merge per-member rows sharing a model into synthetic team-wide
    // aggregates so the shared breakdown derivation applies unchanged.
    let merged_rows = merge_model_rows(merged_rows);
    let totals = headline_totals(&merged_rows);
    let unfiltered = model_breakdown(&merged_rows);
    let models_available: Vec<String> = unfiltered.iter().map(|row| row.model.clone()).collect();
    let breakdown = match &model_filter {
        Some(filter) => unfiltered
            .into_iter()
            .filter(|row| row.model == *filter)
            .collect(),
        None => unfiltered,
    };

    // Traffic: one ladder-union read with `user_id In(current members)`;
    // both backends implement `In` matchers, so the fan-out is one query
    // per ladder tier rather than one per member per tier.
    let from_unix_s = from_ms / 1_000;
    let to_unix_s = to_ms / 1_000;
    let mut traffic = TrafficSeries {
        bucket_secs: crate::ladder_query::span_resolution(to_unix_s - from_unix_s).duration_secs(),
        ..TrafficSeries::default()
    };
    if !member_ids.is_empty() {
        let ids: Vec<String> = member_ids
            .iter()
            .map(|user| user.as_str().to_owned())
            .collect();
        let (merged, bucket_secs) = crate::traffic::merged_model_traffic(
            storage,
            "ocp_tokens_total",
            vec![LabelMatcher::In("user_id".to_owned(), ids)],
            from_unix_s,
            to_unix_s,
        )
        .await?;
        let (series, _) = crate::traffic::align_traffic(&merged, bucket_secs);
        traffic = series;
    }
    if let Some(filter) = &model_filter {
        crate::traffic::filter_traffic(&mut traffic, filter);
    }

    let mut members = Vec::with_capacity(member_ids.len());
    for burn in burns {
        let (requests, tokens_sum, cost) = per_member
            .get(burn.user_id.as_str())
            .copied()
            .unwrap_or((0, 0, 0));
        let share = tokens_sum
            .saturating_mul(100)
            .checked_div(team_tokens_total)
            .map_or(0, |value| u8::try_from(value.min(100)).unwrap_or(100));
        let display = storage
            .find_member(&burn.user_id)
            .await
            .map_err(|_| ConsoleError::Backend)?;
        members.push(TeamMemberUsageRow {
            user_id: burn.user_id.clone(),
            display_name: display
                .as_ref()
                .map(|member| member.display_name().to_owned())
                .unwrap_or_else(|| burn.user_id.as_str().to_owned()),
            email: display
                .as_ref()
                .map(|member| member.email().to_owned())
                .unwrap_or_default(),
            requests,
            tokens: tokens_sum,
            cost_micro_usd: cost,
            share_percent: share,
            grant_used_percent: grant_used_percent(
                policy,
                burn.month_tokens,
                burn.month_cost_micro_usd,
            ),
        });
    }
    members.sort_by_key(|row| std::cmp::Reverse(row.tokens));

    // Recent requests: bounded live scan per member merged newest-first.
    let mut recent_entries = Vec::new();
    for user in member_ids {
        recent_entries.extend(live_requests.recent_for_user(user, 8));
    }
    recent_entries.sort_by_key(|entry| std::cmp::Reverse(entry.timestamp_unix_ms));
    recent_entries.truncate(8);
    let mut recent = Vec::with_capacity(recent_entries.len());
    for entry in &recent_entries {
        let names = tokens::token_name_map(storage, &entry.user_id).await?;
        recent.push(RequestRow::from_live(entry, None).with_token_lookup(&names));
    }

    Ok(TeamUsage {
        period,
        model_filter,
        totals,
        models_available,
        traffic,
        breakdown,
        members,
        recent,
    })
}

/// Merges per-member `UsageGroup::Model` rows into synthetic team-wide rows
/// keyed on model, summing every metered dimension.
fn merge_model_rows(
    rows: Vec<ocp_storage_contract::UsageAggregate>,
) -> Vec<ocp_storage_contract::UsageAggregate> {
    use ocp_storage_contract::UsageAggregate;
    struct Acc {
        requests: u64,
        input: u64,
        output: u64,
        cache_read: u64,
        cost: u64,
    }
    let mut by_model: BTreeMap<String, Acc> = BTreeMap::new();
    for row in rows {
        let acc = by_model.entry(row.group().to_owned()).or_insert(Acc {
            requests: 0,
            input: 0,
            output: 0,
            cache_read: 0,
            cost: 0,
        });
        acc.requests = acc.requests.saturating_add(row.requests());
        acc.input = acc.input.saturating_add(row.input_tokens());
        acc.output = acc.output.saturating_add(row.output_tokens());
        acc.cache_read = acc.cache_read.saturating_add(row.cache_read_tokens());
        acc.cost = acc.cost.saturating_add(row.cost_micro_usd());
    }
    by_model
        .into_iter()
        .map(|(model, acc)| {
            UsageAggregate::new(
                model,
                acc.requests,
                acc.input,
                acc.output,
                acc.cache_read,
                acc.cost,
                0,
            )
        })
        .collect()
}
