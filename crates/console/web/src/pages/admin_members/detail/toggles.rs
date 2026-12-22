//! Member trace, enablement, and admin toggles.

use ocp_console_usecases::AdminMemberView;
use sycamore::prelude::*;

pub(super) fn member_trace_toggle(view: &AdminMemberView) -> View {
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

pub(super) fn member_flag_toggles(view: &AdminMemberView) -> View {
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
