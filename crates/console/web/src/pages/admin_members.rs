//! Admin members list and member drill-down pages, copying `admin-members.html`
//! and `admin-member-detail.html`.

use ocp_console_usecases::{AdminMemberView, RequestRow};
use ocp_kernel_quota::QuotaBound;

use crate::escape::esc;
use crate::fmt;
use crate::pages::dashboard::dimension_label;

/// Compact policy format: `500k total · $50 cost · 2 model caps`.
pub(crate) fn compact_policy(policy: &ocp_kernel_quota::QuotaPolicy) -> String {
    use ocp_kernel_quota::Dimension;
    let mut parts = Vec::new();
    let mut model_caps = 0usize;
    for (dimension, bound) in policy.iter() {
        let format_amount = |micro_cost: bool, amount: &QuotaBound| match amount {
            QuotaBound::Finite(amount) if micro_cost => fmt::cost(*amount),
            QuotaBound::Finite(amount) => fmt::tokens(*amount),
            QuotaBound::Unlimited => "unlimited".to_owned(),
        };
        match dimension {
            Dimension::TokensTotal => parts.push(format!("{} total", format_amount(false, bound))),
            Dimension::CostTotal => parts.push(format!("{} cost", format_amount(true, bound))),
            Dimension::TokensModel(_) | Dimension::CostModel(_) => model_caps += 1,
        }
    }
    if model_caps > 0 {
        parts.push(format!("{model_caps} model caps"));
    }
    if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(" · ")
    }
}

/// Renders the members list with real roster rows.
pub(crate) fn render_list(rows: &[ocp_console_usecases::AdminMemberRow]) -> String {
    let mut body = String::new();
    for row in rows {
        let percent = row.progress.percent;
        let meter = mini_meter(
            percent,
            &format!(
                "{} / {} tokens",
                fmt::tokens(row.progress.used),
                row.progress
                    .limit
                    .map(fmt::tokens)
                    .unwrap_or_else(|| "∞".to_owned())
            ),
        );
        let role_pill = match row.role {
            ocp_kernel_accounts::Role::Admin => r#"<span class="pill pill-info">admin</span>"#,
            ocp_kernel_accounts::Role::Member => r#"<span class="pill pill-dim">member</span>"#,
        };
        let private = row
            .private_policy
            .as_ref()
            .map(compact_policy)
            .unwrap_or_else(|| r#"<span class="mono dim">none</span>"#.to_owned());
        let teams = if row.teams.is_empty() {
            r#"<span class="mono dim">—</span>"#.to_owned()
        } else {
            format!(
                r#"<span class="mono">{}</span>"#,
                esc(&row.teams.join(" · "))
            )
        };
        let user = esc(row.user_id.as_str());
        body.push_str(&format!(
            r#"<tr>
  <td class="member-cell"><strong>{}</strong><span>{}</span></td><td>{role_pill}</td><td>{private}</td><td>{teams}</td><td>{meter}</td><td><a href="/admin/members/{user}" hx-get="/admin/members/{user}" hx-target="main">view</a></td>
</tr>"#,
            esc(&row.display_name),
            esc(&row.email),
        ));
    }
    if rows.is_empty() {
        body = r#"<tr><td colspan="6"><div class="empty-state"><p>No members yet. Members appear here after their first sign-in.</p></div></td></tr>"#.to_owned();
    }
    let content = format!(
        r##"    <header class="title-row">
      <h1>Members</h1>
    </header>
    <section class="panel table-panel">
      <div class="table-scroll"><table class="data-table">
        <thead><tr><th>Member</th><th>Role</th><th>Private quota</th><th>Teams quota</th><th>This month</th><th>Actions</th></tr></thead>
        <tbody>{body}</tbody>
      </table></div>
    </section>"##
    );
    crate::shell::main_column(&content)
}

/// Renders the mini-meter cell used in member listings.
pub(crate) fn mini_meter(percent: u8, label: &str) -> String {
    let class = if percent >= 100 {
        "err"
    } else if percent >= 80 {
        "warn"
    } else {
        "ok"
    };
    format!(
        r#"<div class="month-usage"><div class="month-top"><div class="mini-meter {class}"><span style="width:{percent}%"></span></div><span class="month-percent">{percent}%</span></div><div class="month-tokens">{}</div></div>"#,
        esc(label),
    )
}

fn policy_summary(view: &AdminMemberView) -> String {
    let mut parts = Vec::new();
    for (dimension, bound) in view.quota.iter() {
        let amount = match bound {
            QuotaBound::Finite(amount) => fmt::tokens(*amount),
            QuotaBound::Unlimited => "unlimited".to_owned(),
        };
        parts.push(format!("{} {}", dimension_label(dimension), amount));
    }
    if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(" · ")
    }
}

