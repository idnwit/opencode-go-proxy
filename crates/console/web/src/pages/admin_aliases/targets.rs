//! Target table of the alias detail page.

use ocp_console_usecases::{AdminAliasView, AliasTargetRow, TargetAvailability};
use sycamore::prelude::*;

use crate::components::{EmptyState, PillTone, StatusPill};
use crate::url_encode;

use super::pinned_text;

fn availability_pill(row: &AliasTargetRow) -> View {
    match row.availability {
        TargetAvailability::Available => view! {
            StatusPill(tone=PillTone::Ok, label="available")
        },
        TargetAvailability::Unavailable => {
            let note = row.availability_note;
            view! { StatusPill(tone=PillTone::Warn, label=note) }
        }
        TargetAvailability::Unknown => view! {
            StatusPill(tone=PillTone::Dim, label="—")
        },
    }
}

fn effective_share(target: &AliasTargetRow) -> String {
    match target.effective_share {
        None => "drain".to_owned(),
        Some(share) => format!("{share}%"),
    }
}

fn weight_cell(alias_id: &str, target: &AliasTargetRow) -> View {
    let segment = url_encode(alias_id);
    let weight_url = format!("/admin/aliases/{segment}/targets/weight");
    let provider = target.provider.clone();
    let model = target.model.clone();
    let weight_value = target.weight.to_string();
    view! {
        form(
            class="fe-row",
            style="justify-content:flex-end",
            "hx-post"=weight_url,
            "hx-target"="main",
            "hx-swap"="outerHTML"
        ) {
            input(r#type="hidden", name="provider", value=provider)
            input(r#type="hidden", name="model", value=model)
            input(
                class="fe-input fe-input--mono",
                style="width:90px",
                r#type="number",
                name="weight",
                min="0",
                value=weight_value,
                "aria-label"="Weight"
            )
            button(class="fe-btn fe-btn--ghost fe-btn--sm", r#type="submit") { "save" }
        }
    }
}

/// Switch posting the opposite native-stop state, like the alias enable switch.
fn native_stop_cell(alias_id: &str, target: &AliasTargetRow) -> View {
    let segment = url_encode(alias_id);
    let url = format!("/admin/aliases/{segment}/targets/native-stop");
    let provider = target.provider.clone();
    let model = target.model.clone();
    let native_stop = target.native_stop;
    let next = if native_stop { "false" } else { "true" };
    let label = format!(
        "Native stop sequences for {} {}",
        target.provider, target.model
    );
    let note = if native_stop {
        "upstream"
    } else {
        "proxy emulates"
    };
    view! {
        form(
            class="fe-switch-form",
            "hx-post"=url,
            "hx-trigger"="change",
            "hx-target"="main",
            "hx-swap"="outerHTML"
        ) {
            input(r#type="hidden", name="provider", value=provider)
            input(r#type="hidden", name="model", value=model)
            input(r#type="hidden", name="native_stop", value=next)
            label(class="fe-switch fe-switch--ok") {
                input(r#type="checkbox", checked=native_stop, "aria-label"=label)
            }
        }
        div(class="fe-help") { (note) }
    }
}

fn remove_cell(alias_id: &str, target: &AliasTargetRow) -> View {
    let segment = url_encode(alias_id);
    let remove_url = format!("/admin/aliases/{segment}/targets/remove");
    let hx_vals = serde_json::json!({
        "provider": target.provider,
        "model": target.model,
    })
    .to_string();
    let confirm = format!("Remove target {} · {}?", target.provider, target.model);
    let remove_aria = format!("Remove target {} {}", target.provider, target.model);
    view! {
        button(
            class="fe-btn fe-btn--ghost fe-btn--sm",
            r#type="button",
            "hx-post"=remove_url,
            "hx-target"="main",
            "hx-swap"="outerHTML",
            "hx-vals"=hx_vals,
            "hx-confirm"=confirm,
            "aria-label"=remove_aria
        ) { "remove" }
    }
}

fn target_row_view(alias_id: &str, target: &AliasTargetRow) -> View {
    let provider_cell = target.provider.clone();
    let model_cell = target.model.clone();
    let share = effective_share(target);
    let availability = availability_pill(target);
    let note = target.availability_note;
    let pinned = pinned_text(target.pinned_sessions);
    let weight = weight_cell(alias_id, target);
    let native_stop = native_stop_cell(alias_id, target);
    let remove = remove_cell(alias_id, target);
    view! {
        tr {
            td(class="fe-mono") { (provider_cell) }
            td(class="fe-mono") { (model_cell) }
            td(class="num") { (weight) }
            td(class="num") { (share) }
            td {
                (availability)
                div(class="fe-help") { (note) }
            }
            td { (native_stop) }
            td(class="num") { (pinned) }
            td(class="fe-table__actions fe-table__actions--visible") { (remove) }
        }
    }
}

pub(crate) fn targets_table(view: &AdminAliasView) -> View {
    let rows: Vec<View> = view
        .targets
        .iter()
        .map(|target| target_row_view(&view.id, target))
        .collect();
    let body: View = if rows.is_empty() {
        let empty = view! {
            EmptyState(message="No targets yet. Add the first provider model below — the alias serves nothing until it has one.")
        };
        view! {
            tr {
                td(class="fe-table__empty", colspan="8") { (empty) }
            }
        }
    } else {
        View::from(rows)
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Targets" }
                span(class="fe-panel__meta") { "weights are relative integers · 0 drains" }
            }
            div(class="fe-table-wrap") {
                table(class="fe-table") {
                    thead {
                        tr {
                            th { "Provider" }
                            th { "Model" }
                            th(class="num") { "Weight" }
                            th(class="num") { "Effective share" }
                            th { "Availability now" }
                            th { "Native stop" }
                            th(class="num") { "Pinned (partition)" }
                            th(class="fe-table__actions", "aria-label"="Actions") {}
                        }
                    }
                    tbody { (body) }
                }
            }
            div(class="fe-panel__foot") {
                "Effective share renormalizes over targets available in the last-known runtime state. Pinned is the whole provider partition’s sticky sessions, not an alias-specific count. Missing runtime data renders as —, never zero."
            }
        }
    }
}
