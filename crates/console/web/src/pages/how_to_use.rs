//! The integration guide page (`docs/specs/console/07-integration-guide.md`):
//! static instructions for pointing coding agents at the gateway edge.

use sycamore::prelude::*;

/// Renders the full page content for the given edge base URL display value.
///
/// `edge` is either the operator-configured `OCP_EDGE_PUBLIC_URL` or the
/// literal `<edge-url>` placeholder, which appears inside every command so a
/// copied snippet carries the substitution point with it.
pub(crate) fn render(edge: &str, configured: bool) -> View {
    let bearer_note = "Authorization: Bearer <token>";
    let anthropic_url = format!("{edge}/anthropic/v1/messages");
    let responses_url = format!("{edge}/openai/v1/responses");
    let chat_url = format!("{edge}/openai/v1/chat/completions");
    let models_url = format!("{edge}/openai/v1/models");
    let edge_note = if configured {
        View::new()
    } else {
        view! {
            p(class="fe-muted") {
                "This console does not know where the proxy edge is deployed. Replace "
                span(class="fe-inline-code") { "<edge-url>" }
                " with the address your operator publishes — for example "
                span(class="fe-inline-code") { "http://proxy.internal:8080" }
                " or the LAN address of this deployment."
            }
        }
    };
    let claude_cmd = format!(
        "export ANTHROPIC_BASE_URL=\"{edge}/anthropic\"\nexport ANTHROPIC_AUTH_TOKEN=\"<token>\""
    );
    let codex_conf = format!(
        "model = \"<alias>\"\nmodel_provider = \"ocp\"\nmodel_providers.ocp = {{ name = \"ocp\", base_url = \"{edge}/openai/v1\", wire_api = \"responses\", env_key = \"OCP_API_KEY\" }}"
    );
    let codex_env = "export OCP_API_KEY=\"<token>\"";
    let openai_hint = format!("{edge}/openai/v1");
    let content = view! {
        header(class="fe-pagehead") {
            h1(class="fe-pagehead__title") { "How to use" }
            div(class="fe-toolbar") {
                a(
                    class="fe-link",
                    href="/tokens",
                    "hx-get"="/tokens",
                    "hx-target"="main",
                    "hx-push-url"="true"
                ) { "Manage tokens →" }
            }
        }

        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "1 · Get a token" }
            }
            div(class="fe-panel__body fe-stack") {
                p {
                    "Coding agents authenticate with a downstream token — an "
                    span(class="fe-inline-code") { "ocp_…" }
                    " key that only you control. Create one on the "
                    a(class="fe-link", href="/tokens") { "tokens page" }
                    ": name it after the harness or machine using it, copy the plaintext "
                    "immediately, it is shown exactly once."
                }
                p(class="fe-muted") {
                    "Every request sends it as a bearer credential: "
                    span(class="fe-inline-code") { (bearer_note) }
                    ". Anthropic-native clients may send the same token in "
                    span(class="fe-inline-code") { "x-api-key" }
                    ". Usage counts toward your personal quota. One token per harness keeps "
                    "the requests ledger readable; revoke a token the moment a machine is retired."
                }
            }
        }

        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "2 · Endpoint shape" }
            }
            div(class="fe-panel__body fe-stack") {
                (edge_note)
                p {
                    "The edge is a thin pass-through for the three agent protocols. Append the "
                    "path of the API your harness speaks to the base URL. Model discovery lists only "
                    "the aliases your operator chose to support; use one of those exact ids. Upstream "
                    "ids are not implicitly valid: a bare name works only when the operator made it "
                    "an alias, and provider-prefixed ids are always rejected."
                }
                div(class="fe-table-wrap") {
                    table(class="fe-table") {
                        thead {
                            tr {
                                th { "API" }
                                th { "Path" }
                                th { "Used by" }
                            }
                        }
                        tbody {
                            tr {
                                td { "Anthropic Messages" }
                                td(class="id") { (anthropic_url.clone()) }
                                td { "Claude Code" }
                            }
                            tr {
                                td { "OpenAI Responses" }
                                td(class="id") { (responses_url.clone()) }
                                td { "Codex" }
                            }
                            tr {
                                td { "OpenAI Chat Completions" }
                                td(class="id") { (chat_url.clone()) }
                                td { "Pi, Hermes, generic tooling" }
                            }
                            tr {
                                td { "Model catalog" }
                                td(class="id") { (models_url.clone()) }
                                td { "client-side discovery" }
                            }
                        }
                    }
                }
            }
        }

        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "3 · Claude Code" }
            }
            div(class="fe-panel__body fe-stack") {
                p {
                    "Point the Anthropic SDK environment at the edge and start Claude Code with one "
                    "catalog alias, for example "
                    span(class="fe-inline-code") { "claude --model <alias> -p \"hello\"" }
                    ":"
                }
                div(class="fe-codeblock") {
                    pre(class="fe-code") { code { (claude_cmd) } }
                }
            }
        }

        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "4 · Codex" }
            }
            div(class="fe-panel__body fe-stack") {
                p {
                    "Register a custom provider in "
                    span(class="fe-inline-code") { "~/.codex/config.toml" }
                    " speaking the Responses API, and export the token under the referenced env key:"
                }
                div(class="fe-codeblock") {
                    pre(class="fe-code") { code { (codex_conf) } }
                }
                div(class="fe-codeblock") {
                    pre(class="fe-code") { code { (codex_env) } }
                }
            }
        }

        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "5 · OpenAI-compatible harnesses" }
            }
            div(class="fe-panel__body fe-stack") {
                p {
                    "Pi, Hermes, and any tool that accepts an OpenAI base URL can use chat "
                    "completions directly. Configure the base URL "
                    span(class="fe-inline-code") { (openai_hint) }
                    " and the token as the API key; consult the harness documentation for where "
                    "custom providers are registered. Set the harness model to one alias id from the "
                    "catalog."
                }
            }
        }

        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Sessions and observability" }
            }
            div(class="fe-panel__body fe-stack") {
                p {
                    "Send a stable session id with every request of one conversation via "
                    span(class="fe-inline-code") { "x-opencode-session" }
                    " so the pool pins the conversation to one upstream key and reuses its cache. "
                    "When absent, the proxy synthesizes one per token and hour — correct but not sticky."
                }
                p(class="fe-muted") {
                    "Enable trace on a token from the tokens page while debugging a harness: the "
                    "requests ledger then captures request and response bodies for that token. "
                    "Leave it off in steady state — bodies may contain sensitive content."
                }
            }
        }
    };
    crate::shell::main_column(content)
}
