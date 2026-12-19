//! Member dashboard assembly.
//!
//! `docs/specs/console/04-usage-views.md`: quota progress with a per-source
//! breakdown, headline stats, usage over time stacked by model, and a
//! per-model breakdown table for the selected period.

use std::collections::BTreeMap;

use ocp_kernel_accounts::UserId;
use ocp_kernel_quota::{Dimension, QuotaBound, UsageTotals, VirtualQuota};
use ocp_metrics_engine::LabelMatcher;
use ocp_storage_contract::{
    AccountStore, QuotaStore, TimeSeriesStore, UsageAggregate, UsageGroup, UsageQuery, UsageStore,
};

use crate::live_requests::LiveRequestLog;
use crate::period::Period;
use crate::quota_view::{
    DimensionProgress, build_usage_totals, clone_policy, compose_virtual_quota,
};
use crate::requests::RequestRow;
use crate::{ConsoleError, tokens};

/// Milliseconds per UTC day for day-bucket alignment.
pub(crate) const DAY_MS: u64 = 86_400_000;

/// Headline stats for the selected period.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    /// Completed-record count in the window.
    pub requests: u64,
    /// Incomplete-record count in the window.
    pub incomplete_requests: u64,
    /// Failed-record count in the window.
    pub failed_requests: u64,
    /// Summed input tokens.
    pub input_tokens: u64,
    /// Summed output tokens.
    pub output_tokens: u64,
    /// Summed reasoning tokens.
    pub reasoning_tokens: u64,
    /// Summed cache-write tokens.
    pub cache_write_tokens: u64,
    /// Summed micro-USD cost estimate.
    pub cost_micro_usd: u64,
    /// Weighted average time to first byte in milliseconds.
    pub avg_ttft_ms: Option<u64>,
    /// Weighted average generation tokens per second.
    pub avg_tps: Option<f64>,
    /// Cache hit rate percentage across prompt input tokens.
    pub cache_hit_percent: Option<u8>,
}

/// One per-model breakdown row.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelRow {
    /// Exact model id.
    pub model: String,
    /// Requests in window.
    pub requests: u64,
    /// Incomplete requests in window.
    pub incomplete_requests: u64,
    /// Failed requests in window.
    pub failed_requests: u64,
    /// Summed input tokens.
    pub input_tokens: u64,
    /// Summed output tokens.
    pub output_tokens: u64,
    /// Summed cache-read tokens.
    pub cache_read_tokens: u64,
    /// Total tokens (in + out + cache read).
    pub tokens: u64,
    /// Summed reasoning tokens.
    pub reasoning_tokens: u64,
    /// Summed cache-write tokens.
    pub cache_write_tokens: u64,
    /// Cost estimate in micro-USD.
    pub cost_micro_usd: u64,
    /// Share of total tokens in percent.
    pub share_percent: u8,
    /// Weighted average time to first byte in milliseconds.
    pub avg_ttft_ms: Option<u64>,
    /// Weighted average generation tokens per second.
    pub avg_tps: Option<f64>,
    /// Cache hit rate percentage across prompt input tokens.
    pub cache_hit_percent: Option<u8>,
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
    /// Active model filter, when present.
    pub model_filter: Option<String>,
    /// Window start in unix ms.
    pub from_ms: u64,
    /// Window end in unix ms.
    pub to_ms: u64,
    /// Headline stats.
    pub totals: Totals,
    /// Per-model breakdown ranked by tokens, already model-filtered.
    pub models: Vec<ModelRow>,
    /// Models observed in the window before filtering, ranked by tokens.
    pub models_available: Vec<String>,
    /// Tokens-over-time series, already model-filtered.
    pub traffic: crate::traffic::TrafficSeries,
    /// Usage over time, one row per day in ascending order.
    pub days: Vec<DaySeriesRow>,
    /// Per-token-name usage shares ranked by tokens.
    pub token_shares: Vec<(String, u8)>,
    /// Quota summary for the current month.
    pub quota: QuotaSummary,
    /// Newest request rows for the recent-requests table.
    pub recent: Vec<RequestRow>,
}

/// Upper bound of live requests scanned for request-history pagination.
pub(crate) const SCAN_LIMIT: usize = 10_000;

