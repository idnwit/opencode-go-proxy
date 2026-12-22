//! Balance, quota, lifecycle, and recent-request panels.

use ocp_console_usecases::PoolKeyUsageView;
use ocp_kernel_keypool::{DisableReason, KeyLifecycle};
use sycamore::prelude::*;

use crate::components::{EmptyState, MeterTone, MiniMeter, RequestTable};
use crate::fmt;

/// Balance/availability section of the upstream-status panel: amounts with
/// freshness and observation age, an awaiting-observation line when the
/// provider supports balance but nothing has been reported, or nothing at
/// all for providers without balance support.
fn balance_block(view: &PoolKeyUsageView) -> View {
    if !(view.supports_balance || view.availability.is_some()) {
        return View::default();
    }
    match &view.availability {
        Some(snapshot) => {
            let stale = view.now_unix.saturating_sub(snapshot.observed_at_unix)
                >= ocp_kernel_keypool::METER_STALENESS_SECS;
            let label = if stale {
                "stale · requests allowed"
            } else if snapshot.available {
                "fresh · available"
            } else {
                "fresh · unavailable"
            };
            let age = format!(
                "observed {}s ago",
                view.now_unix.saturating_sub(snapshot.observed_at_unix)
            );
            let amounts = View::from(
                snapshot
                    .balances
                    .iter()
                    .map(|(currency, amount)| {
                        let value = format!("{amount} {currency}");
                        view! { span(class="fe-mono") { (value) } }
                    })
                    .collect::<Vec<View>>(),
            );
            view! {
                div(class="fe-stack", style="gap:var(--space-2)") {
                    h3(class="fe-help", style="margin:0;text-transform:uppercase;letter-spacing:0.04em") { "Balance" }
                    div(class="fe-row", style="gap:var(--space-4);align-items:baseline;flex-wrap:wrap") {
                        (amounts)
                        span(class="fe-help") { (label) }
                        span(class="fe-help") { (age) }
                    }
                }
            }
        }
        None => view! {
            div(class="fe-stack", style="gap:var(--space-2)") {
                h3(class="fe-help", style="margin:0;text-transform:uppercase;letter-spacing:0.04em") { "Balance" }
                span(class="fe-help") { "unknown · awaiting first observation" }
            }
        },
    }
}

pub(super) fn quota_panel(view: &PoolKeyUsageView) -> View {
    // Upstream serviceability panel (`docs/specs/console/04-usage-views.md`
    // pool-key): one panel for whatever the key's provider reports —
    // rolling quota windows, balance/availability, both, or neither.
    let mut meters = Vec::with_capacity(view.quota_windows.len());
    for (window, fraction) in &view.quota_windows {
        let percent = u8::try_from((fraction * 100.0).round().min(100.0) as u64).unwrap_or(100);
        let label = format!("{window} remaining");
        let text = format!("{percent}%");
        meters.push(view! {
            MiniMeter(percent=percent, percent_text=text, label=label, tone=MeterTone::pool(100 - percent), width_style="width:180px")
        });
    }
    let has_quota = !meters.is_empty();
    let meters_view = View::from(meters);
    let quota_block = if has_quota {
        view! {
            div(class="fe-stack", style="gap:var(--space-2)") {
                h3(class="fe-help", style="margin:0;text-transform:uppercase;letter-spacing:0.04em") { "Quota" }
                div(class="fe-row", style="gap:var(--space-4);flex-wrap:wrap") { (meters_view) }
            }
        }
    } else {
        View::default()
    };

    let balance = balance_block(view);
    let body = if has_quota || view.supports_balance || view.availability.is_some() {
        view! { div(class="fe-stack", style="gap:var(--space-4)") { (quota_block) (balance) } }
    } else {
        view! {
            EmptyState(message="No upstream quota or balance reported for this key yet.")
        }
    };
    let refresh_url = format!("/admin/pool/keys/{}/meter-refresh", view.key_id);
    view! {
        article(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Upstream status" }
                span(class="fe-panel__meta") { "quota & balance as reported" }
                form(method="post", action=refresh_url, class="fe-panel__actions") {
                    button(r#type="submit", class="fe-btn fe-btn--sm", title="Poll the upstream meter for this key now; values update within one sync round") { "Refresh" }
                }
            }
            div(class="fe-panel__body") {
                (body)
            }
        }
    }
}

pub(super) fn lifecycle_panel(view: &PoolKeyUsageView) -> View {
    let state = match view.lifecycle {
        KeyLifecycle::Active => "active".to_owned(),
        KeyLifecycle::Cooldown => format!(
            "cooldown ({}s remaining)",
            view.cooldown_remaining_secs.unwrap_or(0)
        ),
        KeyLifecycle::Disabled => "disabled".to_owned(),
    };
    let cause = match view.disabled_reason {
        Some(DisableReason::InvalidCredential) => "invalid credential",
        Some(DisableReason::Manual) => "manual",
        None => "—",
    };
    let sticky = view.sticky_sessions.to_string();
    let added = fmt::date(view.added_at_unix);
    let key_id = view.key_id.clone();
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Lifecycle facts" }
                span(class="fe-panel__meta") { "pool runtime registry" }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap") {
                    table(class="fe-table") {
                        tbody {
                            tr { td { strong { "Key id" } } td(class="fe-mono") { (key_id) } }
                            tr { td { strong { "State" } } td { (state) } }
                            tr { td { strong { "Sticky sessions" } } td(class="num") { (sticky) } }
                            tr { td { strong { "Disable cause" } } td { (cause) } }
                            tr { td { strong { "Added" } } td { (added) } }
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn recent_panel(view: &PoolKeyUsageView) -> View {
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Recent requests" }
                span(class="fe-panel__meta") { "routed through this key" }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                RequestTable(
                    rows=view.recent.clone(),
                    cost_heading="Est. cost",
                    empty_message="No live requests routed through this key in the in-memory buffer."
                )
            }
        }
    }
}
