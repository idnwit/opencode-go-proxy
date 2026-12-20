//! Admin key-pool page, copying `docs/design/admin-pool.html`
//! (reference-only design mock): KPI row, one row per upstream key with state
//! pills and quota-tier meters, the add-key modal, and the table note.

use ocp_console_usecases::{AdminPoolView, PoolKeyRow};
use ocp_kernel_keypool::{DisableReason, KeyLifecycle, MeterSnapshot};
use sycamore::prelude::*;

use crate::components::{
    EmptyState, MeterTone, MiniMeter, Modal, PillTone, StatCard, StatusPill, bare_marker,
};
use crate::fmt;
use crate::ssr;

/// Formats a cooldown remainder as the pill shows it: `3m12s`, `45s`.
fn cooldown_clock(secs: u64) -> String {
    if secs >= 60 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

/// Formats a meter reset hint compactly: `resets in 12d`, `resets in 2h`,
/// `resets in 9m`.
fn reset_hint(snapshot: &MeterSnapshot, now: u64) -> String {
    let remaining = snapshot.resets_at_unix().saturating_sub(now);
    if remaining >= 86_400 {
        format!("resets in {}d", remaining.div_ceil(86_400))
    } else if remaining >= 3_600 {
        format!("resets in {}h", remaining.div_ceil(3_600))
    } else {
        format!("resets in {}m", remaining.div_ceil(60))
    }
}

/// One quota-tier meter cell: mini-meter with percent and reset hint, or the
/// empty `—` form when the meter was never observed (never a fabricated zero).
fn meter_cell(snapshot: Option<&MeterSnapshot>, now: u64) -> View {
    let (percent, percent_text, hint, tone) = match snapshot {
        Some(snapshot) => {
            let percent = snapshot.percent().min(100);
            (
                percent,
                format!("{percent}%"),
                reset_hint(snapshot, now),
                MeterTone::pool(percent),
            )
        }
        None => (0, "—".to_owned(), "resets —".to_owned(), MeterTone::Plain),
    };
    view! {
        MiniMeter(
            percent=percent,
            percent_text=percent_text,
            label=hint,
            tone=tone,
            width_style="width:132px"
        )
    }
}

fn state_cell(row: &PoolKeyRow) -> View {
    match row.lifecycle {
        KeyLifecycle::Active if row.rate_limited_skip => {
            let active = view! { StatusPill(tone=PillTone::Ok, label="active") };
            let limited = view! { StatusPill(tone=PillTone::Dim, label="rate-limited") };
            view! {
                div(class="fe-row") {
                    (active)
                    (limited)
                }
            }
        }
        KeyLifecycle::Active => view! {
            StatusPill(tone=PillTone::Ok, label="active")
        },
        KeyLifecycle::Cooldown => {
            let remaining = cooldown_clock(row.cooldown_remaining_secs.unwrap_or(0));
            let label = format!("cooldown {remaining}");
            view! {
                StatusPill(tone=PillTone::Warn, label=label)
            }
        }
        KeyLifecycle::Disabled => {
            let (tone, reason) = match row.disabled_reason {
                Some(DisableReason::InvalidCredential) => (PillTone::Err, "invalid credential"),
                _ => (PillTone::Dim, "manual"),
            };
            view! {
                div(style="display:grid;gap:var(--space-1)") {
                    StatusPill(tone=tone, label="disabled")
                    div(class="fe-help") { (reason) }
                }
            }
        }
    }
}

fn free_models_cell(row: &PoolKeyRow) -> View {
    let id = row.key_id.as_str().to_owned();
    let masked = row.masked.clone();
    let (action, label, pressed, aria, class) = if row.free_models_enabled {
        (
            "disable",
            "on",
            "true",
            format!("Disable free models for key {masked}"),
            "fe-btn fe-btn--sm",
        )
    } else {
        (
            "enable",
            "off",
            "false",
            format!("Enable free models for key {masked}"),
            "fe-btn fe-btn--ghost fe-btn--sm",
        )
    };
    let url = format!("/admin/pool/keys/{id}/free-models/{action}");
    view! {
        button(
            class=class,
            r#type="button",
            "hx-post"=url,
            "hx-target"="#pool-live",
            "hx-swap"="outerHTML",
            "aria-pressed"=pressed,
            "aria-label"=aria
        ) { (label) }
    }
}

fn trace_cell(row: &PoolKeyRow) -> View {
    let id = row.key_id.as_str().to_owned();
    let masked = row.masked.clone();
    let (action, label, pressed, aria, class) = if row.trace_enabled {
        (
            "disable",
            "on",
            "true",
            format!("Disable trace for key {masked}"),
            "fe-btn fe-btn--sm",
        )
    } else {
        (
            "enable",
            "off",
            "false",
            format!("Enable trace for key {masked}"),
            "fe-btn fe-btn--ghost fe-btn--sm",
        )
    };
    let url = format!("/admin/pool/keys/{id}/trace/{action}");
    view! {
        button(
            class=class,
            r#type="button",
            "hx-post"=url,
            "hx-target"="#pool-live",
            "hx-swap"="outerHTML",
            "aria-pressed"=pressed,
            "aria-label"=aria
        ) { (label) }
    }
}

fn action_cell(row: &PoolKeyRow) -> View {
    let id = row.key_id.as_str().to_owned();
    let masked = row.masked.clone();
    let toggle_btn = match row.lifecycle {
        KeyLifecycle::Disabled => {
            let url = format!("/admin/pool/keys/{id}/enable");
            let aria = format!("Enable key {masked}");
            view! {
                button(
                    class="fe-btn fe-btn--ghost fe-btn--sm",
                    r#type="button",
                    "hx-post"=url,
                    "hx-target"="#pool-live",
                    "hx-swap"="outerHTML",
                    "aria-label"=aria
                ) { "enable" }
            }
        }
        _ => {
            let url = format!("/admin/pool/keys/{id}/disable");
            let aria = format!("Disable key {masked}");
            view! {
                button(
                    class="fe-btn fe-btn--ghost fe-btn--sm",
                    r#type="button",
                    "hx-post"=url,
                    "hx-target"="#pool-live",
                    "hx-swap"="outerHTML",
                    "hx-confirm"="Disable this key? Sticky sessions will be re-bound.",
                    "aria-label"=aria
                ) { "disable" }
            }
        }
    };
    let delete_url = format!("/admin/pool/keys/{id}");
    let delete_aria = format!("Delete key {masked}");
    let delete_btn = view! {
        button(
            class="fe-btn fe-btn--danger fe-btn--sm",
            r#type="button",
            "hx-delete"=delete_url,
            "hx-target"="#pool-live",
            "hx-swap"="outerHTML",
            "hx-confirm"="Delete this key from the pool? Sticky sessions will rebind.",
            "aria-label"=delete_aria
        ) { "delete" }
    };
    view! {
        div(class="fe-btn-group") {
            (toggle_btn)
            (delete_btn)
        }
    }
}

fn row_view(row: &PoolKeyRow, now: u64) -> View {
    let class = if row.lifecycle == KeyLifecycle::Disabled {
        Some("fe-muted")
    } else {
        None
    };
    let masked = row.masked.clone();
    let detail_href = format!("/admin/pool/keys/{}", row.key_id.as_str());
    let detail_href_hx = detail_href.clone();
    let detail_aria = format!("Usage detail for key {}", row.masked);
    let added = format!("{} · added {}", row.provider, fmt::date(row.added_at_unix));
    let state = state_cell(row);
    let sticky = row.sticky_sessions.to_string();
    let rolling = meter_cell(row.rolling.as_ref(), now);
    let weekly = meter_cell(row.weekly.as_ref(), now);
    let monthly = meter_cell(row.monthly.as_ref(), now);
    let free_models = free_models_cell(row);
    let trace = trace_cell(row);
    let action = action_cell(row);
    let balance = super::provider_form::balance_cell(row, now);
    view! {
        tr(class=class) {
            td {
                div(style="display:grid;gap:2px;padding:var(--space-2) 0") {
                    div(class="fe-mono") {
                        a(
                            class="fe-link",
                            href=detail_href,
                            "hx-get"=detail_href_hx,
                            "hx-target"="main",
                            "hx-push-url"="true",
                            "aria-label"=detail_aria
                        ) { (masked) }
                    }
                    div(class="fe-help") { (added) }
                }
            }
            td { (state) }
            td(class="num") { (sticky) }
            td { (rolling) }
            td { (weekly) }
            td { (monthly) }
            td { (balance) }
            td { (free_models) }
            td { (trace) }
            td(class="fe-table__actions fe-table__actions--visible") { (action) }
        }
    }
}

/// Renders one pool table row for row-level tests.
#[cfg(test)]
pub(crate) fn row_html(row: &PoolKeyRow, now: u64) -> String {
    ssr::render(move || row_view(row, now))
}

fn kpi_cards(view: &AdminPoolView) -> View {
    let cooldown_sub = match view.next_cooldown_in_secs {
        Some(secs) => format!("next expiry in {}", cooldown_clock(secs)),
        None => "none cooling".to_owned(),
    };
    let active = view.active.to_string();
    let cooldown = view.cooldown.to_string();
    let disabled = view.disabled.to_string();
    let sticky = view.sticky_total.to_string();
    let active_sub = format!("of {} in pool", view.total);
    let disabled_sub = format!(
        "{} invalid credential · {} manual",
        view.invalid_credential, view.manual
    );
    view! {
        StatCard(label="Active keys", value=active, sub=active_sub)
        StatCard(
            label="Cooldown",
            value=cooldown,
            warn=view.cooldown > 0,
            sub=cooldown_sub
        )
        StatCard(label="Disabled", value=disabled, sub=disabled_sub)
        StatCard(
            label="Sessions sticky",
            value=sticky,
            sub="bound to a pool key"
        )
    }
}

fn pool_rows(view: &AdminPoolView, now: u64) -> View {
    if view.rows.is_empty() {
        let action = view! {
            button(
                class="fe-btn fe-btn--primary",
                r#type="button",
                "hx-get"="/admin/pool/keys/new",
                "hx-target"="#key-dialog",
                "hx-swap"="innerHTML",
                "aria-label"="Add upstream key"
            ) { "Add key" }
        };
        let empty = view! {
            EmptyState(
                message="No upstream keys in the pool yet. Add an upstream key to start routing inference.",
                action=action
            )
        };
        return view! {
            tr {
                td(class="fe-table__empty", colspan="10") { (empty) }
            }
        };
    }
    let rendered: Vec<View> = view.rows.iter().map(|row| row_view(row, now)).collect();
    View::from(rendered)
}

fn table_panel(rows: View, note: String) -> View {
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap", style="border:0;border-radius:var(--radius-lg) var(--radius-lg) 0 0") {
                    table(class="fe-table") {
                        thead {
                            tr {
                                th { "Key" }
                                th { "State" }
                                th(class="num") { "Sticky" }
                                th { "Rolling 5h" }
                                th { "Weekly" }
                                th { "Monthly" }
                                th { "Balance / availability" }
                                th { "Free models" }
                                th { "Trace" }
                                th(class="fe-table__actions", "aria-label"="Actions") {}
                            }
                        }
                        tbody { (rows) }
                    }
                }
            }
            div(class="fe-panel__foot") { (note) }
        }
    }
}

