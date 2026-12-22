//! Member token table with per-token actions.

use ocp_console_usecases::{AdminMemberView, TokenRow};
use sycamore::prelude::*;

use crate::components::{EmptyState, PillTone, StatusPill};

fn token_action(view: &AdminMemberView, token: &TokenRow) -> View {
    if !token.active {
        return view! { span(class="fe-mono fe-muted") { "—" } };
    }
    let url = format!(
        "/admin/members/{}/tokens/{}",
        view.user_id.as_str(),
        token.id.as_str()
    );
    let confirm = format!("Revoke token {}?", token.name);
    let aria = format!("Revoke token {}", token.name);
    view! {
        button(
            class="fe-btn fe-btn--ghost fe-btn--sm",
            r#type="button",
            "hx-delete"=url,
            "hx-target"="main",
            "hx-swap"="outerHTML",
            "hx-confirm"=confirm,
            "hx-disabled-elt"="this",
            "aria-label"=aria
        ) { "revoke" }
    }
}

fn token_trace_cell(view: &AdminMemberView, token: &TokenRow) -> View {
    if !token.active {
        return view! { span(class="fe-mono fe-muted") { "—" } };
    }
    let (action, label, pressed, aria, btn_class) = if token.trace_enabled {
        (
            "disable",
            "on",
            "true",
            format!("Disable trace for token {}", token.name),
            "fe-btn fe-btn--sm",
        )
    } else {
        (
            "enable",
            "off",
            "false",
            format!("Enable trace for token {}", token.name),
            "fe-btn fe-btn--ghost fe-btn--sm",
        )
    };
    let url = format!(
        "/admin/members/{}/tokens/{}/trace/{action}",
        view.user_id.as_str(),
        token.id.as_str()
    );
    view! {
        button(
            class=btn_class,
            r#type="button",
            "hx-post"=url,
            "hx-target"="main",
            "hx-swap"="outerHTML",
            "aria-pressed"=pressed,
            "aria-label"=aria
        ) { (label) }
    }
}

fn token_rows(view: &AdminMemberView) -> View {
    if view.tokens.is_empty() {
        let empty = view! {
            EmptyState(message="No tokens yet — members create their own tokens.")
        };
        return view! {
            tr {
                td(class="fe-table__empty", colspan="5") { (empty) }
            }
        };
    }
    let mut rows = Vec::with_capacity(view.tokens.len());
    for token in &view.tokens {
        let row_class = if token.active { None } else { Some("fe-muted") };
        let name = token.name.clone();
        let masked = token.masked.clone();
        let status = if token.active {
            view! { StatusPill(tone=PillTone::Ok, label="active") }
        } else {
            view! { StatusPill(tone=PillTone::Dim, label="revoked") }
        };
        let trace = token_trace_cell(view, token);
        let action = token_action(view, token);
        rows.push(view! {
            tr(class=row_class) {
                td { (name) }
                td(class="fe-mono") { (masked) }
                td { (status) }
                td { (trace) }
                td(class="fe-table__actions fe-table__actions--visible") { (action) }
            }
        });
    }
    View::from(rows)
}

pub(super) fn tokens_section(view: &AdminMemberView) -> View {
    let tokens = token_rows(view);
    let active_count = view.tokens.iter().filter(|t| t.active).count();
    let tokens_meta = format!("{active_count} active · {} total", view.tokens.len());
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Tokens" }
                span(class="fe-panel__meta") { (tokens_meta) }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap") {
                    table(class="fe-table") {
                        thead {
                            tr {
                                th { "Name" }
                                th { "Prefix" }
                                th { "Status" }
                                th { "Trace" }
                                th(class="num") { "Actions" }
                            }
                        }
                        tbody { (tokens) }
                    }
                }
            }
        }
    }
}
