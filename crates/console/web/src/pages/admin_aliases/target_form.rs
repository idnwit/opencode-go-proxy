//! Add-target panel and the provider-scoped model/weight fields.

use ocp_console_usecases::{AdminAliasView, ProviderModels};
use sycamore::prelude::*;

use crate::ssr;
use crate::url_encode;

use super::AliasDetailState;

fn provider_models<'a>(view: &'a AdminAliasView, provider: &str) -> Option<&'a ProviderModels> {
    view.providers
        .iter()
        .find(|entry| entry.provider == provider)
}

fn model_field(models: &[String]) -> View {
    if models.is_empty() {
        return view! {
            p(class="fe-help", style="margin:0") {
                "No catalog models reported for this provider yet. Availability comes from the proxy’s last successful catalog poll."
            }
        };
    }
    let options: Vec<View> = models
        .iter()
        .map(|model| {
            let value = model.clone();
            let text = model.clone();
            view! { option(value=value) { (text) } }
        })
        .collect();
    let options = View::from(options);
    view! {
        select(class="fe-select", name="model", "aria-label"="Target model") {
            (options)
        }
    }
}

fn weight_field(weight: &str) -> View {
    let weight = weight.to_owned();
    view! {
        div(class="fe-field", style="width:120px") {
            label { "Weight" }
            input(
                class="fe-input fe-input--mono",
                r#type="number",
                name="weight",
                min="0",
                value=weight,
                "aria-label"="Target weight"
            )
        }
    }
}

fn native_stop_field(native_stop: bool) -> View {
    view! {
        div {
            label(class="fe-switch fe-switch--ok") {
                input(r#type="checkbox", name="native_stop", value="true", checked=native_stop)
                "Native stop sequences"
            }
            p(class="fe-help", style="margin:4px 0 0") {
                "Turn off when the upstream rejects stop_sequences (for example “Responses does not support stop sequences”). The proxy then stops the output itself, for Anthropic Messages requests."
            }
        }
    }
}

/// Renders the model/weight fields for one provider, shared by the initial
/// page and the htmx provider-change fragment so both can never drift.
fn fields_view(
    view: &AdminAliasView,
    provider: Option<&str>,
    error: Option<String>,
    weight: &str,
    native_stop: bool,
) -> View {
    let models = provider
        .and_then(|provider| provider_models(view, provider))
        .map(|entry| entry.models.clone())
        .unwrap_or_default();
    let no_models = models.is_empty();
    let error_view: View = match error {
        Some(message) => view! {
            div(class="fe-alert fe-alert--err", role="alert") {
                span(class="fe-alert__tag") { "ERROR" }
                div { (message) }
            }
        },
        None => View::new(),
    };
    let model_field = model_field(&models);
    let weight_field = weight_field(weight);
    let native_stop_field = native_stop_field(native_stop);
    view! {
        (error_view)
        div(class="fe-row", style="align-items:flex-end;gap:8px;flex-wrap:wrap") {
            div(class="fe-field", style="min-width:240px;flex:1") {
                label { "Model" }
                (model_field)
            }
            (weight_field)
            button(
                class="fe-btn fe-btn--primary",
                r#type="submit",
                disabled=no_models
            ) { "Add target" }
        }
        (native_stop_field)
    }
}

/// Renders the fields fragment returned after a provider change.
pub(crate) fn target_fields_html(
    view: &AdminAliasView,
    provider: Option<&str>,
    error: Option<&str>,
    weight: &str,
    native_stop: bool,
) -> String {
    let fields = fields_view(
        view,
        provider,
        error.map(str::to_owned),
        weight,
        native_stop,
    );
    ssr::render(move || fields)
}

/// Providers ordered so the selected one is first, letting the browser's
/// default selection match the rendered fields without a boolean attribute.
fn ordered_providers(view: &AdminAliasView, selected: Option<&str>) -> Vec<String> {
    let mut providers: Vec<String> = view
        .providers
        .iter()
        .map(|entry| entry.provider.clone())
        .collect();
    if let Some(selected) = selected
        && let Some(index) = providers.iter().position(|provider| provider == selected)
    {
        providers.swap(0, index);
    }
    providers
}

fn provider_select_field(form_url: String, providers: Vec<String>) -> View {
    let options: Vec<View> = providers
        .iter()
        .map(|provider| {
            let value = provider.clone();
            let text = provider.clone();
            view! { option(value=value) { (text) } }
        })
        .collect();
    let options = View::from(options);
    view! {
        div(class="fe-field") {
            label { "Provider" }
            select(
                class="fe-select",
                name="provider",
                "aria-label"="Target provider",
                "hx-get"=form_url,
                "hx-target"="#target-fields",
                "hx-trigger"="change"
            ) {
                (options)
            }
        }
    }
}

pub(crate) fn add_target_panel(view: &AdminAliasView, state: &AliasDetailState) -> View {
    let segment = url_encode(&view.id);
    let post_url = format!("/admin/aliases/{segment}/targets");
    let form_url = format!("/admin/aliases/{segment}/target-form");
    let selected = state
        .provider
        .clone()
        .or_else(|| view.providers.first().map(|entry| entry.provider.clone()));
    let providers = ordered_providers(view, selected.as_deref());
    let provider_field = provider_select_field(form_url, providers);
    let fields = fields_view(
        view,
        selected.as_deref(),
        state.target_error.clone(),
        &state.weight,
        !state.stop_emulated,
    );
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Add target" }
            }
            div(class="fe-panel__body") {
                form(
                    class="fe-stack",
                    "hx-post"=post_url,
                    "hx-target"="main",
                    "hx-swap"="outerHTML"
                ) {
                    (provider_field)
                    div(id="target-fields") { (fields) }
                    p(class="fe-help", style="margin:0") {
                        "The model list is the selected provider’s last successful catalog. Duplicate (provider, model) targets are rejected."
                    }
                }
            }
        }
    }
}