fn pool_note(view: &AdminPoolView) -> String {
    // Honest propagation timing (`docs/specs/console/06-key-pool.md`
    // actions rules 1-2): last-known sync views disclose that mutations and
    // meters lag one pool sync interval; a live-pool view stays silent.
    let propagation = if view.last_known {
        " State and meters are the proxy’s last sync report; add, disable, and enable apply to the runtime pool within one sync interval."
    } else {
        ""
    };
    format!(
        "Selection is sticky-session first, then round-robin skipping keys whose rolling or monthly meter is rate-limited. Cooldowns expire automatically.{propagation}"
    )
}

fn live_view(view: &AdminPoolView, now: u64) -> View {
    let kpis = kpi_cards(view);
    let table = table_panel(pool_rows(view, now), pool_note(view));
    view! {
        div(
            class="fe-stack",
            id="pool-live",
            "hx-get"="/admin/pool/live",
            "hx-trigger"="every 30s, poolkeyschanged from:body",
            "hx-swap"="outerHTML"
        ) {
            section(class="fe-stats", "aria-label"="Pool summary") { (kpis) }
            (table)
        }
    }
}

/// Renders the live region — KPI cards plus the pool table — inside the
/// self-refreshing `#pool-live` wrapper. The same fragment answers
/// `/admin/pool/live` htmx polls (every 30 s,
/// `docs/specs/console/06-key-pool.md` rule 6) and `poolkeyschanged` events
/// raised after mutations.
pub(crate) fn live_html(view: &AdminPoolView, now: u64) -> String {
    ssr::render(move || live_view(view, now))
}

