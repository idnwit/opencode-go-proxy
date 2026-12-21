//! Member drill-down page and its section helpers.

use ocp_console_usecases::{AdminMemberView, RequestRow, TokenRow};
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};
use sycamore::prelude::*;

use crate::components::{EmptyState, PillTone, RequestTable, StatCard, StatusPill};
use crate::fmt;
use crate::pages::admin_teams::{cost_cap_input, tokens_cap_input};
use crate::pages::dashboard::dimension_label;

fn dimension_entries<'a>(
    entries: impl IntoIterator<Item = (&'a Dimension, &'a QuotaBound)>,
) -> Vec<String> {
    let mut parts = Vec::new();
    for (dimension, bound) in entries {
        let amount = fmt::quota_bound(dimension, bound);
        parts.push(format!("{} {}", dimension_label(dimension), amount));
    }
    parts
}

fn policy_summary(view: &AdminMemberView) -> String {
    let parts = dimension_entries(view.quota.iter());
    if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(" · ")
    }
}

fn source_rows(view: &AdminMemberView) -> View {
    if view.sources.is_empty() {
        let empty = view! {
            EmptyState(message="No quota sources — this member is fully blocked.")
        };
        return view! {
            tr {
                td(class="fe-table__empty", colspan="3") { (empty) }
            }
        };
    }
    let mut rows = Vec::with_capacity(view.sources.len());
    for (label, policy) in &view.sources {
        let entries = dimension_entries(policy.iter());
        let summary_cell = if entries.is_empty() {
            view! { td(class="fe-mono fe-muted") { "none" } }
        } else {
            let summary = entries.join(" · ");
            view! { td(class="fe-mono") { (summary) } }
        };
        let label = label.clone();
        rows.push(view! {
            tr {
                td { strong { (label) } }
                (summary_cell)
                td(class="fe-muted") { "face-value allocation" }
            }
        });
    }
    View::from(rows)
}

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

fn member_trace_toggle(view: &AdminMemberView) -> View {
    let (action, label, pressed, aria, btn_class) = if view.trace_enabled {
        (
            "disable",
            "on",
            "true",
            format!("Disable trace for member {}", view.user_id.as_str()),
            "fe-btn fe-btn--sm",
        )
    } else {
        (
            "enable",
            "off",
            "false",
            format!("Enable trace for member {}", view.user_id.as_str()),
            "fe-btn fe-btn--ghost fe-btn--sm",
        )
    };
    let url = format!("/admin/members/{}/trace/{action}", view.user_id.as_str());
    view! {
        div(class="fe-row") {
            span(class="fe-label-text") { "Trace" }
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
}

fn member_active_toggle(view: &AdminMemberView) -> View {
    let (action, label, pressed, aria, btn_class) = if view.enabled {
        (
            "disable",
            "active",
            "true",
            format!("Deactivate member {}", view.user_id.as_str()),
            "fe-btn fe-btn--sm",
        )
    } else {
        (
            "enable",
            "inactive",
            "false",
            format!("Activate member {}", view.user_id.as_str()),
            "fe-btn fe-btn--ghost fe-btn--sm",
        )
    };
    let url = format!("/admin/members/{}/active/{action}", view.user_id.as_str());
    view! {
        div(class="fe-row") {
            span(class="fe-label-text") { "Active" }
            button(
                class=btn_class,
                r#type="button",
                "hx-post"=url,
                "hx-target"="main",
                "hx-swap"="outerHTML",
                "hx-confirm"=format!("{label} toggles console and inference access for this member."),
                "aria-pressed"=pressed,
                "aria-label"=aria
            ) { (label) }
        }
    }
}

fn member_admin_toggle(view: &AdminMemberView) -> View {
    let is_admin = view.role == ocp_kernel_accounts::Role::Admin;
    let (action, label, pressed, aria, btn_class) = if is_admin {
        (
            "revoke",
            "admin",
            "true",
            format!("Revoke admin role from {}", view.user_id.as_str()),
            "fe-btn fe-btn--sm",
        )
    } else {
        (
            "grant",
            "member",
            "false",
            format!("Grant admin role to {}", view.user_id.as_str()),
            "fe-btn fe-btn--ghost fe-btn--sm",
        )
    };
    let url = format!("/admin/members/{}/role/{action}", view.user_id.as_str());
    view! {
        div(class="fe-row") {
            span(class="fe-label-text") { "Role" }
            button(
                class=btn_class,
                r#type="button",
                "hx-post"=url,
                "hx-target"="main",
                "hx-swap"="outerHTML",
                "hx-confirm"=format!("{label} changes this member's console role."),
                "aria-pressed"=pressed,
                "aria-label"=aria
            ) { (label) }
        }
    }
}

fn member_flag_toggles(view: &AdminMemberView) -> View {
    if !view.provisioned {
        return View::new();
    }
    let active = member_active_toggle(view);
    let admin = member_admin_toggle(view);
    view! {
        div(class="fe-row") {
            (active)
            (admin)
        }
    }
}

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

fn summary_section(view: &AdminMemberView) -> View {
    let cost_primary = view.cost.limit.is_some();
    let percent = if cost_primary {
        view.cost.percent
    } else {
        view.total.percent
    };
    let percent_text = format!("{percent}%");
    let limit = if cost_primary {
        view.cost
            .limit
            .map(fmt::quota_cost)
            .unwrap_or_else(|| "unlimited".to_owned())
    } else {
        view.total
            .limit
            .map(fmt::tokens)
            .unwrap_or_else(|| "unlimited".to_owned())
    };
    let (used_value, used_sub) = if cost_primary {
        (
            fmt::quota_cost(view.cost.used),
            format!("est. cost · {} tokens", fmt::tokens(view.total.used)),
        )
    } else {
        (fmt::tokens(view.total.used), "tokens".to_owned())
    };
    let summary = policy_summary(view);
    view! {
        section(
            class="fe-stats",
            "aria-label"="Member summary"
        ) {
            StatCard(
                label="This month",
                value=used_value,
                sub=used_sub
            )
            StatCard(
                label="Effective quota now",
                value=percent_text,
                meter=percent,
                warn=percent >= 100,
                sub="private + teams"
            )
            StatCard(
                label="Limit",
                value=limit,
                sub=summary
            )
        }
    }
}

fn sources_section(view: &AdminMemberView) -> View {
    let sources = source_rows(view);
    let source_count = match view.sources.len() {
        1 => "1 source".to_owned(),
        n => format!("{n} sources"),
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Quota sources" }
                span(class="fe-panel__meta") { (source_count) }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap") {
                    table(class="fe-table") {
                        thead {
                            tr {
                                th { "Source" }
                                th { "Allocation per month" }
                                th { "Note" }
                            }
                        }
                        tbody { (sources) }
                    }
                }
            }
            div(class="fe-panel__foot") {
                "Effective limit = private + face value of every team allocation. Usage is metered in aggregate against the effective limit — allocations are never consumed per source."
            }
        }
    }
}

