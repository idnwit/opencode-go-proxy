//! The tokens page (`L3 table-page`), copying `tokens.html`.

use ocp_console_usecases::{TokenCreation, TokenRow};

use crate::escape::esc;
use crate::fmt;

/// Renders one token row copying the sample structure.
fn row_html(row: &TokenRow) -> String {
    let created = fmt::date(row.created_at_unix);
    let last_used = match row.last_used_at_unix {
        Some(unix) => format!(r#"<td class="mono tnum">{}</td>"#, fmt::date(unix)),
        None => r#"<td class="dim italic">Never</td>"#.to_owned(),
    };
    if row.active {
        format!(
            r#"<tr>
  <td>{}</td><td class="mono">{}</td><td class="mono tnum">{created}</td>{last_used}<td><span class="pill pill-ok">active</span></td>
  <td><button class="btn-text" type="button" hx-delete="/tokens/{}" hx-target="closest tr" hx-confirm="Revoke {}? New requests reject immediately." aria-label="Revoke {} token">revoke</button></td>
</tr>"#,
            esc(&row.name),
            esc(&row.masked),
            esc(row.id.as_str()),
            esc(&row.name),
            esc(&row.name),
        )
    } else {
        format!(
            r#"<tr class="dimmed">
  <td>{}</td><td class="mono">{}</td><td class="mono tnum">{created}</td>{last_used}<td><span class="pill pill-dim">revoked</span></td>
  <td></td>
</tr>"#,
            esc(&row.name),
            esc(&row.masked),
        )
    }
}

/// Renders the full `<main>` fragment for the tokens page.
pub(crate) fn render(rows: &[TokenRow]) -> String {
    let body = if rows.is_empty() {
        r##"<tr><td colspan="6"><div class="empty-state"><p>No tokens yet. Create one to start calling inference.</p><button class="btn btn-primary" type="button" hx-get="/tokens/new" hx-target="#modal-root">Create token</button></div></td></tr>"##.to_owned()
    } else {
        rows.iter().map(row_html).collect()
    };
    let content = format!(
        r##"    <header class="title-row">
      <h1>Tokens</h1>
      <button class="btn btn-primary" type="button" hx-get="/tokens/new" hx-target="#modal-root" aria-label="Create token">Create token</button>
    </header>
    <section class="panel table-panel">
      <div class="table-scroll"><table class="data-table">
        <thead><tr><th>Name</th><th>Prefix</th><th>Created</th><th>Last used</th><th>Status</th><th aria-label="Actions"></th></tr></thead>
        <tbody>{body}</tbody>
      </table></div>
    </section>
    <div id="modal-root"></div>"##
    );
    crate::shell::main_column(&content)
}

/// Renders the creation modal form fragment (`/tokens/new`).
pub(crate) fn create_form() -> String {
    r##"<dialog class="modal" open aria-modal="true" aria-labelledby="token-create-title">
  <div class="modal-inner">
    <h2 class="modal-title" id="token-create-title">Create token</h2>
    <form hx-post="/tokens" hx-target="#modal-root">
      <div class="form-row"><input class="inline-input" name="name" maxlength="64" required placeholder="token name, e.g. laptop" aria-label="Token name"></div>
      <div class="modal-actions">
        <button class="btn btn-ghost" type="button" data-close-dialog>Cancel</button>
        <button class="btn btn-primary" type="submit">Create</button>
      </div>
    </form>
  </div>
</dialog>"##.to_owned()
}

/// Renders the one-time reveal modal.
///
/// `docs/specs/console/03-member-tokens.md` lifecycle rule 1: plaintext
/// appears exactly once, here, with a copy action and the warning. This is
/// the single template in the system that may receive plaintext.
pub(crate) fn reveal(creation: &TokenCreation) -> String {
    let plaintext = creation.plaintext().expose();
    format!(
        r#"<dialog class="modal" open aria-modal="true" aria-labelledby="token-created-title">
  <div class="modal-inner">
    <h2 class="modal-title" id="token-created-title">Token created</h2>
    <p class="modal-warning">Copy this token now. It is shown once and cannot be recovered.</p>
    <p class="modal-help">Authorization: Bearer ocp_… &nbsp;·&nbsp; set it as <code>OPENAI_API_KEY</code> or your agent&rsquo;s API key for Claude Code and Codex, with the proxy base URL.</p>
    <div class="key-reveal">
      <code>{}</code>
      <button class="copy-btn" type="button" data-copy="{}" aria-label="Copy token">copy</button>
    </div>
    <div class="modal-actions">
      <button class="btn btn-primary" type="button" data-close-dialog>Done</button>
    </div>
  </div>
</dialog>"#,
        esc(plaintext),
        esc(plaintext),
    )
}
