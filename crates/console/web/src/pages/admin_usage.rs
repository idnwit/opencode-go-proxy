//! The admin fleet usage page, copying `admin-usage.html`.

use ocp_console_usecases::{AdminFleetView, Period};

use crate::escape::esc;
use crate::fmt;
use crate::pages::dashboard::period_pills;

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
        out.push_str(r#"<div class="empty-state"><p>No fleet usage in this period yet.</p></div>"#);
    }
    out
}

/// Renders the full `<main>` fragment for the fleet usage page.
pub(crate) fn render(view: &AdminFleetView, period: Period) -> String {
    let member_ranks: Vec<(String, u8)> = view
        .members
        .iter()
        .take(5)
        .map(|row| (row.user_id.clone(), row.share_percent))
        .collect();
    let model_ranks: Vec<(String, u8)> = view
        .models
        .iter()
        .take(5)
        .map(|row| (row.model.clone(), row.share_percent))
        .collect();
    let mut member_rows = String::new();
    for row in &view.members {
        member_rows.push_str(&format!(
            r#"<tr>
  <td class="mono">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}%</td><td><a href="/admin/members/{}" hx-get="/admin/members/{}" hx-target="main">view</a></td>
</tr>"#,
            esc(&row.user_id),
            fmt::tokens(row.tokens),
            row.requests,
            fmt::cost(row.cost_micro_usd),
            row.share_percent,
            esc(&row.user_id),
            esc(&row.user_id),
        ));
    }
    if view.members.is_empty() {
        member_rows = r#"<tr><td colspan="6"><div class="empty-state"><p>No member usage yet — usage appears here as members start calling inference.</p></div></td></tr>"#.to_owned();
    }
    let content = format!(
        r#"    <header class="title-row">
      <h1>Fleet usage</h1>
      <a class="view-all" href="/admin/members" hx-get="/admin/members" hx-target="main">Manage quotas →</a>
    </header>
    {pills}
    <section class="kpi-row" aria-label="Fleet usage summary">
      <article class="stat-card"><div class="stat-label">Fleet tokens</div><div><span class="stat-value">{tokens}</span></div></article>
      <article class="stat-card"><div class="stat-label">Requests</div><div><span class="stat-value">{requests}</span></div></article>
      <article class="stat-card"><div class="stat-label">Active members</div><div><span class="stat-value">{members}</span></div></article>
      <article class="stat-card"><div class="stat-label">Est. cost</div><div><span class="stat-value">~{cost}</span></div></article>
    </section>
    <section class="rank-grid" aria-label="Fleet usage breakdowns">
      <article class="panel"><div class="panel-header"><h2 class="panel-title">Top members</h2></div><div class="panel-body">{member_rank_rows}</div></article>
      <article class="panel"><div class="panel-header"><h2 class="panel-title">By model</h2></div><div class="panel-body">{model_rank_rows}</div></article>
    </section>
    <section class="panel table-panel">
      <div class="panel-header"><h2 class="panel-title">Per member</h2><span class="chart-note mono">data may lag a few seconds</span></div>
      <div class="table-scroll"><table class="data-table">
        <thead><tr><th>Member</th><th class="num">Tokens</th><th class="num">Requests</th><th class="num">Est. cost</th><th class="num">Share</th><th></th></tr></thead>
        <tbody>{member_rows}</tbody>
      </table></div>
    </section>"#,
        pills = period_pills(period, "/admin/usage"),
        tokens = fmt::tokens(view.totals.input_tokens + view.totals.output_tokens),
        requests = view.totals.requests,
        members = view.members.len(),
        cost = fmt::cost(view.totals.cost_micro_usd),
        member_rank_rows = rank_rows(&member_ranks),
        model_rank_rows = rank_rows(&model_ranks),
    );
    crate::shell::main_column(&content)
}
