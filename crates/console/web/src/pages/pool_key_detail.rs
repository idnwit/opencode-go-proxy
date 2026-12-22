//! Pool-key usage detail page (`/admin/pool/keys/{id}`) — the ops-axis
//! instance of the unified usage screen anatomy
//! (`docs/specs/console/04-usage-views.md`).
//!
//! Billing-axis rows (tokens, cache share, cost) do not exist for pool keys
//! (`07-timeseries-metrics.md` axis separation rule 1); the page states this
//! instead of implying numbers that are not metered.

mod header;
mod status;
mod traffic;

use ocp_console_usecases::PoolKeyUsageView;
use ocp_kernel_keypool::KeyLifecycle;
use sycamore::prelude::*;

use crate::components::StatCard;
use header::{filter_bar, header, percent_text};
use status::{lifecycle_panel, quota_panel, recent_panel};
use traffic::{breakdown_panel, errors_panel, models_panel, traffic_panel, ttft_panel};

fn kpi_row(view: &PoolKeyUsageView) -> View {
    let lifecycle_text = match view.lifecycle {
        KeyLifecycle::Active => "active",
        KeyLifecycle::Cooldown => "cooldown",
        KeyLifecycle::Disabled => "disabled",
    };
    let error_value = view.kpis.error_rate.map_or("—".to_owned(), percent_text);
    let error_sub = match (view.kpis.error_rate, view.kpis.pool_median_error_rate) {
        (Some(rate), Some(median)) => {
            let direction = if rate > median {
                "above"
            } else {
                "at or below"
            };
            Some(format!(
                "pool median {} · {direction}",
                percent_text(median)
            ))
        }
        _ => None,
    };
    let error_warn = matches!(
        (view.kpis.error_rate, view.kpis.pool_median_error_rate),
        (Some(rate), Some(median)) if rate > median * 2.0 && rate > 0.0
    );
    let error_card = match error_sub {
        Some(sub) => {
            view! { StatCard(label="Error rate", value=error_value, sub=sub, warn=error_warn) }
        }
        None => view! { StatCard(label="Error rate", value=error_value) },
    };
    let share_text = view
        .kpis
        .traffic_share_percent
        .map_or("—".to_owned(), |share| format!("{share}%"));
    view! {
        section(class="fe-stats", "aria-label"="Key quality summary") {
            StatCard(label="Lifecycle", value=lifecycle_text)
            StatCard(label="Requests", value=view.kpis.requests.to_string())
            (error_card)
            StatCard(label="429 incidents", value=view.kpis.rate_limit_incidents.to_string())
            StatCard(label="Failovers", value=view.kpis.failovers.to_string())
            StatCard(label="Fleet share", value=share_text)
        }
    }
}

/// Renders the full `<main>` fragment for the pool-key usage detail.
pub(crate) fn render(view: &PoolKeyUsageView) -> View {
    let head = header(view);
    let filters = filter_bar(view);
    let kpis = kpi_row(view);
    let notice = if view.has_ops_data {
        View::new()
    } else {
        view! {
            div(class="fe-empty") {
                p(class="fe-empty__body") {
                    "No ops metrics for this key in the selected period yet — counters appear after the first sync round with activity. History before that point is absent, never backfilled."
                }
            }
        }
    };
    let traffic = traffic_panel(view);
    let breakdown = breakdown_panel(view);
    let errors = errors_panel(view);
    let ttft = ttft_panel(view);
    let quota = quota_panel(view);
    let models = models_panel(view);
    let lifecycle = lifecycle_panel(view);
    let recent = recent_panel(view);
    let content = view! {
        (head)
        (filters)
        (notice)
        (kpis)
        (traffic)
        (breakdown)
        section(class="fe-grid fe-grid--2", "aria-label"="Key quality") {
            (errors)
            (ttft)
        }
        (quota)
        (models)
        (lifecycle)
        (recent)
        div(id="request-drawer") {}
    };
    crate::shell::main_column(content)
}
