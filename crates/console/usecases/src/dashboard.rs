//! Member dashboard assembly.
//!
//! `docs/specs/console/04-usage-views.md`: quota progress with a per-source
//! breakdown, headline stats, usage over time stacked by model, and a
//! per-model breakdown table for the selected period.

use std::collections::BTreeMap;

use ocp_kernel_accounts::UserId;
use ocp_kernel_metering::UsageRecord;
use ocp_kernel_quota::{Dimension, QuotaBound, UsageTotals, VirtualQuota};
use ocp_storage_contract::{AccountStore, QuotaStore, UsageGroup, UsageQuery, UsageStore};

use crate::period::Period;
use crate::quota_view::{
    DimensionProgress, build_usage_totals, clone_policy, compose_virtual_quota,
};
use crate::requests::RequestRow;
use crate::{ConsoleError, tokens};

/// Milliseconds per UTC day for day-bucket alignment.
const DAY_MS: u64 = 86_400_000;

/// Headline stats for the selected period.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Totals {
    /// Completed-record count in the window.
    pub requests: u64,
    /// Summed input tokens.
    pub input_tokens: u64,
    /// Summed output tokens.
    pub output_tokens: u64,
    /// Summed micro-USD cost estimate.
    pub cost_micro_usd: u64,
}

/// One per-model breakdown row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelRow {
    /// Exact model id.
    pub model: String,
    /// Requests in window.
    pub requests: u64,
    /// Total tokens (in + out + cache read).
    pub tokens: u64,
    /// Cost estimate in micro-USD.
    pub cost_micro_usd: u64,
    /// Share of total tokens in percent.
    pub share_percent: u8,
}

/// One day bucket of the usage-over-time series, split by model.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DaySeriesRow {
    /// Day bucket start in unix ms.
    pub day_start_ms: u64,
    /// Per-model token totals in deterministic model order.
    pub series: Vec<(String, u64)>,
    /// Total tokens that day.
    pub total: u64,
}

/// One quota source row of the collapsible breakdown.
pub struct QuotaSourceRow {
    /// Display label (`private` or a team reference).
    pub label: String,
    /// The source policy.
    pub policy: ocp_kernel_quota::QuotaPolicy,
}

/// Quota composition summary for the dashboard meter.
pub struct QuotaSummary {
    /// Composed virtual quota.
    pub quota: VirtualQuota,
    /// Month usage totals by dimension.
    pub usage: UsageTotals,
    /// Total-tokens headline progress.
    pub total: DimensionProgress,
    /// Total-cost headline progress.
    pub cost: DimensionProgress,
    /// Per-model progresses for models carrying finite caps.
    pub models: Vec<(String, DimensionProgress)>,
    /// Per-source breakdown rows.
    pub sources: Vec<QuotaSourceRow>,
    /// Month reset instant in unix seconds.
    pub resets_at_unix: u64,
    /// Whether any finite dimension is at 100%.
    pub blocked: bool,
    /// Whether any finite dimension is at or above 80%.
    pub warn: bool,
}

/// Member dashboard view data.
pub struct DashboardView {
    /// Selected period.
    pub period: Period,
    /// Window start in unix ms.
    pub from_ms: u64,
    /// Window end in unix ms.
    pub to_ms: u64,
    /// Headline stats.
    pub totals: Totals,
    /// Per-model breakdown ranked by tokens.
    pub models: Vec<ModelRow>,
    /// Usage over time, one row per day in ascending order.
    pub days: Vec<DaySeriesRow>,
    /// Per-token-name usage shares ranked by tokens.
    pub token_shares: Vec<(String, u8)>,
    /// Quota summary for the current month.
    pub quota: QuotaSummary,
    /// Newest request rows for the recent-requests table.
    pub recent: Vec<RequestRow>,
}

