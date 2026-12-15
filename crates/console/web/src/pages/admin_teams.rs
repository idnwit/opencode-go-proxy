//! Admin teams list and team detail pages, copying `admin-teams.html` and
//! `admin-team-detail.html`.

use ocp_console_usecases::{AdminTeamRow, AdminTeamView};
use ocp_kernel_quota::{Dimension, QuotaBound};

use crate::escape::esc;
use crate::fmt;

fn allocation_summary(policy: &ocp_kernel_quota::QuotaPolicy) -> String {
    for (dimension, bound) in policy.iter() {
        if matches!(dimension, Dimension::TokensTotal) {
            return match bound {
                QuotaBound::Finite(amount) => format!("{} tokens", fmt::tokens(*amount)),
                QuotaBound::Unlimited => "unlimited tokens".to_owned(),
            };
        }
    }
    "no token cap".to_owned()
}

fn finite_total(policy: &ocp_kernel_quota::QuotaPolicy) -> Option<u64> {
    match policy.get(&Dimension::TokensTotal) {
        Some(QuotaBound::Finite(amount)) => Some(amount),
        _ => None,
    }
}

fn burn_meter(row: &AdminTeamRow) -> String {
    let Some(limit) = finite_total(&row.policy) else {
        return format!(
            r#"<div class="month-usage"><div class="month-tokens">{} burned</div></div>"#,
            fmt::tokens(row.month_burn_tokens)
        );
    };
    let percent = if limit == 0 {
        100
    } else {
        u8::try_from(((row.month_burn_tokens.saturating_mul(100)) / limit).min(100)).unwrap_or(100)
    };
    let class = if percent >= 100 {
        "err"
    } else if percent >= 80 {
        "warn"
    } else {
        "ok"
    };
    format!(
        r#"<div class="month-usage"><div class="month-top"><div class="mini-meter {class}"><span style="width:{percent}%"></span></div><span class="month-percent">{percent}%</span></div><div class="month-tokens">{} / {}</div></div>"#,
        fmt::tokens(row.month_burn_tokens),
        fmt::tokens(limit),
    )
}

/// Renders the teams list page with real rows.
pub(crate) fn render_list(rows: &[AdminTeamRow]) -> String {
    let mut body = String::new();
    for row in rows {
        let id = esc(row.team_id.as_str());
        body.push_str(&format!(
            r#"<tr>
  <td><strong style="color:var(--text-strong);font-weight:500">{}</strong></td><td class="mono tnum">{}</td><td>{}</td><td>{}</td><td><a href="/admin/teams/{id}" hx-get="/admin/teams/{id}" hx-target="main">view</a></td>
</tr>"#,
            esc(&row.name),
            row.member_count,
            esc(&allocation_summary(&row.policy)),
            burn_meter(row),
        ));
    }
    if rows.is_empty() {
        body = r#"<tr><td colspan="5"><div class="empty-state"><p>No teams yet. Create one to allocate one policy to a group of members at once.</p></div></td></tr>"#.to_owned();
    }
    let content = format!(
        r##"    <header class="title-row">
      <h1>Teams</h1>
      <button class="btn btn-primary" type="button" hx-get="/admin/teams/new" hx-target="#team-dialog" aria-label="Create team">Create team</button>
    </header>
    <section class="panel table-panel">
      <div class="table-scroll"><table class="data-table">
        <thead><tr><th>Name</th><th>Members</th><th>Granted per month</th><th>This month burn</th><th>Actions</th></tr></thead>
        <tbody>{body}</tbody>
      </table></div>
    </section>
    <p class="table-note">Each team allocates one policy to every member individually — nothing is shared. Burn is the sum of current members’ usage, informational only.</p>
    <div id="team-dialog"></div>"##
    );
    crate::shell::main_column(&content)
}

/// Renders the create-team dialog fragment.
pub(crate) fn create_form() -> String {
    r##"<dialog class="modal" open aria-modal="true" aria-labelledby="team-create-title">
  <div class="modal-inner">
    <h2 class="modal-title" id="team-create-title">Create team</h2>
    <form hx-post="/admin/teams" hx-target="#team-dialog">
      <div class="form-row"><input class="inline-input" name="name" maxlength="64" required placeholder="team name, e.g. engineering" aria-label="Team name"></div>
      <div class="form-row"><label class="dim" for="team-tokens">tokens per member / month</label><input class="inline-input" id="team-tokens" name="tokens_total" inputmode="numeric" placeholder="e.g. 12000000" aria-label="Tokens per member per month"></div>
      <div class="modal-actions">
        <button class="btn btn-ghost" type="button" data-close-dialog>Cancel</button>
        <button class="btn btn-primary" type="submit">Create</button>
      </div>
    </form>
  </div>
</dialog>"##
        .to_owned()
}

/// Renders the team detail page with real member rows.
pub(crate) fn render_detail(view: &AdminTeamView) -> String {
    let id = esc(view.team_id.as_str());
    let mut rows = String::new();
    for member in &view.members {
        let user = esc(member.user_id.as_str());
        let confirm = esc(&format!(
            "Remove {} from {}?",
            member.display_name, view.name
        ));
        rows.push_str(&format!(
            r#"<tr>
  <td class="member-cell"><strong>{}</strong><span>{}</span></td><td><div class="month-usage"><div class="month-top"><span class="month-percent">{} tokens</span></div></div></td><td><button class="btn-text" type="button" hx-delete="/admin/teams/{id}/members/{user}" hx-target="closest tr" hx-confirm="{confirm}">remove</button></td>
</tr>"#,
            esc(&member.display_name),
            esc(&member.email),
            fmt::tokens(member.month_tokens),
        ));
    }
    if view.members.is_empty() {
        rows = r#"<tr><td colspan="3"><div class="empty-state"><p>No members yet — add people by user id below.</p></div></td></tr>"#.to_owned();
    }
    let content = format!(
        r##"    <header class="title-row" style="align-items:flex-end">
      <div>
        <a class="back-link" href="/admin/teams" hx-get="/admin/teams" hx-target="main">← Teams</a>
        <h1>{}</h1>
        <p class="page-subtitle">{} per member per month · {} members</p>
      </div>
    </header>
    <section class="panel table-panel">
      <div class="panel-header"><h2 class="panel-title">Members</h2></div>
      <div class="table-scroll"><table class="data-table">
        <thead><tr><th>Member</th><th>This month</th><th>Actions</th></tr></thead>
        <tbody>{rows}</tbody>
      </table></div>
    </section>
    <section class="panel" style="margin-top:20px">
      <div class="panel-body">
        <form hx-post="/admin/teams/{id}/members" hx-target="main">
          <div class="form-row">
            <input class="inline-input" name="user_id" required placeholder="user id" aria-label="User id">
            <button class="btn btn-primary" type="submit">Add</button>
            <span class="form-note">membership is bare — everyone gets the allocation above</span>
          </div>
        </form>
      </div>
    </section>
    <section class="panel" style="margin-top:20px">
      <div class="panel-header"><h2 class="panel-title">About team quota</h2></div>
      <div class="panel-body">
        <p class="chart-note" style="margin:0">The team is a configuration convenience: one policy edited here is allocated to every member individually. Nothing is shared — each member burns only against their own sum of private quota plus team allocations. Membership is bare: add or remove people, nothing else.</p>
      </div>
    </section>"##,
        esc(&view.name),
        esc(&allocation_summary(&view.policy)),
        view.members.len(),
    );
    crate::shell::main_column(&content)
}
