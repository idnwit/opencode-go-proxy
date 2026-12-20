use ocp_upstream_contract::{ProviderConfigError, ProviderDefinition};
use serde::Deserialize;

use crate::LocalOpenAiConfig;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalOpenAiKeyConfig {
    pub base_url: Option<String>,
}

impl LocalOpenAiKeyConfig {
    pub fn parse(json: &str) -> Result<Self, ProviderConfigError> {
        if json.len() > 65_536 {
            return Err(ProviderConfigError);
        }
        let config: Self = serde_json::from_str(json).map_err(|_| ProviderConfigError)?;
        if let Some(base) = &config.base_url {
            LocalOpenAiConfig::new(base.clone(), "proxy".to_owned())
                .map_err(|_| ProviderConfigError)?;
        }
        Ok(config)
    }
}

pub fn definition() -> ProviderDefinition {
    ProviderDefinition {
        id: "local-openai".to_owned(),
        name: "Local OpenAI-compatible".to_owned(),
        supports_balance: false,
        stream_usage_injection: true,
        schema_json: serde_json::json!({
            "$id":"local-openai/v1", "type":"object", "additionalProperties":false,
            "properties": {
                "base_url": {"type":"string", "format":"uri", "title":"Base URL", "description":"Local OpenAI-compatible server origin, for example http://127.0.0.1:8009. The credential field is placeholder identity material and is never sent upstream."}
            }
        }).to_string(),
    }
}

pub fn validate_key(credential: &str, json: &str) -> Result<(), ProviderConfigError> {
    // The upstream is unauthenticated. Pool material is only a unique local
    // identity placeholder, so it must be non-empty printable ASCII but no
    // provider key shape is imposed.
    if credential.is_empty()
        || credential.len() > 4096
        || !credential.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
    {
        return Err(ProviderConfigError);
    }
    LocalOpenAiKeyConfig::parse(json).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_placeholder_material_and_base_url() {
        assert!(validate_key("local-placeholder", "{}").is_ok());
        assert!(validate_key("", "{}").is_err());
        assert!(validate_key("white space", "{}").is_err());
        assert!(validate_key("local-placeholder", r#"{"unknown":true}"#).is_err());
        assert!(LocalOpenAiKeyConfig::parse(r#"{"base_url":"http://127.0.0.1:8009"}"#).is_ok());
        assert!(
            LocalOpenAiKeyConfig::parse(r#"{"base_url":"http://user@127.0.0.1:8009"}"#).is_err()
        );
    }
}