/// Upper bound of records scanned for series and token-share derivation.
///
/// NOTE(storage-gap): the usage contract cannot group by (day, model) or by
/// downstream token, so those series derive from a bounded record scan.
/// 10k rows bounds worst-case work for the in-memory bootstrap adapter.
pub(crate) const SCAN_LIMIT: usize = 10_000;

/// Assembles the member dashboard for one user.
pub(crate) async fn assemble<S>(
    storage: &S,
    user: &UserId,
    period: Period,
    now_unix: u64,
) -> Result<DashboardView, ConsoleError>
where
    S: AccountStore + UsageStore + QuotaStore,
{
    let (from_ms, to_ms) = period.window_ms(now_unix);
    let month = ocp_kernel_quota::QuotaPeriod::containing(now_unix);
    let month_query = UsageQuery::new(
        Some(user.clone()),
        month.starts_at_unix() * 1_000,
        month.resets_at_unix() * 1_000,
        UsageGroup::Model,
    )
    .map_err(|_| ConsoleError::Backend)?;
    let month_rows = storage
        .query_usage(&month_query)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let usage_totals = build_usage_totals(&month_rows);

    let (composed, labeled) = compose_virtual_quota(storage, user)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let quota = build_quota_summary(composed, usage_totals, labeled, month.resets_at_unix());

    let window_query = UsageQuery::new(Some(user.clone()), from_ms, to_ms, UsageGroup::Model)
        .map_err(|_| ConsoleError::Backend)?;
    let model_rows = storage
        .query_usage(&window_query)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let totals = headline_totals(&model_rows);
    let models = model_breakdown(&model_rows);

    let records = storage
        .member_usage(user, SCAN_LIMIT)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let in_window: Vec<&UsageRecord> = records
        .iter()
        .filter(|record| {
            record.timestamp_unix_ms() >= from_ms && record.timestamp_unix_ms() < to_ms
        })
        .collect();
    let days = day_series(&in_window, from_ms, to_ms);
    let token_shares = token_share_rows(storage, user, &in_window).await;
    let recent = in_window
        .iter()
        .take(6)
        .map(|record| RequestRow::from_record(record, None))
        .collect::<Vec<_>>();
    let token_names = tokens::token_name_map(storage, user).await?;
    let recent = recent
        .into_iter()
        .map(|row| row.with_token_lookup(&token_names))
        .collect();

    Ok(DashboardView {
        period,
        from_ms,
        to_ms,
        totals,
        models,
        days,
        token_shares,
        quota,
        recent,
    })
}

fn build_quota_summary(
    quota: VirtualQuota,
    usage: UsageTotals,
    labeled: Vec<(String, ocp_kernel_quota::QuotaPolicy)>,
    resets_at_unix: u64,
) -> QuotaSummary {
    let total = DimensionProgress::derive(&quota, &usage, &Dimension::TokensTotal);
    let cost = DimensionProgress::derive(&quota, &usage, &Dimension::CostTotal);
    let mut models = Vec::new();
    let mut blocked = false;
    let mut warn = false;
    for (dimension, bound) in quota.iter() {
        let QuotaBound::Finite(_) = bound else {
            continue;
        };
        let progress = DimensionProgress::derive(&quota, &usage, dimension);
        if progress.percent >= 100 {
            blocked = true;
        }
        if progress.percent >= 80 {
            warn = true;
        }
        let model = match dimension {
            Dimension::TokensModel(model) | Dimension::CostModel(model) => model.clone(),
            Dimension::TokensTotal | Dimension::CostTotal => continue,
        };
        let label = model.as_str().to_owned();
        if !models
            .iter()
            .any(|(existing, _): &(String, DimensionProgress)| *existing == label)
        {
            models.push((label, progress));
        }
    }
    if !quota.has_sources() {
        blocked = true;
    }
    let sources = labeled
        .into_iter()
        .map(|(label, policy)| QuotaSourceRow {
            label,
            policy: clone_policy(&policy),
        })
        .collect();
    QuotaSummary {
        quota,
        usage,
        total,
        cost,
        models,
        sources,
        resets_at_unix,
        blocked,
        warn,
    }
}

