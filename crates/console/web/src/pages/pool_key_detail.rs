//! Pool-key usage detail page (`/admin/pool/keys/{id}`) — the ops-axis
//! instance of the unified usage screen anatomy
//! (`docs/specs/console/04-usage-views.md`).
//!
//! Billing-axis rows (tokens, cache share, cost) do not exist for pool keys
//! (`07-timeseries-metrics.md` axis separation rule 1); the page states this
//! instead of implying numbers that are not metered.

use ocp_console_usecases::{Period, PoolKeyUsageView};
use ocp_kernel_keypool::{DisableReason, KeyLifecycle};
use sycamore::prelude::*;

use crate::components::{
    ChartKind, EmptyState, MeterTone, MiniMeter, PillTone, RequestTable, StatCard, StatusPill,
    UPlotChart,
};
use crate::fmt;
use crate::pages::pool_key_charts::{bars_fallback, chart_spec, lines_fallback};

fn state_pill(view: &PoolKeyUsageView) -> View {
    match view.lifecycle {
        KeyLifecycle::Active => view! {
            StatusPill(tone=PillTone::Ok, label="active")
        },
        KeyLifecycle::Cooldown => {
            let secs = view.cooldown_remaining_secs.unwrap_or(0);
            let label = if secs >= 60 {
                format!("cooldown {}m{:02}s", secs / 60, secs % 60)
            } else {
                format!("cooldown {secs}s")
            };
            view! {
                StatusPill(tone=PillTone::Warn, label=label)
            }
        }
        KeyLifecycle::Disabled => view! {
            StatusPill(tone=PillTone::Err, label="disabled")
        },
    }
}

fn query_string(view: &PoolKeyUsageView, period: Period) -> String {
    let mut query = format!("period={}", period.as_str());
    if let Some(model) = &view.model_filter {
        query.push_str(&format!("&model={}", crate::url_encode(model)));
    }
    query
}

/// Page-local filter bar: period pills plus a catalog-bounded model select.
///
/// The shared `PeriodPills` primitive cannot carry the model parameter, so
/// URLs are built here preserving both dimensions (anatomy rule: selection
/// persists in the URL).
fn filter_bar(view: &PoolKeyUsageView) -> View {
    let base = format!("/admin/pool/keys/{}", view.key_id);
    let mut buttons = Vec::new();
    for period in Period::all() {
        let pressed = if period == view.period {
            "true"
        } else {
            "false"
        };
        let url = format!("{base}?{}", query_string(view, period));
        let label = period.as_str();
        let aria = format!("Filter period {label}");
        buttons.push(view! {
            button(
                r#type="button",
                "aria-pressed"=pressed,
                "hx-get"=url,
                "hx-target"="main",
                "hx-push-url"="true",
                "aria-label"=aria
            ) { (label) }
        });
    }
    let buttons = View::from(buttons);
    let active_model = view.model_filter.clone();
    let none_selected = active_model.is_none();
    let mut options = vec![view! {
        option(value="", selected=none_selected) { "all models" }
    }];
    for model in &view.models_present {
        let selected = active_model.as_deref() == Some(model.as_str());
        let value = model.clone();
        let text = model.clone();
        options.push(view! {
            option(value=value, selected=selected) { (text) }
        });
    }
    let options = View::from(options);
    let period_label = view.period.as_str().to_owned();
    // The action stays param-free: the hidden period input below carries the
    // value, so native GET and htmx serialization never duplicate `period`.
    let action = base.to_owned();
    let hx_action = action.clone();
    view! {
        div(class="fe-filterbar") {
            div(class="fe-seg", role="group", "aria-label"="Period filter") {
                (buttons)
            }
            form(
                method="get",
                action=action,
                "hx-get"=hx_action,
                "hx-target"="main",
                "hx-push-url"="true",
                "hx-trigger"="change"
            ) {
                input(r#type="hidden", name="period", value=period_label)
                div(class="fe-field") {
                    label(class="fe-label-text", "for"="filter-key-model") { "Model" }
                    select(
                        class="fe-select",
                        id="filter-key-model",
                        name="model",
                        "aria-label"="Model filter"
                    ) {
                        (options)
                    }
                }
            }
        }
    }
}

fn percent_text(rate: f64) -> String {
    format!("{:.1}%", rate * 100.0)
}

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

fn traffic_panel(view: &PoolKeyUsageView) -> View {
    let spec = chart_spec(&view.traffic, ChartKind::StackedBars);
    let fallback = bars_fallback(
        &view.traffic,
        "requests",
        "Upstream requests per bucket stacked by model",
    );
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Traffic over time" }
                span(class="fe-panel__meta") { "requests · data may lag up to one sync round" }
            }
            div(class="fe-panel__body") {
                UPlotChart(spec=spec, fallback=fallback)
                p(class="fe-help") {
                    "Per-key token counts are not metered — the ops axis counts requests only, so the requests/tokens toggle of the shared anatomy has nothing honest to switch to here."
                }
            }
        }
    }
}