/// Renders the full pool page main column.
pub(crate) fn render_page(view: &AdminPoolView, now: u64) -> View {
    let live = live_view(view, now);
    let content = view! {
        header(class="fe-pagehead") {
            h1(class="fe-pagehead__title") { "Key pool" }
            button(
                class="fe-btn fe-btn--primary",
                r#type="button",
                "hx-get"="/admin/pool/keys/new",
                "hx-target"="#key-dialog",
                "hx-swap"="innerHTML",
                "aria-label"="Add upstream key"
            ) { "Add key" }
        }
        (live)
        div(id="key-dialog") {}
    };
    crate::shell::main_column(content)
}

/// Renders a pool mutation success response: refreshed `#pool-live` fragment
/// plus the out-of-band modal close
/// (`docs/specs/console/06-key-pool.md` rule 6).
pub(crate) fn mutation_response(view: &AdminPoolView, now: u64) -> String {
    ssr::render(move || {
        let live = live_view(view, now);
        view! {
            (live)
            div(id="key-dialog", "hx-swap-oob"="true") {}
        }
    })
}

/// Renders the add-key modal fragment; `error` carries a validation or
/// conflict message when a submission failed.
pub(crate) fn add_key_dialog(error: Option<&str>) -> String {
    let error_message = error.map(str::to_owned);
    ssr::render(move || {
        let has_error = error_message.is_some();
        let error_view = match error_message {
            Some(message) => view! {
                p(class="fe-help fe-help--err", id="upstream-key-error", role="alert", style="margin:0") { (message) }
            },
            None => View::new(),
        };
        let invalid_attr = has_error.then_some("true");
        let describedby_attr = has_error.then_some("upstream-key-error");
        let cancel_attrs = bare_marker("data-close-dialog");
        let focus_attrs = bare_marker("autofocus");
        view! {
            Modal(title_id="add-key-title", title="Add upstream key") {
                p(class="fe-help", style="margin:0") {
                    "Paste an opencode-go upstream key. It enters the pool as active immediately."
                }
                form(
                    class="fe-stack",
                    "hx-post"="/admin/pool/keys",
                    "hx-target"="#key-dialog",
                    "hx-swap"="innerHTML"
                ) {
                    div(class="fe-field") {
                        label("for"="upstream-key") { "Upstream key" }
                        input(
                            class="fe-input fe-input--mono",
                            id="upstream-key",
                            r#type="text",
                            name="key",
                            placeholder="oc_sk_…",
                            "aria-label"="Upstream key",
                            "aria-invalid"=invalid_attr,
                            "aria-describedby"=describedby_attr,
                            autocomplete="off",
                            "spellcheck"="false",
                            ..focus_attrs
                        )
                        (error_view)
                    }
                    p(class="fe-help", style="margin:0") {
                        "The key is stored in the proxy storage and never shown again."
                    }
                    div(class="fe-dialog__foot", style="margin:0 calc(var(--space-4) * -1) calc(var(--space-4) * -1)") {
                        button(class="fe-btn fe-btn--ghost", r#type="button", ..cancel_attrs) { "Cancel" }
                        button(class="fe-btn fe-btn--primary", r#type="submit") { "Add key" }
                    }
                }
            }
        }
    })
}

pub(crate) use super::provider_form::render as provider_key_dialog;
