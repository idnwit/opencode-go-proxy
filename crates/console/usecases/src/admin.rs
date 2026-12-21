//! Admin view assemblies: fleet usage, member drill-down, team editing.
//!
//! `docs/specs/console/04-usage-views.md` admin rules: fleet dashboard
//! aggregated across members with a per-member ranked table, per-member
//! drill-down with policy editing, and team views per `05-teams.md`.

use ocp_kernel_accounts::UserId;
use ocp_kernel_quota::{Dimension, QuotaPolicy, UsageTotals, VirtualQuota};
use ocp_storage_contract::{AccountStore, QuotaStore, UsageGroup, UsageQuery, UsageStore};

use crate::quota_view::{DimensionProgress, build_usage_totals, compose_virtual_quota};
use crate::{ConsoleError, ModelRow, Totals};

/// One per-member ranked fleet row.
#[derive(Clone)]
pub struct FleetMemberRow {
    /// Internal member id; fleet rows rank by usage before member records
    /// exist for them, so this row stays keyed on the opaque id.
    pub user_id: String,
    /// Member display name when provisioned, otherwise the opaque id.
    pub display_name: String,
    /// Verified email when provisioned.
    pub email: String,
    /// Total tokens in the window.
    pub tokens: u64,
    /// Requests in the window.
    pub requests: u64,
    /// Cost estimate in micro-USD.
    pub cost_micro_usd: u64,
    /// Share of fleet tokens in percent.
    pub share_percent: u8,
}

/// One model × provider comparison row for admin fleet observability.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderComparisonRow {
    /// Exact model id (or `—` when absent).
    pub model: String,
    /// Upstream provider id.
    pub provider: String,
    /// Completed + incomplete requests in window.
    pub requests: u64,
    /// Error rate percentage (`failed / (requests + failed)`).
    pub error_rate_percent: u8,
    /// Weighted average time to first byte in milliseconds.
    pub avg_ttft_ms: Option<u64>,
    /// Weighted average generation tokens per second.
    pub avg_tps: Option<f64>,
    /// Cache hit rate percentage across prompt input tokens.
    pub cache_hit_percent: Option<u8>,
    /// Cost per 1M tokens in micro-USD, when tokens > 0.
    pub cost_per_1m_micro_usd: Option<u64>,
    /// Total cost estimate in micro-USD.
    pub cost_micro_usd: u64,
}

/// Admin fleet usage view data.
pub struct AdminFleetView {
    /// Fleet headline stats.
    pub totals: Totals,
    /// Per-member rows ranked by tokens.
    pub members: Vec<FleetMemberRow>,
    /// Per-model rows ranked by tokens.
    pub models: Vec<ModelRow>,
    /// Per-(model, provider) comparison rows.
    pub provider_comparison: Vec<ProviderComparisonRow>,
}

/// Admin member drill-down view data.
pub struct AdminMemberView {
    /// The member id under inspection.
    pub user_id: UserId,
    /// Display name when the member is provisioned.
    pub display_name: String,
    /// Verified email when provisioned.
    pub email: String,
    /// Console role when the member record exists.
    pub role: ocp_kernel_accounts::Role,
    /// Whether the member is enabled; meaningful only when `provisioned`.
    pub enabled: bool,
    /// Whether a member record exists for this id.
    pub provisioned: bool,
    /// Whether request-body tracing is enabled for this member.
    pub trace_enabled: bool,
    /// Private policy when set.
    pub private_policy: Option<QuotaPolicy>,
    /// Composed virtual quota.
    pub quota: VirtualQuota,
    /// Month usage totals.
    pub usage: UsageTotals,
    /// Total-tokens progress.
    pub total: DimensionProgress,
    /// Total-cost progress.
    pub cost: DimensionProgress,
    /// Quota sources with labels.
    pub sources: Vec<(String, QuotaPolicy)>,
    /// The member's token rows for admin revocation; never carries plaintext.
    pub tokens: Vec<crate::TokenRow>,
    /// The member usage anatomy for the selected period — the same assembly
    /// the member sees at `/`, so the admin drill-down answers with the
    /// member's own numbers (`04-usage-views.md` unified anatomy).
    pub usage_view: crate::DashboardView,
}

