//! Guide sections for the OpenAI-protocol coding agents.

use sycamore::prelude::*;

use super::parts::{code_block, panel};

const EXPORT_KEY: &str = "export OCP_API_KEY=\"<token>\"";

fn export_key() -> View {
    code_block("In the shell that starts the agent:", EXPORT_KEY.to_owned())
}

pub(super) fn codex(edge: &str) -> View {
    let config = format!(
        "model = \"<alias>\"\nmodel_provider = \"ocp\"\nmodel_context_window = <context window>\n\n[model_providers.ocp]\nname = \"ocp\"\nbase_url = \"{edge}/openai/v1\"\nenv_key = \"OCP_API_KEY\"\nwire_api = \"responses\"\nenv_http_headers = {{ \"x-opencode-session\" = \"OCP_SESSION\" }}"
    );
    let config = code_block("In ~/.codex/config.toml:", config);
    let key = export_key();
    panel(
        "5 · Codex",
        view! {
            p { "Codex speaks OpenAI Responses through a custom provider." }
            (config)
            (key)
            p(class="fe-muted") {
                "Codex warns that model metadata was not found for an alias. "
                span(class="fe-inline-code") { "model_context_window" }
                " supplies the value that matters most. The session header is optional and is sent only when "
                span(class="fe-inline-code") { "OCP_SESSION" }
                " is set."
            }
        },
    )
}

pub(super) fn opencode(edge: &str) -> View {
    let config = format!(
        r#"{{
  "$schema": "https://opencode.ai/config.json",
  "model": "ocp/<alias>",
  "providers": {{
    "ocp": {{
      "env": ["OCP_API_KEY"],
      "package": "@opencode/ai/providers/openai-compatible",
      "settings": {{ "baseURL": "{edge}/openai/v1" }},
      "models": {{ "<alias>": {{}} }}
    }}
  }}
}}"#
    );
    let config = code_block(
        "In opencode.json, in the project or in ~/.config/opencode:",
        config,
    );
    let key = export_key();
    panel(
        "6 · OpenCode",
        view! {
            p { "OpenCode speaks Chat Completions through a custom provider. List every alias you want to select under models." }
            (config)
            (key)
        },
    )
}

pub(super) fn pi(edge: &str) -> View {
    let config = format!(
        r#"{{
  "providers": {{
    "ocp": {{
      "baseUrl": "{edge}/openai/v1",
      "api": "openai-completions",
      "apiKey": "$OCP_API_KEY",
      "models": [{{ "id": "<alias>" }}]
    }}
  }}
}}"#
    );
    let config = code_block("In ~/.pi/agent/models.json:", config);
    let key = export_key();
    let run = code_block("Start it with:", "pi --model ocp/<alias>".to_owned());
    panel(
        "7 · Pi",
        view! {
            p { "Pi speaks Chat Completions through a custom provider." }
            (config)
            (key)
            (run)
        },
    )
}

pub(super) fn hermes_and_generic(edge: &str) -> View {
    let hermes = format!(
        "model:\n  default: <alias>\n  provider: custom\n  base_url: {edge}/openai/v1\n  key_env: OCP_API_KEY"
    );
    let hermes = code_block("Hermes, in ~/.hermes/config.yaml:", hermes);
    let key = export_key();
    let curl = format!(
        "curl {edge}/openai/v1/chat/completions \\\n  -H \"Authorization: Bearer $OCP_API_KEY\" \\\n  -H \"Content-Type: application/json\" \\\n  -d '{{\"model\":\"<alias>\",\"messages\":[{{\"role\":\"user\",\"content\":\"hello\"}}]}}'"
    );
    let curl = code_block("Check any setup without an agent:", curl);
    let base = format!("{edge}/openai/v1");
    panel(
        "8 · Hermes and other OpenAI-compatible tools",
        view! {
            p {
                "Any tool that accepts an OpenAI base URL works. Use the base URL "
                span(class="fe-inline-code") { (base) }
                ", the token as the API key, and one alias as the model."
            }
            (hermes)
            (key)
            (curl)
        },
    )
}
