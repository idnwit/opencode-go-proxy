//! Alias list page: KPI row and one row per alias.

use ocp_console_usecases::{AdminAliasesView, AliasRow};
use sycamore::prelude::*;

use crate::components::{EmptyState, PillTone, StatCard, StatusPill};
use crate::url_encode;

use super::{enabled_toggle, pinned_text};

fn target_pills(row: &AliasRow) -> View {
    if row.targets.is_empty() {
        return view! {
            span(class="fe-badge") { "no targets yet" }
        };
    }
    let pills: Vec<View> = row
        .targets
        .iter()
        .map(|target| {
            let label = format!("{} · {} · {}", target.provider, target.model, target.weight);
            view! { span(class="fe-badge") { (label) } }
        })
        .collect();
    let pills = View::from(pills);
    view! {
        div(style="display:flex;flex-wrap:wrap;gap:4px") { (pills) }
    }
}

fn alias_meta(row: &AliasRow) -> String {
    if row.is_draft {
        "draft · no targets".to_owned()
    } else if row.targets.len() == 1 {
        "single target".to_owned()
    } else {
        format!("weighted · {} targets", row.targets.len())
    }
}

fn alias_row_view(row: &AliasRow) -> View {
    let id = row.id.clone();
    let meta = alias_meta(row);
    let segment = url_encode(&row.id);
    let href = format!("/admin/aliases/{segment}");
    let hx_get = href.clone();
    let view_aria = format!("Edit alias {}", row.id);
    let summary = row.availability_summary.clone();
    let shadow: View = if row.shadowed.is_empty() {
        View::new()
    } else {
        let label = format!("overlaps {}", row.shadowed.join(", "));
        view! { StatusPill(tone=PillTone::Warn, label=label) }
    };
    let pinned = pinned_text(row.pinned_sessions);
    let delete_url = format!("/admin/aliases/{segment}/delete");
    let confirm = format!("Delete alias {}?", row.id);
    let delete_aria = format!("Delete alias {}", row.id);
    let pills = target_pills(row);
    let toggle = enabled_toggle(&row.id, row.enabled);
    view! {
        tr {
            td {
                div(class="fe-mono") { (id) }
                div(class="fe-help") { (meta) }
            }
            td { (pills) }
            td {
                div(class="fe-row") {
                    span(class="fe-badge") { (summary) }
                    (shadow)
                }
            }
            td(class="num") { (pinned) }
            td(class="fe-table__actions fe-table__actions--visible") {
                div(class="fe-btn-group") {
                    a(
                        class="fe-btn fe-btn--ghost fe-btn--sm",
                        href=href,
                        "hx-get"=hx_get,
                        "hx-target"="main",
                        "hx-push-url"="true",
                        "aria-label"=view_aria
                    ) { "edit" }
                    (toggle)
                    button(
                        class="fe-btn fe-btn--ghost fe-btn--sm",
                        r#type="button",
                        "hx-post"=delete_url,
                        "hx-confirm"=confirm,
                        "aria-label"=delete_aria
                    ) { "delete" }
                }
            }
        }
    }
}

fn list_rows(view: &AdminAliasesView) -> View {
    if view.rows.is_empty() {
        let action = create_button();
        let empty = view! {
            EmptyState(
                message="No model aliases yet. Create one before clients can use inference; aliases are the only supported downstream model ids.",
                action=action
            )
        };
        return view! {
            tr {
                td(class="fe-table__empty", colspan="5") { (empty) }
            }
        };
    }
    let rows: Vec<View> = view.rows.iter().map(alias_row_view).collect();
    View::from(rows)
}

fn create_button() -> View {
    view! {
        button(
            class="fe-btn fe-btn--primary",
            r#type="button",
            "hx-get"="/admin/aliases?create=1",
            "hx-target"="#alias-dialog",
            "hx-swap"="innerHTML",
            "aria-label"="Create alias"
        ) { "Create alias" }
    }
}

fn kpi_cards(view: &AdminAliasesView) -> View {
    let aliases = view.alias_count.to_string();
    let targets = view.target_count.to_string();
    let shadowing = view.shadowing_count.to_string();
    let pinned = pinned_text(view.sticky_total);
    let lag = if view.last_known {
        "last-known sync state"
    } else {
        "live pool state"
    };
    view! {
        StatCard(label="Aliases", value=aliases, sub="client-facing names")
        StatCard(label="Targets", value=targets, sub="weighted provider models")
        StatCard(
            label="Catalog overlap",
            value=shadowing,
            warn=view.shadowing_count > 0,
            sub="alias reuses an existing bare catalog id"
        )
        StatCard(
            label="Sessions pinned",
            value=pinned,
            sub=format!("{lag} · provider partitions")
        )
    }
}

/// Renders the alias list page main column.
pub(crate) fn render_list(view: &AdminAliasesView) -> View {
    let kpis = kpi_cards(view);
    let rows = list_rows(view);
    let content = view! {
        header(class="fe-pagehead") {
            h1(class="fe-pagehead__title") { "Model aliases" }
            (create_button())
        }
        section(class="fe-stats", "aria-label"="Alias summary") { (kpis) }
        section(class="fe-panel") {
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap", style="border:0;border-radius:var(--radius-lg) var(--radius-lg) 0 0") {
                    table(class="fe-table") {
                        thead {
                            tr {
                                th { "Alias" }
                                th { "Targets (provider · model · weight)" }
                                th { "Availability now" }
                                th(class="num") { "Pinned (partition)" }
                                th(class="fe-table__actions", "aria-label"="Actions") {}
                            }
                        }
                        tbody { (rows) }
                    }
                }
            }
            div(class="fe-panel__foot") {
                "Only aliases are callable downstream; upstream ids are never implicit routes and provider-prefixed strings are always rejected. Targets with no eligible upstream key are skipped and weights renormalize over what is left. Pinned counts are the proxy’s last-known sticky sessions per provider partition, not per alias target. Admin changes reach the proxy within one pool sync interval."
            }
        }
        div(id="alias-dialog") {}
    };
    crate::shell::main_column(content)
}
