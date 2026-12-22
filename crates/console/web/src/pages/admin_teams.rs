//! Admin teams list and team detail pages, copying `admin-teams.html` and
//! `admin-team-detail.html`.

mod detail;
mod list;
mod members;
mod quota_format;

pub(crate) use detail::{TeamDetailState, render_detail};
pub(crate) use list::{create_form, create_form_with_error, render_list};
pub(crate) use members::{member_error_note, members_panel_html};
pub(crate) use quota_format::{cost_cap_input, tokens_cap_input};
