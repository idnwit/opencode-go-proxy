//! Member drill-down page and its section helpers.

mod policy;
mod toggles;
mod tokens;

use ocp_console_usecases::{AdminMemberView, RequestRow};
use sycamore::prelude::*;

use crate::components::RequestTable;
use policy::{policy_editor_section, sources_section, summary_section};
use toggles::{member_flag_toggles, member_trace_toggle};
use tokens::tokens_section;

pub(crate) use policy::MemberDetailState;

fn detail_header(view: &AdminMemberView) -> View {
    let display = view.display_name.clone();
    let email = view.email.clone();
    let email_view = if email.is_empty() {
        View::new()
    } else {
        view! { div(class="fe-muted") { (email) } }
    };
    let user_id = view.user_id.as_str().to_owned();
    let flag_toggles = member_flag_toggles(view);
    let trace_toggle = member_trace_toggle(view);
    view! {
        header(class="fe-pagehead") {
            div {
                div(class="fe-pagehead__crumb") {
                    a(
                        class="fe-link",
                        href="/admin/members",
                        "hx-get"="/admin/members",
                        "hx-target"="main",
                        "hx-push-url"="true"
                    ) { "← Members" }
                }
                h1(class="fe-pagehead__title") { (display) }
                (email_view)
            }
            div(class="fe-toolbar") {
                (flag_toggles)
                (trace_toggle)
                span(class="fe-panel__meta") { (user_id) }
            }
        }
    }
}

/// Renders the history panel; `None` means the history read failed, which
/// must stay distinguishable from an empty history.
fn history_section(recent: Option<&[RequestRow]>) -> View {
    let history_meta = match recent.map(<[RequestRow]>::len) {
        None => "unavailable".to_owned(),
        Some(1) => "1 request".to_owned(),
        Some(n) => format!("{n} requests"),
    };
    let empty_message = if recent.is_some() {
        "No requests this month."
    } else {
        "Request history could not be loaded. Reload to try again."
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Request history" }
                span(class="fe-panel__meta") { (history_meta) }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                RequestTable(
                    rows=recent.unwrap_or_default().to_vec(),
                    cost_heading="Cost",
                    empty_message=empty_message
                )
            }
        }
    }
}

/// Renders the member drill-down (`L4 detail` layout).
///
/// `docs/specs/console/04-usage-views.md` unified anatomy: the admin reaches
/// the same member usage sections the member sees at `/` — the usage data
/// comes from the embedded `usage_view` assembly, while the admin-specific
/// panels (quota composition, private policy editing, token lifecycle) stay
/// below it.
pub(crate) fn render_detail(
    view: &AdminMemberView,
    recent: Option<&[RequestRow]>,
    now_unix: u64,
    state: &MemberDetailState,
) -> View {
    let _ = now_unix;
    let quota_url = format!("/admin/members/{}/quota", view.user_id.as_str());
    let base_path = format!("/admin/members/{}", view.user_id.as_str());
    let header = detail_header(view);
    let summary = summary_section(view);
    let sections = crate::pages::dashboard::sections_of(&view.usage_view, &base_path);
    let pills = crate::pages::usage_sections::period_pills(&sections);
    let filters = crate::pages::usage_sections::filter_bar(&sections);
    let cards = View::from(crate::pages::usage_sections::kpi_cards(&sections));
    let traffic = crate::pages::usage_sections::traffic_panel(&sections);
    let breakdown = crate::pages::usage_sections::breakdown_panel(&sections);
    let sources = sources_section(view);
    let editor = policy_editor_section(quota_url, view, state);
    let tokens = tokens_section(view);
    let history = history_section(recent);
    let content = view! {
        (header)
        (summary)
        (pills)
        (filters)
        section(class="fe-stats", "aria-label"="Member usage summary") {
            (cards)
        }
        (traffic)
        (breakdown)
        (sources)
        (editor)
        (tokens)
        (history)
        div(id="request-drawer") {}
    };
    crate::shell::main_column(content)
}
