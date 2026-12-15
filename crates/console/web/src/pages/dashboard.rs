//! The member dashboard page (`L2 dashboard` layout), copying `index.html`.

use ocp_console_usecases::{DashboardView, Period};
use ocp_kernel_quota::QuotaBound;

use crate::escape::esc;
use crate::fmt;
use crate::svg;

/// Renders the period pill group, copying the sample verbatim.
pub(crate) fn period_pills(active: Period, base: &str) -> String {
    let mut out = String::from(
        r#"<div class="filter-bar"><div class="pill-group" role="group" aria-label="Period filter">"#,
    );
    for period in Period::all() {
        let class = if period == active {
            "pill-option active"
        } else {
            "pill-option"
        };
        let label = period.as_str();
        out.push_str(&format!(
            r#"<button class="{class}" type="button" hx-get="{base}?period={label}" hx-target="main" aria-label="Filter period {label}">{label}</button>"#
        ));
    }
    out.push_str("</div></div>");
    out
}

/// Renders the quota meter card content for one progress.
fn quota_meter_card(view: &DashboardView) -> String {
    let quota = &view.quota;
    if !quota.quota.has_sources() {
        return r##"<article class="stat-card warn-accent"><div class="stat-label">Quota</div><div><span class="stat-value">blocked</span></div><div class="stat-sub">no quota sources — ask an admin</div></article>"##.to_owned();
    }
    match quota.total.limit {
        Some(limit) => {
            let percent = quota.total.percent;
            let reset_days = quota
                .resets_at_unix
                .saturating_sub(view.to_ms / 1_000)
                / 86_400;
            format!(
                r##"<article class="stat-card"><div class="stat-label">Quota</div><div><span class="stat-value">{percent}%</span></div><div class="quota-meter"><span style="width:{percent}%"></span></div><div class="stat-sub">{} / {} tokens · resets in {reset_days}d</div></article>"##,
                fmt::tokens(quota.total.used),
                fmt::tokens(limit),
            )
        }
        None => r##"<article class="stat-card"><div class="stat-label">Quota</div><div><span class="stat-value">unlimited</span></div><div class="stat-sub">no finite cap</div></article>"##.to_owned(),
    }
}

