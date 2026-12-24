//! Building blocks shared by the integration guide sections.

use sycamore::prelude::*;

/// One titled guide panel.
pub(super) fn panel(title: &'static str, body: View) -> View {
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { (title) }
            }
            div(class="fe-panel__body fe-stack") { (body) }
        }
    }
}

/// One copyable block, captioned with where it belongs.
pub(super) fn code_block(place: &'static str, code: String) -> View {
    view! {
        div {
            p(class="fe-help", style="margin:0 0 4px") { (place) }
            div(class="fe-codeblock") {
                pre(class="fe-code") { code { (code) } }
            }
        }
    }
}

/// A two-column reference table; the first column renders as code.
pub(super) fn reference_table(
    heads: [&'static str; 2],
    rows: &[(&'static str, &'static str)],
) -> View {
    let [first, second] = heads;
    let rows: Vec<View> = rows
        .iter()
        .map(|&(name, meaning)| {
            view! {
                tr {
                    td(class="id") { (name) }
                    td(style="white-space:normal") { (meaning) }
                }
            }
        })
        .collect();
    let rows = View::from(rows);
    view! {
        div(class="fe-table-wrap") {
            table(class="fe-table") {
                thead {
                    tr {
                        th { (first) }
                        th { (second) }
                    }
                }
                tbody { (rows) }
            }
        }
    }
}
