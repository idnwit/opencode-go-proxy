//! The tokens page (`L3 table-page`), copying `tokens.html`.

use ocp_console_usecases::{TokenCreation, TokenRow};
use sycamore::prelude::*;

use crate::components::{EmptyState, Modal, PillTone, StatusPill, bare_marker};
use crate::fmt;
use crate::ssr;

/// Renders the last-used cell: the date, or `Never` when unused.
fn last_used_cell(row: &TokenRow) -> View {
    match row.last_used_at_unix {
        Some(unix) => {
            let date = fmt::date(unix);
            view! { td(class="fe-mono") { (date) } }
        }
        None => view! { td(class="missing") { "Never" } },
    }
}

/// Renders the trace toggle button for active tokens, or an em dash.
fn trace_cell_view(row: &TokenRow) -> View {
    if !row.active {
        return view! { span(class="fe-mono fe-muted") { "—" } };
    }
    let id = row.id.as_str().to_owned();
    let token_name = row.name.clone();
    let (action, label, pressed, aria, btn_class) = if row.trace_enabled {
        (
            "disable",
            "on",
            "true",
            format!("Disable trace for token {token_name}"),
            "fe-btn fe-btn--sm",
        )
    } else {
        (
            "enable",
            "off",
            "false",
            format!("Enable trace for token {token_name}"),
            "fe-btn fe-btn--ghost fe-btn--sm",
        )
    };
    let trace_url = format!("/tokens/{id}/trace/{action}");
    view! {
        button(
            class=btn_class,
            r#type="button",
            "hx-post"=trace_url,
            "hx-target"="#tokens-panel",
            "hx-swap"="outerHTML",
            "aria-pressed"=pressed,
            "aria-label"=aria
        ) { (label) }
    }
}

/// Renders the regenerate/revoke button group for active tokens.
fn action_cell_view(row: &TokenRow) -> View {
    if !row.active {
        return View::new();
    }
    let url = format!("/tokens/{}", row.id.as_str());
    let confirm = format!("Revoke {}? New requests reject immediately.", row.name);
    let aria = format!("Revoke {} token", row.name);
    let regen_url = format!("/tokens/{}/regenerate", row.id.as_str());
    let regen_confirm = "Regenerate this token? The current token stops working immediately.";
    let regen_aria = format!("Regenerate {} token", row.name);
    view! {
        div(class="fe-btn-group") {
            button(
                class="fe-btn fe-btn--ghost fe-btn--sm",
                r#type="button",
                "hx-post"=regen_url,
                "hx-target"="#modal-root",
                "hx-swap"="innerHTML",
                "hx-confirm"=regen_confirm,
                "aria-label"=regen_aria
            ) { "Regenerate" }
            button(
                class="fe-btn fe-btn--ghost fe-btn--sm",
                r#type="button",
                "hx-delete"=url,
                "hx-target"="closest tr",
                "hx-swap"="outerHTML",
                "hx-confirm"=confirm,
                "aria-label"=aria
            ) { "Revoke" }
        }
    }
}

/// Renders one token row copying the sample structure.
fn row_view(row: &TokenRow) -> View {
    let name = row.name.clone();
    let masked = row.masked.clone();
    let created = fmt::date(row.created_at_unix);
    let last_used = last_used_cell(row);
    let class = if row.active { None } else { Some("fe-muted") };
    let pill = if row.active {
        view! { StatusPill(tone=PillTone::Ok, label="active") }
    } else {
        view! { StatusPill(tone=PillTone::Dim, label="revoked") }
    };
    let trace_cell = trace_cell_view(row);
    let action = action_cell_view(row);
    let detail = format!("/tokens/{}", row.id.as_str());
    let detail_hx = detail.clone();
    let detail_aria = format!("Usage detail for {name}");
    view! {
        tr(class=class) {
            td {
                a(
                    class="fe-link",
                    href=detail,
                    "hx-get"=detail_hx,
                    "hx-target"="main",
                    "hx-push-url"="true",
                    "aria-label"=detail_aria
                ) { (name) }
            }
            td(class="id") { (masked) }
            td(class="fe-mono") { (created) }
            (last_used)
            td { (pill) }
            td { (trace_cell) }
            td(class="fe-table__actions fe-table__actions--visible") { (action) }
        }
    }
}