fn rank_rows(rows: &[(String, u8)]) -> String {
    let mut out = String::new();
    for (index, (label, percent)) in rows.iter().enumerate() {
        out.push_str(&format!(
            r#"<div class="rank-row">
  <div class="rank-label">{}</div>
  <div class="rank-meter"><span style="width:{percent}%;background:var(--chart-{})"></span></div>
  <div class="rank-percent">{percent}%</div>
</div>"#,
            esc(label),
            index % 6 + 1,
        ));
    }
    if rows.is_empty() {
        out.push_str(r#"<div class="empty-state"><p>No usage in this period yet.</p></div>"#);
    }
    out
}

fn recent_table(view: &DashboardView) -> String {
    let mut rows = String::new();
    for row in &view.recent {
        rows.push_str(&crate::pages::requests::row_html(row));
    }
    if view.recent.is_empty() {
        rows = r#"<tr><td colspan="7"><div class="empty-state"><p>No requests yet — create a token and point your agent at the proxy.</p></div></td></tr>"#.to_owned();
    }
    format!(
        r#"<section class="panel table-panel">
      <div class="panel-header"><h2 class="panel-title">Recent requests</h2><a class="view-all" href="/requests" hx-get="/requests" hx-target="main">View all →</a></div>
      <div class="table-scroll"><table class="data-table">
        <thead><tr><th>Time</th><th>Status</th><th>Model</th><th class="num">Latency</th><th class="num">In/out</th><th class="num">Est. cost</th><th>Token</th></tr></thead>
        <tbody>{rows}</tbody>
      </table></div>
    </section>"#
    )
}

fn quota_breakdown(view: &DashboardView) -> String {
    let mut rows = String::new();
    for source in &view.quota.sources {
        let mut parts = Vec::new();
        for (dimension, bound) in source.policy.iter() {
            let amount = match bound {
                QuotaBound::Finite(amount) => fmt::tokens(*amount),
                QuotaBound::Unlimited => "unlimited".to_owned(),
            };
            parts.push(format!("{} {}", esc(&dimension_label(dimension)), amount));
        }
        let summary = if parts.is_empty() {
            "empty policy".to_owned()
        } else {
            parts.join(" · ")
        };
        rows.push_str(&format!(
            r#"<tr><td class="member-cell"><strong>{}</strong></td><td class="mono">{summary}</td></tr>"#,
            esc(&source.label),
        ));
    }
    if rows.is_empty() {
        return String::new();
    }
    format!(
        r#"<section class="panel table-panel">
      <div class="panel-header"><h2 class="panel-title">Quota sources</h2></div>
      <div class="table-scroll"><table class="data-table">
        <thead><tr><th>Source</th><th>Allocation per month</th></tr></thead>
        <tbody>{rows}</tbody>
      </table></div>
    </section>"#
    )
}

/// Compact one-line label for a quota dimension.
pub(crate) fn dimension_label(dimension: &ocp_kernel_quota::Dimension) -> String {
    use ocp_kernel_quota::Dimension;
    match dimension {
        Dimension::TokensTotal => "total".to_owned(),
        Dimension::TokensModel(model) => format!("{} tokens", model.as_str()),
        Dimension::CostTotal => "cost".to_owned(),
        Dimension::CostModel(model) => format!("{} cost", model.as_str()),
    }
}

/// Renders the full `<main>` fragment for the dashboard.
pub(crate) fn render(view: &DashboardView) -> String {
    let banner = if view.quota.blocked {
        r#"<div class="banner err">Quota exhausted — requests reject until the month resets. Ask an admin to raise your allocation.</div>"#
    } else if view.quota.warn {
        r#"<div class="banner warn">Quota above 80% — pace your usage or ask an admin for more.</div>"#
    } else {
        ""
    };
    let models: Vec<(String, u8)> = view
        .models
        .iter()
        .take(5)
        .map(|row| (row.model.clone(), row.share_percent))
        .collect();
    let model_names: Vec<String> = view.models.iter().map(|row| row.model.clone()).collect();
    let content = format!(
        r#"    <header class="title-row">
      <h1>Dashboard</h1>
      <a class="view-all" href="/tokens" hx-get="/tokens" hx-target="main">Manage tokens →</a>
    </header>
    {banner}
    {pills}
    <section class="kpi-row" aria-label="Usage summary">
      <article class="stat-card"><div class="stat-label">Tokens</div><div><span class="stat-value">{tokens}</span></div></article>
      <article class="stat-card"><div class="stat-label">Requests</div><div><span class="stat-value">{requests}</span></div></article>
      <article class="stat-card"><div class="stat-label">Est. cost</div><div><span class="stat-value">~{cost}</span></div></article>
      {quota_card}
    </section>
    <section class="panel chart-wrap">
      <div class="panel-header"><h2 class="panel-title">Usage over time</h2><span class="chart-note mono">tokens · data may lag a few seconds</span></div>
      <div class="panel-body">{chart}</div>
    </section>
    <section class="rank-grid" aria-label="Usage breakdowns">
      <article class="panel"><div class="panel-header"><h2 class="panel-title">By model</h2></div><div class="panel-body">{model_ranks}</div></article>
      <article class="panel"><div class="panel-header"><h2 class="panel-title">By token</h2></div><div class="panel-body">{token_ranks}</div></article>
    </section>
    {breakdown}
    {recent}"#,
        pills = period_pills(view.period, ""),
        tokens = fmt::tokens(view.totals.input_tokens + view.totals.output_tokens),
        requests = view.totals.requests,
        cost = fmt::cost(view.totals.cost_micro_usd),
        quota_card = quota_meter_card(view),
        chart = svg::stacked_bars(
            &view.days,
            &model_names,
            "Token usage over the selected period"
        ),
        model_ranks = rank_rows(&models),
        token_ranks = rank_rows(&view.token_shares),
        breakdown = quota_breakdown(view),
        recent = recent_table(view),
    );
    crate::shell::main_column(&content)
}