/// Renders the member drill-down (`L4 detail` layout).
pub(crate) fn render_detail(
    view: &AdminMemberView,
    recent: &[RequestRow],
    now_unix: u64,
) -> String {
    let percent = view.total.percent;
    let mut source_rows = String::new();
    for (label, policy) in &view.sources {
        let mut parts = Vec::new();
        for (dimension, bound) in policy.iter() {
            let amount = match bound {
                QuotaBound::Finite(amount) => fmt::tokens(*amount),
                QuotaBound::Unlimited => "unlimited".to_owned(),
            };
            parts.push(format!("{} {}", dimension_label(dimension), amount));
        }
        source_rows.push_str(&format!(
            r#"<tr>
  <td class="member-cell"><strong>{}</strong></td>
  <td class="mono">{}</td>
  <td class="dim" style="font-size:var(--text-sm)">face-value allocation</td>
</tr>"#,
            esc(label),
            esc(&parts.join(" · ")),
        ));
    }
    if view.sources.is_empty() {
        source_rows = r#"<tr><td colspan="3"><div class="empty-state"><p>No quota sources — this member is fully blocked.</p></div></td></tr>"#.to_owned();
    }
    let mut request_rows = String::new();
    for row in recent {
        request_rows.push_str(&crate::pages::requests::row_html(row));
    }
    if recent.is_empty() {
        request_rows = r#"<tr><td colspan="7"><div class="empty-state"><p>No requests this month.</p></div></td></tr>"#.to_owned();
    }
    let used = view.total.used;
    let mut token_rows = String::new();
    for token in &view.tokens {
        let status = if token.active {
            r#"<span class="pill pill-ok">active</span>"#
        } else {
            r#"<span class="pill pill-dim">revoked</span>"#
        };
        let action = if token.active {
            format!(
                r#"<button class="btn btn-ghost" type="button" hx-delete="/admin/members/{}/tokens/{}" hx-target="main" hx-confirm="Revoke token {}?">revoke</button>"#,
                esc(view.user_id.as_str()),
                esc(token.id.as_str()),
                esc(&token.name),
            )
        } else {
            r#"<span class="mono dim">—</span>"#.to_owned()
        };
        token_rows.push_str(&format!(
            r#"<tr><td>{}</td><td class="mono">{}</td><td>{status}</td><td>{action}</td></tr>"#,
            esc(&token.name),
            esc(&token.masked),
        ));
    }
    if view.tokens.is_empty() {
        token_rows = r#"<tr><td colspan="4"><div class="empty-state"><p>No tokens yet — members create their own tokens.</p></div></td></tr>"#.to_owned();
    }
    let limit = view
        .total
        .limit
        .map(fmt::tokens)
        .unwrap_or_else(|| "unlimited".to_owned());
    let summary = policy_summary(view);
    let display = esc(&view.display_name);
    let email = esc(&view.email);
    let _ = now_unix;
    let user = esc(view.user_id.as_str());
    let content = format!(
        r#"    <header class="title-row" style="align-items:flex-end">
      <div>
        <a class="back-link" href="/admin/members" hx-get="/admin/members" hx-target="main">← Members</a>
        <h1>{display}</h1>
        <p class="page-subtitle">{email}</p>
      </div>
    </header>
    <section class="kpi-row" style="grid-template-columns:repeat(3,minmax(0,1fr))" aria-label="Member summary">
      <article class="stat-card"><div class="stat-label">This month</div><div><span class="stat-value">{}</span></div><div class="stat-sub">tokens</div></article>
      <article class="stat-card"><div class="stat-label">Effective quota now</div><div><span class="stat-value">{percent}%</span></div><div class="quota-meter"><span style="width:{percent}%"></span></div><div class="stat-sub">private + teams</div></article>
      <article class="stat-card"><div class="stat-label">Limit</div><div><span class="stat-value">{limit}</span></div><div class="stat-sub mono" style="font-size:var(--text-xs)">{summary}</div></article>
    </section>
    <section class="panel table-panel" style="margin-bottom:20px">
      <div class="panel-header"><h2 class="panel-title">Quota sources</h2></div>
      <div class="table-scroll"><table class="data-table">
        <thead><tr><th>Source</th><th>Allocation per month</th><th>Note</th></tr></thead>
        <tbody>{source_rows}</tbody>
      </table></div>
      <div class="panel-body" style="padding-top:12px;border-top:1px solid var(--border)">
        <p class="chart-note" style="margin:0">Effective limit = private + face value of every team allocation. Usage is metered in aggregate against the effective limit — allocations are never consumed per source.</p>
      </div>
    </section>
    <section class="panel">
      <div class="panel-header"><h2 class="panel-title">Edit private policy</h2></div>
      <div class="panel-body">
        <form hx-post="/admin/members/{user}/quota" hx-target="main">
          <div class="form-row">
            <label class="dim" for="tokens-total">tokens total / month</label>
            <input class="inline-input" id="tokens-total" name="tokens_total" inputmode="numeric" placeholder="e.g. 2000000 — empty removes the cap" aria-label="Tokens total per month">
          </div>
          <div class="form-row">
            <label class="dim" for="cost-total">cost cap / month</label>
            <span class="dim mono">$</span>
            <input class="inline-input policy-cost-input" id="cost-total" name="cost_total_dollars" inputmode="decimal" placeholder="e.g. 50" aria-label="Cost cap in dollars per month">
          </div>
          <div class="form-row">
            <button class="btn btn-primary" type="submit">Save private policy</button>
            <span class="form-note">applies within seconds — enforcement recomputes on every request</span>
          </div>
        </form>
      </div>
    </section>
    <section class="panel table-panel" style="margin-top:20px">
      <div class="panel-header"><h2 class="panel-title">Tokens</h2></div>
      <div class="table-scroll"><table class="data-table">
        <thead><tr><th>Name</th><th>Prefix</th><th>Status</th><th>Actions</th></tr></thead>
        <tbody>{token_rows}</tbody>
      </table></div>
    </section>
    <section class="panel table-panel" style="margin-top:20px">
      <div class="panel-header"><h2 class="panel-title">Request history</h2></div>
      <div class="table-scroll"><table class="data-table">
        <thead><tr><th>Time</th><th>Status</th><th>Model</th><th class="num">Latency</th><th class="num">In/out</th><th class="num">Cost</th><th>Token</th></tr></thead>
        <tbody>{request_rows}</tbody>
      </table></div>
    </section>"#,
        fmt::tokens(used),
    );
    crate::shell::main_column(&content)
}
