//! Create-alias modal and its inline validation states.

use sycamore::prelude::*;

use crate::components::{Modal, bare_marker};
use crate::ssr;

fn error_alert(message: Option<String>) -> View {
    match message {
        Some(message) => view! {
            div(class="fe-alert fe-alert--err", role="alert") {
                span(class="fe-alert__tag") { "ERROR" }
                div { (message) }
            }
        },
        None => View::new(),
    }
}

fn shadow_alert(shadowed: &[String]) -> View {
    if shadowed.is_empty() {
        return View::new();
    }
    let ids = shadowed.join(", ");
    view! {
        div(class="fe-alert fe-alert--warn", role="status") {
            span(class="fe-alert__tag") { "OVERLAP" }
            div {
                (format!("This id matches existing catalog ids: {ids}. The alias becomes their only public meaning."))
            }
        }
    }
}

fn confirm_field(needs_confirm: bool, confirmed_id: &str) -> View {
    if needs_confirm {
        let confirmed_id = confirmed_id.to_owned();
        view! { input(r#type="hidden", name="confirm", value=confirmed_id) }
    } else {
        View::new()
    }
}

fn id_field(id: String, focus_attrs: Attributes) -> View {
    view! {
        div(class="fe-field") {
            label("for"="alias-id") { "Alias id" }
            input(
                class="fe-input fe-input--mono",
                id="alias-id",
                name="alias",
                maxlength="128",
                required=true,
                value=id,
                placeholder="fast-chat",
                autocomplete="off",
                "spellcheck"="false",
                ..focus_attrs
            )
            div(class="fe-help") {
                "Case-sensitive, 1–128 printable ASCII without whitespace or “/”; “.” and “..” are reserved. Must not equal a provider id."
            }
        }
    }
}

fn footer(cancel_attrs: Attributes, submit_label: &'static str) -> View {
    view! {
        div(class="fe-dialog__foot", style="margin:0 calc(var(--space-4) * -1) calc(var(--space-4) * -1)") {
            button(class="fe-btn fe-btn--ghost", r#type="button", ..cancel_attrs) { "Cancel" }
            button(class="fe-btn fe-btn--primary", r#type="submit") { (submit_label) }
        }
    }
}

/// Renders the create-alias modal; `shadowed` lists ids requiring explicit
/// confirmation and `needs_confirm` switches the submit action.
pub(crate) fn create_form(
    error: Option<&str>,
    id: &str,
    shadowed: &[String],
    needs_confirm: bool,
) -> String {
    let error = error.map(str::to_owned);
    let id = id.to_owned();
    let shadowed = shadowed.to_vec();
    ssr::render(move || {
        let focus_attrs = bare_marker("autofocus");
        let error_view = error_alert(error);
        let shadow_view = shadow_alert(&shadowed);
        let confirm_view = confirm_field(needs_confirm, &id);
        let submit_label = if needs_confirm {
            "Create anyway"
        } else {
            "Create alias"
        };
        let id_field = id_field(id.clone(), focus_attrs);
        let footer = footer(bare_marker("data-close-dialog"), submit_label);
        view! {
            Modal(title_id="alias-create-title", title="Create alias") {
                p(class="fe-help", style="margin:0") {
                    "Pick the client-facing name now. Targets and weights are edited on the alias page, after it exists."
                }
                form(
                    class="fe-stack",
                    "hx-post"="/admin/aliases",
                    "hx-target"="#alias-dialog",
                    "hx-swap"="innerHTML"
                ) {
                    (error_view)
                    (shadow_view)
                    (id_field)
                    (confirm_view)
                    (footer)
                }
            }
        }
    })
}
