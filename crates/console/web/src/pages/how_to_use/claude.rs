//! Claude Code sections of the integration guide: connection and auto mode.

use sycamore::prelude::*;

use super::parts::{code_block, panel, reference_table};

/// Optional settings that matter for a model id Claude Code does not know.
const MODEL_SETTINGS: &[(&str, &str)] = &[
    (
        "CLAUDE_CODE_MAX_CONTEXT_TOKENS",
        "The model’s real context window in tokens. Without it, Claude Code guesses the window of an alias it does not recognize, and compacts too late when the guess is too large.",
    ),
    (
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        "Alias for background work such as session titles.",
    ),
    (
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "Alias behind the name sonnet. Without it the name sends a claude-… id, which the proxy rejects unless your operator made it an alias.",
    ),
    (
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "The same for the name opus.",
    ),
    ("CLAUDE_CODE_SUBAGENT_MODEL", "Default alias for subagents."),
];

const AUTO_MODE_SETTINGS: &[(&str, &str)] = &[
    (
        "CLAUDE_CODE_AUTO_MODE_SERVER=0",
        "Skips the server-side check and uses Claude Code’s own classifier requests. Set it for non-Claude models. Ignored from February 16, 2027.",
    ),
    (
        "CLAUDE_CODE_AUTO_MODE_MODEL=<alias>",
        "Optional. Alias that answers the classifier requests. When unset, Claude Code tries claude-sonnet-5 first, then falls back to the session’s model.",
    ),
    (
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
        "Leave unset, or set CLAUDE_CODE_AUTO_MODE_SERVER=0 with it. It stops feature-flag fetching, which can remove the fallback to classifier requests.",
    ),
];

const AUTO_MODE_SUPPORT: &[(&str, &str)] = &[
    (
        "Claude model",
        "The server-side check works when the upstream returns its result. The proxy passes the request and the result through unchanged on pass-through providers.",
    ),
    (
        "Other model, before February 16, 2027",
        "Claude Code’s own classifier requests work, answered by an alias.",
    ),
    (
        "Other model, from February 16, 2027",
        "Not supported by Claude Code. Actions that need a check ask for approval, or are denied in claude -p.",
    ),
];

/// Connection and model settings.
pub(super) fn connection(edge: &str) -> View {
    let shell = format!(
        "export ANTHROPIC_BASE_URL=\"{edge}/anthropic\"\nexport ANTHROPIC_AUTH_TOKEN=\"<token>\"\nexport ANTHROPIC_MODEL=\"<alias>\"\nclaude"
    );
    let settings = format!(
        "{{\n  \"env\": {{\n    \"ANTHROPIC_BASE_URL\": \"{edge}/anthropic\",\n    \"ANTHROPIC_AUTH_TOKEN\": \"<token>\",\n    \"ANTHROPIC_MODEL\": \"<alias>\",\n    \"CLAUDE_CODE_MAX_CONTEXT_TOKENS\": \"<context window>\"\n  }}\n}}"
    );
    let shell = code_block("For one shell:", shell);
    let settings = code_block("For every session, in ~/.claude/settings.json:", settings);
    let table = reference_table(["Optional variable", "Purpose"], MODEL_SETTINGS);
    panel(
        "3 · Claude Code",
        view! {
            p {
                "Claude Code speaks Anthropic Messages. The base URL ends in "
                span(class="fe-inline-code") { "/anthropic" }
                "; Claude Code appends "
                span(class="fe-inline-code") { "/v1/messages" }
                " itself."
            }
            (shell)
            (settings)
            (table)
            p(class="fe-muted") {
                "Run "
                span(class="fe-inline-code") { "/status" }
                " inside Claude Code to confirm the base URL and the model."
            }
        },
    )
}

/// Auto mode: which check runs, and how to configure it behind the proxy.
pub(super) fn auto_mode() -> View {
    let example = code_block(
        "For a non-Claude model:",
        "export CLAUDE_CODE_AUTO_MODE_SERVER=0\nclaude --permission-mode auto".to_owned(),
    );
    let settings = reference_table(["Variable", "Effect"], AUTO_MODE_SETTINGS);
    let support = reference_table(["Session", "Auto mode"], AUTO_MODE_SUPPORT);
    panel(
        "4 · Claude Code auto mode",
        view! {
            p {
                "Auto mode checks risky actions before they run. By default Claude Code asks the API "
                "to do it: the request carries the "
                span(class="fe-inline-code") { "safeguards" }
                " field, and the response must carry "
                span(class="fe-inline-code") { "safeguard_results" }
                ". Only Claude models return that result."
            }
            (support)
            (example)
            (settings)
            div(class="fe-alert fe-alert--warn") {
                span(class="fe-alert__tag") { "NOTE" }
                div {
                    "The proxy never invents a safety result. Without auto mode, use "
                    span(class="fe-inline-code") { "--permission-mode acceptEdits" }
                    ", or "
                    span(class="fe-inline-code") { "dontAsk" }
                    " with allow rules for scripted runs."
                }
            }
            p(class="fe-muted") {
                "The "
                span(class="fe-inline-code") { "safeguards" }
                " field holds your user name, working paths, and git state. It reaches the upstream provider like the rest of the request. Setting CLAUDE_CODE_AUTO_MODE_SERVER=0 stops sending it."
            }
        },
    )
}
