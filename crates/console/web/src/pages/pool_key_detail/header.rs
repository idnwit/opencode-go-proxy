//! Page header, lifecycle pill, and period/model filters.

use ocp_console_usecases::{Period, PoolKeyUsageView};
use ocp_kernel_keypool::KeyLifecycle;
use sycamore::prelude::*;

use crate::components::{PillTone, StatusPill};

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
pub(super) fn filter_bar(view: &PoolKeyUsageView) -> View {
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

pub(super) fn percent_text(rate: f64) -> String {
    format!("{:.1}%", rate * 100.0)
}

pub(super) fn header(view: &PoolKeyUsageView) -> View {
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
