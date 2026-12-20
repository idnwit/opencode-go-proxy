use ocp_upstream_contract::ProviderDefinition;
use sycamore::prelude::*;

use crate::components::{Modal, bare_marker};
use crate::ssr;

pub(crate) fn render(
    definitions: &[ProviderDefinition],
    selected: Option<&str>,
    error: Option<&str>,
) -> String {
    let selected = definitions
        .iter()
        .find(|definition| Some(definition.id.as_str()) == selected)
        .or_else(|| definitions.first());
    let Some(selected) = selected else {
        return String::new();
    };
    let options: Vec<View> = definitions
        .iter()
        .map(|definition| {
            let id = definition.id.clone();
            let name = definition.name.clone();
            let selected = if definition.id == selected.id {
                bare_marker("selected")
            } else {
                Default::default()
            };
            view! { option(value=id, ..selected) { (name) } }
        })
        .collect();
    let schema: serde_json::Value = serde_json::from_str(&selected.schema_json).unwrap_or_default();
    let fields: Vec<View> = schema["properties"]
        .as_object()
        .into_iter()
        .flat_map(|properties| properties.iter())
        .map(|(name, property)| config_field(name, property))
        .collect();
    let options = View::from(options);
    let fields = View::from(fields);
    let schema_id = schema["$id"].as_str().unwrap_or("").to_owned();
    let error = error.map(str::to_owned);
    ssr::render(move || {
        let cancel = bare_marker("data-close-dialog");
        let error = match error {
            Some(error) => view! { p(class="fe-help fe-help--err", role="alert") { (error) } },
            None => View::new(),
        };
        view! {
            Modal(title_id="add-key-title", title="Add upstream key") {
                form(class="fe-stack", "hx-post"="/admin/pool/keys", "hx-target"="#key-dialog", "hx-swap"="innerHTML") {
                    div(class="fe-field") {
                        label("for"="key-provider") { "Provider" }
                        select(id="key-provider", name="provider", class="fe-select", "hx-get"="/admin/pool/keys/new", "hx-trigger"="change", "hx-include"="this", "hx-target"="#key-dialog") { (options) }
                        p(class="fe-help") { "Choose the upstream service. Changing provider clears the credential field." }
                    }
                    div(class="fe-field") {
                        label("for"="upstream-key") { "API credential" }
                        input(id="upstream-key", name="key", r#type="password", class="fe-input fe-input--mono", autocomplete="new-password", "aria-label"="Upstream key", required=true)
                        p(class="fe-help") { "Stored separately from provider config. Never displayed again." }
                    }
                    (error)
                    fieldset(class="fe-stack", style="border:1px solid var(--line-control);border-radius:var(--radius-md);padding:var(--space-3)") {
                        legend { "Provider configuration" }
                        p(class="fe-help") { (schema_id) " · optional fields use provider defaults" }
                        (fields)
                    }
                    p(class="fe-help") { "The key becomes available after the next successful pool sync." }
                    div(class="fe-dialog__foot") {
                        button(class="fe-btn fe-btn--ghost", r#type="button", ..cancel) { "Cancel" }
                        button(class="fe-btn fe-btn--primary", r#type="submit") { "Add key" }
                    }
                }
            }
        }
    })
}

fn config_field(name: &str, property: &serde_json::Value) -> View {
    let id = format!("provider-config-{name}");
    let label_id = id.clone();
    let input_name = format!("config.{name}");
    let title = property["title"].as_str().unwrap_or(name).to_owned();
    let description = property["description"].as_str().unwrap_or("").to_owned();
    let input = if property["type"] == "object" {
        view! { textarea(id=id, name=input_name, class="fe-textarea fe-input--mono", rows="5", placeholder="{}") {} }
    } else {
        let kind = if property["format"] == "uri" {
            "url"
        } else {
            "text"
        };
        view! { input(id=id, name=input_name, class="fe-input", r#type=kind, autocomplete="off") }
    };
    view! { div(class="fe-field") { label("for"=label_id) { (title) } (input) p(class="fe-help") { (description) } } }
}

pub(crate) fn balance_cell(row: &ocp_console_usecases::PoolKeyRow, now: u64) -> View {
    let Some(snapshot) = &row.availability else {
        let label = if row.supports_balance {
            "unknown · awaiting observation"
        } else {
            "not supported"
        };
        return view! { span(class="fe-help") { (label) } };
    };
    let stale =
        now.saturating_sub(snapshot.observed_at_unix) >= ocp_kernel_keypool::METER_STALENESS_SECS;
    let label = if stale {
        "stale · requests allowed"
    } else if snapshot.available {
        "fresh · available"
    } else {
        "fresh · unavailable"
    };
    let amounts: Vec<View> = snapshot
        .balances
        .iter()
        .map(|(currency, amount)| {
            let value = format!("{amount} {currency}");
            view! { div(class="fe-mono") { (value) } }
        })
        .collect();
    let amounts = View::from(amounts);
    let age = format!(
        "observed {}s ago",
        now.saturating_sub(snapshot.observed_at_unix)
    );
    view! { div(class="fe-stack", style="gap:2px") { (amounts) span(class="fe-help") { (label) } span(class="fe-help") { (age) } } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_drives_provider_selection_and_fields_without_secret_echo() {
        let definitions = vec![ProviderDefinition {
            id: "cloud".to_owned(), name: "Cloud <example>".to_owned(), stream_usage_injection: false,
            supports_balance: true,
            schema_json: r#"{"$id":"cloud/v1","type":"object","properties":{"base_url":{"type":"string","format":"uri","title":"API endpoint"},"prices":{"type":"object","title":"Rates"}}}"#.to_owned(),
        }];
        let html = render(&definitions, Some("cloud"), Some("<script>bad</script>"));
        for text in [
            "name=\"provider\"",
            "name=\"config.base_url\"",
            "name=\"config.prices\"",
            "type=\"password\"",
            "cloud/v1",
            "API endpoint",
        ] {
            assert!(html.contains(text), "missing {text}: {html}");
        }
        assert!(!html.contains("<script>bad</script>"));
        assert!(html.contains("&lt;script&gt;bad&lt;/script&gt;"));
        assert!(html.contains("Cloud &lt;example&gt;"));
    }
}
