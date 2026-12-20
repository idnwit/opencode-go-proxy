use std::collections::BTreeMap;

use ocp_upstream_contract::{ProviderConfigError, ProviderDefinition};
use serde::Deserialize;

use crate::price::ModelPrice;
use crate::{DeepSeekConfig, PriceList};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeepSeekKeyConfig {
    pub base_url: Option<String>,
    #[serde(default)]
    prices: BTreeMap<String, ModelPrice>,
}

impl DeepSeekKeyConfig {
    pub fn parse(json: &str) -> Result<Self, ProviderConfigError> {
        if json.len() > 65_536 {
            return Err(ProviderConfigError);
        }
        let config: Self = serde_json::from_str(json).map_err(|_| ProviderConfigError)?;
        if let Some(base) = &config.base_url {
            DeepSeekConfig::new(base.clone(), "proxy".to_owned())
                .map_err(|_| ProviderConfigError)?;
        }
        for price in config.prices.values() {
            price.validate().map_err(|_| ProviderConfigError)?;
        }
        Ok(config)
    }

    pub fn price_list(&self) -> PriceList {
        self.prices
            .iter()
            .fold(PriceList::published(), |list, (model, price)| {
                list.with_model(model, price.clone())
            })
    }
}

pub fn definition() -> ProviderDefinition {
    ProviderDefinition {
        id: "deepseek".to_owned(),
        name: "DeepSeek Cloud".to_owned(),
        supports_balance: true,
        stream_usage_injection: false,
        schema_json: serde_json::json!({
            "$id":"deepseek/v1", "type":"object", "additionalProperties":false,
            "properties": {
                "base_url": {"type":"string", "format":"uri", "title":"Base URL", "description":"Optional override. Default: https://api.deepseek.com"},
                "prices": {"type":"object", "title":"Price overrides (JSON)", "description":"Optional model → rates object: hit_peak, hit_offpeak, miss_peak, miss_offpeak, output_peak, output_offpeak. Each rate is a decimal string in USD per million tokens."}
            }
        }).to_string(),
    }
}

pub fn validate_key(credential: &str, json: &str) -> Result<(), ProviderConfigError> {
    if !(16..=4096).contains(&credential.len())
        || !credential.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
    {
        return Err(ProviderConfigError);
    }
    DeepSeekKeyConfig::parse(json).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_schema_and_exact_prices() {
        assert!(validate_key("sk-test-not-a-real-key", "{}").is_ok());
        assert!(DeepSeekKeyConfig::parse(r#"{"unknown":true}"#).is_err());
        assert!(
            DeepSeekKeyConfig::parse(r#"{"base_url":"https://user:password@example.com"}"#)
                .is_err()
        );
        assert!(DeepSeekKeyConfig::parse(r#"{"prices":{"x":{"hit_peak":"-1"}}}"#).is_err());
    }
}
