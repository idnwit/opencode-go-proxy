//! Admin key-pool page, copying `.generated/console-design/admin-pool.html`
//! (reference-only design mock): KPI row, one row per upstream key with state
//! pills and quota-tier meters, the add-key modal, and the table note.

use ocp_console_usecases::{AdminPoolView, PoolKeyRow};
use ocp_kernel_keypool::{DisableReason, KeyLifecycle, MeterSnapshot};

use crate::escape::esc;
use crate::fmt;

/// Formats a cooldown remainder as the pill shows it: `3m12s`, `45s`.
fn cooldown_clock(secs: u64) -> String {
    if secs >= 60 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

/// Formats a meter reset hint compactly: `rst 12d`, `rst 2h`, `rst 9m`.
fn reset_hint(snapshot: &MeterSnapshot, now: u64) -> String {
    let remaining = snapshot.resets_at_unix().saturating_sub(now);
    if remaining >= 86_400 {
        format!("rst {}d", remaining.div_ceil(86_400))
    } else if remaining >= 3_600 {
        format!("rst {}h", remaining.div_ceil(3_600))
    } else {
        format!("rst {}m", remaining.div_ceil(60))
    }
}

/// One quota-tier meter cell: mini-meter with percent and reset hint, or the
/// empty `—` form when the meter was never observed (never a fabricated zero).
fn meter_cell(snapshot: Option<&MeterSnapshot>, now: u64) -> String {
    let (width, percent, hint, class) = match snapshot {
        Some(snapshot) => {
            let percent = snapshot.percent().min(100);
            let class = if percent >= 100 {
                " err"
            } else if percent >= 80 {
                " warn"
            } else {
                ""
            };
            (
                format!("{percent}%"),
                format!("{percent}%"),
                reset_hint(snapshot, now),
                class,
            )
        }
        None => ("0%".to_owned(), "—".to_owned(), "rst —".to_owned(), ""),
    };
    format!(
        r#"<div class="month-top"><div class="mini-meter{class}" style="width:90px"><span style="width:{width}"></span></div><span class="month-percent">{percent}</span></div><div class="month-tokens">{hint}</div>"#
    )
}

fn state_cell(row: &PoolKeyRow) -> String {
    match row.lifecycle {
        KeyLifecycle::Active if row.rate_limited_skip => {
            r#"<span class="pill pill-ok">active</span> <span class="pill pill-dim">rate-limited skip</span>"#.to_owned()
        }
        KeyLifecycle::Active => r#"<span class="pill pill-ok">active</span>"#.to_owned(),
        KeyLifecycle::Cooldown => {
            let remaining = cooldown_clock(row.cooldown_remaining_secs.unwrap_or(0));
            format!(r#"<span class="pill pill-warn">cooldown {remaining}</span>"#)
        }
        KeyLifecycle::Disabled => {
            let (class, reason) = match row.disabled_reason {
                Some(DisableReason::InvalidCredential) => ("pill-err", "invalid credential"),
                _ => ("pill-dim", "manual"),
            };
            format!(
                r#"<span class="pill {class}">disabled</span><div class="month-tokens">{reason}</div>"#
            )
        }
    }
}

fn action_cell(row: &PoolKeyRow) -> String {
    let id = esc(row.key_id.as_str());
    let masked = esc(&row.masked);
    match row.lifecycle {
        KeyLifecycle::Disabled => format!(
            r#"<button class="btn-text" type="button" hx-post="/admin/pool/keys/{id}/enable" hx-target="closest tr" aria-label="Enable key {masked}">enable</button>"#
        ),
        _ => format!(
            r#"<button class="btn-text" type="button" hx-post="/admin/pool/keys/{id}/disable" hx-target="closest tr" hx-confirm="Disable this key? Sticky sessions will be re-bound." aria-label="Disable key {masked}">disable</button>"#
        ),
    }
}

/// Renders one pool table row; also the htmx fragment returned after
/// enable/disable mutations (`hx-target="closest tr"`).
pub(crate) fn row_html(row: &PoolKeyRow, now: u64) -> String {
    let dimmed = if row.lifecycle == KeyLifecycle::Disabled {
        r#" class="dimmed""#
    } else {
        ""
    };
    format!(
        r#"<tr{dimmed}>
  <td><div class="mono">{}</div><div class="month-tokens">added {}</div></td>
  <td>{}</td>
  <td class="num">{}</td>
  <td>{}</td>
  <td>{}</td>
  <td>{}</td>
  <td>{}</td>
</tr>"#,
        esc(&row.masked),
        fmt::date(row.added_at_unix),
        state_cell(row),
        row.sticky_sessions,
        meter_cell(row.rolling.as_ref(), now),
        meter_cell(row.weekly.as_ref(), now),
        meter_cell(row.monthly.as_ref(), now),
        action_cell(row),
    )
}

fn kpi_cards(view: &AdminPoolView) -> String {
    let cooldown_class = if view.cooldown > 0 {
        "stat-card warn-accent"
    } else {
        "stat-card"
    };
    let cooldown_sub = match view.next_cooldown_in_secs {
        Some(secs) => format!("next expiry in {}", cooldown_clock(secs)),
        None => "none cooling".to_owned(),
    };
    format!(
        r#"<article class="stat-card"><div class="stat-label">Active keys</div><div><span class="stat-value">{}</span></div><div class="stat-sub">of {} in pool</div></article>
      <article class="{cooldown_class}"><div class="stat-label">Cooldown</div><div><span class="stat-value">{}</span></div><div class="stat-sub">{}</div></article>
      <article class="stat-card"><div class="stat-label">Disabled</div><div><span class="stat-value">{}</span></div><div class="stat-sub">{} invalid credential · {} manual</div></article>
      <article class="stat-card"><div class="stat-label">Sessions sticky</div><div><span class="stat-value">{}</span></div><div class="stat-sub">bound to a pool key</div></article>"#,
        view.active,
        view.total,
        view.cooldown,
        esc(&cooldown_sub),
        view.disabled,
        view.invalid_credential,
        view.manual,
        view.sticky_total,
    )
}

/// Renders the live region — KPI cards plus the pool table — inside the
/// self-refreshing `#pool-live` wrapper. The same fragment answers
/// `/admin/pool/live` htmx polls (every 30 s,
/// `docs/specs/console/06-key-pool.md` rule 6) and `poolkeyschanged` events
/// raised after mutations.
pub(crate) fn live_html(view: &AdminPoolView, now: u64) -> String {
    let mut rows = String::new();
    for row in &view.rows {
        rows.push_str(&row_html(row, now));
    }
    if view.rows.is_empty() {
        rows = r#"<tr><td colspan="7"><div class="empty-state"><p>No upstream keys in the pool yet.</p></div></td></tr>"#.to_owned();
    }
    // Honest propagation timing (`docs/specs/console/06-key-pool.md`
    // actions rules 1-2): last-known sync views disclose that mutations and
    // meters lag one pool sync interval; a live-pool view stays silent.
    let propagation = if view.last_known {
        " State and meters are the proxy’s last sync report; add, disable, and enable apply to the runtime pool within one sync interval."
    } else {
        ""
    };
    format!(
        r##"<div id="pool-live" hx-get="/admin/pool/live" hx-trigger="every 30s, poolkeyschanged from:body" hx-swap="outerHTML">
    <section class="kpi-row" aria-label="Pool summary">
      {}
    </section>
    <section class="panel table-panel">
      <div class="table-scroll"><table class="data-table">
        <thead><tr><th>Key</th><th>State</th><th class="num">Sticky</th><th>Rolling 5h</th><th>Weekly</th><th>Monthly</th><th aria-label="Actions"></th></tr></thead>
        <tbody>{rows}</tbody>
      </table></div>
    </section>
    <p class="table-note">Selection is sticky-session first, then round-robin skipping keys whose rolling or monthly meter is rate-limited. Cooldowns expire automatically.{propagation}</p>
</div>"##,
        kpi_cards(view),
    )
}

/// Renders the full pool page main column.
pub(crate) fn render_page(view: &AdminPoolView, now: u64) -> String {
    let content = format!(
        r##"    <header class="title-row">
      <h1>Key pool</h1>
      <button class="btn btn-primary" type="button" hx-get="/admin/pool/keys/new" hx-target="#key-dialog" aria-label="Add upstream key">Add key</button>
    </header>
    {}
    <div id="key-dialog"></div>"##,
        live_html(view, now),
    );
    crate::shell::main_column(&content)
}

/// Renders the add-key modal fragment; `error` carries a validation or
/// conflict message when a submission failed.
pub(crate) fn add_key_dialog(error: Option<&str>) -> String {
    let error_html = error.map_or(String::new(), |message| {
        format!(
            r#"<p class="modal-help" style="color:var(--err,#b00);margin-bottom:10px">{}</p>"#,
            esc(message)
        )
    });
    format!(
        r##"<dialog class="modal" open aria-modal="true" aria-labelledby="add-key-title">
  <div class="modal-inner">
    <h2 class="modal-title" id="add-key-title">Add upstream key</h2>
    <p class="modal-help">Paste an opencode-go upstream key. It enters the pool as active immediately.</p>
    <form hx-post="/admin/pool/keys" hx-target="#key-dialog">
      <input class="inline-input mono" type="text" name="key" placeholder="oc_sk_…" aria-label="Upstream key" autocomplete="off" spellcheck="false" style="width:100%;height:32px;margin-bottom:10px">
      {error_html}
      <p class="modal-help" style="margin-bottom:15px">The key is stored in the proxy storage and never shown again.</p>
      <div class="modal-actions">
        <button class="btn btn-ghost" type="button" data-close-dialog>Cancel</button>
        <button class="btn btn-primary" type="submit">Add key</button>
      </div>
    </form>
  </div>
</dialog>"##
    )
}