/// Renders one updated token row for the revoke mutation response.
pub(crate) fn row_html(row: &TokenRow) -> String {
    let row = row.clone();
    ssr::render(move || row_view(&row))
}

fn panel_inner(rows: &[TokenRow]) -> View {
    let total = rows.len();
    let active_count = rows.iter().filter(|row| row.active).count();
    let meta = if total == 0 {
        "0 tokens".to_owned()
    } else {
        format!("{active_count} active · {total} total")
    };
    let body: View = if rows.is_empty() {
        let action = view! {
            button(
                class="fe-btn fe-btn--primary",
                r#type="button",
                "hx-get"="/tokens/new",
                "hx-target"="#modal-root",
                "aria-label"="Create token"
            ) { "+ Create token" }
        };
        let empty = view! {
            EmptyState(
                message="No tokens yet. Create one to start calling inference.",
                action=action
            )
        };
        view! {
            tr {
                td(class="fe-table__empty", colspan="7") { (empty) }
            }
        }
    } else {
        let rendered: Vec<View> = rows.iter().map(row_view).collect();
        View::from(rendered)
    };
    view! {
        div(class="fe-panel__head") {
            h2(class="fe-panel__title") { "API tokens" }
            span(class="fe-panel__meta") { (meta) }
        }
        div(class="fe-panel__body fe-panel__body--flush") {
            div(class="fe-table-wrap", style="border:0;border-radius:0 0 var(--radius-lg) var(--radius-lg)") {
                table(class="fe-table") {
                    thead {
                        tr {
                            th { "Name" }
                            th { "Prefix" }
                            th { "Created" }
                            th { "Last used" }
                            th { "Status" }
                            th { "Trace" }
                            th(class="fe-table__actions", "aria-label"="Actions") {}
                        }
                    }
                    tbody { (body) }
                }
            }
        }
    }
}

/// Renders the full `<main>` fragment for the tokens page.
pub(crate) fn render(rows: &[TokenRow]) -> View {
    let inner = panel_inner(rows);
    let content = view! {
        header(class="fe-pagehead") {
            h1(class="fe-pagehead__title") { "Tokens" }
            button(
                class="fe-btn fe-btn--primary",
                r#type="button",
                "hx-get"="/tokens/new",
                "hx-target"="#modal-root",
                "aria-label"="Create token"
            ) { "+ Create token" }
        }
        section(class="fe-panel", id="tokens-panel") { (inner) }
        div(id="modal-root") {}
    };
    crate::shell::main_column(content)
}

/// Renders the `#tokens-panel` fragment for trace-toggle mutation responses.
pub(crate) fn panel_html(rows: &[TokenRow]) -> String {
    let rows = rows.to_vec();
    ssr::render(move || {
        let inner = panel_inner(&rows);
        view! {
            section(class="fe-panel", id="tokens-panel") { (inner) }
        }
    })
}

/// Renders an out-of-band refreshed token table for creation responses so
/// the list updates behind the one-time reveal modal without a reload.
fn oob_panel(rows: &[TokenRow]) -> String {
    let rows = rows.to_vec();
    ssr::render(move || {
        let inner = panel_inner(&rows);
        view! {
            section(
                class="fe-panel",
                id="tokens-panel",
                "hx-swap-oob"="outerHTML"
            ) {
                (inner)
            }
        }
    })
}

/// Renders the creation modal form fragment (`/tokens/new`).
pub(crate) fn create_form() -> String {
    create_form_with_error(None, "")
}