fn headline_totals(rows: &[ocp_storage_contract::UsageAggregate]) -> Totals {
    let mut totals = Totals::default();
    for row in rows {
        totals.requests = totals.requests.saturating_add(row.requests());
        totals.input_tokens = totals.input_tokens.saturating_add(row.input_tokens());
        totals.output_tokens = totals.output_tokens.saturating_add(row.output_tokens());
        totals.cost_micro_usd = totals.cost_micro_usd.saturating_add(row.cost_micro_usd());
    }
    totals
}

fn model_breakdown(rows: &[ocp_storage_contract::UsageAggregate]) -> Vec<ModelRow> {
    let total_tokens: u64 = rows
        .iter()
        .map(|row| row.input_tokens() + row.output_tokens() + row.cache_read_tokens())
        .sum();
    let mut models: Vec<ModelRow> = rows
        .iter()
        .map(|row| {
            let tokens = row.input_tokens() + row.output_tokens() + row.cache_read_tokens();
            let share = tokens
                .saturating_mul(100)
                .checked_div(total_tokens)
                .map_or(0, |value| u8::try_from(value.min(100)).unwrap_or(100));
            ModelRow {
                model: row.group().to_owned(),
                requests: row.requests(),
                tokens,
                cost_micro_usd: row.cost_micro_usd(),
                share_percent: share,
            }
        })
        .collect();
    models.sort_by_key(|row| std::cmp::Reverse(row.tokens));
    models
}

fn day_series(records: &[&UsageRecord], from_ms: u64, to_ms: u64) -> Vec<DaySeriesRow> {
    let mut by_day: BTreeMap<u64, BTreeMap<String, u64>> = BTreeMap::new();
    for record in records {
        let day = record.timestamp_unix_ms() / DAY_MS * DAY_MS;
        let model = record.model().unwrap_or("unknown").to_owned();
        let tokens = record.input_tokens().unwrap_or(0)
            + record.output_tokens().unwrap_or(0)
            + record.cache_read_tokens().unwrap_or(0);
        *by_day.entry(day).or_default().entry(model).or_insert(0) += tokens;
    }
    let mut rows = Vec::new();
    let mut day = from_ms / DAY_MS * DAY_MS;
    while day < to_ms {
        let series_map = by_day.get(&day);
        let series: Vec<(String, u64)> = series_map
            .map(|map| map.iter().map(|(m, t)| (m.clone(), *t)).collect())
            .unwrap_or_default();
        rows.push(DaySeriesRow {
            day_start_ms: day,
            total: series.iter().map(|(_, t)| *t).sum(),
            series,
        });
        day += DAY_MS;
    }
    rows
}

async fn token_share_rows<S>(
    storage: &S,
    user: &UserId,
    records: &[&UsageRecord],
) -> Vec<(String, u8)>
where
    S: AccountStore,
{
    let names = tokens::token_name_map(storage, user)
        .await
        .unwrap_or_default();
    let mut by_token: BTreeMap<String, u64> = BTreeMap::new();
    let mut total = 0u64;
    for record in records {
        let tokens = record.input_tokens().unwrap_or(0)
            + record.output_tokens().unwrap_or(0)
            + record.cache_read_tokens().unwrap_or(0);
        if tokens == 0 {
            continue;
        }
        let key = record.attribution().downstream_key_id();
        let name = names
            .get(key.as_str())
            .cloned()
            .unwrap_or_else(|| "unknown".to_owned());
        *by_token.entry(name).or_insert(0) += tokens;
        total += tokens;
    }
    let mut rows: Vec<(String, u8)> = by_token
        .into_iter()
        .map(|(name, tokens)| {
            let share = tokens
                .saturating_mul(100)
                .checked_div(total)
                .map_or(0, |value| u8::try_from(value.min(100)).unwrap_or(100));
            (name, share)
        })
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.1));
    rows.truncate(5);
    rows
}