/// Assembles the member dashboard for one user.
pub(crate) async fn assemble<S>(
    storage: &S,
    live_requests: &dyn LiveRequestLog,
    user: &UserId,
    period: Period,
    model_filter: Option<String>,
    now_unix: u64,
) -> Result<DashboardView, ConsoleError>
where
    S: AccountStore + UsageStore + QuotaStore + TimeSeriesStore,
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
    let unfiltered_models = model_breakdown(&model_rows);
    let models_available: Vec<String> = unfiltered_models
        .iter()
        .map(|row| row.model.clone())
        .collect();
    // The model filter applies to traffic and the breakdown, never the KPI
    // row (`04-usage-views.md` unified anatomy rule 1).
    let models = match &model_filter {
        Some(filter) => unfiltered_models
            .into_iter()
            .filter(|row| row.model == *filter)
            .collect(),
        None => unfiltered_models,
    };

    let day_model_query = UsageQuery::new(Some(user.clone()), from_ms, to_ms, UsageGroup::DayModel)
        .map_err(|_| ConsoleError::Backend)?;
    let day_model_rows = storage
        .query_usage(&day_model_query)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let days = crate::day_series::day_series(&day_model_rows, from_ms, to_ms);

    // Traffic over time: `ocp_tokens_total` carries `user_id` + `model` +
    // `token_kind` labels, so summing grouped by model reproduces the rollup
    // token definition (in + out + cache read) at ladder resolution instead
    // of day grain. When the window holds no timeseries points at all —
    // usage dual-written before the timeseries store existed — the honest
    // fallback is the same token facts at day grain from the rollups,
    // never a fabricated empty chart.
    let from_unix_s = from_ms / 1_000;
    let to_unix_s = to_ms / 1_000;
    let (merged, bucket_secs) = crate::traffic::merged_model_traffic(
        storage,
        "ocp_tokens_total",
        vec![LabelMatcher::Eq(
            "user_id".to_owned(),
            user.as_str().to_owned(),
        )],
        from_unix_s,
        to_unix_s,
    )
    .await?;
    let (merged, bucket_secs) = if merged.is_empty() && !day_model_rows.is_empty() {
        (
            crate::day_series::rollup_fallback_grid(&day_model_rows),
            DAY_MS / 1_000,
        )
    } else {
        (merged, bucket_secs)
    };
    let (mut traffic, _) = crate::traffic::align_traffic(&merged, bucket_secs);
    if let Some(filter) = &model_filter {
        crate::traffic::filter_traffic(&mut traffic, filter);
    }

    let key_query = UsageQuery::new(
        Some(user.clone()),
        from_ms,
        to_ms,
        UsageGroup::DownstreamKey,
    )
    .map_err(|_| ConsoleError::Backend)?;
    let key_rows = storage
        .query_usage(&key_query)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let token_names = tokens::token_name_map(storage, user).await?;
    let token_shares = token_share_rows(&token_names, &key_rows);

    let recent = live_requests
        .recent_for_user(user, 6)
        .iter()
        .map(|entry| RequestRow::from_live(entry, None).with_token_lookup(&token_names))
        .collect();

    Ok(DashboardView {
        period,
        model_filter,
        from_ms,
        to_ms,
        totals,
        models,
        models_available,
        traffic,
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
    let scan = scan_finite_dimensions(&quota, &usage);
    let sources = labeled
        .into_iter()
        .map(|(label, policy)| QuotaSourceRow {
            label,
            policy: clone_policy(&policy),
        })
        .collect();
    QuotaSummary {
        blocked: scan.blocked || !quota.has_sources(),
        warn: scan.warn,
        models: scan.models,
        quota,
        usage,
        total,
        cost,
        sources,
        resets_at_unix,
    }
}

/// Threshold scan result over the finite quota dimensions.
struct DimensionScan {
    /// Per-model progresses for models carrying finite caps, deduplicated.
    models: Vec<(String, DimensionProgress)>,
    /// Whether any finite dimension is at 100%.
    blocked: bool,
    /// Whether any finite dimension is at or above 80%.
    warn: bool,
}

/// Scans finite dimensions once, collecting per-model progresses and the
/// blocked/warn threshold flags.
fn scan_finite_dimensions(quota: &VirtualQuota, usage: &UsageTotals) -> DimensionScan {
    let mut scan = DimensionScan {
        models: Vec::new(),
        blocked: false,
        warn: false,
    };
    for (dimension, bound) in quota.iter() {
        let QuotaBound::Finite(_) = bound else {
            continue;
        };
        let progress = DimensionProgress::derive(quota, usage, dimension);
        scan.blocked |= progress.percent >= 100;
        scan.warn |= progress.percent >= 80;
        let model = match dimension {
            Dimension::TokensModel(model) | Dimension::CostModel(model) => model.clone(),
            Dimension::TokensTotal | Dimension::CostTotal => continue,
        };
        let label = model.as_str().to_owned();
        if !scan
            .models
            .iter()
            .any(|(existing, _): &(String, DimensionProgress)| *existing == label)
        {
            scan.models.push((label, progress));
        }
    }
    scan
}

pub(crate) fn avg_ttft_ms(first_byte_ms_sum: u64, first_byte_count: u64) -> Option<u64> {
    first_byte_ms_sum.checked_div(first_byte_count)
}

pub(crate) fn avg_tps(gen_output_tokens: u64, gen_ms_sum: u64) -> Option<f64> {
    if gen_ms_sum == 0 {
        None
    } else {
        Some((gen_output_tokens as f64) * 1_000.0 / (gen_ms_sum as f64))
    }
}

pub(crate) fn cache_hit_percent(cache_read_tokens: u64, input_tokens: u64) -> Option<u8> {
    let denom = input_tokens.saturating_add(cache_read_tokens);
    if denom == 0 {
        return None;
    }
    let pct = cache_read_tokens.saturating_mul(100) / denom;
    Some(u8::try_from(pct.min(100)).unwrap_or(100))
}

pub(crate) fn headline_totals(rows: &[UsageAggregate]) -> Totals {
    let mut totals = Totals::default();
    let mut cache_read_tokens = 0u64;
    let mut first_byte_ms_sum = 0u64;
    let mut first_byte_count = 0u64;
    let mut gen_ms_sum = 0u64;
    let mut gen_output_tokens = 0u64;
    for row in rows {
        totals.requests = totals.requests.saturating_add(row.requests());
        totals.incomplete_requests = totals
            .incomplete_requests
            .saturating_add(row.incomplete_requests());
        totals.failed_requests = totals.failed_requests.saturating_add(row.failed_requests());
        totals.input_tokens = totals.input_tokens.saturating_add(row.input_tokens());
        totals.output_tokens = totals.output_tokens.saturating_add(row.output_tokens());
        totals.reasoning_tokens = totals
            .reasoning_tokens
            .saturating_add(row.reasoning_tokens());
        totals.cache_write_tokens = totals
            .cache_write_tokens
            .saturating_add(row.cache_write_tokens());
        totals.cost_micro_usd = totals.cost_micro_usd.saturating_add(row.cost_micro_usd());
        cache_read_tokens = cache_read_tokens.saturating_add(row.cache_read_tokens());
        first_byte_ms_sum = first_byte_ms_sum.saturating_add(row.first_byte_ms_sum());
        first_byte_count = first_byte_count.saturating_add(row.first_byte_count());
        gen_ms_sum = gen_ms_sum.saturating_add(row.gen_ms_sum());
        gen_output_tokens = gen_output_tokens.saturating_add(row.gen_output_tokens());
    }
    totals.avg_ttft_ms = avg_ttft_ms(first_byte_ms_sum, first_byte_count);
    totals.avg_tps = avg_tps(gen_output_tokens, gen_ms_sum);
    totals.cache_hit_percent = cache_hit_percent(cache_read_tokens, totals.input_tokens);
    totals
}

pub(crate) fn model_breakdown(rows: &[UsageAggregate]) -> Vec<ModelRow> {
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
                input_tokens: row.input_tokens(),
                output_tokens: row.output_tokens(),
                cache_read_tokens: row.cache_read_tokens(),
                requests: row.requests(),
                incomplete_requests: row.incomplete_requests(),
                failed_requests: row.failed_requests(),
                tokens,
                reasoning_tokens: row.reasoning_tokens(),
                cache_write_tokens: row.cache_write_tokens(),
                cost_micro_usd: row.cost_micro_usd(),
                share_percent: share,
                avg_ttft_ms: avg_ttft_ms(row.first_byte_ms_sum(), row.first_byte_count()),
                avg_tps: avg_tps(row.gen_output_tokens(), row.gen_ms_sum()),
                cache_hit_percent: cache_hit_percent(row.cache_read_tokens(), row.input_tokens()),
            }
        })
        .collect();
    models.sort_by_key(|row| std::cmp::Reverse(row.tokens));
    models
}

fn token_share_rows(
    names: &BTreeMap<String, String>,
    key_rows: &[UsageAggregate],
) -> Vec<(String, u8)> {
    let mut by_token: BTreeMap<String, u64> = BTreeMap::new();
    let mut total = 0u64;
    for row in key_rows {
        let tokens = row.input_tokens() + row.output_tokens() + row.cache_read_tokens();
        if tokens == 0 {
            continue;
        }
        let name = names
            .get(row.group())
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
