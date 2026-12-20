use ocp_upstream_contract::{ProviderConfigError, ProviderDefinition};
use serde::Deserialize;

use crate::OpenCodeGoConfig;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenCodeGoKeyConfig {
    pub base_url: Option<String>,
}

impl OpenCodeGoKeyConfig {
    pub fn parse(json: &str) -> Result<Self, ProviderConfigError> {
        if json.len() > 65_536 {
            return Err(ProviderConfigError);
        }
        let config: Self = serde_json::from_str(json).map_err(|_| ProviderConfigError)?;
        if let Some(base) = &config.base_url {
            OpenCodeGoConfig::new(base.clone(), "proxy".to_owned())
                .map_err(|_| ProviderConfigError)?;
        }
        Ok(config)
    }
}

pub fn definition() -> ProviderDefinition {
    ProviderDefinition {
        id: "opencode-go".to_owned(),
        name: "opencode-go".to_owned(),
        supports_balance: false,
        stream_usage_injection: true,
        schema_json: serde_json::json!({
            "$id":"opencode-go/v1", "type":"object", "additionalProperties":false,
            "properties": {"base_url": {"type":"string", "format":"uri", "title":"Base URL", "description":"Optional override of the opencode-go service URL."}}
        }).to_string(),
    }
}

pub fn validate_key(credential: &str, json: &str) -> Result<(), ProviderConfigError> {
    let body = credential
        .strip_prefix("oc_sk_")
        .ok_or(ProviderConfigError)?;
    if !(16..=4096).contains(&body.len())
        || !body
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(ProviderConfigError);
    }
    OpenCodeGoKeyConfig::parse(json).map(|_| ())
}
