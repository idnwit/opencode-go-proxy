//! The member dashboard page (`L2 dashboard` layout), copying `index.html`.

use ocp_console_usecases::DashboardView;
use sycamore::prelude::*;

use crate::components::{RankList, RequestTable, StatCard};
use crate::fmt;

/// Renders the quota meter card content for one progress.
fn quota_meter_card(view: &DashboardView) -> View {
    let quota = &view.quota;
    if !quota.quota.has_sources() {
        return view! {
            StatCard(
                label="Quota",
                value="blocked",
                warn=true,
                sub="no quota sources — ask an admin"
            )
        };
    }
    let reset_days = quota.resets_at_unix.saturating_sub(view.to_ms / 1_000) / 86_400;
    if let Some(limit) = quota.cost.limit {
        let percent = quota.cost.percent;
        let value = format!("{percent}%");
        let mut sub = format!(
            "{} / {} cost · resets in {reset_days}d",
            fmt::quota_cost(quota.cost.used),
            fmt::quota_cost(limit),
        );
        if let Some(token_limit) = quota.total.limit {
            sub = format!(
                "{} / {} cost · {} / {} tokens · resets in {reset_days}d",
                fmt::quota_cost(quota.cost.used),
                fmt::quota_cost(limit),
                fmt::tokens(quota.total.used),
                fmt::tokens(token_limit),
            );
        }
        let is_warn = view.quota.blocked;
        return view! {
            StatCard(label="Quota", value=value, meter=percent, warn=is_warn, sub=sub)
        };
    }
    match quota.total.limit {
        Some(limit) => {
            let percent = quota.total.percent;
            let value = format!("{percent}%");
            let is_warn = view.quota.blocked;
            let sub = format!(
                "{} / {} tokens · resets in {reset_days}d",
                fmt::tokens(quota.total.used),
                fmt::tokens(limit),
            );
            view! {
                StatCard(label="Quota", value=value, meter=percent, warn=is_warn, sub=sub)
            }
        }
        None => view! {
            StatCard(label="Quota", value="unlimited", sub="no finite cap")
        },
    }
}

fn quota_breakdown(view: &DashboardView) -> View {
    let mut rows = Vec::new();
    for source in &view.quota.sources {
        let mut parts = Vec::new();
        for (dimension, bound) in source.policy.iter() {
            let amount = fmt::quota_bound(dimension, bound);
            parts.push(format!("{} {}", dimension_label(dimension), amount));
        }
        let summary = if parts.is_empty() {
            "empty policy".to_owned()
        } else {
            parts.join(" · ")
        };
        let label = source.label.clone();
        rows.push(view! {
            tr {
                td { strong { (label) } }
                td(class="fe-mono") { (summary) }
            }
        });
    }
    if rows.is_empty() {
        return View::new();
    }
    let count_meta = if rows.len() == 1 {
        "1 source".to_owned()
    } else {
        format!("{} sources", rows.len())
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Quota sources" }
                span(class="fe-panel__meta") { (count_meta) }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap") {
                    table(class="fe-table") {
                        thead { tr {
                            th { "Source" }
                            th { "Allocation per month" }
                        } }
                        tbody { (rows) }
                    }
                }
            }
        }
    }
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

fn quota_banner(view: &DashboardView) -> View {
    if !view.quota.quota.has_sources() {
        view! {
            div(class="fe-alert fe-alert--err", role="alert") {
                span(class="fe-alert__tag") { "ERROR" }
                div {
                    div(class="fe-alert__title") { "No quota sources — requests reject until an admin assigns your quota." }
                }
            }
        }
    } else if view.quota.blocked {
        view! {
            div(class="fe-alert fe-alert--err", role="alert") {
                span(class="fe-alert__tag") { "ERROR" }
                div {
                    div(class="fe-alert__title") { "Quota exhausted — requests reject until the month resets. Ask an admin to raise your allocation." }
                }
            }
        }
    } else if view.quota.warn {
        view! {
            div(class="fe-alert fe-alert--warn", role="status") {
                span(class="fe-alert__tag") { "WARN" }
                div {
                    div(class="fe-alert__title") { "Quota above 80% — pace your usage or ask an admin for more." }
                }
            }
        }
    } else {
        View::new()
    }
}

