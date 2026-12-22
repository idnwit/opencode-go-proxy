//! The `L1 app-shell` layout: sidebar, navigation, document shell, and the
//! global script.
//!
//! Markup copies `docs/design/index.html`; sample data is
//! replaced by real values. htmx loads from the CDN once in the shell.

use sycamore::prelude::*;

/// htmx runtime configuration. The history cache would write page HTML, which
/// can hold one-time token plaintext and traced prompts, to `localStorage`;
/// back navigation reloads from the server instead.
const HTMX_CONFIG: &str = r#"{"historyCacheSize":0,"refreshOnHistoryMiss":true}"#;

/// The vanilla-JS interaction budget implementation (under 50 lines), copied
/// verbatim from the design samples: clipboard copy, dialog close, drawer close.
///
/// This is trusted static script text; it is the only raw inner HTML injected
/// into a template, because script content must not be HTML-escaped.
pub(crate) const GLOBAL_SCRIPT: &str = r#"
try { localStorage.removeItem('htmx-history-cache'); } catch (_) {}
document.addEventListener('DOMContentLoaded', () => { promoteModals(); initFeCharts(); });
document.addEventListener('htmx:afterSwap', () => { promoteModals(); initFeCharts(); });
if (document.readyState !== 'loading') { promoteModals(); initFeCharts(); }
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
  const modeBtn = event.target.closest('[data-trace-mode-btn]');
  if (modeBtn) {
    const dialog = modeBtn.closest('dialog[data-trace-mode]');
    if (dialog) {
      dialog.setAttribute('data-trace-mode', modeBtn.getAttribute('data-trace-mode-btn'));
      dialog.querySelectorAll('[data-trace-mode-btn]').forEach((btn) => {
        btn.setAttribute('aria-pressed', btn.getAttribute('data-trace-mode-btn') === dialog.getAttribute('data-trace-mode') ? 'true' : 'false');
      });
    }
  }
  if (event.target.matches('dialog')) event.target.close();
});
document.addEventListener('keydown', (event) => {
  if (event.key !== 'Escape') return;
  document.querySelector('dialog[open]')?.close();
});
function initFeCharts() {
  if (!window.uPlot) return;
  const palette = ['#3987e5', '#199e70', '#9085e9', '#d55181', '#ee8a45'];
  document.querySelectorAll('.fe-uplot[data-fe-chart]').forEach((el) => {
    if (el.dataset.feMounted) return;
    const mount = el.querySelector('.fe-uplot__mount');
    if (!mount) return;
    let spec;
    try { spec = JSON.parse(el.dataset.feChart); } catch (_) { return; }
    if (!spec || !Array.isArray(spec.timestamps) || spec.timestamps.length === 0) return;
    if (!Array.isArray(spec.series) || spec.series.length === 0) return;
    const labels = Array.isArray(spec.labels) ? spec.labels : [];
    const colors = Array.isArray(spec.colors) ? spec.colors : [];
    const isStacked = spec.kind === 'stacked-bars';
    const isBars = spec.kind === 'bars' || isStacked;
    const barPaths = isBars && uPlot.paths && uPlot.paths.bars ? uPlot.paths.bars({ size: [0.6, 100] }) : undefined;
    let yArrays = spec.series;
    let yIndices = spec.series.map((_, i) => i);
    if (isStacked && spec.series.length > 1) {
      const len = spec.timestamps.length;
      const acc = new Array(len).fill(0);
      const cum = spec.series.map((arr) => {
        const out = new Array(len);
        for (let i = 0; i < len; i += 1) {
          const v = arr && arr[i] != null ? Number(arr[i]) : 0;
          acc[i] += Number.isFinite(v) ? v : 0;
          out[i] = acc[i];
        }
        return out;
      });
      yArrays = cum.reverse();
      yIndices = yIndices.reverse();
    }
    const data = [spec.timestamps, ...yArrays];
    const series = [{}];
    yIndices.forEach((origIdx) => {
      const color = colors[origIdx] || palette[origIdx % palette.length];
      const origArr = spec.series[origIdx] || [];
      const cfg = {
        label: labels[origIdx] || ('Series ' + (origIdx + 1)),
        stroke: color,
        width: isStacked ? 0 : (isBars ? 1 : 2),
        points: { show: false },
      };
      if (isBars) {
        cfg.fill = isStacked ? color : (color.startsWith('#') && color.length === 7 ? color + '66' : color);
        if (barPaths) cfg.paths = barPaths;
      }
      if (isStacked) {
        cfg.value = (_, __, ___, idx) => (idx == null || origArr[idx] == null ? '--' : origArr[idx]);
      }
      series.push(cfg);
    });
    const width = Math.max(Math.floor(mount.clientWidth || el.clientWidth || 600), 200);
    const opts = {
      width,
      height: 180,
      series,
      scales: isBars
        ? { x: { time: true }, y: { range: (_, __, max) => [0, max > 0 ? max : 1] } }
        : { x: { time: true }, y: { auto: true } },
      axes: [
        { stroke: '#858c97', grid: { stroke: 'rgba(255,255,255,0.06)', width: 1 }, ticks: { stroke: 'rgba(255,255,255,0.06)' } },
        { stroke: '#858c97', grid: { stroke: 'rgba(255,255,255,0.06)', width: 1 }, ticks: { stroke: 'rgba(255,255,255,0.06)' } },
      ],
    };
    const syncKey = spec.sync || el.dataset.feSync;
    if (syncKey) opts.cursor = { sync: { key: syncKey } };
    try {
      const plot = new uPlot(opts, data, mount);
      el.classList.add('is-mounted');
      el.dataset.feMounted = '1';
      if (typeof ResizeObserver !== 'undefined') {
        const ro = new ResizeObserver((entries) => {
          const w = Math.floor(entries[0].contentRect.width);
          if (w > 0) plot.setSize({ width: w, height: 180 });
        });
        ro.observe(mount);
      }
    } catch (_) {}
  });
}
"#;

/// Navigation target identifiers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Nav {
    Dashboard,
    Tokens,
    Requests,
    HowToUse,
    AdminUsage,
    AdminMembers,
    AdminTeams,
    AdminPool,
    AdminAliases,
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
                NavItem(active=active == Nav::AdminAliases, href="/admin/aliases", label="Aliases")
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
                NavItem(active=active == Nav::HowToUse, href="/how-to-use", label="How to use")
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
                meta(name="htmx-config", content=HTMX_CONFIG)
                title { (page_title) }
                link(rel="preconnect", href="https://fonts.googleapis.com")
                link(rel="preconnect", href="https://fonts.gstatic.com", crossorigin="anonymous")
                link(rel="stylesheet", href="https://fonts.googleapis.com/css2?family=IBM+Plex+Mono:wght@400;500;600&family=IBM+Plex+Sans:wght@400;500;600&display=swap")
                link(rel="stylesheet", href="/static/tokens.css")
                link(rel="stylesheet", href="/static/components.css")
                link(rel="stylesheet", href="/static/uplot.min.css")
                script(src="/static/htmx.min.js", defer=true)
                script(src="/static/uplot.min.js", defer=true)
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
