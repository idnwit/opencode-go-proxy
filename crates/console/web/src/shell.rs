//! The `L1 app-shell` layout: sidebar, navigation, and the global script.
//!
//! Markup copies `.generated/console-design/index.html` verbatim; sample data
//! is replaced by real values. htmx loads from the CDN once in the shell.

use crate::escape::esc;

/// The vanilla-JS interaction budget implementation (under 50 lines), copied
/// verbatim from the design samples: clipboard copy, dialog close, drawer close.
pub(crate) const GLOBAL_SCRIPT: &str = r#"<script>
document.addEventListener('click', async (event) => {
  const copyButton = event.target.closest('[data-copy]');
  if (copyButton) {
    const text = copyButton.getAttribute('data-copy');
    try { await navigator.clipboard.writeText(text); } catch (_) {
      const input = document.createElement('textarea');
      input.value = text; document.body.appendChild(input); input.select();
      document.execCommand('copy'); input.remove();
    }
    copyButton.classList.add('copied');
    const old = copyButton.textContent;
    copyButton.textContent = 'copied';
    setTimeout(() => { copyButton.classList.remove('copied'); copyButton.textContent = old; }, 1200);
  }
  const dialogClose = event.target.closest('[data-close-dialog]');
  if (dialogClose) dialogClose.closest('dialog').close();
  if (event.target.matches('dialog')) event.target.close();
  if (event.target.closest('[data-close-drawer]') || event.target.classList.contains('drawer-backdrop')) {
    document.querySelector('.detail-drawer')?.remove();
    document.querySelector('.drawer-backdrop')?.remove();
  }
});
document.addEventListener('keydown', (event) => {
  if (event.key !== 'Escape') return;
  document.querySelector('dialog[open]')?.close();
  document.querySelector('.detail-drawer')?.remove();
  document.querySelector('.drawer-backdrop')?.remove();
});
</script>"#;

/// Navigation target identifiers.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Nav {
    Dashboard,
    Tokens,
    Requests,
    AdminUsage,
    AdminMembers,
    AdminTeams,
    AdminPool,
}

fn nav_item(active: Nav, item: Nav, href: &str, label: &str) -> String {
    let class = if active == item {
        "nav-item active"
    } else {
        "nav-item"
    };
    format!(r#"<a class="{class}" href="{href}">{label}</a>"#)
}

/// Renders the sidebar with the active item and the signed-in email.
pub(crate) fn sidebar(active: Nav, email: &str, admin: bool) -> String {
    let admin_section = if admin {
        format!(
            r#"<div class="nav-section">
      <div class="nav-label">Admin</div>
      {}
      {}
      {}
      {}
    </div>"#,
            nav_item(active, Nav::AdminUsage, "/admin/usage", "Usage"),
            nav_item(active, Nav::AdminMembers, "/admin/members", "Members"),
            nav_item(active, Nav::AdminTeams, "/admin/teams", "Teams"),
            nav_item(active, Nav::AdminPool, "/admin/pool", "Pool"),
        )
    } else {
        String::new()
    };
    format!(
        r##"<aside class="sidebar" aria-label="Console navigation">
  <div class="wordmark">opencode-go-proxy</div>
  <nav class="nav">
    <div class="nav-section">
      <div class="nav-label">Personal</div>
      {}
      {}
      {}
    </div>
    {admin_section}
  </nav>
  <div class="sidebar-user">
    <div class="email">{}</div>
    <a href="#" hx-post="/logout" hx-target="body">Sign out</a>
  </div>
</aside>"##,
        nav_item(active, Nav::Dashboard, "/", "Dashboard"),
        nav_item(active, Nav::Tokens, "/tokens", "Tokens"),
        nav_item(active, Nav::Requests, "/requests", "Requests"),
        esc(email),
    )
}

/// Wraps one `<main class="content">` fragment in the full document shell.
pub(crate) fn document_shell(
    title: &str,
    active: Nav,
    email: &str,
    admin: bool,
    main: &str,
) -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{} · opencode-go-proxy</title>
<link rel="preconnect" href="https://fonts.googleapis.com">
<link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>
<link href="https://fonts.googleapis.com/css2?family=IBM+Plex+Mono:wght@400;500&family=IBM+Plex+Sans:wght@400;500;600&display=swap" rel="stylesheet">
<link rel="stylesheet" href="/static/tokens.css">
<link rel="stylesheet" href="/static/components.css">
<script src="https://unpkg.com/htmx.org@2.0.4" integrity="sha384-HGfztofotfshcF7+8n44JQL2oJmowVChPTg48S+jvZoztPfvwD79OC/LTtG6dMp+" crossorigin="anonymous"></script>
</head>
<body>
<div class="app-shell">
{}
{}
</div>
{}
</body>
</html>"#,
        esc(title),
        sidebar(active, email, admin),
        main,
        GLOBAL_SCRIPT,
    )
}

/// Renders the `<main class="content">` column around page content.
pub(crate) fn main_column(content: &str) -> String {
    format!(
        r#"<main class="content">
  <div class="page">

{content}

  </div>
</main>"#
    )
}

/// The L6 auth splash: centered sign-in link, no sidebar.
pub(crate) fn sign_in_page(sign_in_url: &str) -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Sign in · opencode-go-proxy</title>
<link rel="stylesheet" href="/static/tokens.css">
<link rel="stylesheet" href="/static/components.css">
</head>
<body>
<div class="auth-splash">
  <div class="wordmark">opencode-go-proxy</div>
  <p class="chart-note">Sign in with your organization account to use the console.</p>
  <a class="btn btn-primary" href="{}">Sign in</a>
</div>
</body>
</html>"#,
        esc(sign_in_url),
    )
}
