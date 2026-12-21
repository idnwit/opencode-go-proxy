//! Alias detail page: header, KPI row, targets, add-target form, audit.

use ocp_console_usecases::{AdminAliasView, TargetAvailability};
use sycamore::prelude::*;

use crate::components::StatCard;
use crate::fmt;
use crate::url_encode;

use super::target_form::add_target_panel;
use super::targets::targets_table;
use super::{AliasDetailState, enabled_pill, enabled_toggle, pinned_text};

fn audit_panel(view: &AdminAliasView) -> View {
    if view.audit.is_empty() {
        return view! {
            section(class="fe-panel") {
                div(class="fe-panel__head") { h2(class="fe-panel__title") { "Audit" } }
                div(class="fe-panel__body") {
                    p(class="fe-help", style="margin:0") { "No audited mutations yet." }
                }
            }
        };
    }
    let rows: Vec<View> = view
        .audit
        .iter()
        .map(|entry| {
            let when = fmt::date(entry.at_unix);
            let admin = entry.admin_id.clone();
            let old = entry.old_targets.clone();
            let new = entry.new_targets.clone();
            view! {
                tr {
                    td(class="fe-mono") { (when) }
                    td(class="fe-mono") { (admin) }
                    td(class="fe-help") { (old) }
                    td(class="fe-help") { (new) }
                }
            }
        })
        .collect();
    let rows = View::from(rows);
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") { h2(class="fe-panel__title") { "Audit" } }
            div(class="fe-table-wrap") {
                table(class="fe-table") {
                    thead {
                        tr {
                            th { "When" }
                            th { "Admin" }
                            th { "Old targets" }
                            th { "New targets" }
                        }
                    }
                    tbody { (rows) }
                }
            }
        }
    }
}

fn detail_header(view: &AdminAliasView) -> View {
    let id = view.id.clone();
    let meta = if view.is_draft {
        format!(
            "created {} · draft · no targets",
            fmt::date(view.created_at_unix)
        )
    } else {
        format!(
            "created {} · {} targets · updated {}",
            fmt::date(view.created_at_unix),
            view.targets.len(),
            fmt::date(view.updated_at_unix)
        )
    };
    let delete_url = format!("/admin/aliases/{}/delete", url_encode(&view.id));
    let confirm = if view.shadowed.is_empty() {
        format!(
            "Delete alias {}? Every session pin for it is dropped.",
            view.id
        )
    } else {
        format!(
            "Delete alias {}? These overlapping catalog ids become unsupported: {}.",
            view.id,
            view.shadowed.join(", ")
        )
    };
    let delete_aria = format!("Delete alias {}", view.id);
    let enabled = enabled_pill(view.enabled);
    let toggle = enabled_toggle(&view.id, view.enabled);
    view! {
        header(class="fe-pagehead") {
            div {
                div(class="fe-pagehead__crumb") {
                    a(
                        class="fe-link",
                        href="/admin/aliases",
                        "hx-get"="/admin/aliases",
                        "hx-target"="main",
                        "hx-push-url"="true"
                    ) { "← Aliases" }
                }
                h1(class="fe-pagehead__title fe-mono") { (id) }
                p(class="fe-help", style="margin:0") { (meta) }
                div(style="margin-top:4px") { (enabled) }
            }
            div(class="fe-btn-group") {
                (toggle)
                button(
                    class="fe-btn fe-btn--danger",
                    r#type="button",
                    "hx-post"=delete_url,
                    "hx-confirm"=confirm,
                    "aria-label"=delete_aria
                ) { "Delete alias" }
            }
        }
    }
}

fn detail_kpis(view: &AdminAliasView) -> View {
    let pinned = pinned_text(view.pinned_sessions);
    let available = view
        .targets
        .iter()
        .filter(|target| target.availability == TargetAvailability::Available)
        .count();
    let total = view.targets.len();
    let available_label = format!("{available} of {total}");
    let lag = if view.last_known {
        "last-known sync state"
    } else {
        "live pool state"
    };
    view! {
        StatCard(
            label="Pinned sessions",
            value=pinned,
            sub=format!("{lag} · provider partitions")
        )
        StatCard(label="Targets available", value=available_label, sub="others filtered at resolution")
        StatCard(
            label="Overlapping ids",
            value=view.shadowed.len().to_string(),
            warn=!view.shadowed.is_empty(),
            sub="unsupported if this alias is deleted"
        )
    }
}

/// Renders one alias detail page main column.
pub(crate) fn render_detail(view: &AdminAliasView, state: &AliasDetailState) -> View {
    let header = detail_header(view);
    let kpis = detail_kpis(view);
    let targets = targets_table(view);
    let add = add_target_panel(view, state);
    let audit = audit_panel(view);
    let error_view: View = match &state.error {
        Some(message) => {
            let message = message.clone();
            view! {
                div(class="fe-alert fe-alert--err", role="alert") {
                    span(class="fe-alert__tag") { "ERROR" }
                    div { (message) }
                }
            }
        }
        None => View::new(),
    };
    let content = view! {
        (header)
        (error_view)
        section(class="fe-stats", "aria-label"="Alias summary") { (kpis) }
        (targets)
        (add)
        (audit)
    };
    crate::shell::main_column(content)
}
