//! The `L1 app-shell` layout: sidebar, navigation, document shell, and the
//! global script.
//!
//! Markup copies `.generated/console-design/index.html`; sample data is
//! replaced by real values. htmx loads from the CDN once in the shell.

use sycamore::prelude::*;

/// The vanilla-JS interaction budget implementation (under 50 lines), copied
/// verbatim from the design samples: clipboard copy, dialog close, drawer close.
///
/// This is trusted static script text; it is the only raw inner HTML injected
/// into a template, because script content must not be HTML-escaped.
pub(crate) const GLOBAL_SCRIPT: &str = r#"
document.addEventListener('DOMContentLoaded', () => promoteModals());
document.addEventListener('htmx:afterSwap', () => promoteModals());
function promoteModals() {
  document.querySelectorAll('dialog.fe-dialog[open]:not([data-shown]), dialog.fe-drawer[open]:not([data-shown])').forEach((dialog) => {
    if (dialog.classList.contains('static-demo')) return;
    dialog.removeAttribute('open');
    try { dialog.showModal(); } catch (_) { dialog.setAttribute('open', ''); }
    dialog.setAttribute('data-shown', '1');
    const field = dialog.querySelector('input:not([type=hidden]), select, textarea, button');
    if (field) field.focus();
  });
}
document.addEventListener('click', async (event) => {
  const copyButton = event.target.closest('[data-copy]');
  if (copyButton) {
    const text = copyButton.getAttribute('data-copy');
    try { await navigator.clipboard.writeText(text); } catch (_) {
      const input = document.createElement('textarea');
      input.value = text; document.body.appendChild(input); input.select();
      document.execCommand('copy'); input.remove();
    }
    copyButton.setAttribute('data-state', 'copied');
    const old = copyButton.textContent;
    copyButton.textContent = 'copied';
    setTimeout(() => { copyButton.removeAttribute('data-state'); copyButton.textContent = old; }, 1200);
  }
  const openDialog = event.target.closest('[data-open-dialog]');
  if (openDialog) {
    const dialog = document.getElementById(openDialog.getAttribute('data-open-dialog'));
    if (dialog && !dialog.open) dialog.showModal();
  }
  const dialogClose = event.target.closest('[data-close-dialog], [data-close-drawer]');
  if (dialogClose) {
    const dialog = dialogClose.closest('dialog');
    if (dialog) dialog.close();
    else dialogClose.closest('.fe-drawer')?.remove();
  }
  if (event.target.matches('dialog')) event.target.close();
});
document.addEventListener('keydown', (event) => {
  if (event.key !== 'Escape') return;
  document.querySelector('dialog[open]')?.close();
});
"#;

/// Navigation target identifiers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Nav {
    Dashboard,
    Tokens,
    Requests,
    AdminUsage,
    AdminMembers,
    AdminTeams,
    AdminPool,
}

#[component(inline_props)]
fn NavItem(active: bool, href: &'static str, label: &'static str) -> View {
    if active {
        view! { a(class="fe-nav__item", href=href, "aria-current"="page") { (label) } }
    } else {
        view! { a(class="fe-nav__item", href=href) { (label) } }
    }
}

/// Props for [`Sidebar`].
#[derive(Props)]
pub(crate) struct SidebarProps {
    active: Nav,
    email: String,
    admin: bool,
}

