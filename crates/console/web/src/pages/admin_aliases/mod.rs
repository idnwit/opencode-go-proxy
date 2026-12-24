//! Admin model-alias pages, following `docs/specs/console/08-model-aliases.md`
//! and the `.generated/model-alias` UX mock: create the id first, then edit
//! targets on the detail page.
//!
//! Every alias id crosses a URL path segment percent-encoded as one segment,
//! so ids containing `?`, `#`, `%`, or quotes can never change the route shape.

mod create;
mod detail;
mod list;
mod target_form;
mod targets;

use sycamore::prelude::*;

use crate::url_encode;

pub(crate) use create::create_form;
pub(crate) use detail::render_detail;
pub(crate) use list::render_list;
pub(crate) use target_form::target_fields_html;

/// Inline state carried by a re-rendered detail page after one mutation.
#[derive(Default)]
pub(crate) struct AliasDetailState {
    /// Page-level error.
    pub error: Option<String>,
    /// Provider selected in the add-target form.
    pub provider: Option<String>,
    /// Weight input value preserved on error.
    pub weight: String,
    /// Whether the native-stop checkbox was cleared, preserved on error.
    pub stop_emulated: bool,
    /// Add-target error.
    pub target_error: Option<String>,
}

/// Renders an optional sticky count: missing runtime data is `—`, never zero.
pub(crate) fn pinned_text(pinned: Option<usize>) -> String {
    pinned.map_or_else(|| "—".to_owned(), |value| value.to_string())
}

/// Renders the alias enabled-state pill, matching the pool status language.
pub(crate) fn enabled_pill(enabled: bool) -> View {
    if enabled {
        view! { crate::components::StatusPill(tone=crate::components::PillTone::Ok, label="enabled") }
    } else {
        view! { crate::components::StatusPill(tone=crate::components::PillTone::Dim, label="disabled") }
    }
}

/// Renders the enable/disable switch posting the opposite state to
/// `/admin/aliases/{id}/enabled`; the write path lands separately, so the
/// route currently fails closed. The hidden input carries the state to set;
/// the checkbox only mirrors the current state and its change submits the
/// form through the same `hx-trigger="change"` pattern as the filter bars.
pub(crate) fn enabled_toggle(alias_id: &str, enabled: bool) -> View {
    let segment = url_encode(alias_id);
    let url = format!("/admin/aliases/{segment}/enabled");
    let target = if enabled { "false" } else { "true" };
    let title = if enabled {
        format!("Disable alias {alias_id}")
    } else {
        format!("Enable alias {alias_id}")
    };
    let action_url = url.clone();
    let aria_title = title.clone();
    view! {
        form(
            class="fe-switch-form",
            method="post",
            action=action_url,
            "hx-post"=url,
            "hx-trigger"="change",
            "hx-target"="main",
            "hx-swap"="outerHTML"
        ) {
            input(r#type="hidden", name="enabled", value=target)
            label(class="fe-switch fe-switch--ok", title=title) {
                input(r#type="checkbox", checked=enabled, "aria-label"=aria_title)
            }
        }
    }
}