/// Assembles the fleet view for one window.
pub(crate) async fn fleet<S>(
    storage: &S,
    from_ms: u64,
    to_ms: u64,
) -> Result<AdminFleetView, ConsoleError>
where
    S: AccountStore + UsageStore,
{
    let roster: std::collections::BTreeMap<String, (String, String)> = storage
        .list_members()
        .await
        .map_err(|_| ConsoleError::Backend)?
        .into_iter()
        .map(|member| {
            (
                member.id().as_str().to_owned(),
                (member.display_name().to_owned(), member.email().to_owned()),
            )
        })
        .collect();
    let by_user = UsageQuery::new(None, from_ms, to_ms, UsageGroup::User)
        .map_err(|_| ConsoleError::Backend)?;
    let user_rows = storage
        .query_usage(&by_user)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let by_model = UsageQuery::new(None, from_ms, to_ms, UsageGroup::Model)
        .map_err(|_| ConsoleError::Backend)?;
    let model_rows = storage
        .query_usage(&by_model)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let by_provider = UsageQuery::new(None, from_ms, to_ms, UsageGroup::ModelProvider)
        .map_err(|_| ConsoleError::Backend)?;
    let provider_rows = storage
        .query_usage(&by_provider)
        .await
        .map_err(|_| ConsoleError::Backend)?;

    let totals = crate::dashboard::headline_totals(&user_rows);
    let fleet_tokens: u64 = user_rows
        .iter()
        .map(|row| row.input_tokens() + row.output_tokens() + row.cache_read_tokens())
        .sum();
    let mut members: Vec<FleetMemberRow> = user_rows
        .iter()
        .map(|row| {
            let tokens = row.input_tokens() + row.output_tokens() + row.cache_read_tokens();
            let (display_name, email) = roster
                .get(row.group())
                .cloned()
                .unwrap_or_else(|| (row.group().to_owned(), String::new()));
            FleetMemberRow {
                user_id: row.group().to_owned(),
                display_name,
                email,
                tokens,
                requests: row.requests(),
                cost_micro_usd: row.cost_micro_usd(),
                share_percent: tokens
                    .saturating_mul(100)
                    .checked_div(fleet_tokens)
                    .map_or(0, |share| u8::try_from(share.min(100)).unwrap_or(100)),
            }
        })
        .collect();
    members.sort_by_key(|row| std::cmp::Reverse(row.tokens));

    let models = crate::dashboard::model_breakdown(&model_rows);

    let mut provider_comparison: Vec<ProviderComparisonRow> = provider_rows
        .iter()
        .map(|row| {
            let (model, provider) = row
                .group()
                .split_once('|')
                .map(|(m, p)| (m.to_owned(), p.to_owned()))
                .unwrap_or_else(|| (row.group().to_owned(), row.provider().to_owned()));
            let total_attempts = row.requests().saturating_add(row.failed_requests());
            let error_rate_percent = row
                .failed_requests()
                .saturating_mul(100)
                .checked_div(total_attempts)
                .map_or(0, |v| u8::try_from(v.min(100)).unwrap_or(100));
            let tokens = row
                .input_tokens()
                .saturating_add(row.output_tokens())
                .saturating_add(row.cache_read_tokens());
            let cost_per_1m_micro_usd = if tokens > 0 {
                let scaled = (u128::from(row.cost_micro_usd())).saturating_mul(1_000_000)
                    / u128::from(tokens);
                Some(u64::try_from(scaled).unwrap_or(u64::MAX))
            } else {
                None
            };
            ProviderComparisonRow {
                model,
                provider,
                requests: row.requests(),
                error_rate_percent,
                avg_ttft_ms: crate::dashboard::avg_ttft_ms(
                    row.first_byte_ms_sum(),
                    row.first_byte_count(),
                ),
                avg_tps: crate::dashboard::avg_tps(row.gen_output_tokens(), row.gen_ms_sum()),
                cache_hit_percent: crate::dashboard::cache_hit_percent(
                    row.cache_read_tokens(),
                    row.input_tokens(),
                ),
                cost_per_1m_micro_usd,
                cost_micro_usd: row.cost_micro_usd(),
            }
        })
        .collect();
    provider_comparison.sort_by(|a, b| {
        b.requests
            .cmp(&a.requests)
            .then_with(|| a.model.cmp(&b.model))
            .then_with(|| a.provider.cmp(&b.provider))
    });

    Ok(AdminFleetView {
        totals,
        members,
        models,
        provider_comparison,
    })
}

