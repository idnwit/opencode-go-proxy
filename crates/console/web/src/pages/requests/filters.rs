//! Request-history filter bar and its canonical query string.

use ocp_console_usecases::{HistoryPage, RequestFilters};
use ocp_kernel_metering::UsageStatus;
use sycamore::prelude::*;

use crate::fmt;

fn option(value: &str, label: &str, selected: bool) -> View {
    let value = value.to_owned();
    let label = label.to_owned();
    view! {
        option(value=value, selected=selected) { (label) }
    }
}

fn token_options(page: &HistoryPage, filters: &RequestFilters) -> Vec<View> {
    std::iter::once(option("", "Token: all", filters.token.is_none()))
        .chain(
            page.tokens
                .iter()
                .map(|(id, name)| option(id, name, filters.token.as_deref() == Some(id.as_str()))),
        )
        .collect()
}

fn model_options(page: &HistoryPage, filters: &RequestFilters) -> Vec<View> {
    let mut options: Vec<View> = vec![option("", "Model: all", filters.model.is_none())];
    for model in &page.models {
        options.push(option(
            model,
            model,
            filters.model.as_deref() == Some(model.as_str()),
        ));
    }
    // An active model filter outside the scanned rows still renders as a
    // selected option; otherwise the select would silently drop the filter
    // the URL carries.
    if let Some(active) = &filters.model
        && !page.models.contains(active)
    {
        options.push(option(active, active, true));
    }
    options
}

fn status_value(status: Option<UsageStatus>) -> &'static str {
    match status {
        Some(UsageStatus::Completed) => "200",
        Some(UsageStatus::Incomplete) => "incomplete",
        Some(UsageStatus::Failed) => "500",
        None => "",
    }
}

fn status_options(filters: &RequestFilters) -> Vec<View> {
    let active = status_value(filters.status);
    vec![
        option("", "Status: all", active.is_empty()),
        option("200", "200", active == "200"),
        option("incomplete", "incomplete", active == "incomplete"),
        option("500", "500", active == "500"),
    ]
}

fn date_bounds(filters: &RequestFilters) -> (String, String) {
    // The `to` bound is stored exclusive one day past the picked date, so
    // the input renders the day before the stored midnight.
    let from = filters
        .from_ms
        .map(fmt::date_input_value)
        .unwrap_or_default();
    let to = filters
        .to_ms
        .map(|ms| fmt::date_input_value(ms.saturating_sub(86_400_000)))
        .unwrap_or_default();
    (from, to)
}

pub(super) fn filter_bar(page: &HistoryPage, filters: &RequestFilters) -> View {
    let token_options = token_options(page, filters);
    let model_options = model_options(page, filters);
    let status_options = status_options(filters);
    let (from_value, to_value) = date_bounds(filters);
    let clear_link: View = if *filters == RequestFilters::default() {
        View::new()
    } else {
        view! {
            a(
                class="fe-btn fe-btn--ghost",
                href="/requests",
                style="text-decoration: none;",
                "hx-get"="/requests",
                "hx-target"="main",
                "hx-push-url"="true"
            ) { "Clear filters" }
        }
    };
    // One real form carries every filter control: a change anywhere submits
    // the full state, so filters combine instead of resetting each other.
    // htmx swaps `main`; the handler returns the canonical URL without empty
    // parameters via `HX-Push-Url`. Without JavaScript the same form performs
    // plain GET navigation.
    view! {
        form(
            class="fe-filterbar",
            action="/requests",
            method="get",
            "hx-get"="/requests",
            "hx-trigger"="change",
            "hx-target"="main"
        ) {
            div(class="fe-field") {
                label(class="fe-label-text", "for"="filter-token") { "Token" }
                select(
                    class="fe-select",
                    id="filter-token",
                    name="token",
                    "aria-label"="Filter by token"
                ) { (token_options) }
            }
            div(class="fe-field") {
                label(class="fe-label-text", "for"="filter-model") { "Model" }
                select(
                    class="fe-select",
                    id="filter-model",
                    name="model",
                    "aria-label"="Filter by model"
                ) { (model_options) }
            }
            div(class="fe-field") {
                label(class="fe-label-text", "for"="filter-status") { "Status" }
                select(
                    class="fe-select",
                    id="filter-status",
                    name="status",
                    "aria-label"="Filter by status"
                ) { (status_options) }
            }
            div(class="fe-field") {
                label(class="fe-label-text", "for"="filter-from") { "From" }
                input(
                    class="fe-input",
                    id="filter-from",
                    r#type="date",
                    name="from",
                    value=from_value,
                    "aria-label"="Filter from date"
                )
            }
            div(class="fe-field") {
                label(class="fe-label-text", "for"="filter-to") { "To" }
                input(
                    class="fe-input",
                    id="filter-to",
                    r#type="date",
                    name="to",
                    value=to_value,
                    "aria-label"="Filter to date"
                )
            }
            span(class="fe-spacer") {}
            div(class="fe-row", style="align-self: flex-end; min-height: var(--control-md);") {
                (clear_link)
                span(class="fe-help") { "filters persist in URL" }
            }
        }
    }
}

/// Builds the clean canonical `/requests` URL, omitting empty filter values.
/// Returned to htmx via `HX-Push-Url` so the address bar never shows clutter.
pub(crate) fn canonical_url(filters: &RequestFilters) -> String {
    let mut parts = Vec::new();
    if let Some(token) = &filters.token {
        parts.push(format!("token={}", crate::url_encode(token)));
    }
    if let Some(model) = &filters.model {
        parts.push(format!("model={}", crate::url_encode(model)));
    }
    if let Some(status) = filters.status {
        parts.push(format!("status={}", status_value(Some(status))));
    }
    if let Some(from) = filters.from_ms {
        parts.push(format!("from={}", fmt::date_input_value(from)));
    }
    if let Some(to) = filters.to_ms {
        parts.push(format!(
            "to={}",
            fmt::date_input_value(to.saturating_sub(86_400_000))
        ));
    }
    if parts.is_empty() {
        "/requests".to_owned()
    } else {
        format!("/requests?{}", parts.join("&"))
    }
}

/// Serializes the active filters as query parameters for the load-more link,
/// so pagination never silently drops filter state. Date bounds round-trip
/// as exact unix-ms values, which the handler accepts alongside date input.
pub(super) fn filter_query(filters: &RequestFilters) -> String {
    let mut parts = Vec::new();
    if let Some(model) = &filters.model {
        parts.push(format!("model={}", crate::url_encode(model)));
    }
    if let Some(status) = filters.status {
        parts.push(format!("status={}", status_value(Some(status))));
    }
    if let Some(token) = &filters.token {
        parts.push(format!("token={}", crate::url_encode(token)));
    }
    if let Some(from) = filters.from_ms {
        parts.push(format!("from={from}"));
    }
    if let Some(to) = filters.to_ms {
        parts.push(format!("to={to}"));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("&{}", parts.join("&"))
    }
}
