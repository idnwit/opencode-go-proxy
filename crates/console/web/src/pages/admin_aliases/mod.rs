//! Admin model-alias pages, following `docs/specs/console/08-model-aliases.md`
//! and the `.generated/model-alias` UX mock: create the id first, then edit
//! targets on the detail page.
//!
//! Every alias id crosses a URL path segment percent-encoded as one segment,
//! so ids containing `?`, `#`, `%`, or quotes can never change the route shape.

mod create;
mod detail;
mod list;
mod target_form;
mod targets;

pub(crate) use create::create_form;
pub(crate) use detail::render_detail;
pub(crate) use list::render_list;
pub(crate) use target_form::target_fields_html;

/// Inline state carried by a re-rendered detail page after one mutation.
#[derive(Default)]
pub(crate) struct AliasDetailState {
    /// Page-level error.
    pub error: Option<String>,
    /// Provider selected in the add-target form.
    pub provider: Option<String>,
    /// Weight input value preserved on error.
    pub weight: String,
    /// Add-target error.
    pub target_error: Option<String>,
}

/// Renders an optional sticky count: missing runtime data is `—`, never zero.
pub(crate) fn pinned_text(pinned: Option<usize>) -> String {
    pinned.map_or_else(|| "—".to_owned(), |value| value.to_string())
}