/// Renders the creation modal with an inline validation error and preserved
/// submitted name; htmx swaps it into `#modal-root` with a `200` status.
pub(crate) fn create_form_with_error(error: Option<&str>, submitted: &str) -> String {
    let error = error.map(str::to_owned);
    let submitted = submitted.to_owned();
    ssr::render(move || {
        let cancel_attrs = bare_marker("data-close-dialog");
        let focus_attrs = bare_marker("autofocus");
        let invalid = error.as_ref().map(|_| "true");
        let described_by = if error.is_some() {
            "token-name-err"
        } else {
            "token-name-help"
        };
        let hint_view: View = match error {
            Some(message) => view! {
                p(class="fe-help fe-help--err", id="token-name-err", role="alert", style="margin:0") { (message) }
            },
            None => view! {
                p(class="fe-help", id="token-name-help", style="margin:0") {
                    "A recognizable label for this token (up to 64 characters)."
                }
            },
        };
        view! {
            Modal(title_id="token-create-title", title="Create token") {
                form(
                    class="fe-stack",
                    "hx-post"="/tokens",
                    "hx-target"="#modal-root",
                    "hx-swap"="innerHTML"
                ) {
                    div(class="fe-field") {
                        label(class="fe-field-label", "for"="token-name") { "Token name" }
                        input(
                            class="fe-input",
                            id="token-name",
                            name="name",
                            maxlength="64",
                            required=true,
                            ..focus_attrs,
                            value=submitted,
                            placeholder="e.g. laptop, ci-bot, cursor",
                            "aria-invalid"=invalid,
                            "aria-describedby"=described_by
                        )
                        (hint_view)
                    }
                    div(class="fe-dialog__foot") {
                        button(class="fe-btn fe-btn--ghost", r#type="button", ..cancel_attrs) { "Cancel" }
                        button(class="fe-btn fe-btn--primary", r#type="submit") { "Create token" }
                    }
                }
            }
        }
    })
}

/// Builds the create-token response: the one-time reveal modal plus an
/// out-of-band refreshed token table.
pub(crate) fn creation_response(creation: &TokenCreation, rows: &[TokenRow]) -> String {
    format!("{}{}", reveal(creation), oob_panel(rows))
}

/// Renders the one-time reveal modal.
///
/// `docs/specs/console/03-member-tokens.md` lifecycle rule 1: plaintext
/// appears exactly once, here, with a copy action and the warning. This is
/// the single template in the system that may receive plaintext.
pub(crate) fn reveal(creation: &TokenCreation) -> String {
    let plaintext = creation.plaintext().expose().to_owned();
    ssr::render(move || {
        let token_text = plaintext.clone();
        let token_attr = plaintext;
        let done_attrs = bare_marker("data-close-dialog");
        view! {
            Modal(title_id="token-created-title", title="Token created") {
                div(class="fe-alert fe-alert--warn") {
                    span(class="fe-alert__tag") { "ONCE" }
                    div {
                        div(class="fe-alert__title") { "Copy your token now" }
                        div(class="fe-alert__body") { "It is shown once and cannot be recovered." }
                    }
                }
                p(class="fe-help", style="margin:0") {
                    "Send as "
                    code(class="fe-inline-code") { "Authorization: Bearer <token>" }
                    " or set "
                    code(class="fe-inline-code") { "OPENAI_API_KEY" }
                    " in Claude Code or Codex with the proxy base URL."
                }
                div(class="fe-codeblock") {
                    pre(class="fe-code", style="padding-right:64px") { code { (token_text) } }
                    button(
                        class="fe-copy fe-codeblock__copy",
                        r#type="button",
                        "data-copy"=token_attr,
                        "aria-label"="Copy token"
                    ) { "Copy" }
                }
                div(class="fe-dialog__foot") {
                    button(class="fe-btn fe-btn--primary", r#type="button", ..done_attrs) { "Done" }
                }
            }
        }
    })
}