/// Catalog panel: the key's supported models with provider pricing
/// (`docs/specs/core/08-provider-routing.md` priced-model catalog). Rates
/// render as exact decimal lexemes per million tokens; split rates show
/// peak with the off-peak rate parenthesized, never summed or averaged.
fn models_panel(view: &PoolKeyUsageView) -> View {
    let rate = |rate: Option<&ocp_upstream_contract::PriceRate>| -> String {
        match rate {
            Some(rate) => match rate.offpeak() {
                Some(offpeak) => format!("${} peak · ${} off-peak", rate.peak(), offpeak),
                None => format!("${}", rate.peak()),
            },
            None => "—".to_owned(),
        }
    };
    let mut rows = Vec::with_capacity(view.priced_models.len());
    for model in &view.priced_models {
        let pricing = model.pricing();
        let input = rate(pricing.and_then(|p| p.input.as_ref()));
        let cache_read = rate(pricing.and_then(|p| p.cache_read.as_ref()));
        let output = rate(pricing.and_then(|p| p.output.as_ref()));
        let id = model.id().to_owned();
        let name = model
            .name()
            .map(|name| format!(" {name}"))
            .unwrap_or_default();
        rows.push((id, name, input, cache_read, output));
    }
    let rows: Vec<View> = rows
        .into_iter()
        .map(|(id, name, input, cache_read, output)| {
            view! {
                tr {
                    td {
                        strong { (id) }
                        span(class="fe-help") { (name) }
                    }
                    td(class="num") { (input) }
                    td(class="num") { (cache_read) }
                    td(class="num") { (output) }
                }
            }
        })
        .collect();
    let empty_rows = rows.is_empty();
    let rows = View::from(rows);
    let body = if empty_rows {
        let empty = view! {
            EmptyState(message="No catalog entries reported for this key yet — they appear after the first successful catalog poll.")
        };
        view! {
            tr {
                td(class="fe-table__empty", colspan="4") { (empty) }
            }
        }
    } else {
        rows
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Supported models" }
                span(class="fe-panel__meta") { "USD per million tokens · provider catalog" }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap") {
                    table(class="fe-table") {
                        thead { tr {
                            th { "Model" }
                            th(class="num") { "Input" }
                            th(class="num") { "Cache read" }
                            th(class="num") { "Output" }
                        } }
                        tbody { (body) }
                    }
                }
            }
        }
    }
}

fn breakdown_panel(view: &PoolKeyUsageView) -> View {
    let mut rows = Vec::with_capacity(view.model_rows.len());
    for row in &view.model_rows {
        let model = row.model.clone();
        let requests = row.requests.to_string();
        let five_xx = row.upstream_5xx.to_string();
        let share = format!("{}%", row.share_percent);
        rows.push(view! {
            tr {
                td { strong { (model) } }
                td(class="num") { (requests) }
                td(class="num") { (five_xx) }
                td(class="num") { (share) }
            }
        });
    }
    let body = if rows.is_empty() {
        let empty = view! {
            EmptyState(message="No upstream traffic for this key in the selected period.")
        };
        view! {
            tr {
                td(class="fe-table__empty", colspan="4") { (empty) }
            }
        }
    } else {
        View::from(rows)
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Model breakdown" }
                span(class="fe-panel__meta") { "requests · upstream 5xx · share" }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap") {
                    table(class="fe-table") {
                        thead { tr {
                            th { "Model" }
                            th(class="num") { "Requests" }
                            th(class="num") { "Upstream 5xx" }
                            th(class="num") { "Share" }
                        } }
                        tbody { (body) }
                    }
                }
            }
        }
    }
}

fn errors_panel(view: &PoolKeyUsageView) -> View {
    let spec = chart_spec(&view.errors_by_class, ChartKind::StackedBars);
    let fallback = bars_fallback(
        &view.errors_by_class,
        "errors",
        "Upstream errors per bucket stacked by error class",
    );
    view! {
        article(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Errors by class" }
                span(class="fe-panel__meta") { "key-level" }
            }
            div(class="fe-panel__body") {
                UPlotChart(spec=spec, fallback=fallback)
                p(class="fe-help") {
                    "Rate-limit and credential errors are key-level properties: this chart does not respond to the model filter."
                }
            }
        }
    }
}

fn ttft_panel(view: &PoolKeyUsageView) -> View {
    let spec = chart_spec(&view.ttft, ChartKind::Line);
    let fallback = lines_fallback(
        &view.ttft,
        "ms",
        "Time-to-first-byte quantiles against the pooled provider reference",
    );
    view! {
        article(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "TTFT quantiles" }
                span(class="fe-panel__meta") { "key p50/p95 · pooled provider p50" }
            }
            div(class="fe-panel__body") {
                UPlotChart(spec=spec, fallback=fallback)
                p(class="fe-help") {
                    "The pool reference merges histograms across every key of the same provider before estimating, so it is the true pooled quantile rather than a median of medians."
                }
            }
        }
    }
}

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

fn quota_panel(view: &PoolKeyUsageView) -> View {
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

fn lifecycle_panel(view: &PoolKeyUsageView) -> View {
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

fn recent_panel(view: &PoolKeyUsageView) -> View {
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

fn header(view: &PoolKeyUsageView) -> View {
    let masked = view.masked.clone();
    let pill = state_pill(view);
    view! {
        header(class="fe-pagehead") {
            h1(class="fe-pagehead__title") { (masked) }
            div(class="fe-toolbar") {
                span(class="fe-badge fe-badge--info") { "pool key" }
                (pill)
                a(
                    class="fe-link",
                    href="/admin/pool",
                    "hx-get"="/admin/pool",
                    "hx-target"="main",
                    "hx-push-url"="true"
                ) { "← Key pool" }
            }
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
