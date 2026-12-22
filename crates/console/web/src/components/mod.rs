//! Typed design-system components shared by console pages.
//!
//! Names and markup contracts follow `docs/design/DESIGN.md`.
//! Every template is a sycamore `view!` macro rendered through
//! [`crate::ssr::render`]; no component injects dynamic data as raw HTML.

mod chart;
mod data;
mod modal;
mod primitives;
mod requests;
mod trace_chat;

pub(crate) use chart::{ChartKind, ChartSpec, UPlotChart, uplot_palette};
pub(crate) use data::{MeterTone, MiniMeter, RankList};
pub(crate) use modal::Modal;
pub(crate) use primitives::{EmptyState, PeriodPills, PillTone, StatCard, StatusPill};
pub(crate) use requests::{RequestRowView, RequestStatusPill, RequestTable};
pub(crate) use trace_chat::trace_chat_view;

use sycamore::prelude::*;
use sycamore::web::{BoolAttribute, SetAttribute};

/// Builds an attribute bag containing one bare boolean attribute.
///
/// The design-system markup uses valueless markers such as
/// `data-close-dialog`; `view!` hyphenated props always emit `name="value"`,
/// so these are spread onto the element as boolean attributes instead.
pub(crate) fn bare_marker(name: &'static str) -> Attributes {
    let mut attrs = Attributes::new();
    attrs.set_attribute(name, BoolAttribute::from(true));
    attrs
}