/// Sidebar navigation (`sidebar nav` catalog component).
#[component]
pub(crate) fn Sidebar(props: SidebarProps) -> View {
    let active = props.active;
    let email = props.email;
    let admin = props.admin;
    let admin_section = if admin {
        view! {
            div(class="fe-nav__group") {
                div(class="fe-nav__section fe-nav__section--admin") { "Admin" }
                NavItem(active=active == Nav::AdminUsage, href="/admin/usage", label="Usage")
                NavItem(active=active == Nav::AdminMembers, href="/admin/members", label="Members")
                NavItem(active=active == Nav::AdminTeams, href="/admin/teams", label="Teams")
                NavItem(active=active == Nav::AdminPool, href="/admin/pool", label="Pool")
            }
        }
    } else {
        View::new()
    };
    view! {
        aside(class="fe-nav", "aria-label"="Console navigation") {
            div(class="fe-nav__brand") { "opencode-go-proxy" }
            nav(class="fe-nav__group") {
                div(class="fe-nav__section") { "Personal" }
                NavItem(active=active == Nav::Dashboard, href="/", label="Dashboard")
                NavItem(active=active == Nav::Tokens, href="/tokens", label="Tokens")
                NavItem(active=active == Nav::Requests, href="/requests", label="Requests")
            }
            (admin_section)
            div(class="fe-nav__foot") {
                div(class="fe-muted fe-mono") { (email) }
                form(method="post", action="/logout") {
                    button(class="fe-btn fe-btn--ghost fe-btn--sm", r#type="submit") { "Sign out" }
                }
            }
        }
    }
}

/// Props for [`DocumentShell`].
#[derive(Props)]
pub(crate) struct DocumentShellProps {
    title: String,
    active: Nav,
    email: String,
    admin: bool,
    children: Children,
}

/// Full document shell (`document shell` catalog component).
#[component]
pub(crate) fn DocumentShell(props: DocumentShellProps) -> View {
    let title = props.title;
    let active = props.active;
    let email = props.email;
    let admin = props.admin;
    let main = props.children.call();
    let page_title = format!("{title} · opencode-go-proxy");
    view! {
        html(lang="en") {
            head {
                meta(charset="utf-8")
                meta(name="viewport", content="width=device-width, initial-scale=1")
                meta(name="color-scheme", content="dark")
                title { (page_title) }
                link(rel="preconnect", href="https://fonts.googleapis.com")
                link(rel="preconnect", href="https://fonts.gstatic.com", crossorigin="anonymous")
                link(rel="stylesheet", href="https://fonts.googleapis.com/css2?family=IBM+Plex+Mono:wght@400;500;600&family=IBM+Plex+Sans:wght@400;500;600&display=swap")
                link(rel="stylesheet", href="/static/tokens.css")
                link(rel="stylesheet", href="/static/components.css")
                script(src="https://unpkg.com/htmx.org@2.0.4", integrity="sha384-HGfztofotfshcF7+8n44JQL2oJmowVChPTg48S+jvZoztPfvwD79OC/LTtG6dMp+", crossorigin="anonymous")
            }
            body(class="fe-root") {
                div(class="fe-app") {
                    Sidebar(active=active, email=email, admin=admin)
                    (main)
                }
                script(dangerously_set_inner_html=GLOBAL_SCRIPT)
            }
        }
    }
}

/// Wraps one `<main class="content">` fragment in the full document shell.
pub(crate) fn document_shell(
    title: &str,
    active: Nav,
    email: &str,
    admin: bool,
    main: View,
) -> View {
    let title = title.to_owned();
    let email = email.to_owned();
    view! {
        DocumentShell(title=title, active=active, email=email, admin=admin) {
            (main)
        }
    }
}

/// Props for [`MainColumn`].
#[derive(Props)]
pub(crate) struct MainColumnProps {
    children: Children,
}

/// `<main class="content">` column (`main column` catalog component).
#[component]
pub(crate) fn MainColumn(props: MainColumnProps) -> View {
    let content = props.children.call();
    view! {
        main(class="fe-main") {
            (content)
        }
    }
}

/// Wraps page content in [`MainColumn`].
pub(crate) fn main_column(content: View) -> View {
    view! {
        MainColumn {
            (content)
        }
    }
}

/// Props for [`SignInSplash`].
#[derive(Props)]
struct SignInSplashProps {
    sign_in_url: String,
    action_label: &'static str,
    dev_auth: bool,
}

/// The `L6 auth` splash: centered sign-in link, no sidebar.
#[component]
fn SignInSplash(props: SignInSplashProps) -> View {
    let sign_in_url = props.sign_in_url;
    let action_label = props.action_label;
    let dev_auth = props.dev_auth;
    let note = if dev_auth {
        "Dev auth is enabled — every request signs in as the configured dev member."
    } else {
        "Sign in with your organization account to use the console."
    };
    view! {
        html(lang="en") {
            head {
                meta(charset="utf-8")
                meta(name="viewport", content="width=device-width, initial-scale=1")
                meta(name="color-scheme", content="dark")
                title { "Sign in · opencode-go-proxy" }
                link(rel="stylesheet", href="/static/tokens.css")
                link(rel="stylesheet", href="/static/components.css")
            }
            body(class="fe-root") {
                div(class="fe-auth") {
                    div(class="fe-auth__card") {
                        div(class="fe-auth__brand") {
                            span(class="fe-mark") {}
                            "opencode-go-proxy"
                        }
                        p(class="fe-muted") { (note) }
                        a(class="fe-btn fe-btn--primary", href=sign_in_url) { (action_label) }
                    }
                }
            }
        }
    }
}

/// Renders the L6 sign-in document.
pub(crate) fn sign_in_page(sign_in_url: &str, dev_auth: bool) -> String {
    let sign_in_url = if dev_auth {
        "/".to_owned()
    } else {
        sign_in_url.to_owned()
    };
    let action_label = if dev_auth { "Open console" } else { "Sign in" };
    crate::ssr::render_document(move || {
        view! {
            SignInSplash(sign_in_url=sign_in_url, action_label=action_label, dev_auth=dev_auth)
        }
    })
}
