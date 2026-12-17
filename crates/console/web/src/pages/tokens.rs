//! The tokens page (`L3 table-page`), copying `tokens.html`.

use ocp_console_usecases::{TokenCreation, TokenRow};
use sycamore::prelude::*;

use crate::components::{EmptyState, Modal, PillTone, StatusPill, bare_marker};
use crate::fmt;
use crate::ssr;

/// Renders one token row copying the sample structure.
fn row_view(row: &TokenRow) -> View {
    let name = row.name.clone();
    let masked = row.masked.clone();
    let created = fmt::date(row.created_at_unix);
    let last_used = match row.last_used_at_unix {
        Some(unix) => {
            let date = fmt::date(unix);
            view! { td(class="mono tnum") { (date) } }
        }
        None => view! { td(class="dim italic") { "Never" } },
    };
    let class = if row.active { None } else { Some("dimmed") };
    let pill = if row.active {
        view! { StatusPill(tone=PillTone::Ok, label="active") }
    } else {
        view! { StatusPill(tone=PillTone::Dim, label="revoked") }
    };
    let action = if row.active {
        let url = format!("/tokens/{}", row.id.as_str());
        let confirm = format!("Revoke {}? New requests reject immediately.", row.name);
        let aria = format!("Revoke {} token", row.name);
        view! {
            button(
                class="btn-text",
                r#type="button",
                "hx-delete"=url,
                "hx-target"="closest tr",
                "hx-confirm"=confirm,
                "aria-label"=aria
            ) { "revoke" }
        }
    } else {
        View::new()
    };
    view! {
        tr(class=class) {
            td { (name) }
            td(class="mono") { (masked) }
            td(class="mono tnum") { (created) }
            (last_used)
            td { (pill) }
            td { (action) }
        }
    }
}

/// Renders the full `<main>` fragment for the tokens page.
pub(crate) fn render(rows: &[TokenRow]) -> View {
    let body: View = if rows.is_empty() {
        let action = view! {
            button(
                class="btn btn-primary",
                r#type="button",
                "hx-get"="/tokens/new",
                "hx-target"="#modal-root"
            ) { "Create token" }
        };
        let empty = view! {
            EmptyState(
                message="No tokens yet. Create one to start calling inference.",
                action=action
            )
        };
        view! {
            tr {
                td(colspan="6") { (empty) }
            }
        }
    } else {
        let rendered: Vec<View> = rows.iter().map(row_view).collect();
        View::from(rendered)
    };
    let content = view! {
        header(class="title-row") {
            h1 { "Tokens" }
            button(
                class="btn btn-primary",
                r#type="button",
                "hx-get"="/tokens/new",
                "hx-target"="#modal-root",
                "aria-label"="Create token"
            ) { "Create token" }
        }
        section(class="panel table-panel") {
            div(class="table-scroll") {
                table(class="data-table") {
                    thead {
                        tr {
                            th { "Name" }
                            th { "Prefix" }
                            th { "Created" }
                            th { "Last used" }
                            th { "Status" }
                            th("aria-label"="Actions") {}
                        }
                    }
                    tbody { (body) }
                }
            }
        }
        div(id="modal-root") {}
    };
    crate::shell::main_column(content)
}

/// Renders the creation modal form fragment (`/tokens/new`).
pub(crate) fn create_form() -> String {
    ssr::render(move || {
        let cancel_attrs = bare_marker("data-close-dialog");
        view! {
            Modal(title_id="token-create-title", title="Create token") {
                form("hx-post"="/tokens", "hx-target"="#modal-root") {
                    div(class="form-row") {
                        input(
                            class="inline-input",
                            name="name",
                            maxlength="64",
                            required=true,
                            placeholder="token name, e.g. laptop",
                            "aria-label"="Token name"
                        )
                    }
                    div(class="modal-actions") {
                        button(class="btn btn-ghost", r#type="button", ..cancel_attrs) { "Cancel" }
                        button(class="btn btn-primary", r#type="submit") { "Create" }
                    }
                }
            }
        }
    })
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
                p(class="modal-warning") {
                    "Copy this token now. It is shown once and cannot be recovered."
                }
                p(class="modal-help") {
                    "Authorization: Bearer ocp_… \u{a0}·\u{a0} set it as "
                    code { "OPENAI_API_KEY" }
                    " or your agent’s API key for Claude Code and Codex, with the proxy base URL."
                }
                div(class="key-reveal") {
                    code { (token_text) }
                    button(
                        class="copy-btn",
                        r#type="button",
                        "data-copy"=token_attr,
                        "aria-label"="Copy token"
                    ) { "copy" }
                }
                div(class="modal-actions") {
                    button(class="btn btn-primary", r#type="button", ..done_attrs) { "Done" }
                }
            }
        }
    })
}