/// State carried into the private policy editor for inline feedback and
/// preserved submitted values after a validation error.
#[derive(Clone, Default)]
pub(crate) struct MemberDetailState {
    /// Success banner text after a saved edit.
    pub notice: Option<String>,
    /// Inline error banner text after a rejected edit.
    pub error: Option<String>,
    /// Submitted cost cap text when re-rendering an invalid form.
    pub cost_dollars: Option<String>,
    /// Submitted token cap text when re-rendering an invalid form.
    pub tokens: Option<String>,
}

fn policy_editor_section(
    quota_url: String,
    view: &AdminMemberView,
    state: &MemberDetailState,
) -> View {
    let empty_policy = QuotaPolicy::empty();
    let private = view.private_policy.as_ref().unwrap_or(&empty_policy);
    let cost_value = state
        .cost_dollars
        .clone()
        .unwrap_or_else(|| cost_cap_input(private));
    let tokens_value = state
        .tokens
        .clone()
        .unwrap_or_else(|| tokens_cap_input(private));
    let banner: View = if let Some(error) = &state.error {
        let text = error.clone();
        view! {
            div(class="fe-alert fe-alert--err", role="alert") {
                span(class="fe-alert__tag") { "ERROR" }
                div { (text) }
            }
        }
    } else if let Some(notice) = &state.notice {
        let text = notice.clone();
        view! {
            div(class="fe-alert fe-alert--ok", role="status") {
                span(class="fe-alert__tag") { "OK" }
                div { (text) }
            }
        }
    } else {
        View::new()
    };
    let policy_meta = match view.private_policy.as_ref() {
        Some(policy) => super::compact_policy(policy),
        None => "unset".to_owned(),
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Edit private policy" }
                span(class="fe-panel__meta") { (policy_meta) }
            }
            div(class="fe-panel__body fe-stack") {
                (banner)
                form("hx-post"=quota_url, "hx-target"="main", "hx-swap"="outerHTML") {
                    div(class="fe-form-row") {
                        div(class="fe-form-row__label") {
                            label("for"="cost-total") {
                                "Monthly cost cap"
                            }
                            div(class="fe-help", id="cost-total-help") {
                                "Preferred primary quota: weights input, output, and cached tokens by price."
                            }
                        }
                        div(class="fe-form-row__control") {
                            div(class="fe-input-group") {
                                span(class="fe-addon") { "$" }
                                input(
                                    class="fe-input fe-input--mono",
                                    id="cost-total",
                                    name="cost_total_dollars",
                                    inputmode="decimal",
                                    value=cost_value,
                                    placeholder="e.g. 50 — blank leaves the cost dimension unset",
                                    "aria-describedby"="cost-total-help"
                                )
                            }
                        }
                    }
                    div(class="fe-form-row") {
                        div(class="fe-form-row__label") {
                            label("for"="tokens-total") {
                                "Monthly token cap (optional)"
                            }
                            div(class="fe-help", id="tokens-total-help") {
                                "Hard ceiling on total tokens. Leave both blank to remove the private policy."
                            }
                        }
                        div(class="fe-form-row__control") {
                            div(class="fe-input-group") {
                                input(
                                    class="fe-input fe-input--mono",
                                    id="tokens-total",
                                    name="tokens_total",
                                    inputmode="numeric",
                                    value=tokens_value,
                                    placeholder="e.g. 2000000 — blank leaves the token dimension unset",
                                    "aria-describedby"="tokens-total-help"
                                )
                                span(class="fe-addon fe-addon--suffix") { "tokens" }
                            }
                        }
                    }
                    div(class="fe-form-row") {
                        div(class="fe-form-row__label") {
                            span(class="fe-help") {
                                "Applies at the next request — enforcement recomputes from sources."
                            }
                        }
                        div(class="fe-form-row__control") {
                            div(class="fe-row") {
                                button(
                                    class="fe-btn fe-btn--primary",
                                    r#type="submit",
                                    "hx-disabled-elt"="this"
                                ) { "Save private policy" }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn tokens_section(view: &AdminMemberView) -> View {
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

fn history_section(recent: &[RequestRow]) -> View {
    let history_meta = match recent.len() {
        1 => "1 request".to_owned(),
        n => format!("{n} requests"),
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Request history" }
                span(class="fe-panel__meta") { (history_meta) }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                RequestTable(
                    rows=recent.to_vec(),
                    cost_heading="Cost",
                    empty_message="No requests this month."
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
    recent: &[RequestRow],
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