/// Assembles the admin drill-down for one member.
pub(crate) async fn member_detail<S>(
    storage: &S,
    live_requests: &dyn crate::live_requests::LiveRequestLog,
    user: &UserId,
    period: crate::period::Period,
    model_filter: Option<String>,
    now_unix: u64,
) -> Result<AdminMemberView, ConsoleError>
where
    S: AccountStore + UsageStore + QuotaStore + ocp_storage_contract::TimeSeriesStore,
{
    let month = ocp_kernel_quota::QuotaPeriod::containing(now_unix);
    let query = UsageQuery::new(
        Some(user.clone()),
        month.starts_at_unix() * 1_000,
        month.resets_at_unix() * 1_000,
        UsageGroup::Model,
    )
    .map_err(|_| ConsoleError::Backend)?;
    let rows = storage
        .query_usage(&query)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let usage = build_usage_totals(&rows);
    let private_policy = storage
        .private_policy(user)
        .await
        .map_err(|_| ConsoleError::Backend)?
        .map(|policy| crate::quota_view::clone_policy(&policy));
    let (quota, labeled) = compose_virtual_quota(storage, user)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let total = DimensionProgress::derive(&quota, &usage, &Dimension::TokensTotal);
    let cost = DimensionProgress::derive(&quota, &usage, &Dimension::CostTotal);
    let sources = labeled
        .into_iter()
        .map(|(label, policy)| (label, crate::quota_view::clone_policy(&policy)))
        .collect();
    let member = storage
        .find_member(user)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let tokens = crate::tokens::list_rows(storage, user, now_unix).await?;
    let usage_view =
        crate::dashboard::assemble(storage, live_requests, user, period, model_filter, now_unix)
            .await?;
    Ok(AdminMemberView {
        user_id: user.clone(),
        display_name: member
            .as_ref()
            .map(|m| m.display_name().to_owned())
            .unwrap_or_else(|| user.as_str().to_owned()),
        email: member
            .as_ref()
            .map(|m| m.email().to_owned())
            .unwrap_or_default(),
        role: member
            .as_ref()
            .map(|m| m.role())
            .unwrap_or(ocp_kernel_accounts::Role::Member),
        enabled: member.as_ref().is_some_and(|m| m.enabled()),
        provisioned: member.is_some(),
        trace_enabled: member
            .as_ref()
            .is_some_and(ocp_kernel_accounts::Member::trace_enabled),
        private_policy,
        quota,
        usage,
        total,
        cost,
        sources,
        tokens,
        usage_view,
    })
}

/// One row of the admin members list.
pub struct AdminMemberRow {
    /// Member id.
    pub user_id: UserId,
    /// Display name.
    pub display_name: String,
    /// Verified email.
    pub email: String,
    /// Console role.
    pub role: ocp_kernel_accounts::Role,
    /// Whether the member is enabled for console and inference.
    pub enabled: bool,
    /// Whether request-body tracing is enabled for this member.
    pub trace_enabled: bool,
    /// Private policy summary when present.
    pub private_policy: Option<QuotaPolicy>,
    /// Team names the member belongs to.
    pub teams: Vec<String>,
    /// Month tokens used.
    pub month_tokens: u64,
    /// Effective total-tokens progress.
    pub progress: DimensionProgress,
    /// Effective total-cost progress.
    pub cost_progress: DimensionProgress,
}

/// Assembles the admin members list with quota composition per member.
///
/// Per-member composition is N+1 by construction; the in-memory bootstrap
/// adapter makes each read trivial, and the durable adapter contract review
/// is the place to batch this if it ever matters.
pub(crate) async fn members_list<S>(
    storage: &S,
    now_unix: u64,
) -> Result<Vec<AdminMemberRow>, ConsoleError>
where
    S: AccountStore + UsageStore + QuotaStore,
{
    let month = ocp_kernel_quota::QuotaPeriod::containing(now_unix);
    let mut rows = Vec::new();
    let members = storage
        .list_members()
        .await
        .map_err(|_| ConsoleError::Backend)?;
    for member in &members {
        let user = member.id();
        let query = UsageQuery::new(
            Some(user.clone()),
            month.starts_at_unix() * 1_000,
            month.resets_at_unix() * 1_000,
            UsageGroup::Model,
        )
        .map_err(|_| ConsoleError::Backend)?;
        let usage_rows = storage
            .query_usage(&query)
            .await
            .map_err(|_| ConsoleError::Backend)?;
        let usage = build_usage_totals(&usage_rows);
        let month_tokens = usage.get(&Dimension::TokensTotal);
        let (quota, labeled) = compose_virtual_quota(storage, user)
            .await
            .map_err(|_| ConsoleError::Backend)?;
        let progress = DimensionProgress::derive(&quota, &usage, &Dimension::TokensTotal);
        let cost_progress = DimensionProgress::derive(&quota, &usage, &Dimension::CostTotal);
        let private_policy = storage
            .private_policy(user)
            .await
            .map_err(|_| ConsoleError::Backend)?
            .map(|policy| crate::quota_view::clone_policy(&policy));
        rows.push(AdminMemberRow {
            user_id: user.clone(),
            display_name: member.display_name().to_owned(),
            email: member.email().to_owned(),
            role: member.role(),
            enabled: member.enabled(),
            trace_enabled: member.trace_enabled(),
            private_policy,
            teams: labeled
                .iter()
                .filter(|(label, _)| label != "private")
                .map(|(label, _)| label.clone())
                .collect(),
            month_tokens,
            progress,
            cost_progress,
        });
    }
    rows.sort_by(|a, b| a.user_id.cmp(&b.user_id));
    Ok(rows)
}