fn dashboard_header() -> View {
    view! {
        header(class="fe-pagehead") {
            h1(class="fe-pagehead__title") { "Dashboard" }
            div(class="fe-toolbar") {
                a(
                    class="fe-link",
                    href="/tokens",
                    "hx-get"="/tokens",
                    "hx-target"="main",
                    "hx-push-url"="true"
                ) {
                    "Manage tokens →"
                }
            }
        }
    }
}

fn token_shares_panel(view: &DashboardView) -> View {
    let token_shares = view.token_shares.clone();
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "By token" }
                span(class="fe-panel__meta") { "share" }
            }
            div(class="fe-panel__body") {
                RankList(rows=token_shares, empty_message="No usage in this period yet.")
            }
        }
    }
}

fn recent_panel(view: &DashboardView) -> View {
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Recent requests" }
                a(
                    class="fe-link",
                    href="/requests",
                    "hx-get"="/requests",
                    "hx-target"="main",
                    "hx-push-url"="true"
                ) {
                    "View all →"
                }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                RequestTable(
                    rows=view.recent.clone(),
                    cost_heading="Est. cost",
                    empty_message="No requests yet — create a token and point your agent at the proxy."
                )
            }
        }
    }
}

/// Formats the optional cache-hit subline for the Tokens stat card.
pub(crate) fn tokens_subline(totals: &ocp_console_usecases::Totals) -> Option<String> {
    totals
        .cache_hit_percent
        .map(|percent| format!("cache hit {percent}%"))
}

/// Formats the optional TTFT / TPS subline for the Requests stat card.
pub(crate) fn speed_subline(totals: &ocp_console_usecases::Totals) -> Option<String> {
    match (totals.avg_ttft_ms, totals.avg_tps) {
        (Some(ttft), Some(tps)) => Some(format!(
            "avg TTFT {} · avg {}",
            fmt::ttft(ttft),
            fmt::tps(tps)
        )),
        (Some(ttft), None) => Some(format!("avg TTFT {}", fmt::ttft(ttft))),
        (None, Some(tps)) => Some(format!("avg {}", fmt::tps(tps))),
        (None, None) => None,
    }
}

/// Renders a `StatCard` with an optional subline, omitting `.fe-stat__delta` when `None`.
pub(crate) fn stat_with_opt_sub(label: &'static str, value: String, sub: Option<String>) -> View {
    match sub {
        Some(sub) => view! { StatCard(label=label, value=value, sub=sub) },
        None => view! { StatCard(label=label, value=value) },
    }
}

/// Sections-shaped projection of the dashboard for the shared anatomy
/// renderers (`usage_sections.rs`); also reused by the admin member
/// drill-down, which embeds the same `DashboardView`.
pub(crate) fn sections_of(
    view: &DashboardView,
    base_path: &str,
) -> crate::pages::usage_sections::UsageSections {
    crate::pages::usage_sections::UsageSections {
        base_path: base_path.to_owned(),
        period: view.period,
        model_filter: view.model_filter.clone(),
        models_available: view.models_available.clone(),
        totals: view.totals,
        traffic: view.traffic.clone(),
        breakdown: view.models.clone(),
    }
}

/// Renders the full `<main>` fragment for the dashboard.
pub(crate) fn render(view: &DashboardView) -> View {
    let sections = sections_of(view, "/");
    let header = dashboard_header();
    let banner = quota_banner(view);
    let quota_card = quota_meter_card(view);
    let quota_sources = quota_breakdown(view);
    let pills = crate::pages::usage_sections::period_pills(&sections);
    let filters = crate::pages::usage_sections::filter_bar(&sections);
    let traffic = crate::pages::usage_sections::traffic_panel(&sections);
    let breakdown = crate::pages::usage_sections::breakdown_panel(&sections);
    let token_panel = token_shares_panel(view);
    let recent = recent_panel(view);
    let mut cards = crate::pages::usage_sections::kpi_cards(&sections);
    cards.push(quota_card);
    let cards = View::from(cards);
    let content = view! {
        (header)
        (banner)
        (pills)
        (filters)
        section(class="fe-stats", "aria-label"="Usage summary") {
            (cards)
        }
        (traffic)
        (breakdown)
        (token_panel)
        (quota_sources)
        (recent)
        div(id="request-drawer") {}
    };
    crate::shell::main_column(content)
}
