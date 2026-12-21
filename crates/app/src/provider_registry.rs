use std::sync::Arc;

use ocp_pipeline_transforms::SharedUsageExtension;
use ocp_upstream_contract::{ProviderCatalog, ProviderConfigError, ProviderDefinition};
use ocp_upstream_deepseek::{DeepSeekClient, DeepSeekConfig, DeepSeekUsageExtension};
use ocp_upstream_local_openai::{LocalOpenAiClient, LocalOpenAiConfig, LocalOpenAiUsageExtension};
use ocp_upstream_opencode_go::{OpenCodeGoClient, OpenCodeGoConfig, OpenCodeGoUsageExtension};

use crate::shared_upstream::SharedUpstream;

pub(crate) struct StaticProviderCatalog;

impl ProviderCatalog for StaticProviderCatalog {
    fn definitions(&self) -> Vec<ProviderDefinition> {
        vec![
            ocp_upstream_opencode_go::config_schema::definition(),
            ocp_upstream_deepseek::config::definition(),
            ocp_upstream_local_openai::config::definition(),
        ]
    }

    fn validate(
        &self,
        provider: &str,
        credential: &str,
        config_json: &str,
    ) -> Result<(), ProviderConfigError> {
        match provider {
            "opencode-go" => {
                ocp_upstream_opencode_go::config_schema::validate_key(credential, config_json)
            }
            "deepseek" => ocp_upstream_deepseek::config::validate_key(credential, config_json),
            "local-openai" => {
                ocp_upstream_local_openai::config::validate_key(credential, config_json)
            }
            _ => Err(ProviderConfigError),
        }
    }
}

/// Catalog view containing only the provider partitions a composition wired.
///
/// The single-process dev/test path wires only the opencode-go provider forwarder.
/// Advertising the full static catalog there would let operators store keys
/// the edge cannot route honestly; validation therefore fails closed for every
/// unwired provider id.
pub(crate) struct WiredProviderCatalog {
    provider: &'static str,
}

impl WiredProviderCatalog {
    /// Creates the catalog view for one wired provider partition.
    pub(crate) fn single(provider: &'static str) -> Self {
        Self { provider }
    }
}

impl ProviderCatalog for WiredProviderCatalog {
    fn definitions(&self) -> Vec<ProviderDefinition> {
        StaticProviderCatalog
            .definitions()
            .into_iter()
            .filter(|definition| definition.id == self.provider)
            .collect()
    }

    fn validate(
        &self,
        provider: &str,
        credential: &str,
        config_json: &str,
    ) -> Result<(), ProviderConfigError> {
        if provider != self.provider {
            return Err(ProviderConfigError);
        }
        StaticProviderCatalog.validate(provider, credential, config_json)
    }
}

#[derive(Clone)]
pub(crate) struct ProviderAssemblyConfig {
    pub opencode_base_url: String,
    pub deepseek_base_url: String,
    pub local_openai_base_url: String,
    pub user_agent: String,
}

impl ProviderAssemblyConfig {
    pub fn assemble(
        &self,
        provider: &str,
        credential: &str,
        json: &str,
    ) -> Result<(SharedUpstream, SharedUsageExtension), ProviderConfigError> {
        StaticProviderCatalog.validate(provider, credential, json)?;
        match provider {
            "opencode-go" => self.assemble_opencode(json),
            "deepseek" => self.assemble_deepseek(json),
            "local-openai" => self.assemble_local_openai(json),
            _ => Err(ProviderConfigError),
        }
    }

    fn assemble_opencode(
        &self,
        json: &str,
    ) -> Result<(SharedUpstream, SharedUsageExtension), ProviderConfigError> {
        let config = ocp_upstream_opencode_go::config_schema::OpenCodeGoKeyConfig::parse(json)?;
        let config = OpenCodeGoConfig::new(
            config
                .base_url
                .unwrap_or_else(|| self.opencode_base_url.clone()),
            self.user_agent.clone(),
        )
        .map_err(|_| ProviderConfigError)?;
        let client = OpenCodeGoClient::new(config).map_err(|_| ProviderConfigError)?;
        Ok((
            SharedUpstream::from_opencode_go(client),
            Arc::new(OpenCodeGoUsageExtension),
        ))
    }

    fn assemble_deepseek(
        &self,
        json: &str,
    ) -> Result<(SharedUpstream, SharedUsageExtension), ProviderConfigError> {
        let config = ocp_upstream_deepseek::config::DeepSeekKeyConfig::parse(json)?;
        let price_list = config.price_list();
        let extension_price_list = price_list.clone();
        let extension = DeepSeekUsageExtension::new(
            price_list,
            Arc::new(|| crate::system::now_unix_millis() / 1000),
        );
        let config = DeepSeekConfig::new(
            config
                .base_url
                .unwrap_or_else(|| self.deepseek_base_url.clone()),
            self.user_agent.clone(),
        )
        .map_err(|_| ProviderConfigError)?;
        let client =
            DeepSeekClient::new(config, extension_price_list).map_err(|_| ProviderConfigError)?;
        Ok((SharedUpstream::from_deepseek(client), Arc::new(extension)))
    }

    fn assemble_local_openai(
        &self,
        json: &str,
    ) -> Result<(SharedUpstream, SharedUsageExtension), ProviderConfigError> {
        let config = ocp_upstream_local_openai::config::LocalOpenAiKeyConfig::parse(json)?;
        let config = LocalOpenAiConfig::new(
            config
                .base_url
                .unwrap_or_else(|| self.local_openai_base_url.clone()),
            self.user_agent.clone(),
        )
        .map_err(|_| ProviderConfigError)?;
        let client = LocalOpenAiClient::new(config).map_err(|_| ProviderConfigError)?;
        Ok((
            SharedUpstream::from_local_openai(client),
            Arc::new(LocalOpenAiUsageExtension),
        ))
    }
}

#[cfg(test)]
mod tests {
    use ocp_upstream_contract::ProviderCatalog;

    use super::StaticProviderCatalog;

    #[test]
    fn local_openai_is_registered_and_validates_placeholder_material() {
        let definitions = StaticProviderCatalog.definitions();
        let definition = definitions
            .iter()
            .find(|definition| definition.id == "local-openai")
            .expect("local provider registered");
        assert!(!definition.supports_balance);
        assert!(definition.stream_usage_injection);
        assert!(
            StaticProviderCatalog
                .validate(
                    "local-openai",
                    "placeholder",
                    r#"{"base_url":"http://127.0.0.1:8009"}"#
                )
                .is_ok()
        );
        assert!(
            StaticProviderCatalog
                .validate("local-openai", "", "{}")
                .is_err()
        );
    }

    #[test]
    fn wired_catalog_hides_and_rejects_unwired_providers() {
        use super::WiredProviderCatalog;

        let catalog = WiredProviderCatalog::single("opencode-go");
        let definitions = catalog.definitions();
        assert_eq!(definitions.len(), 1, "case=only wired provider visible");
        assert_eq!(definitions[0].id, "opencode-go");
        assert!(
            catalog
                .validate("deepseek", "sk-deepseek-test-material", "{}")
                .is_err(),
            "case=unwired provider validation fails closed"
        );
        assert!(
            catalog
                .validate("opencode-go", "oc_sk_validkey00000001", "{}")
                .is_ok(),
            "case=wired provider validation delegates"
        );
    }
}
